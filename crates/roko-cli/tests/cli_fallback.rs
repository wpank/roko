//! CLI fallback and regression coverage tests (CLI-TUI-05).
//!
//! Verifies:
//! - Every top-level command has `--help` output (no panics).
//! - Common commands produce valid output without `roko-serve` running.
//! - `init` creates `.roko/` and `roko.toml` in a tempdir.
//! - Help text completeness: every subcommand has a description.
//! - Keybinding consistency: no conflicting bindings in the same context.

mod common;

use common::Isolated;

use assert_cmd::Command;
use common::*;
use predicates::str::contains;
use std::fs;
use tempfile::TempDir;

// -----------------------------------------------------------------------
// 1. CLI smoke tests — --help output for every top-level subcommand
// -----------------------------------------------------------------------

/// All top-level subcommands the CLI exposes.
const TOP_LEVEL_COMMANDS: &[&str] = &[
    "init",
    "run",
    "status",
    "doctor",
    "plan",
    "agent",
    "research",
    "knowledge",
    "learn",
    "job",
    "config",
    "index",
    "serve",
    "daemon",
    "deploy",
    "worker",
    "dashboard",
    "replay",
    "inject",
    "completions",
    "new",
    "explain",
];

/// Nested subcommands that also need `--help` verification.
const NESTED_COMMANDS: &[&[&str]] = &[
    &["plan", "list"],
    &["plan", "show"],
    &["plan", "create"],
    &["plan", "validate"],
    &["plan", "run"],
    &["plan", "generate"],
    &["plan", "regenerate"],
    &["research", "topic"],
    &["research", "enhance-plan"],
    &["research", "enhance-tasks"],
    &["research", "analyze"],
    &["research", "list"],
    &["research", "search"],
    &["config", "show"],
    &["config", "path"],
    &["config", "edit"],
    &["config", "set"],
    &["config", "validate"],
    &["config", "migrate"],
    &["config", "providers", "list"],
    &["config", "providers", "health"],
    &["config", "providers", "test"],
    &["config", "models", "list"],
    &["config", "models", "route"],
    &["config", "subscriptions", "list"],
    &["config", "subscriptions", "add"],
    &["config", "subscriptions", "remove"],
    &["config", "subscriptions", "enable"],
    &["config", "subscriptions", "disable"],
    &["config", "events"],
    &["config", "plugins", "list"],
    &["config", "plugins", "install"],
    &["config", "plugins", "remove"],
    &["config", "plugins", "audit"],
    &["config", "secrets", "list"],
    &["config", "secrets", "get"],
    &["config", "secrets", "set"],
    &["config", "secrets", "rotate"],
    &["config", "secrets", "check"],
    &["agent", "create"],
    &["agent", "delete"],
    &["agent", "list"],
    &["agent", "start"],
    &["agent", "stop"],
    &["agent", "status"],
    &["agent", "serve"],
    &["agent", "chat"],
    &["knowledge", "query"],
    &["knowledge", "stats"],
    &["knowledge", "gc"],
    &["knowledge", "backup"],
    &["knowledge", "restore"],
    &["knowledge", "sync"],
    &["knowledge", "dream", "run"],
    &["knowledge", "dream", "report"],
    &["knowledge", "dream", "schedule"],
    &["knowledge", "dream", "journal"],
    &["knowledge", "custody", "list"],
    &["knowledge", "custody", "show"],
    &["knowledge", "custody", "verify"],
    &["knowledge", "archive"],
    &["learn", "all"],
    &["learn", "route"],
    &["learn", "experiments"],
    &["learn", "efficiency"],
    &["learn", "episodes"],
    &["learn", "inspect"],
    &["job", "list"],
    &["job", "create"],
    &["job", "show"],
    &["job", "execute"],
    &["job", "cancel"],
    &["deploy", "railway"],
    &["deploy", "fly"],
    &["deploy", "docker"],
    &["index", "build"],
    &["index", "rebuild"],
    &["index", "search"],
    &["index", "stats"],
    &["daemon", "start"],
    &["daemon", "stop"],
    &["daemon", "status"],
    &["daemon", "logs"],
    &["daemon", "reload"],
    &["daemon", "restart"],
    &["daemon", "install"],
    &["daemon", "uninstall"],
];

#[test]
fn every_top_level_command_has_help_output() {
    for cmd in TOP_LEVEL_COMMANDS {
        let assert = Command::cargo_bin("roko")
            .unwrap_or_else(|e| panic!("roko binary not found: {e}"))
            .isolated()
            .args([cmd, "--help"])
            .assert();
        let output = assert.get_output();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "'{cmd} --help' failed with exit code {:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
            output.status.code()
        );
        assert!(!stdout.is_empty(), "'{cmd} --help' produced empty stdout");
        assert!(
            stdout.contains(&format!("Usage: roko {cmd}"))
                || stdout.contains(&format!("Usage: roko [OPTIONS] {cmd}")),
            "'{cmd} --help' fell through to root help instead of subcommand help\n{stdout}"
        );
    }
}

