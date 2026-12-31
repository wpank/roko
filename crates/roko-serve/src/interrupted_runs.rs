//! Runs whose roko process is gone (bug-dceafd).
//!
//! A run's manifest, `.roko/runs/<run>/manifest.json`, names the process that
//! runs it: one invocation per start or resume, with its pid and when it
//! started. When that process dies before the run ends (a machine restart, a
//! crash, `kill -9`), nothing ends the run: its manifest stays open and its
//! event index never records an end. It would read as running forever, hold
//! its host's budget, and answer a cancel with "no active execution".
//!
//! [`settle`] ends such a run as [`INTERRUPTED`]. Its manifest records the
//! interruption and closes, its dead part ends there at the run's last sign
//! of life, and that part's own event index (the run's, or a resume's,
//! gap-1ac9eb), when it has one, gets a `run_completed` row with that
//! outcome, [`INTERRUPTED_REASON`] and the part's run time, stamped at the
//! run's last sign of life. The row goes to that index only
//! ([`crate::run_end`]), never to the shared state hub or `.roko/events.jsonl`,
//! as a refused run's rows do (bug-09e21e): a live run's dashboard would take
//! it for its own end. Serve
//! settles the open runs when it starts ([`settle_open_runs`]), and a run it
//! holds no handle of when its summary, detail or cancel is asked for. A
//! resume does not end the run, but it records the interruption of the
//! invocation it takes over in the same words ([`dead_invocation`],
//! bug-df0e79).
//!
//! A process counts as gone only when that is certain: no process has its
//! pid, or the one that has it started after the invocation did, so the pid
//! was recycled. An invocation on another host, or a process whose start this
//! host cannot tell, counts as alive. Nothing is ever signalled.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

use roko_fs::RokoLayout;
use roko_learn::telemetry::records::{MANIFEST_FILE, RunClosed, RunInvocation};
use roko_learn::telemetry::{AttemptTally, RunInterruption, RunProvenanceManifest};
use serde_json::json;

/// The state and `run_completed` outcome of a run whose process was gone.
pub const INTERRUPTED: &str = "interrupted";

/// What happened to such a run, in words a host can show its person.
pub const INTERRUPTED_REASON: &str =
    "roko stopped while this run was going (machine restart or crash)";

/// What happened to a run serve stopped as it shut down (ASYNC-01).
///
/// `roko serve stop` or `restart`, a signal or `--idle-exit` stopped serve,
/// and the run settled, ending [`INTERRUPTED`], before serve exited. Its own
/// `run_completed` row says so.
pub const SERVE_STOPPED_REASON: &str = "roko serve stopped while this run was going";

/// What happened to an operation (a plan write, a research job, a dream)
/// still going when serve stopped (bug-a0f01e).
///
/// Operations run on serve's runtime and end with it, so serve ends each
/// one [`INTERRUPTED`] as it shuts down, with this as its error, and the
/// kept record of finished operations answers for it after a restart.
pub const SERVE_STOPPED_OPERATION_REASON: &str =
    "roko serve stopped while this operation was going";

/// What happened to a run that waited in serve's queue when serve stopped.
///
/// It never started (gap-67db90): its own index ends it [`INTERRUPTED`] with
/// this reason.
pub const SERVE_STOPPED_BEFORE_START_REASON: &str =
    "roko serve stopped before this run started; it waited in the queue";

/// How many runs serve settles when it starts, the most recently written
/// manifests first.
const MAX_SETTLED_AT_START: usize = 256;

/// How much later than its invocation a process may have started and still
/// be the invocation's own. The invocation is recorded after its process
/// starts; `ps` reports a start to the second, and a clock may step.
const START_SLACK_MS: i64 = 5_000;

/// One settle at a time, so no run gets two ends.
static SETTLING: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// How a run whose process was gone ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interrupted {
    /// The run's last sign of life (RFC 3339, UTC).
    pub at: String,
    /// What happened ([`INTERRUPTED_REASON`]).
    pub reason: String,
    /// Whether this call ended the run; `false` when it had ended so before.
    pub settled_now: bool,
}

