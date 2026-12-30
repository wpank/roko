#![allow(missing_docs)]

use std::time::Duration;

use roko_runtime::{
    cancel::CancelToken,
    process::{
        ProcessResumeError, ProcessResumePolicy, ProcessSessionConfig, ProcessSessionLedger,
        ProcessSessionState, ProcessSupervisor, SpawnConfig,
    },
};
use tokio::{
    process::Command,
    time::{Instant, sleep, timeout},
};

/// How long a wait for something that must happen may take. The wait ends
/// as soon as it happens, so the deadline can be long enough for a loaded
/// machine without slowing an idle one.
const DEADLINE: Duration = Duration::from_secs(30);

/// How often such a wait looks.
const POLL: Duration = Duration::from_millis(25);

/// How long a child gets between SIGTERM and SIGKILL.
const GRACE: Duration = Duration::from_millis(50);

fn spawn_config(label: &str, grace_period: Duration) -> SpawnConfig {
    let (program, args) = long_running_command();

    SpawnConfig {
        program,
        args,
        grace_period,
        label: label.to_string(),
        ..Default::default()
    }
}

fn session_config(path: std::path::PathBuf, suffix: &str) -> ProcessSessionConfig {
    ProcessSessionConfig {
        session_id: format!("session-{suffix}"),
        invocation_id: format!("invocation-{suffix}"),
        backend_id: "test-backend".to_string(),
        task_id: Some(format!("task-{suffix}")),
        reuse_policy_id: Some("test-policy".to_string()),
        resumable: true,
        timeout_ms: Some(50),
        ledger_path: path,
    }
}

#[cfg(unix)]
fn long_running_command() -> (String, Vec<String>) {
    (
        "bash".to_string(),
        vec![
            "-c".to_string(),
            "trap '' TERM; while :; do :; done".to_string(),
        ],
    )
}

#[cfg(windows)]
fn long_running_command() -> (String, Vec<String>) {
    (
        "powershell".to_string(),
        vec![
            "-NoProfile".to_string(),
            "-Command".to_string(),
            "while ($true) { Start-Sleep -Milliseconds 100 }".to_string(),
        ],
    )
}

async fn wait_until_process_stops(pid: u32) {
    timeout(DEADLINE, async {
        loop {
            if !process_is_running(pid).await {
                return;
            }
            sleep(POLL).await;
        }
    })
    .await
    .expect("process should stop within the deadline");
}