#[test]
fn every_nested_command_has_help_output() {
    for args in NESTED_COMMANDS {
        let mut full_args: Vec<&str> = args.to_vec();
        full_args.push("--help");
        let label = args.join(" ");

        let assert = Command::cargo_bin("roko")
            .unwrap_or_else(|e| panic!("roko binary not found: {e}"))
            .isolated()
            .args(&full_args)
            .assert();
        let output = assert.get_output();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "'{label} --help' failed with exit code {:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
            output.status.code()
        );
        assert!(!stdout.is_empty(), "'{label} --help' produced empty stdout");
        assert!(
            stdout.contains("Usage:"),
            "'{label} --help' did not include usage\n{stdout}"
        );
    }
}

#[test]
fn root_help_lists_all_top_level_commands() {
    let assert = Command::cargo_bin("roko")
        .unwrap()
        .isolated()
        .arg("--help")
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout);

    for cmd in TOP_LEVEL_COMMANDS {
        assert!(
            stdout.contains(cmd),
            "root --help is missing subcommand '{cmd}'\nOutput:\n{stdout}"
        );
    }
}

// -----------------------------------------------------------------------
// 2. Init creates .roko/ and roko.toml
// -----------------------------------------------------------------------

#[test]
fn init_creates_workspace_artifacts() {
    let tmp = TempDir::new().expect("tempdir");
    Command::cargo_bin("roko")
        .unwrap()
        .isolated()
        .current_dir(tmp.path())
        .arg("init")
        .arg(tmp.path())
        .assert()
        .success();

    assert!(
        tmp.path().join(".roko").is_dir(),
        "init did not create .roko/ directory"
    );
    assert!(
        tmp.path().join("roko.toml").is_file(),
        "init did not create roko.toml"
    );

    // Verify roko.toml is valid TOML
    let toml_text = fs::read_to_string(tmp.path().join("roko.toml")).expect("read roko.toml");
    assert!(
        toml_text.parse::<toml::Table>().is_ok(),
        "roko.toml is not valid TOML:\n{toml_text}"
    );
}

/// gap-cad57a: `roko init` writes M1's shipped viability policy to
/// `.roko/policy/viability.toml` for a person to edit, the policy M1 runs on
/// in shadow until one does, and never overwrites a policy already there.
#[test]
fn init_writes_the_default_viability_policy() {
    use roko_learn::homeostasis::policy::{
        DEFAULT_VIABILITY_POLICY, PolicyOrigin, ViabilityPolicy,
    };

    let tmp = TempDir::new().expect("tempdir");
    let init = || {
        Command::cargo_bin("roko")
            .unwrap()
            .isolated()
            .current_dir(tmp.path())
            .arg("init")
            .arg(tmp.path())
            .assert()
            .success();
    };
    init();
    let roko = tmp.path().join(".roko");
    let path = ViabilityPolicy::path_in(&roko);
    let text = fs::read_to_string(&path).expect("init wrote the policy");
    assert_eq!(text, DEFAULT_VIABILITY_POLICY);
    let (policy, origin) = ViabilityPolicy::load_or_shipped(&roko).expect("the policy loads");
    assert_eq!(policy, ViabilityPolicy::shipped_default());
    assert_eq!(origin, PolicyOrigin::Shipped);

    // A person's edit survives another `roko init`, and makes it theirs.
    let edited = text.replace("policy_version = 1", "policy_version = 2");
    fs::write(&path, &edited).expect("edit the policy");
    init();
    assert_eq!(fs::read_to_string(&path).expect("read it back"), edited);
    let (_, origin) = ViabilityPolicy::load_or_shipped(&roko).expect("the edited policy loads");
    assert_eq!(origin, PolicyOrigin::Person);
}

/// bug-173d28: the global `--workdir` and `--repo` name the directory `roko
/// init` initializes, wherever it runs from: that directory gets `roko.toml`,
/// `.roko/` and `.gitignore`, and the current directory gets nothing. A
/// positional path that names another directory is refused.
#[test]
fn init_initializes_the_global_workdir() {
    let entries = |dir: &std::path::Path| -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .expect("read dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    };
    for flag in ["--workdir", "--repo"] {
        let cwd = TempDir::new().expect("tempdir");
        let workspace = TempDir::new().expect("tempdir");
        Command::cargo_bin("roko")
            .unwrap()
            .isolated()
            .current_dir(cwd.path())
            .args(["--no-serve", flag])
            .arg(workspace.path())
            .arg("init")
            .assert()
            .success();
        assert!(
            workspace.path().join("roko.toml").is_file(),
            "roko {flag} <dir> init wrote no roko.toml in <dir>: {:?}",
            entries(workspace.path())
        );
        assert!(
            workspace.path().join(".roko/signals.jsonl").is_file(),
            "roko {flag} <dir> init made no workspace state in <dir>"
        );
        assert_eq!(
            entries(cwd.path()),
            Vec::<String>::new(),
            "roko {flag} <dir> init wrote into the directory it ran from"
        );

        let elsewhere = TempDir::new().expect("tempdir");
        let assert = Command::cargo_bin("roko")
            .unwrap()
            .isolated()
            .current_dir(cwd.path())
            .args(["--no-serve", flag])
            .arg(workspace.path())
            .arg("init")
            .arg(elsewhere.path())
            .assert()
            .failure();
        let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
        assert!(
            stderr.contains("names another directory"),
            "roko {flag} <dir> init <other> did not refuse the disagreement:\n{stderr}"
        );
        assert_eq!(entries(elsewhere.path()), Vec::<String>::new());
    }
}

// -----------------------------------------------------------------------
// 4. CLI fallback — commands work WITHOUT roko-serve
// -----------------------------------------------------------------------

#[test]
fn status_works_offline_with_filesystem() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());

    // status should succeed reading from .roko/ without any server
    let assert = Command::cargo_bin("roko")
        .unwrap()
        .isolated()
        .current_dir(tmp.path())
        .args(["status", "--workdir"])
        .arg(tmp.path())
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout);

    // Should report signal/episode counts (even if zero)
    assert!(
        stdout.contains("signals:")
            || stdout.contains("episodes:")
            || stdout.contains("Signal")
            || stdout.contains("Episode")
            || stdout.contains("0"),
        "offline status did not produce recognizable output\n{stdout}"
    );
}