/// End run `run_id` of the workspace at `workdir` as [`INTERRUPTED`] when its
/// manifest is open and the process its last invocation names is gone.
///
/// Returns how the run ended when it ended interrupted, now or before;
/// `None` when it has no manifest, ended some other way, or its process may
/// still be running.
pub fn settle(workdir: &Path, run_id: &str) -> Option<Interrupted> {
    roko_fs::run_index::validate_scoped_id(run_id).ok()?;
    let _settling = SETTLING.lock();
    let layout = RokoLayout::for_project(workdir);
    let run_dir = layout.run_dir(run_id);
    let mut manifest = match RunProvenanceManifest::load(&run_dir) {
        Ok(manifest) => manifest?,
        // Asked on every read of the run's summary: a run that cannot be told
        // about stays as its index says, without a warning each time.
        Err(error) => {
            tracing::debug!(
                run_id,
                %error,
                "run manifest unreadable; cannot tell whether the run is still going"
            );
            return None;
        }
    };
    if let Some(closed) = &manifest.closed {
        if closed.status != INTERRUPTED {
            return None;
        }
        let last = manifest.interruptions.last();
        return Some(Interrupted {
            at: last.map_or_else(|| closed.ended_at.clone(), |last| last.at.clone()),
            reason: last.map_or_else(
                || INTERRUPTED_REASON.to_string(),
                |last| last.reason.clone(),
            ),
            settled_now: false,
        });
    }
    let interruption = dead_invocation(workdir, &manifest)?;
    let (at, pid, inv) = (interruption.at.clone(), interruption.pid, interruption.inv);
    let at_ms = parse_ms(&at).unwrap_or_else(now_ms);
    let global_log = layout.events_jsonl_path();
    let tally = AttemptTally::read(&run_dir).unwrap_or_default();
    // The dead part ended at the run's last sign of life (gap-1ac9eb).
    manifest.record_interruption(interruption, INTERRUPTED);
    manifest.closed = Some(RunClosed {
        ended_at: at.clone(),
        status: INTERRUPTED.to_string(),
        attempts_opened: tally.opened,
        attempts_settled: tally.settled,
        abandoned: tally.abandoned,
        ..RunClosed::default()
    });
    if let Err(error) = manifest.store(&run_dir) {
        tracing::warn!(
            run_id,
            %error,
            "run manifest not closed; only the run's index records its end"
        );
    }
    // The end goes to the dead part's own index, where its events are, with
    // its own run time: a run's TIME is the sum of its parts' (bug-29f52f).
    let dead = manifest
        .invocations
        .iter()
        .find(|invocation| invocation.inv == inv);
    let index_run_id = dead
        .and_then(|invocation| invocation.index_run_id.clone())
        .unwrap_or_else(|| run_id.to_string());
    let duration_ms = dead
        .and_then(|invocation| invocation.duration_ms)
        .unwrap_or(0);
    if let Err(error) = record_end(&global_log, &index_run_id, at_ms, duration_ms) {
        tracing::warn!(run_id, %error, "the run's index does not record its end");
    }
    tracing::warn!(
        run_id,
        pid,
        last_seen = %at,
        "the roko process running this run is gone; closed the run as interrupted"
    );
    Some(Interrupted {
        at,
        reason: INTERRUPTED_REASON.to_string(),
        settled_now: true,
    })
}

/// How the last invocation of a run ended, when its process is certainly
/// gone (bug-df0e79).
///
/// The run is the one whose manifest is `manifest`, in the workspace at
/// `workdir`. When the manifest is open and its last invocation's process is
/// gone, that invocation ended interrupted, at the run's last sign of life,
/// with [`INTERRUPTED_REASON`]: [`settle`] records that as it ends the run,
/// and a resume as it takes the run over. `None` when the manifest is closed,
/// or names no invocation or one whose process may still run. It only reads.
#[must_use]
pub fn dead_invocation(
    workdir: &Path,
    manifest: &RunProvenanceManifest,
) -> Option<RunInterruption> {
    roko_fs::run_index::validate_scoped_id(&manifest.run_id).ok()?;
    if manifest.closed.is_some() {
        return None;
    }
    let owner = manifest
        .invocations
        .iter()
        .max_by_key(|invocation| invocation.inv)?;
    if !process_gone(owner) {
        return None;
    }
    let layout = RokoLayout::for_project(workdir);
    // Its events are in its own index: the run's, or a resume's (gap-1ac9eb).
    let index_run_id = owner.index_run_id.as_deref().unwrap_or(&manifest.run_id);
    let index = roko_fs::run_index::run_index_path(&layout.events_jsonl_path(), index_run_id).ok();
    let at_ms = last_sign_of_life(
        &layout.run_dir(&manifest.run_id),
        index.as_deref(),
        parse_ms(&owner.started_at),
    );
    Some(RunInterruption {
        at: rfc3339(at_ms),
        detected_at: rfc3339(now_ms()),
        inv: owner.inv,
        pid: owner.pid,
        reason: INTERRUPTED_REASON.to_string(),
    })
}