async fn process_is_running(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let output = Command::new("sh")
            .args(["-c", &format!("ps -o stat= -p {pid}")])
            .output()
            .await
            .expect("ps should be available");

        if !output.status.success() {
            return false;
        }

        let state = String::from_utf8_lossy(&output.stdout).trim().to_string();
        !state.is_empty() && !state.starts_with('Z')
    }

    #[cfg(windows)]
    {
        let output = Command::new("cmd")
            .args(["/C", &format!(r#"tasklist /FI "PID eq {pid}" /NH"#)])
            .output()
            .await
            .expect("tasklist should be available");

        if !output.status.success() {
            return false;
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        stdout.contains(&pid.to_string())
    }
}

/// The child says when it ignores SIGTERM by creating a file, and the test
/// shuts it down only then: a SIGTERM that arrived before its trap would end
/// it without the escalation under test.
#[tokio::test(flavor = "current_thread")]
#[cfg(unix)]
async fn sigterm_then_sigkill_escalates_when_the_child_ignores_term() {
    let cancel = CancelToken::new();
    let supervisor = ProcessSupervisor::new(cancel);
    let tmp = tempfile::tempdir().expect("tempdir");
    let trapped = tmp.path().join("trapped");
    let mut config = spawn_config("sigterm-then-sigkill", GRACE);
    config.args = vec![
        "-c".to_string(),
        format!(
            "trap '' TERM; : > '{}'; while :; do :; done",
            trapped.display()
        ),
    ];

    let id = supervisor
        .spawn(config)
        .await
        .expect("spawn should succeed");

    let pid = supervisor
        .active_pids()
        .await
        .into_iter()
        .next()
        .map(|(pid, _)| pid)
        .expect("child pid should be tracked");

    timeout(DEADLINE, async {
        while !trapped.exists() {
            sleep(POLL).await;
        }
    })
    .await
    .expect("the child should set its trap within the deadline");
    let started = Instant::now();

    let outcome = supervisor
        .shutdown(id)
        .await
        .expect("shutdown should return an outcome");

    assert!(
        outcome.was_killed,
        "ignored SIGTERM should force escalation"
    );
    assert!(
        started.elapsed() >= GRACE,
        "shutdown should honor the grace period before escalating"
    );
    wait_until_process_stops(pid).await;
}

/// ASYNC-05: a supervised child never blocks on a full output pipe. One that
/// writes far more than a pipe holds (16–64 KiB) to stdout and to stderr goes
/// on running.
#[tokio::test(flavor = "current_thread")]
#[cfg(unix)]
async fn a_child_writing_more_than_a_pipe_holds_is_not_blocked() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let wrote_it_all = tmp.path().join("wrote-it-all");
    let supervisor = ProcessSupervisor::new(CancelToken::new());
    supervisor
        .spawn(SpawnConfig {
            program: "sh".to_string(),
            args: vec![
                "-c".to_string(),
                format!(
                    "head -c 300000 /dev/zero; head -c 300000 /dev/zero >&2; : > '{}'; \
                     exec sleep 30",
                    wrote_it_all.display()
                ),
            ],
            grace_period: GRACE,
            label: "chatty".to_string(),
            ..Default::default()
        })
        .await
        .expect("spawn should succeed");

    timeout(DEADLINE, async {
        while !wrote_it_all.exists() {
            sleep(POLL).await;
        }
    })
    .await
    .expect("the child wrote all its output without blocking");
    assert_eq!(supervisor.count().await, 1, "the child still runs");
    supervisor.shutdown_all().await;
}

/// The text of `path`, or nothing while it does not exist.
fn read_log(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// Wait, at most [`DEADLINE`], until `done` holds; `what` names the wait.
async fn wait_until(what: &str, done: impl Fn() -> bool) {
    timeout(DEADLINE, async {
        while !done() {
            sleep(POLL).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting until {what}"));
}

/// ASYNC-05: a supervised child's stdout and stderr go to `stdout.log` and
/// `stderr.log` in its output directory, each keeping the newest output: at
/// most `OUTPUT_LOG_MAX_BYTES` in the log, and the bytes before in
/// `<log>.1`. A new start moves the last start's logs to `<log>.1`, so a
/// restarted child's previous output is still there.
#[tokio::test(flavor = "current_thread")]
#[cfg(unix)]
async fn a_childs_output_is_kept_in_bounded_logs() {
    use roko_runtime::process::{OUTPUT_LOG_MAX_BYTES, STDERR_LOG, STDOUT_LOG};

    let tmp = tempfile::tempdir().expect("tempdir");
    let logs = tmp.path().join("logs");
    let stdout_log = logs.join(STDOUT_LOG);
    let stderr_log = logs.join(STDERR_LOG);
    let rolled = |log: &std::path::Path| {
        let mut path = log.as_os_str().to_owned();
        path.push(".1");
        std::path::PathBuf::from(path)
    };
    let supervisor = ProcessSupervisor::new(CancelToken::new());
    let start = |script: String| SpawnConfig {
        program: "sh".to_string(),
        args: vec!["-c".to_string(), script],
        output_dir: Some(logs.clone()),
        grace_period: GRACE,
        label: "chatty".to_string(),
        ..Default::default()
    };

    // Three logs' worth of stdout, then a last line; one line of stderr.
    supervisor
        .spawn(start(format!(
            "yes xxxxxxxxxxxxxxx | head -c {}; echo; echo last-line; echo on-stderr >&2",
            3 * OUTPUT_LOG_MAX_BYTES
        )))
        .await
        .expect("spawn should succeed");
    wait_until("the first start's output is kept", || {
        read_log(&stdout_log).ends_with("\nlast-line\n") && read_log(&stderr_log) == "on-stderr\n"
    })
    .await;
    let kept = std::fs::metadata(&stdout_log).expect("stdout.log").len();
    let before = std::fs::metadata(rolled(&stdout_log))
        .expect("stdout.log.1")
        .len();
    assert!(
        kept <= OUTPUT_LOG_MAX_BYTES,
        "stdout.log holds {kept} bytes"
    );
    assert!(
        before > 0 && before <= OUTPUT_LOG_MAX_BYTES,
        "stdout.log.1 holds {before} bytes"
    );

    // A new start keeps the last start's output beside its own.
    supervisor
        .spawn(start("echo second-start".to_string()))
        .await
        .expect("spawn should succeed");
    wait_until("the second start's output is kept", || {
        read_log(&stdout_log) == "second-start\n"
    })
    .await;
    assert!(read_log(&rolled(&stdout_log)).ends_with("\nlast-line\n"));
    assert_eq!(read_log(&rolled(&stderr_log)), "on-stderr\n");
    assert_eq!(read_log(&stderr_log), "");
    supervisor.shutdown_all().await;
}

/// ASYNC-06: a child that exits by itself leaves the supervisor at once, and
/// the session ledger records how it ended. A supervisor that kept it would
/// go on counting a dead agent as running.
#[tokio::test(flavor = "current_thread")]
async fn an_exited_child_leaves_the_supervisor() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ledger_path = tmp.path().join("process-sessions.json");
    let supervisor = ProcessSupervisor::new(CancelToken::new());
    supervisor
        .spawn(SpawnConfig {
            program: "sh".to_string(),
            args: vec!["-c".to_string(), "exit 3".to_string()],
            grace_period: GRACE,
            session: Some(session_config(ledger_path.clone(), "exits")),
            label: "exits".to_string(),
            ..Default::default()
        })
        .await
        .expect("spawn should succeed");

    timeout(DEADLINE, async {
        while supervisor.count().await > 0 {
            sleep(POLL).await;
        }
    })
    .await
    .expect("the exited child leaves the supervisor");
    assert!(supervisor.list().await.is_empty());
    assert!(supervisor.snapshots().await.is_empty());

    let ledger = ProcessSessionLedger::load(&ledger_path).expect("load ledger");
    let record = ledger
        .latest_for_session("session-exits")
        .expect("session record");
    assert_eq!(record.state, ProcessSessionState::Failed, "{record:?}");
    assert!(record.ended_at_ms.is_some(), "{record:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn dropping_the_supervisor_kills_live_children() {
    let cancel = CancelToken::new();
    let supervisor = ProcessSupervisor::new(cancel);

    supervisor
        .spawn(spawn_config("drop-kills-live-children", GRACE))
        .await
        .expect("spawn should succeed");

    let pid = supervisor
        .active_pids()
        .await
        .into_iter()
        .next()
        .map(|(pid, _)| pid)
        .expect("child pid should be tracked");

    drop(supervisor);

    wait_until_process_stops(pid).await;
}

#[tokio::test(flavor = "current_thread")]
async fn cancellation_token_triggers_shutdown() {
    let root = CancelToken::new();
    let cancellation = CancelToken::new();
    let supervisor = ProcessSupervisor::new(root);
    let mut config = spawn_config("per-process-cancellation", GRACE);
    config.cancellation = Some(cancellation.clone());

    supervisor
        .spawn(config)
        .await
        .expect("spawn should succeed");

    let pid = supervisor
        .active_pids()
        .await
        .into_iter()
        .next()
        .map(|(pid, _)| pid)
        .expect("child pid should be tracked");

    cancellation.cancel();

    timeout(DEADLINE, async {
        loop {
            if supervisor.count().await == 0 {
                break;
            }
            sleep(POLL).await;
        }
    })
    .await
    .expect("cancellation should remove the child from supervisor tracking");

    assert!(cancellation.is_cancelled());
    wait_until_process_stops(pid).await;
}

#[tokio::test(flavor = "current_thread")]
async fn wait_timeout_records_resumable_timeout_state() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ledger_path = tmp.path().join("process-sessions.json");
    let root = CancelToken::new();
    let supervisor = ProcessSupervisor::new(root);
    let mut config = spawn_config("timeout-ledger", GRACE);
    config.session = Some(session_config(ledger_path.clone(), "timeout"));

    supervisor
        .spawn(config)
        .await
        .expect("spawn should succeed");
    // A wait that must run out stays short: the child never ends by itself.
    let completed = supervisor.wait_all(Duration::from_millis(10)).await;
    assert!(completed.is_empty(), "long-running process should time out");

    let ledger = ProcessSessionLedger::load(&ledger_path).expect("load ledger");
    let record = ledger
        .latest_for_session("session-timeout")
        .expect("session record");
    assert_eq!(record.state, ProcessSessionState::TimedOut);
    assert_eq!(record.backend_id, "test-backend");
    assert!(ledger.validate_resume("session-timeout").is_ok());

    let killed = supervisor.kill_all().await;
    assert_eq!(killed.len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn cancellation_records_cancelled_state() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ledger_path = tmp.path().join("process-sessions.json");
    let root = CancelToken::new();
    let cancellation = CancelToken::new();
    let supervisor = ProcessSupervisor::new(root);
    let mut config = spawn_config("cancel-ledger", GRACE);
    config.session = Some(session_config(ledger_path.clone(), "cancel"));
    config.cancellation = Some(cancellation.clone());

    supervisor
        .spawn(config)
        .await
        .expect("spawn should succeed");
    cancellation.cancel();

    timeout(DEADLINE, async {
        loop {
            let ledger = ProcessSessionLedger::load(&ledger_path).expect("load ledger");
            if ledger
                .latest_for_session("session-cancel")
                .is_some_and(|record| record.state == ProcessSessionState::Cancelled)
            {
                return;
            }
            sleep(POLL).await;
        }
    })
    .await
    .expect("cancelled state should be persisted");

    let ledger = ProcessSessionLedger::load(&ledger_path).expect("load ledger");
    assert!(ledger.validate_resume("session-cancel").is_ok());
}

#[test]
fn resume_validation_rejects_terminal_success() {
    let mut ledger = ProcessSessionLedger::default();
    ledger.upsert(roko_runtime::process::ProcessSessionRecord {
        session_id: "session-done".to_string(),
        invocation_id: "invocation-done".to_string(),
        backend_id: "test-backend".to_string(),
        task_id: None,
        reuse_policy_id: None,
        resumable: true,
        process_id: roko_runtime::process::ProcessId(1),
        os_pid: None,
        label: "done".to_string(),
        program: "true".to_string(),
        args: Vec::new(),
        started_at_ms: 1,
        updated_at_ms: 2,
        ended_at_ms: Some(2),
        timeout_ms: None,
        state: ProcessSessionState::Succeeded,
        reason: None,
    });

    assert_eq!(
        ledger.validate_resume("session-done"),
        Err(ProcessResumeError::TerminalState(
            ProcessSessionState::Succeeded
        ))
    );
}

#[test]
fn resume_validation_rejects_incompatible_backend_and_stale_state() {
    let mut ledger = ProcessSessionLedger::default();
    ledger.upsert(roko_runtime::process::ProcessSessionRecord {
        session_id: "session-live".to_string(),
        invocation_id: "invocation-live".to_string(),
        backend_id: "backend-a".to_string(),
        task_id: Some("task-a".to_string()),
        reuse_policy_id: None,
        resumable: true,
        process_id: roko_runtime::process::ProcessId(7),
        os_pid: None,
        label: "live".to_string(),
        program: "sleep".to_string(),
        args: Vec::new(),
        started_at_ms: 10,
        updated_at_ms: 100,
        ended_at_ms: None,
        timeout_ms: Some(1_000),
        state: ProcessSessionState::Started,
        reason: None,
    });

    let backend_policy = ProcessResumePolicy {
        expected_backend_id: Some("backend-b".to_string()),
        ..Default::default()
    };
    assert_eq!(
        ledger.validate_resume_with_policy("session-live", &backend_policy),
        Err(ProcessResumeError::BackendMismatch {
            expected: "backend-b".to_string(),
            actual: "backend-a".to_string(),
        })
    );

    let stale_policy = ProcessResumePolicy {
        max_staleness_ms: Some(50),
        now_ms: Some(200),
        ..Default::default()
    };
    assert_eq!(
        ledger.validate_resume_with_policy("session-live", &stale_policy),
        Err(ProcessResumeError::Stale {
            max_staleness_ms: 50,
            age_ms: 100,
        })
    );
}

#[test]
fn process_session_summary_counts_terminal_resumable_and_stale_records() {
    let mut ledger = ProcessSessionLedger::default();
    for (idx, state) in [
        ProcessSessionState::Started,
        ProcessSessionState::TimedOut,
        ProcessSessionState::Cancelled,
        ProcessSessionState::Failed,
        ProcessSessionState::Succeeded,
    ]
    .into_iter()
    .enumerate()
    {
        ledger.upsert(roko_runtime::process::ProcessSessionRecord {
            session_id: format!("session-{idx}"),
            invocation_id: format!("invocation-{idx}"),
            backend_id: "backend".to_string(),
            task_id: None,
            reuse_policy_id: None,
            resumable: true,
            process_id: roko_runtime::process::ProcessId(idx as u64),
            os_pid: None,
            label: format!("record-{idx}"),
            program: "test".to_string(),
            args: Vec::new(),
            started_at_ms: 1,
            updated_at_ms: if state == ProcessSessionState::Started {
                10
            } else {
                100
            },
            ended_at_ms: state.is_terminal().then_some(100),
            timeout_ms: None,
            state,
            reason: None,
        });
    }

    let summary = ledger.state_summary(Some(50), 100);
    assert_eq!(summary.total, 5);
    assert_eq!(summary.started, 1);
    assert_eq!(summary.timed_out, 1);
    assert_eq!(summary.cancelled, 1);
    assert_eq!(summary.failed, 1);
    assert_eq!(summary.succeeded, 1);
    assert_eq!(summary.resumable, 3);
    assert_eq!(summary.stale, 1);
    assert_eq!(summary.latest_updated_at_ms, Some(100));
}