/// The daily log files, `roko.log.<date>`, in `workdir`'s `.roko`.
fn day_logs(workdir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(workdir.join(".roko"))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with("roko.log"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// bug-7dc3ef: a read-only view run where the day's log file does not exist
/// leaves it so: the log file opens on the first line logged, not at
/// startup.
#[test]
fn a_read_only_view_creates_no_day_log_file() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());
    for name in day_logs(tmp.path()) {
        fs::remove_file(tmp.path().join(".roko").join(name)).expect("remove init's log");
    }

    for view in [
        &["status"][..],
        &["plan", "list"],
        &["plan", "status"],
        &["show"],
        &["learn", "all"],
    ] {
        Command::cargo_bin("roko")
            .unwrap()
            .isolated()
            .current_dir(tmp.path())
            .args(view)
            .arg("--workdir")
            .arg(tmp.path())
            .assert()
            .success();
    }
    assert_eq!(day_logs(tmp.path()), Vec::<String>::new());
}

/// Every path under `dir`, relative to it, sorted.
fn tree(dir: &std::path::Path) -> Vec<String> {
    let mut paths = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            paths.push(
                path.strip_prefix(dir)
                    .unwrap_or(&path)
                    .display()
                    .to_string(),
            );
            if path.is_dir() {
                pending.push(path);
            }
        }
    }
    paths.sort();
    paths
}

/// bug-1f4ca6: a read-only view run in a directory that is no roko
/// workspace leaves it as it was: the shared workspace lock it takes creates
/// no `.roko/runtime/roko.lock`, and the view writes nothing else there.
#[test]
fn a_view_in_a_directory_without_roko_creates_none() {
    let tmp = TempDir::new().expect("tempdir");

    for view in [
        &["status"][..],
        &["plan", "list"],
        &["plan", "status"],
        &["show"],
        &["learn", "all"],
        &["learn", "efficiency"],
        &["learn", "episodes"],
        &["knowledge", "stats"],
        &["research", "list"],
    ] {
        Command::cargo_bin("roko")
            .unwrap()
            .isolated()
            .current_dir(tmp.path())
            .args(view)
            .arg("--workdir")
            .arg(tmp.path())
            .assert()
            .success();
        assert_eq!(
            tree(tmp.path()),
            Vec::<String>::new(),
            "roko {view:?} wrote in a directory without .roko"
        );
    }
}

/// bug-77381a: a command that logs keeps only the newest daily log files: as
/// it opens the day's file it deletes the older ones beyond the newest 13,
/// so with the day's file there are 14 at most.
#[test]
fn a_command_keeps_only_the_newest_daily_log_files() {
    let tmp = TempDir::new().expect("tempdir");
    fs::create_dir(tmp.path().join(".roko")).expect("create .roko");
    for day in 1..=20 {
        let old = tmp.path().join(format!(".roko/roko.log.2026-11-{day:02}"));
        fs::write(old, "an old day\n").expect("seed an old log");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }

    Command::cargo_bin("roko")
        .unwrap()
        .isolated()
        .env("ROKO_LOG", "trace")
        .current_dir(tmp.path())
        .args(["status", "--workdir"])
        .arg(tmp.path())
        .output()
        .expect("run roko status");

    let logs = day_logs(tmp.path());
    assert_eq!(logs.len(), 14, "{logs:?}");
    let kept: Vec<String> = (8..=20)
        .map(|day| format!("roko.log.2026-11-{day:02}"))
        .collect();
    assert!(kept.iter().all(|name| logs.contains(name)), "{logs:?}");
    assert!(
        !logs.contains(&"roko.log.2026-11-07".to_string()),
        "{logs:?}"
    );
}

/// `roko status` in `workdir`, as JSON with `json`, with roko's internals
/// with `details`: its stdout.
fn roko_status(workdir: &std::path::Path, json: bool, details: bool) -> String {
    let mut command = Command::cargo_bin("roko").expect("roko binary");
    command.isolated().current_dir(workdir);
    if json {
        command.arg("--json");
    }
    command.arg("status");
    if details {
        command.arg("--details");
    }
    let assert = command.arg("--workdir").arg(workdir).assert().success();
    String::from_utf8_lossy(&assert.get_output().stdout).into_owned()
}