/// Whether run `run_id` of the workspace at `workdir` has stopped.
///
/// It has when its manifest is closed, or names a process that is certainly
/// gone, which [`settle`] would end as [`INTERRUPTED`] (bug-693bb3); `None`
/// when the run has no manifest that reads. It only reads: a host shows a
/// plan whose checkpoint still says `running` as stopped without settling
/// anything.
#[must_use]
pub fn run_has_stopped(workdir: &Path, run_id: &str) -> Option<bool> {
    roko_fs::run_index::validate_scoped_id(run_id).ok()?;
    let run_dir = RokoLayout::for_project(workdir).run_dir(run_id);
    let manifest = RunProvenanceManifest::load(&run_dir).ok()??;
    if manifest.closed.is_some() {
        return Some(true);
    }
    let owner = manifest
        .invocations
        .iter()
        .max_by_key(|invocation| invocation.inv)?;
    Some(process_gone(owner))
}

/// [`settle`] each open run of the workspace at `workdir`, the
/// [`MAX_SETTLED_AT_START`] most recently written manifests first, as serve
/// does when it starts. Returns the runs it ended.
pub fn settle_open_runs(workdir: &Path) -> Vec<String> {
    let runs_dir = RokoLayout::for_project(workdir).runs_dir();
    let Ok(entries) = std::fs::read_dir(&runs_dir) else {
        return Vec::new();
    };
    let mut runs: Vec<(SystemTime, String)> = entries
        .flatten()
        .filter_map(|entry| {
            let run_id = entry.file_name().into_string().ok()?;
            let written = std::fs::metadata(entry.path().join(MANIFEST_FILE))
                .and_then(|metadata| metadata.modified())
                .ok()?;
            Some((written, run_id))
        })
        .collect();
    runs.sort_by(|left, right| right.cmp(left));
    runs.into_iter()
        .take(MAX_SETTLED_AT_START)
        .filter_map(|(_, run_id)| {
            settle(workdir, &run_id)
                .filter(|ended| ended.settled_now)
                .map(|_| run_id)
        })
        .collect()
}

/// Whether the process `invocation` names is certainly gone.
fn process_gone(invocation: &RunInvocation) -> bool {
    if invocation.host != "local" || invocation.pid == 0 {
        return false;
    }
    let Some(invoked_ms) = parse_ms(&invocation.started_at) else {
        return false;
    };
    match pid_holder(invocation.pid) {
        PidHolder::None => true,
        // A process that started after the invocation did has a recycled pid.
        PidHolder::StartedAt(started_ms) => started_ms > invoked_ms.saturating_add(START_SLACK_MS),
        PidHolder::Unknown => false,
    }
}

/// What this host can tell of the process that has a pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PidHolder {
    /// No process has it.
    None,
    /// The process that has it started then (ms since the Unix epoch).
    StartedAt(i64),
    /// A process may have it, but its start cannot be told.
    Unknown,
}

