#![cfg(unix)]

//! `roko serve --detach`, `status`, `stop` and `restart`, the signals and
//! `--idle-exit`, driven through the real binary (gap-fb1594).
//!
//! Each project is a git checkout set up with `roko init`, with `[server]
//! port` pinned to a port in 6800–6849 that the test claims (`ClaimedPort`),
//! and every `roko` (and every serve it starts) runs with a temporary `HOME`,
//! so the machine's serve registry is the test's own. No model runs: the one
//! case with a plan run going
//! (`sigterm_interrupts_the_running_plan_and_serve_exits`) runs it on the
//! shared scripted Claude CLI.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::scripted_provider::{Script, Turn};
use common::{Isolated, ScriptedPlanWorkspace};
use serde_json::Value;

/// The serves this test started, killed when it ends however it ends: a
/// detached serve outlives the test process otherwise.
#[derive(Default)]
struct Started(Vec<u32>);

impl Drop for Started {
    fn drop(&mut self) {
        for pid in &self.0 {
            if alive(*pid) {
                // SAFETY: kill(2) on a serve this test started.
                #[allow(unsafe_code)]
                unsafe {
                    libc::kill(*pid as libc::pid_t, libc::SIGKILL);
                }
            }
        }
    }
}

fn alive(pid: u32) -> bool {
    // SAFETY: kill(2) with signal 0 only checks that the process exists.
    #[allow(unsafe_code)]
    let found = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
    found
}

/// `roko <args>` in `cwd`, isolated from the machine, with `home` as `HOME`.
fn roko(home: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_roko"))
        .isolated()
        .env("HOME", home)
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("run roko")
}

/// The one JSON object a `--json` command printed.
fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "not one JSON object ({error}):\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn describe(output: &Output) -> String {
    format!(
        "status {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// A git checkout set up for roko as `roko init` does.
fn project(root: &Path, name: &str, home: &Path) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).expect("project dir");
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .status()
        .expect("git init");
    assert!(git.success());
    let init = roko(home, &dir, &["init"]);
    assert!(init.status.success(), "roko init: {}", describe(&init));
    dir.canonicalize().expect("canonical project dir")
}

/// Pin the project at `dir` to `port`: its `[server] port`.
fn pin_port(dir: &Path, port: u16) {
    let config = dir.join("roko.toml");
    let mut table: toml::Table = std::fs::read_to_string(&config)
        .expect("roko.toml")
        .parse()
        .expect("parse roko.toml");
    table
        .entry("server")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .expect("[server] is a table")
        .insert("port".to_string(), toml::Value::Integer(i64::from(port)));
    std::fs::write(
        &config,
        toml::to_string(&table).expect("serialize roko.toml"),
    )
    .expect("pin the port");
}

/// A port for projects to pin as their `[server] port`, claimed for as long
/// as this lives (bug-5c85b4).
///
/// A test that only needs a serve starts it on port 0 and reads the port it
/// reports. This one is about a configured port: the number is in
/// `roko.toml` before the serve starts, must be free when the serve binds
/// it, and free again when a restart moves the serve back onto it. It comes
/// from 6800–6849, below every system's ephemeral ports (32768 and up on
/// Linux, 49152 on macOS), so no outgoing connection is given it; what could
/// take it is another copy of this suite on the machine (parallel workers
/// each run one), picking its port while this one sets up. The claim keeps
/// the copies apart: a copy takes a port only while it holds a listener on
/// the port's twin, 1000 up, which no other copy can bind until this one
/// lets it go.
struct ClaimedPort {
    port: u16,
    _twin: std::net::TcpListener,
}

impl ClaimedPort {
    fn new() -> Self {
        (6800..6850)
            .find_map(|port| {
                let twin = std::net::TcpListener::bind(("127.0.0.1", port + 1000)).ok()?;
                let free = std::net::TcpListener::bind(("127.0.0.1", port)).is_ok();
                free.then_some(Self { port, _twin: twin })
            })
            .expect("a port in 6800-6849 that no other copy of this suite has claimed")
    }
}

/// Wait up to `limit` for `done`.
fn wait_for(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    done()
}

fn serve_json(workdir: &Path) -> PathBuf {
    workdir.join(".roko/runtime/serve.json")
}

fn serve_token(workdir: &Path) -> PathBuf {
    workdir.join(".roko/runtime/serve.token")
}

/// The project's entry in the machine's serve registry under `home`.
fn registry_entry(home: &Path, workdir: &Path) -> PathBuf {
    home.join(".roko/runtime/serves").join(format!(
        "{}.json",
        roko_serve::endpoint::registry_key(workdir)
    ))
}