/// `roko status --json` is the report `roko status` prints, as typed JSON:
/// the project, its runs, its plans and spend, and the one Next command,
/// with roko's internals under `details` only when asked for. It carries no
/// figure the text does not compute (a hard-coded `health` was one).
#[test]
fn status_json_is_the_report_the_text_prints() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());
    let plan = tmp.path().join("plans").join("demo");
    fs::create_dir_all(&plan).expect("create plan dir");
    fs::write(
        plan.join("tasks.toml"),
        "[meta]\nplan = \"demo\"\n\n[[tasks]]\nid = \"T1\"\ntitle = \"One task\"\n",
    )
    .expect("write tasks.toml");
    let project = tmp
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .expect("a temp dir name")
        .to_string();

    let text = roko_status(tmp.path(), false, false);
    assert!(text.contains(&format!("status {project}")), "{text}");
    assert!(text.contains("1 plan"), "{text}");
    assert!(text.contains("No runs yet"), "{text}");

    let stdout = roko_status(tmp.path(), true, false);
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|err| panic!("status --json is not JSON: {err}\n{stdout}"));
    assert_eq!(parsed["project"], project.as_str(), "{parsed}");
    assert_eq!(parsed["plans"], 1, "{parsed}");
    assert_eq!(parsed["runs"], serde_json::json!([]), "{parsed}");
    assert!(parsed["next"].is_null(), "{parsed}");
    assert_eq!(parsed["today_usd"], 0.0, "{parsed}");
    assert!(parsed.get("health").is_none(), "{parsed}");
    assert!(parsed.get("details").is_none(), "{parsed}");

    let stdout = roko_status(tmp.path(), true, true);
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|err| panic!("status --json --details is not JSON: {err}\n{stdout}"));
    assert_eq!(parsed["project"], project.as_str(), "{parsed}");
    let details = &parsed["details"];
    assert!(details["signal_counts"].is_object(), "{parsed}");
    assert_eq!(details["gates"]["pass"], 0, "{parsed}");
    assert!(details["costs"].is_object(), "{parsed}");
    assert!(details.get("health").is_none(), "{parsed}");
}

/// gap-2bec05: `roko status --json` counts the recorded calls whose cost is
/// unknown, which its total leaves out, and the text prints them beside the
/// total. A call priced at $0 is free, not unpriced.
#[test]
fn status_json_reports_unpriced_call_count() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());
    let learn = tmp.path().join(".roko").join("learn");
    fs::create_dir_all(&learn).expect("create learn dir");
    let costs = learn.join("costs.jsonl");
    // A `.roko/learn/costs.jsonl` row: one per call. A row written before
    // backlog 2109 does not say whether its call was priced.
    let row = |cost_usd: f64, priced: Option<bool>| {
        let mut row = serde_json::json!({
            "timestamp": "2026-10-02T12:00:00+00:00",
            "model": "test-model",
            "provider": "test",
            "role": "implementer",
            "plan_id": "demo",
            "task_id": "T1",
            "complexity_band": "focused",
            "input_tokens": 100,
            "output_tokens": 50,
            "cached_tokens": 0,
            "cost_usd": cost_usd,
            "duration_ms": 1000,
            "success": true,
            "session_id": "",
        });
        if let Some(priced) = priced {
            row["priced"] = priced.into();
        }
        row.to_string() + "\n"
    };
    let status_json = || -> serde_json::Value {
        let stdout = roko_status(tmp.path(), true, true);
        serde_json::from_str(stdout.trim())
            .unwrap_or_else(|err| panic!("status --json is not JSON: {err}\n{stdout}"))
    };

    let priced = [row(0.25, Some(true)), row(0.0, Some(true))].concat();
    fs::write(&costs, &priced).expect("write costs");
    let parsed = status_json();
    assert_eq!(parsed["unpriced_calls"], 0, "{parsed}");
    assert_eq!(parsed["details"]["costs"]["unpriced_calls"], 0, "{parsed}");
    assert_eq!(parsed["details"]["costs"]["total_usd"], 0.25, "{parsed}");
    let text = roko_status(tmp.path(), false, true);
    assert!(text.contains("  Total:    $0.2500\n"), "{text}");
    assert!(!text.contains("Unpriced"), "{text}");
    assert!(!roko_status(tmp.path(), false, false).contains("no known price"));

    // A call roko could not price, and an older row with $0 for its tokens.
    let unpriced = [row(0.0, Some(false)), row(0.0, None)].concat();
    fs::write(&costs, priced + &unpriced).expect("write costs");
    let parsed = status_json();
    assert_eq!(parsed["unpriced_calls"], 2, "{parsed}");
    assert_eq!(parsed["details"]["costs"]["unpriced_calls"], 2, "{parsed}");
    assert_eq!(parsed["details"]["costs"]["total_usd"], 0.25, "{parsed}");
    let text = roko_status(tmp.path(), false, true);
    let line = "  Unpriced: 2 calls, whose cost is unknown and not in the total\n";
    assert!(text.contains(line), "{text}");
    // The default status says so too (gap-7a3f11).
    let text = roko_status(tmp.path(), false, false);
    assert!(
        text.contains("2 calls have no known price; the spend leaves them out."),
        "{text}"
    );
}