fn pid_holder(pid: u32) -> PidHolder {
    if let Some(started_ms) = roko_agent::process::process_identity(pid)
        .and_then(|identity| identity.started_at_ms)
        .and_then(|started_ms| i64::try_from(started_ms).ok())
    {
        return PidHolder::StartedAt(started_ms);
    }
    // The kernel probe cannot inspect another user's process; `ps` lists
    // every process with how long it has been running.
    let Ok(output) = Command::new("ps")
        .args(["-o", "etime=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return PidHolder::Unknown;
    };
    let listed = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if listed.is_empty() {
        // `ps` exits 1 when it lists no process.
        return if output.status.code() == Some(1) {
            PidHolder::None
        } else {
            PidHolder::Unknown
        };
    }
    parse_elapsed_secs(&listed)
        .and_then(|secs| secs.checked_mul(1_000))
        .map_or(PidHolder::Unknown, |elapsed_ms| {
            PidHolder::StartedAt(now_ms().saturating_sub(elapsed_ms))
        })
}

/// Seconds from `ps`'s `etime`, `[[dd-]hh:]mm:ss`.
fn parse_elapsed_secs(etime: &str) -> Option<i64> {
    let (days, clock) = match etime.split_once('-') {
        Some((days, clock)) => (days.parse::<i64>().ok()?, clock),
        None => (0, etime),
    };
    let parts = clock
        .split(':')
        .map(|part| part.parse::<i64>().ok())
        .collect::<Option<Vec<_>>>()?;
    let (hours, minutes, seconds) = match parts.as_slice() {
        [minutes, seconds] => (0, *minutes, *seconds),
        [hours, minutes, seconds] => (*hours, *minutes, *seconds),
        _ => return None,
    };
    Some(((days * 24 + hours) * 60 + minutes) * 60 + seconds)
}

/// The run's last sign of life (ms since the Unix epoch): the latest write
/// to its index or its attempt and manifest files, and no earlier than its
/// last invocation's start.
fn last_sign_of_life(run_dir: &Path, index: Option<&Path>, started_ms: Option<i64>) -> i64 {
    let written = [
        index.map(Path::to_path_buf),
        Some(run_dir.join("attempts.jsonl")),
        Some(run_dir.join(MANIFEST_FILE)),
    ]
    .into_iter()
    .flatten()
    .filter_map(|path: PathBuf| {
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    })
    .filter_map(|modified| modified.duration_since(SystemTime::UNIX_EPOCH).ok())
    .filter_map(|since| i64::try_from(since.as_millis()).ok())
    .max();
    written.max(started_ms).unwrap_or_else(now_ms)
}

/// Append a `run_completed` row, outcome [`INTERRUPTED`], after
/// `duration_ms`, to the event index of `run_id` (a run's, or a resume's)
/// beside `global_log`, when there is one and it has no end yet. A part that
/// never wrote an event has no index.
fn record_end(
    global_log: &Path,
    run_id: &str,
    at_ms: i64,
    duration_ms: u64,
) -> std::io::Result<()> {
    let end = crate::run_end::index_end(global_log, run_id)?;
    if !end.exists || end.ended {
        return Ok(());
    }
    let mut row = serde_json::to_value(roko_core::DashboardEvent::RunCompleted {
        run_id: Some(run_id.to_string()),
        outcome: INTERRUPTED.to_string(),
        duration_ms,
        cleanup_degraded: false,
        surviving_agent_ids: Vec::new(),
        surviving_agent_pids: Vec::new(),
        reason: None,
    })
    .map_err(std::io::Error::other)?;
    if let Some(fields) = row.as_object_mut() {
        fields.insert("reason".into(), json!(INTERRUPTED_REASON));
        fields.insert("ts_millis".into(), json!(at_ms));
        fields.insert("detected_at_ms".into(), json!(now_ms()));
    }
    crate::run_end::append(global_log, run_id, &[row], end.partial)
}

fn parse_ms(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|at| at.timestamp_millis())
}