/// Whether some process holds the project's workspace lock.
fn lock_held(workdir: &Path) -> bool {
    roko_cli::workspace_lock::workspace_lock_is_held(&workdir.join(".roko"))
}

/// What a serve leaves while it runs, and removes when it stops: serve.json,
/// serve.token and its registry entry.
fn advertised(home: &Path, workdir: &Path) -> [bool; 3] {
    [
        serve_json(workdir).exists(),
        serve_token(workdir).exists(),
        registry_entry(home, workdir).exists(),
    ]
}

/// `roko serve --detach --json` for `workdir`: the A1 object.
fn detach(home: &Path, workdir: &Path, extra: &[&str], started: &mut Started) -> Value {
    let workdir_arg = workdir.to_str().expect("utf-8 path");
    let mut args = vec!["serve", "--detach", "--json", "--workdir", workdir_arg];
    args.extend_from_slice(extra);
    let output = roko(home, workdir, &args);
    assert!(output.status.success(), "detach: {}", describe(&output));
    let value = json(&output);
    assert_eq!(value["ok"], true, "{value}");
    let pid = value["pid"].as_u64().expect("pid") as u32;
    if !started.0.contains(&pid) {
        started.0.push(pid);
    }
    value
}

/// `roko serve <args> --json`: the status and the object.
fn serve_cmd(home: &Path, cwd: &Path, args: &[&str]) -> (Option<i32>, Value) {
    let mut all = vec!["serve"];
    all.extend_from_slice(args);
    all.push("--json");
    let output = roko(home, cwd, &all);
    (output.status.code(), json(&output))
}