/// CLI-05: `roko status --quick --json` is JSON with the values its three
/// lines give, and its exit code says whether the setup is healthy;
/// `--quick` refuses `--details`, which it would drop.
#[test]
fn status_quick_json_is_the_quick_report() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());
    let quick = |args: &[&str]| {
        Command::cargo_bin("roko")
            .expect("roko binary")
            .isolated()
            .with_mock_agents()
            .current_dir(tmp.path())
            .args(args)
            .arg("--workdir")
            .arg(tmp.path())
            .output()
            .expect("run roko status --quick")
    };

    let output = quick(&["--json", "status", "--quick"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|err| panic!("status --quick --json is not JSON: {err}\n{stdout}"));
    assert_eq!(parsed["roko_toml"], true, "{parsed}");
    assert!(parsed["learning"].is_boolean(), "{parsed}");
    let healthy = parsed["healthy"].as_bool().expect("healthy");
    assert_eq!(healthy, !parsed["provider"].is_null(), "{parsed}");
    assert_eq!(output.status.code(), Some(if healthy { 0 } else { 1 }));
    let text = quick(&["status", "--quick"]);
    let text = String::from_utf8_lossy(&text.stdout);
    assert_eq!(text.lines().count(), 3, "{text}");
    assert!(text.starts_with("provider:   "), "{text}");

    let refused = quick(&["status", "--quick", "--details"]);
    assert_eq!(refused.status.code(), Some(2), "a usage error");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("cannot be used with"), "{stderr}");
}

#[test]
fn plan_list_works_offline() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());

    // Create a minimal plan directory
    let plan_dir = tmp.path().join("plans").join("test-plan-alpha");
    fs::create_dir_all(&plan_dir).expect("create plan dir");
    fs::write(
        plan_dir.join("plan.md"),
        "# Plan: test-plan-alpha\n\nA test plan.\n",
    )
    .expect("write plan.md");
    fs::write(
        plan_dir.join("tasks.toml"),
        r#"[meta]
plan = "test-plan-alpha"
iteration = 1
total = 1
done = 0
status = "ready"

[[task]]
id = "T1"
title = "Test task"
description = "A test task."
role = "implementer"
status = "ready"
tier = "focused"
files = []
allowed_tools = []
denied_tools = []
mcp_servers = []
depends_on = []
depends_on_plan = []
acceptance = []
verify = []
timeout_secs = 60
max_retries = 0
"#,
    )
    .expect("write tasks.toml");

    // plan list reads from filesystem, not serve
    let assert = Command::cargo_bin("roko")
        .unwrap()
        .isolated()
        .current_dir(tmp.path())
        .args(["plan", "list", "--workdir"])
        .arg(tmp.path())
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout);

    assert!(
        stdout.contains("test-plan-alpha"),
        "plan list did not show the test plan\n{stdout}"
    );
}

/// CLI-02: `roko plan status` in a workspace where no plan has run says so,
/// and how to start one, on the terminal, as `roko status` says it of an
/// empty workspace: a view with nothing to show, exit 0. `--json` says the
/// latest run is none.
#[test]
fn plan_status_with_no_run_says_so() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());
    let plan_status = |json: bool| {
        let mut command = Command::cargo_bin("roko").expect("roko binary");
        command.isolated().current_dir(tmp.path());
        if json {
            command.arg("--json");
        }
        command
            .args(["plan", "status", "--workdir"])
            .arg(tmp.path())
            .output()
            .expect("run roko plan status")
    };

    let output = plan_status(false);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("plan status"), "{stdout}");
    assert!(
        stdout.contains("No plan has run here yet. Run one with `roko run plans/<plan>`."),
        "{stdout}"
    );

    let output = plan_status(true);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|err| panic!("plan status --json is not JSON: {err}\n{stdout}"));
    assert_eq!(parsed, serde_json::json!({ "run_id": null }));
}

/// `roko prd` and `roko do` (folded into `roko run` on 2026-10-02) and the
/// deprecated aliases are gone after their release of grace: each is a usage
/// error (exit 2) that names the unknown word, offline, and runs nothing.
#[test]
fn removed_commands_are_usage_errors() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());

    for args in [
        &["prd", "list"][..],
        &["do", "fix the bug"][..],
        &["tune", "gates"][..],
        &["up"][..],
    ] {
        let assert = Command::cargo_bin("roko")
            .unwrap()
            .isolated()
            .current_dir(tmp.path())
            .args(args)
            .assert()
            .code(2);
        let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
        assert!(
            stderr.contains(&format!("unrecognized subcommand '{}'", args[0])),
            "`roko {}`:\n{stderr}",
            args.join(" ")
        );
    }
}

#[test]
fn config_show_works_offline() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());

    let assert = Command::cargo_bin("roko")
        .unwrap()
        .isolated()
        .current_dir(tmp.path())
        .args(["config", "show", "--workdir"])
        .arg(tmp.path())
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout);

    // config show should produce at least some output referencing roko.toml or config fields
    assert!(
        !stdout.trim().is_empty(),
        "config show produced empty output"
    );
}