fn rfc3339(ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// An open manifest for run `run_id` in `workdir` whose one invocation
    /// is process `pid`, started at `started_at`.
    fn write_open_run(workdir: &Path, run_id: &str, pid: u32, started_at: &str) {
        let mut manifest = RunProvenanceManifest::new(run_id, "plan_run");
        manifest.plan_ids.push("p1".to_string());
        manifest.begin_invocation(RunInvocation {
            started_at: started_at.to_string(),
            pid,
            host: "local".to_string(),
            ..RunInvocation::default()
        });
        manifest
            .store(&RokoLayout::for_project(workdir).run_dir(run_id))
            .expect("store the manifest");
    }

    /// A pid no process has: a child that has exited and been reaped.
    fn exited_pid() -> u32 {
        let mut child = Command::new("true").spawn().expect("spawn true");
        let pid = child.id();
        child.wait().expect("reap true");
        pid
    }

    #[test]
    fn elapsed_times_parse_as_ps_prints_them() {
        assert_eq!(parse_elapsed_secs("00:07"), Some(7));
        assert_eq!(parse_elapsed_secs("01:02:03"), Some(3_723));
        assert_eq!(parse_elapsed_secs("2-01:02:03"), Some(2 * 86_400 + 3_723));
        assert_eq!(parse_elapsed_secs("soon"), None);
    }

    /// A live process is never taken for gone: this test's own process, and
    /// an invocation on another host or with no pid.
    #[test]
    fn a_live_process_or_one_that_cannot_be_checked_is_not_gone() {
        let me = RunInvocation {
            started_at: rfc3339(now_ms()),
            pid: std::process::id(),
            host: "local".to_string(),
            ..RunInvocation::default()
        };
        assert!(!process_gone(&me), "this process is running");
        let elsewhere = RunInvocation {
            pid: exited_pid(),
            host: "build-02".to_string(),
            ..me.clone()
        };
        assert!(!process_gone(&elsewhere), "another host's process");
        let unknown = RunInvocation { pid: 0, ..me };
        assert!(!process_gone(&unknown), "no pid");
    }

    /// A pid that now names a process started after the invocation was
    /// recycled: the invocation's own process is gone.
    #[test]
    fn a_recycled_pid_is_gone() {
        let recycled = RunInvocation {
            started_at: rfc3339(now_ms() - 3_600_000),
            pid: std::process::id(),
            host: "local".to_string(),
            ..RunInvocation::default()
        };
        assert!(process_gone(&recycled));
        let exited = RunInvocation {
            pid: exited_pid(),
            ..recycled
        };
        assert!(process_gone(&exited));
    }

    /// Settling ends an open run whose process is gone once: the manifest
    /// closes interrupted with the interruption, the run's index gets one
    /// `run_completed` row, and settling again reports the same end without
    /// writing another. A run whose process runs is left alone.
    /// bug-693bb3: a run has stopped when its manifest is closed or names a
    /// process that is gone; one whose process runs has not; one with no
    /// manifest cannot be told. Asking writes nothing.
    #[test]
    fn a_run_has_stopped_when_its_process_is_gone_or_it_closed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let started = rfc3339(now_ms() - 60_000);
        write_open_run(dir.path(), "dead", exited_pid(), &started);
        let alive_since = rfc3339(now_ms());
        write_open_run(dir.path(), "live", std::process::id(), &alive_since);
        let manifest = |run_id: &str| {
            std::fs::read(
                RokoLayout::for_project(dir.path())
                    .run_dir(run_id)
                    .join(MANIFEST_FILE),
            )
            .expect("manifest")
        };
        let before = manifest("dead");

        assert_eq!(run_has_stopped(dir.path(), "dead"), Some(true));
        assert_eq!(manifest("dead"), before, "asking settles nothing");
        assert_eq!(run_has_stopped(dir.path(), "live"), Some(false));
        assert_eq!(run_has_stopped(dir.path(), "never-ran"), None);
        settle(dir.path(), "dead").expect("the dead run settles");
        assert_eq!(run_has_stopped(dir.path(), "dead"), Some(true));
    }

    #[test]
    fn settling_ends_a_run_whose_process_is_gone_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let layout = RokoLayout::for_project(dir.path());
        std::fs::create_dir_all(layout.root()).expect("create .roko");
        let gone = exited_pid();
        write_open_run(dir.path(), "r-gone", gone, "2026-10-15T14:58:36.254Z");
        write_open_run(dir.path(), "r-live", std::process::id(), &rfc3339(now_ms()));
        // The writer was killed in the middle of a row. The index is written
        // as roko's writer writes one: owner-only, whatever the umask.
        let started = json!({"type": "task_started", "run_id": "r-gone", "ts_millis": 1});
        let (index, mut file) =
            roko_fs::run_index::open_run_index_append(&layout.events_jsonl_path(), "r-gone")
                .expect("the run's index");
        std::io::Write::write_all(
            &mut file,
            format!("{started}\n{{\"type\":\"agent_out").as_bytes(),
        )
        .expect("write the index");

        assert_eq!(settle_open_runs(dir.path()), ["r-gone"]);
        let ended = settle(dir.path(), "r-gone").expect("ended interrupted");
        assert!(!ended.settled_now, "it ended at start");
        assert_eq!(ended.reason, INTERRUPTED_REASON);
        assert!(settle(dir.path(), "r-live").is_none(), "its process runs");
        assert!(settle(dir.path(), "no-such-run").is_none());

        let manifest = RunProvenanceManifest::load(&layout.run_dir("r-gone"))
            .expect("load")
            .expect("manifest");
        let closed = manifest.closed.expect("closed");
        assert_eq!(closed.status, INTERRUPTED);
        assert_eq!(closed.ended_at, ended.at);
        assert_eq!(manifest.interruptions.len(), 1);
        assert_eq!(manifest.interruptions[0].pid, gone);
        assert_eq!(manifest.interruptions[0].inv, 1);

        let text = std::fs::read_to_string(&index).expect("read the index");
        let ends: Vec<Value> = text
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|row| row["type"] == "run_completed")
            .collect();
        assert_eq!(ends.len(), 1, "{text}");
        assert_eq!(ends[0]["outcome"], INTERRUPTED);
        assert_eq!(ends[0]["reason"], INTERRUPTED_REASON);
        assert_eq!(ends[0]["run_id"], "r-gone");
        assert!(
            text.contains("\"agent_out\n{"),
            "the partial row stays apart: {text}"
        );
    }

    /// gap-1ac9eb, bug-29f52f: a resume whose process died ends where its
    /// events are, in the index of the run id serve gave it, with its own
    /// run time; the manifest records that part's end. The first part's
    /// index, which ended already, gets nothing.
    #[test]
    fn a_dead_resume_ends_in_its_own_index_with_its_own_run_time() {
        let dir = tempfile::tempdir().expect("tempdir");
        let layout = RokoLayout::for_project(dir.path());
        std::fs::create_dir_all(layout.root()).expect("create .roko");
        let mut manifest = RunProvenanceManifest::new("r-run", "plan_run");
        manifest.begin_invocation(RunInvocation {
            started_at: "2026-11-12T10:00:00.000Z".to_string(),
            pid: exited_pid(),
            host: "local".to_string(),
            index_run_id: Some("r-run".to_string()),
            ..RunInvocation::default()
        });
        manifest.end_invocation(1, "2026-11-12T10:11:51.416Z", "failed", 711_416);
        let resumed_at = now_ms() - 90_000;
        manifest.begin_invocation(RunInvocation {
            started_at: rfc3339(resumed_at),
            pid: exited_pid(),
            host: "local".to_string(),
            index_run_id: Some("serve-2".to_string()),
            ..RunInvocation::default()
        });
        manifest
            .store(&layout.run_dir("r-run"))
            .expect("store the manifest");
        let global = layout.events_jsonl_path();
        let index_of = |run_id: &str, row: Value| {
            let (path, mut file) =
                roko_fs::run_index::open_run_index_append(&global, run_id).expect("an index");
            std::io::Write::write_all(&mut file, format!("{row}\n").as_bytes())
                .expect("write the index");
            path
        };
        let first = index_of(
            "r-run",
            json!({"type": "run_completed", "run_id": "r-run", "outcome": "failed",
                   "duration_ms": 711_416}),
        );
        let second = index_of(
            "serve-2",
            json!({"type": "task_started", "run_id": "serve-2", "ts_millis": resumed_at}),
        );

        let ended = settle(dir.path(), "r-run").expect("the run ends interrupted");
        let at_ms = parse_ms(&ended.at).expect("its last sign of life");
        let ran = u64::try_from(at_ms - resumed_at).expect("after the resume started");

        let manifest = RunProvenanceManifest::load(&layout.run_dir("r-run"))
            .expect("load")
            .expect("manifest");
        let parts: Vec<_> = manifest
            .invocations
            .iter()
            .map(|part| (part.outcome.as_deref(), part.duration_ms))
            .collect();
        assert_eq!(
            parts,
            [
                (Some("failed"), Some(711_416)),
                (Some(INTERRUPTED), Some(ran))
            ]
        );
        assert_eq!(
            manifest.invocations[1].ended_at.as_deref(),
            Some(&*ended.at)
        );
        assert_eq!(manifest.run_time_ms(None), Some(711_416 + ran));

        let ends = |path: &Path| -> Vec<Value> {
            std::fs::read_to_string(path)
                .expect("read an index")
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter(|row| row["type"] == "run_completed")
                .collect()
        };
        assert_eq!(
            ends(&first).len(),
            1,
            "the first part's index keeps its own end"
        );
        let resume_end = ends(&second);
        assert_eq!(resume_end.len(), 1);
        assert_eq!(resume_end[0]["run_id"], "serve-2");
        assert_eq!(resume_end[0]["outcome"], INTERRUPTED);
        assert_eq!(resume_end[0]["duration_ms"], ran);
    }
}