#[test]
fn serve_detach_lifecycle_end_to_end() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).expect("home");
    let alpha = project(temp.path(), "alpha", &home);
    let beta = project(temp.path(), "beta", &home);
    let mut started = Started::default();

    // A folder that is not a directory is refused, and not created.
    let missing = temp.path().join("missing");
    let output = roko(
        &home,
        temp.path(),
        &[
            "serve",
            "--detach",
            "--json",
            "--workdir",
            missing.to_str().expect("utf-8"),
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{}", describe(&output));
    assert_eq!(json(&output)["error"]["code"], "not_a_workspace");
    assert!(!missing.exists(), "the missing workdir was created");

    // A folder roko is not set up in (no roko.toml, no provider): roko serve
    // would refuse it, so --detach fails fast with the fix.
    let bare = temp.path().join("bare");
    std::fs::create_dir_all(&bare).expect("bare dir");
    let begun = Instant::now();
    let output = roko(
        &home,
        &bare,
        &[
            "serve",
            "--detach",
            "--json",
            "--workdir",
            bare.to_str().expect("utf-8"),
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{}", describe(&output));
    let refused = json(&output);
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["code"], "not_initialized", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("roko init")),
        "{refused}"
    );
    assert!(
        begun.elapsed() < Duration::from_secs(30),
        "it waited out the timeout"
    );

    // Detach starts alpha's serve on its configured port and returns once it
    // answers as itself. Both projects pin the port the test claims, just
    // before the first serve starts on it.
    let claim = ClaimedPort::new();
    let pinned = claim.port;
    pin_port(&alpha, pinned);
    pin_port(&beta, pinned);
    let first = detach(&home, &alpha, &[], &mut started);
    assert_eq!(first["started"], true, "{first}");
    assert_eq!(first["port"], u64::from(pinned), "{first}");
    assert_eq!(first["workdir"], alpha.to_str().expect("utf-8"), "{first}");
    assert_eq!(
        first["url"],
        format!("http://127.0.0.1:{pinned}"),
        "{first}"
    );
    let alpha_instance = first["instance_id"]
        .as_str()
        .expect("instance id")
        .to_string();
    assert_eq!(alpha_instance.len(), 36, "a UUID: {first}");
    assert!(first["git_sha"].is_string(), "{first}");
    assert!(
        first["exe"]
            .as_str()
            .is_some_and(|exe| exe.ends_with("roko")),
        "{first}"
    );
    assert_eq!(first["idle_exit_secs"], Value::Null, "{first}");
    assert_eq!(
        first["args"]["port_requested"],
        u64::from(pinned),
        "{first}"
    );
    assert_eq!(
        first["log"],
        alpha.join(".roko/logs/serve.log").to_str().expect("utf-8"),
        "{first}"
    );
    let alpha_pid = first["pid"].as_u64().expect("pid") as u32;
    assert_eq!(advertised(&home, &alpha), [true, true, true]);

    // Twice: the same serve, not started again.
    let again = detach(&home, &alpha, &[], &mut started);
    assert_eq!(again["started"], false, "{again}");
    assert_eq!(again["instance_id"], alpha_instance.as_str(), "{again}");
    assert_eq!(again["pid"], u64::from(alpha_pid), "{again}");

    // Status says it runs, with its build and runs.
    let (code, status) = serve_cmd(
        &home,
        &alpha,
        &["status", "--workdir", alpha.to_str().expect("utf-8")],
    );
    assert_eq!(code, Some(0), "{status}");
    let serve = &status["serves"][0];
    assert_eq!(serve["state"], "running", "{status}");
    assert_eq!(serve["instance_id"], alpha_instance.as_str(), "{status}");
    assert_eq!(serve["active_runs"], 0, "{status}");
    assert_eq!(serve["outdated"], false, "{status}");

    // Beta pins the same port, which alpha holds: its serve gets one the OS
    // picks, and serve.json records it.
    let second = detach(&home, &beta, &[], &mut started);
    assert_eq!(second["started"], true, "{second}");
    let beta_port = second["port"].as_u64().expect("port");
    assert!(beta_port != 0 && beta_port != u64::from(pinned), "{second}");
    assert_eq!(second["args"]["port_requested"], 0, "{second}");
    let beta_pid = second["pid"].as_u64().expect("pid") as u32;

    // --all finds both through the registry.
    let (code, all) = serve_cmd(&home, temp.path(), &["status", "--all"]);
    assert_eq!(code, Some(0), "{all}");
    let mut workdirs: Vec<&str> = all["serves"]
        .as_array()
        .expect("serves")
        .iter()
        .map(|serve| serve["workdir"].as_str().expect("workdir"))
        .collect();
    workdirs.sort_unstable();
    let mut expected = vec![
        alpha.to_str().expect("utf-8"),
        beta.to_str().expect("utf-8"),
    ];
    expected.sort_unstable();
    assert_eq!(workdirs, expected, "{all}");

    // Restart: a new process with a new instance id, on its old port.
    let (code, restarted) = serve_cmd(
        &home,
        &alpha,
        &["restart", "--workdir", alpha.to_str().expect("utf-8")],
    );
    assert_eq!(code, Some(0), "{restarted}");
    let renewed = &restarted["restarted"][0];
    let renewed_pid = renewed["pid"].as_u64().expect("pid") as u32;
    started.0.push(renewed_pid);
    assert_ne!(
        renewed["instance_id"],
        alpha_instance.as_str(),
        "{restarted}"
    );
    assert_ne!(renewed_pid, alpha_pid, "{restarted}");
    assert_eq!(renewed["port"], u64::from(pinned), "{restarted}");
    assert!(
        wait_for(Duration::from_secs(10), || !alive(alpha_pid)),
        "the old serve is still running"
    );

    // Stop: the serve, its files and its registry entry are gone.
    let (code, stopped) = serve_cmd(
        &home,
        &alpha,
        &["stop", "--workdir", alpha.to_str().expect("utf-8")],
    );
    assert_eq!(code, Some(0), "{stopped}");
    assert_eq!(
        stopped["stopped"][0]["pid"],
        u64::from(renewed_pid),
        "{stopped}"
    );
    assert!(
        wait_for(Duration::from_secs(10), || !alive(renewed_pid)),
        "the stopped serve is still running"
    );
    assert_eq!(advertised(&home, &alpha), [false, false, false]);
    assert!(!lock_held(&alpha));
    let (code, status) = serve_cmd(
        &home,
        &alpha,
        &["status", "--workdir", alpha.to_str().expect("utf-8")],
    );
    assert_eq!(code, Some(1), "{status}");
    assert_eq!(status["serves"][0]["state"], "stopped", "{status}");
    let (code, stopped) = serve_cmd(
        &home,
        &alpha,
        &["stop", "--workdir", alpha.to_str().expect("utf-8")],
    );
    assert_eq!(code, Some(0), "{stopped}");
    assert_eq!(stopped["not_running"][0], alpha.to_str().expect("utf-8"));

    // SIGTERM: beta's serve shuts down gracefully and removes its own files.
    assert_eq!(advertised(&home, &beta), [true, true, true]);
    // SAFETY: kill(2) on the serve this test started.
    #[allow(unsafe_code)]
    unsafe {
        libc::kill(beta_pid as libc::pid_t, libc::SIGTERM);
    }
    assert!(
        wait_for(Duration::from_secs(20), || !alive(beta_pid)),
        "SIGTERM did not stop the serve"
    );
    assert_eq!(advertised(&home, &beta), [false, false, false]);
    assert!(!lock_held(&beta));
    let lock_pid = std::fs::read_to_string(beta.join(".roko/runtime/roko.lock")).expect("lock");
    assert!(
        lock_pid.trim().is_empty(),
        "the lock still names {lock_pid}"
    );
    let log = std::fs::read_to_string(beta.join(".roko/logs/serve.log")).expect("serve.log");
    assert!(log.contains("SIGTERM: shutting down"), "{log}");

    // A crash leaves the files; status reports the serve stale and removes
    // them.
    let crashed = detach(&home, &beta, &[], &mut started);
    let crashed_pid = crashed["pid"].as_u64().expect("pid") as u32;
    // SAFETY: kill(2) on the serve this test started.
    #[allow(unsafe_code)]
    unsafe {
        libc::kill(crashed_pid as libc::pid_t, libc::SIGKILL);
    }
    assert!(wait_for(Duration::from_secs(10), || !alive(crashed_pid)));
    assert_eq!(advertised(&home, &beta), [true, true, true]);
    let (code, status) = serve_cmd(
        &home,
        &beta,
        &["status", "--workdir", beta.to_str().expect("utf-8")],
    );
    assert_eq!(code, Some(1), "{status}");
    assert_eq!(status["serves"][0]["state"], "stale", "{status}");
    assert_eq!(status["serves"][0]["cleaned"], true, "{status}");
    assert_eq!(advertised(&home, &beta), [false, false, false]);

    // --idle-exit: a serve nobody uses exits by itself, cleanly.
    let idle = detach(&home, &alpha, &["--idle-exit", "2"], &mut started);
    assert_eq!(idle["idle_exit_secs"], 2, "{idle}");
    let idle_pid = idle["pid"].as_u64().expect("pid") as u32;
    assert!(
        wait_for(Duration::from_secs(30), || !alive(idle_pid)),
        "the idle serve did not exit"
    );
    assert_eq!(advertised(&home, &alpha), [false, false, false]);
    assert!(!lock_held(&alpha));
    let (code, all) = serve_cmd(&home, temp.path(), &["status", "--all"]);
    assert_eq!(code, Some(0), "{all}");
    assert_eq!(all["serves"], serde_json::json!([]), "{all}");
}

// ── A shutdown with a plan run going (ASYNC-01) ─────────────────────────

/// The plan of the shutdown case: one task, whose agent works on, silently,
/// for a minute.
const SHUTDOWN_PLAN: &str = "serve-shutdown";

const SHUTDOWN_TASKS: &str = r#"[meta]
plan = "serve-shutdown"
total = 1
max_parallel = 1
skip_enrichment = true

[[task]]
id = "T1"
title = "Task T1"
description = "Report a finished turn."
role = "implementer"
status = "ready"
tier = "focused"
model_hint = "scripted"
files = ["NOTES.md"]
depends_on = []
timeout_secs = 300
max_retries = 0
verify = [{ phase = "structural", command = "test -d ." }]
"#;

/// How long a stopped serve may take to exit: its runs' settle grace
/// (`roko_serve::state::RUN_SETTLE_GRACE`, 10 s), with room for a loaded
/// machine.
const SERVE_STOP_LIMIT: Duration = Duration::from_secs(40);

/// A `roko serve` the test started in the foreground, its output in `log`;
/// killed when the test ends however it ends.
struct ForegroundServe {
    child: Child,
    log: PathBuf,
}

impl ForegroundServe {
    /// The last lines of its output, for failure messages.
    fn tail(&self) -> String {
        let text = std::fs::read_to_string(&self.log).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        lines[lines.len().saturating_sub(80)..].join("\n")
    }

    /// Wait up to `limit` for it to exit.
    fn wait(&mut self, limit: Duration) -> Option<std::process::ExitStatus> {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().expect("poll roko serve") {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    }
}

impl Drop for ForegroundServe {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

/// ASYNC-01: SIGTERM to a serve with a plan run going stops the run, which
/// ends `interrupted` and says why, and then the serve exits 0. Before, the
/// run kept a token of its own that the shutdown never cancelled: the serve
/// let go of its workspace, then hung in its runtime, deaf to further
/// signals, while the run went on spending. No agent outlives the serve, and
/// the workspace is free once it is gone.
#[test]
fn sigterm_interrupts_the_running_plan_and_serve_exits() {
    let script = Script::new().otherwise(
        Turn::reply()
            .append("NOTES.md", "attempt\n")
            .silent_for(60.0),
    );
    let (workspace, provider) = ScriptedPlanWorkspace::with_provider_at_short_path(
        SHUTDOWN_PLAN,
        SHUTDOWN_TASKS,
        &script,
        "gates.sibling_settle_secs = 0\n",
    );
    let repo = &workspace.repo;
    // A port the OS picks, which serve.json then records: the range
    // `ClaimedPort` claims from is the other case's.
    let log = workspace.root.join("serve.log");
    let file = std::fs::File::create(&log).expect("create the serve log");
    let child = Command::new(env!("CARGO_BIN_EXE_roko"))
        .isolated()
        .env("HOME", &workspace.home)
        .env("ROKO_LOG", "info")
        .current_dir(repo)
        .args(["serve", "--bind", "127.0.0.1", "--port", "0"])
        .arg("--workdir")
        .arg(repo)
        .stdin(Stdio::null())
        .stdout(file.try_clone().expect("share the serve log"))
        .stderr(file)
        .spawn()
        .expect("start roko serve");
    let mut serve = ForegroundServe { child, log };
    let pid = serve.child.id();
    let mut base = String::new();
    assert!(
        wait_for(Duration::from_secs(60), || {
            match roko_serve::endpoint::read_endpoint(repo) {
                Some(served) if served.pid == pid && served.port != 0 => {
                    base = served.url;
                    true
                }
                _ => false,
            }
        }),
        "roko serve did not record where it listens\n{}",
        serve.tail()
    );
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("an HTTP client");

    assert!(
        wait_for(Duration::from_secs(60), || {
            client
                .get(format!("{base}/health"))
                .send()
                .is_ok_and(|response| response.status().is_success())
        }),
        "roko serve did not answer\n{}",
        serve.tail()
    );
    let token = std::fs::read_to_string(serve_token(repo)).unwrap_or_default();
    let started = client
        .post(format!("{base}/api/plans/{SHUTDOWN_PLAN}/execute"))
        .bearer_auth(token.trim())
        .send()
        .expect("start the plan run");
    assert_eq!(
        started.status().as_u16(),
        202,
        "the plan run did not start\n{}",
        serve.tail()
    );
    let started: Value = started.json().expect("the start's JSON");
    let run_id = started["run_id"].as_str().expect("a run id").to_string();
    assert!(
        wait_for(Duration::from_secs(90), || {
            provider.calls().iter().any(|call| call.pid.is_some())
        }),
        "the run's agent never started\n{}",
        serve.tail()
    );

    // SAFETY: kill(2) on the serve this test started.
    #[allow(unsafe_code)]
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
    let Some(status) = serve.wait(SERVE_STOP_LIMIT) else {
        panic!(
            "roko serve was still running {}s after SIGTERM, with its plan run going\n{}",
            SERVE_STOP_LIMIT.as_secs(),
            serve.tail()
        );
    };
    assert!(status.success(), "{status}\n{}", serve.tail());

    // The run ended interrupted, in its checkpoint, its manifest and its own
    // event index, which a serve started later reads it from.
    let checkpoint: Value = serde_json::from_slice(
        &std::fs::read(
            repo.join(".roko/state/graph")
                .join(SHUTDOWN_PLAN)
                .join("checkpoint.json"),
        )
        .expect("read the checkpoint"),
    )
    .expect("the checkpoint's JSON");
    assert_eq!(checkpoint["status"], "interrupted", "{checkpoint}");
    assert_eq!(
        roko_cli::graph_checkpoint::canonical_stop_cause(repo, SHUTDOWN_PLAN).as_deref(),
        Some("shutdown")
    );
    let manifest: Value = serde_json::from_slice(
        &std::fs::read(repo.join(".roko/runs").join(&run_id).join("manifest.json"))
            .expect("read the run's manifest"),
    )
    .expect("the manifest's JSON");
    assert_eq!(manifest["closed"]["status"], "interrupted", "{manifest}");
    let index = roko_fs::run_index::run_index_path(&repo.join(".roko/events.jsonl"), &run_id)
        .expect("the run's index path");
    let ends: Vec<Value> = std::fs::read_to_string(&index)
        .expect("read the run's index")
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|row| row["type"] == "run_completed")
        .collect();
    assert_eq!(ends.len(), 1, "{ends:?}");
    assert_eq!(ends[0]["outcome"], "interrupted", "{ends:?}");
    assert_eq!(
        ends[0]["reason"],
        roko_serve::interrupted_runs::SERVE_STOPPED_REASON,
        "{ends:?}"
    );

    // Nothing of the serve is left running, and the workspace is free.
    for call in provider.calls() {
        let agent = call.pid.expect("the agent's pid");
        assert!(
            wait_for(Duration::from_secs(5), || !alive(agent)),
            "agent {agent} outlived roko serve"
        );
    }
    assert!(!lock_held(repo), "the workspace is still held");
    assert!(!serve_json(repo).exists(), "serve.json is left");
}