#[test]
fn doctor_works_offline() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());

    // Bootstrap the full layout (VERSION file + subdirectories) so doctor
    // passes the layout check.
    let layout = roko_fs::RokoLayout::for_project(tmp.path());
    for dir in layout.top_level_dirs() {
        fs::create_dir_all(dir).expect("create layout dir");
    }
    fs::write(
        layout.version_file(),
        format!("{}\n", roko_fs::LayoutVersion::CURRENT.as_u32()),
    )
    .expect("write VERSION");

    // doctor should run in a bootstrapped workspace (serve_health will be skipped).
    // The serve_auth check may fail if the default config enables auth with an
    // empty key, so we accept both exit 0 (all ok) and exit 1 (warnings only).
    let assert = Command::cargo_bin("roko")
        .unwrap()
        .isolated()
        .current_dir(tmp.path())
        .args(["doctor", "--workdir"])
        .arg(tmp.path())
        .assert()
        .stdout(contains("[skipped] serve_health"));
    let code = assert.get_output().status.code().unwrap_or(-1);
    assert!(
        code == 0 || code == 1,
        "doctor exited with unexpected code {code}"
    );
}

#[test]
fn dashboard_text_fallback_works_offline() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());

    let assert = Command::cargo_bin("roko")
        .unwrap()
        .isolated()
        .current_dir(tmp.path())
        .args(["dashboard", "--text", "--workdir"])
        .arg(tmp.path())
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout);

    assert!(
        stdout.contains("dashboard scaffold:"),
        "dashboard --text did not render dashboard text in offline mode\n{stdout}"
    );
}

/// CLI-16: `roko resume <id>` of a run not on record exits 1 and names what
/// `roko status` shows of a stopped run, its resume command: status lists
/// the runs by plan, without the run ids `resume <id>` takes.
#[test]
fn resume_of_an_unknown_run_names_the_resume_command() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());

    let assert = Command::cargo_bin("roko")
        .unwrap()
        .isolated()
        .current_dir(tmp.path())
        .args(["resume", "graph-nosuch-20261230T000000", "--workdir"])
        .arg(tmp.path())
        .assert()
        .code(1);
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(
        stderr.contains("no Graph run graph-nosuch-20261230T000000 on record"),
        "{stderr}"
    );
    assert!(
        stderr.contains("roko run <dir> --resume-plan"),
        "the hint names no resume command:\n{stderr}"
    );
}

// -----------------------------------------------------------------------
// 5. Help text completeness
// -----------------------------------------------------------------------

#[test]
fn every_top_level_command_has_description_in_root_help() {
    let assert = Command::cargo_bin("roko")
        .unwrap()
        .isolated()
        .arg("--help")
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout);

    // Find the Commands section and verify each command has associated text
    let commands_section = stdout
        .split("Commands:")
        .nth(1)
        .unwrap_or_else(|| panic!("root --help missing Commands section\n{stdout}"));

    for cmd in TOP_LEVEL_COMMANDS {
        // Each command should appear in the Commands: section with some description
        let has_entry = commands_section.lines().any(|line| {
            let trimmed = line.trim();
            trimmed.starts_with(cmd) || trimmed.contains(&format!("  {cmd}"))
        });
        assert!(
            has_entry,
            "subcommand '{cmd}' is missing from the Commands section of --help\n{commands_section}"
        );
    }
}

#[test]
fn subcommand_help_has_description_and_usage() {
    // Sample a representative subset of commands to check structure
    let sample_commands: Vec<Vec<&str>> = vec![
        vec!["init"],
        vec!["status"],
        vec!["plan", "list"],
        vec!["config", "show"],
        vec!["doctor"],
        vec!["research", "topic"],
        vec!["knowledge", "query"],
    ];

    for args in &sample_commands {
        let mut full_args = args.clone();
        full_args.push("--help");
        let label = args.join(" ");

        let assert = Command::cargo_bin("roko")
            .unwrap()
            .isolated()
            .args(&full_args)
            .assert()
            .success();
        let stdout = String::from_utf8_lossy(&assert.get_output().stdout);

        // Every subcommand help should have a Usage: line
        assert!(
            stdout.contains("Usage:"),
            "'{label} --help' missing Usage: section\n{stdout}"
        );
    }
}

// -----------------------------------------------------------------------
// 6. Keybinding consistency tests
// -----------------------------------------------------------------------

/// This test verifies the TUI keybinding system for internal consistency.
/// It uses the publicly-exported types from roko_cli::tui to verify
/// the key dispatch function produces deterministic, non-conflicting results.
#[test]
fn keybinding_consistency_no_conflicting_global_keys() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    use roko_cli::tui::input::{FocusZone, InputMode, ModalVisibility, TuiAction, handle_key};
    use roko_cli::tui::tabs::Tab;

    let key = |code: KeyCode| -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::empty(),
            kind: KeyEventKind::Press,
            state: KeyEventState::empty(),
        }
    };

    let modals = ModalVisibility::default();

    // Verify F-keys consistently switch to tabs in every tab context
    for source_tab in Tab::ALL {
        for target_tab in Tab::ALL {
            let action = handle_key(
                key(target_tab.fkey()),
                InputMode::Normal,
                source_tab,
                FocusZone::PlanTree,
                &modals,
            );
            assert_eq!(
                action,
                TuiAction::SwitchTab(target_tab),
                "F-key for {target_tab:?} did not switch tab when active tab was {source_tab:?}"
            );
        }
    }
}

#[test]
fn keybinding_ctrl_c_always_quits_in_all_modes() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    use roko_cli::tui::input::{FocusZone, InputMode, ModalVisibility, TuiAction, handle_key};
    use roko_cli::tui::tabs::Tab;

    let ctrl_c = KeyEvent {
        code: KeyCode::Char('c'),
        modifiers: KeyModifiers::CONTROL,
        kind: KeyEventKind::Press,
        state: KeyEventState::empty(),
    };

    let modals = ModalVisibility::default();

    let modes = [
        InputMode::Normal,
        InputMode::Inject,
        InputMode::Filter,
        InputMode::Confirm,
        InputMode::ConfigEdit,
    ];

    for mode in modes {
        for tab in Tab::ALL {
            let action = handle_key(ctrl_c, mode, tab, FocusZone::PlanTree, &modals);
            assert_eq!(
                action,
                TuiAction::QuitConfirmed,
                "Ctrl-C did not produce QuitConfirmed in mode {mode:?} on tab {tab:?}"
            );
        }
    }
}

#[test]
fn keybinding_modal_intercepts_override_normal_keys() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    use roko_cli::tui::input::{FocusZone, InputMode, ModalVisibility, TuiAction, handle_key};
    use roko_cli::tui::modals::ModalState;
    use roko_cli::tui::tabs::Tab;

    let key = |code: KeyCode| -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::empty(),
            kind: KeyEventKind::Press,
            state: KeyEventState::empty(),
        }
    };

    // When Help modal is active, '?' should toggle help (not produce global action)
    let help = ModalState::Help;
    let vis = ModalVisibility::from_active_modal(Some(&help));
    let action = handle_key(
        key(KeyCode::Char('?')),
        InputMode::Normal,
        Tab::Dashboard,
        FocusZone::PlanTree,
        &vis,
    );
    assert_eq!(
        action,
        TuiAction::ShowHelp,
        "Help modal did not intercept '?' key"
    );

    // When Help modal is active, 'q' should also close help
    let action = handle_key(
        key(KeyCode::Char('q')),
        InputMode::Normal,
        Tab::Dashboard,
        FocusZone::PlanTree,
        &vis,
    );
    assert_eq!(
        action,
        TuiAction::ShowHelp,
        "Help modal did not intercept 'q' key"
    );
}

#[test]
fn keybinding_text_input_modes_capture_all_chars() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    use roko_cli::tui::input::{FocusZone, InputMode, ModalVisibility, TuiAction, handle_key};
    use roko_cli::tui::tabs::Tab;

    let modals = ModalVisibility::default();

    let char_key = |c: char| -> KeyEvent {
        KeyEvent {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::empty(),
            kind: KeyEventKind::Press,
            state: KeyEventState::empty(),
        }
    };

    let text_modes = [InputMode::Inject, InputMode::Filter, InputMode::ConfigEdit];
    let test_chars = ['a', 'z', '0', '9', ' ', '-', '.'];

    for mode in text_modes {
        for ch in test_chars {
            let action = handle_key(
                char_key(ch),
                mode,
                Tab::Dashboard,
                FocusZone::PlanTree,
                &modals,
            );
            let expected = TuiAction::InputChar(ch);
            assert_eq!(
                action, expected,
                "Text input mode {mode:?} did not capture char '{ch}'"
            );
        }

        // Backspace should produce InputBackspace in text modes
        let action = handle_key(
            KeyEvent {
                code: KeyCode::Backspace,
                modifiers: KeyModifiers::empty(),
                kind: KeyEventKind::Press,
                state: KeyEventState::empty(),
            },
            mode,
            Tab::Dashboard,
            FocusZone::PlanTree,
            &modals,
        );
        assert_eq!(
            action,
            TuiAction::InputBackspace,
            "Text input mode {mode:?} did not capture Backspace"
        );
    }
}

#[test]
fn keybinding_no_tab_loses_navigation() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    use roko_cli::tui::input::{FocusZone, InputMode, ModalVisibility, TuiAction, handle_key};
    use roko_cli::tui::tabs::Tab;

    let modals = ModalVisibility::default();

    let key = |code: KeyCode| -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::empty(),
            kind: KeyEventKind::Press,
            state: KeyEventState::empty(),
        }
    };

    // Every tab must respond to Up/Down with some non-None action
    // (scroll, select, or navigation)
    for tab in Tab::ALL {
        let up_action = handle_key(
            key(KeyCode::Up),
            InputMode::Normal,
            tab,
            FocusZone::PlanTree,
            &modals,
        );
        assert_ne!(
            up_action,
            TuiAction::None,
            "Tab {tab:?} does not respond to Up key"
        );

        let down_action = handle_key(
            key(KeyCode::Down),
            InputMode::Normal,
            tab,
            FocusZone::PlanTree,
            &modals,
        );
        assert_ne!(
            down_action,
            TuiAction::None,
            "Tab {tab:?} does not respond to Down key"
        );
    }
}

#[test]
fn keybinding_tab_key_cycles_focus_globally() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    use roko_cli::tui::input::{FocusZone, InputMode, ModalVisibility, TuiAction, handle_key};
    use roko_cli::tui::tabs::Tab;

    let modals = ModalVisibility::default();

    // Tab key should produce FocusNext on every tab (in Normal mode)
    for tab in Tab::ALL {
        let action = handle_key(
            KeyEvent {
                code: KeyCode::Tab,
                modifiers: KeyModifiers::empty(),
                kind: KeyEventKind::Press,
                state: KeyEventState::empty(),
            },
            InputMode::Normal,
            tab,
            FocusZone::PlanTree,
            &modals,
        );
        // Tab key produces FocusNext on every tab in Normal mode
        assert_eq!(
            action,
            TuiAction::FocusNext,
            "Tab key did not produce FocusNext on tab {tab:?}, got {action:?}"
        );
    }
}

#[test]
fn keybinding_confirm_mode_only_accepts_yes_no() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    use roko_cli::tui::input::{FocusZone, InputMode, ModalVisibility, TuiAction, handle_key};
    use roko_cli::tui::tabs::Tab;

    let modals = ModalVisibility::default();

    let key = |code: KeyCode| -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::empty(),
            kind: KeyEventKind::Press,
            state: KeyEventState::empty(),
        }
    };

    // y/Y/Enter should confirm
    for code in [KeyCode::Char('y'), KeyCode::Char('Y'), KeyCode::Enter] {
        let action = handle_key(
            key(code),
            InputMode::Confirm,
            Tab::Dashboard,
            FocusZone::PlanTree,
            &modals,
        );
        assert_eq!(
            action,
            TuiAction::ConfirmYes,
            "Confirm mode did not produce ConfirmYes for {code:?}"
        );
    }

    // n/N/Esc should reject
    for code in [KeyCode::Char('n'), KeyCode::Char('N'), KeyCode::Esc] {
        let action = handle_key(
            key(code),
            InputMode::Confirm,
            Tab::Dashboard,
            FocusZone::PlanTree,
            &modals,
        );
        assert_eq!(
            action,
            TuiAction::ConfirmNo,
            "Confirm mode did not produce ConfirmNo for {code:?}"
        );
    }

    // Random keys should produce None in confirm mode
    let action = handle_key(
        key(KeyCode::Char('x')),
        InputMode::Confirm,
        Tab::Dashboard,
        FocusZone::PlanTree,
        &modals,
    );
    assert_eq!(
        action,
        TuiAction::None,
        "Confirm mode should ignore unrelated keys"
    );
}

// -----------------------------------------------------------------------
// 7. Focus zone cycling is deterministic
// -----------------------------------------------------------------------

#[test]
fn focus_zone_next_prev_roundtrip() {
    use roko_cli::tui::input::FocusZone;
    use roko_cli::tui::tabs::Tab;

    // For Dashboard, cycling through all zones should return to start
    let start = FocusZone::PlanTree;
    let mut current = start;
    for _ in 0..5 {
        current = current.next(Tab::Dashboard);
    }
    assert_eq!(
        current, start,
        "FocusZone::next did not cycle back to start on Dashboard"
    );

    // Same for prev
    let mut current = start;
    for _ in 0..5 {
        current = current.prev(Tab::Dashboard);
    }
    assert_eq!(
        current, start,
        "FocusZone::prev did not cycle back to start on Dashboard"
    );
}

// -----------------------------------------------------------------------
// 8. Tab enum consistency
// -----------------------------------------------------------------------

#[test]
fn tab_fkey_roundtrip_for_all_tabs() {
    use roko_cli::tui::tabs::Tab;

    for tab in Tab::ALL {
        let fkey = tab.fkey();
        let resolved = Tab::from_key(fkey);
        assert_eq!(
            resolved,
            Some(tab),
            "Tab::from_key did not roundtrip for {tab:?}"
        );
    }
}

#[test]
fn tab_next_prev_cycle_returns_to_start() {
    use roko_cli::tui::tabs::Tab;

    let mut t = Tab::Dashboard;
    for _ in 0..Tab::ALL.len() {
        t = t.next();
    }
    assert_eq!(
        t,
        Tab::Dashboard,
        "Tab::next did not cycle back to Dashboard"
    );

    for _ in 0..Tab::ALL.len() {
        t = t.prev();
    }
    assert_eq!(
        t,
        Tab::Dashboard,
        "Tab::prev did not cycle back to Dashboard"
    );
}

#[test]
fn tab_indices_are_sequential_and_unique() {
    use roko_cli::tui::tabs::Tab;
    use std::collections::HashSet;

    let mut indices = HashSet::new();
    for (i, tab) in Tab::ALL.iter().enumerate() {
        assert_eq!(tab.index(), i, "Tab {tab:?} has non-sequential index");
        assert!(indices.insert(tab.index()), "duplicate tab index {i}");
    }
}
