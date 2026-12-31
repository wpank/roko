//! How a failing command tells the person who ran it (CLI-07, CLI-09,
//! CLI-13): on stderr as `error: …` and `hint: …`, under `--json` also as
//! one error document on stdout, with the exit code `exit_codes.rs` gives
//! the failure, never only in the log file. The validators print their
//! report, `"valid": false` under `--json`, and exit 1.

mod common;

use assert_cmd::Command;
use common::Isolated;
use serde_json::Value;
use std::path::Path;

/// `roko` in `workdir`, fenced from the invoking environment, with roko
/// serve pointed at a port where nothing listens.
fn roko(workdir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("roko").expect("roko binary");
    cmd.isolated()
        .env("ROKO_SERVE_URL", "http://127.0.0.1:9")
        .env("NO_COLOR", "1")
        .current_dir(workdir)
        .arg("--workdir")
        .arg(workdir);
    cmd
}

/// The exit code, stdout and stderr of `roko args…` in `workdir`.
fn run(workdir: &Path, args: &[&str]) -> (i32, String, String) {
    let output = roko(workdir).args(args).output().expect("run roko");
    (
        output.status.code().expect("an exit code"),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// The one JSON document on `stdout`.
fn document(stdout: &str) -> Value {
    serde_json::from_str(stdout.trim()).unwrap_or_else(|error| panic!("{error}: {stdout}"))
}

/// A workspace with a `roko.toml` and a `.roko/`.
fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("workspace");
    std::fs::write(dir.path().join("roko.toml"), "").expect("roko.toml");
    std::fs::create_dir_all(dir.path().join(".roko")).expect(".roko");
    dir
}

/// CLI-09: `roko trigger show` of a missing trigger exited 1 with nothing on
/// the terminal. It says so on stderr; under `--json` the document carries
/// the same message, the hint and a code, and the text stays on stderr.
#[test]
fn a_missing_trigger_is_reported_on_stderr_and_as_a_document() {
    let dir = workspace();

    let (code, stdout, stderr) = run(dir.path(), &["trigger", "show", "nosuch"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "error: trigger 'nosuch' not found\n\nhint: run `roko trigger list` to see the triggers\n"
    );

    let (code, stdout, stderr) = run(dir.path(), &["--json", "trigger", "show", "nosuch"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(
        document(&stdout),
        serde_json::json!({
            "error": "trigger 'nosuch' not found",
            "hint": "run `roko trigger list` to see the triggers",
            "code": "not_found",
        })
    );
    assert!(
        stderr.starts_with("error: trigger 'nosuch' not found"),
        "{stderr}"
    );
}

/// CLI-09: firing a disabled trigger pointed at `roko trigger enable`, which
/// does not exist. The hint names the file to edit.
#[test]
fn a_disabled_trigger_points_at_its_file() {
    let dir = workspace();
    let (code, _, stderr) = run(
        dir.path(),
        &[
            "trigger", "create", "off", "--kind", "manual", "--graph", "g.toml",
        ],
    );
    assert_eq!(code, 0, "{stderr}");
    let binding = dir.path().join(".roko/triggers/off.toml");
    let text = std::fs::read_to_string(&binding).expect("the binding");
    std::fs::write(&binding, text.replace("enabled = true", "enabled = false"))
        .expect("disable it");

    let (code, _, stderr) = run(dir.path(), &["trigger", "fire", "off"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.starts_with("error: trigger 'off' is disabled\n"),
        "{stderr}"
    );
    assert!(stderr.contains("set `enabled = true` in"), "{stderr}");
    assert!(stderr.contains("off.toml"), "{stderr}");
    assert!(!stderr.contains("roko trigger enable"), "{stderr}");
}

/// CLI-09: a server roko serve does not answer is outside the request: exit
/// 2 with the reason, where it exited 1 in silence. `feed list` is a view,
/// which shows no feeds then, and says why under `--json` too.
#[test]
fn a_feed_command_without_roko_serve_says_so() {
    let dir = workspace();

    let (code, stdout, stderr) = run(dir.path(), &["feed", "status", "x"]);
    assert_eq!(code, 2, "{stderr}");
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "error: roko serve is not running at http://127.0.0.1:9\n\nhint: start it with `roko serve`\n"
    );

    let (code, stdout, _) = run(dir.path(), &["--json", "feed", "list"]);
    assert_eq!(code, 0);
    assert_eq!(
        document(&stdout),
        serde_json::json!({ "feeds": [], "total": 0, "serve_running": false })
    );
}

/// CLI-09: an empty stdin, `roko login --check` without a credential, a
/// signal hash that is not in the log, a cycle among the plans, notes that
/// are not there: each exited non-zero with nothing on the terminal.
#[test]
fn silent_failures_say_what_failed() {
    let dir = workspace();

    let output = roko(dir.path()).write_stdin("").output().expect("run roko");
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).starts_with("error: no input on stdin\n"),
        "{output:?}"
    );

    let hash = "ab".repeat(32);
    for (args, expected) in [
        (
            &["login", "--api-key", "--check"][..],
            "error: no stored credential\n",
        ),
        (&["replay", &hash][..], "error: replay root not found: "),
        (
            &["plan", "generate", "--from-notes"][..],
            "error: no notes in ",
        ),
    ] {
        let (code, _, stderr) = run(dir.path(), args);
        assert_eq!(code, 1, "{args:?}: {stderr}");
        assert!(stderr.starts_with(expected), "{args:?}: {stderr}");
    }

    for plan in ["a", "b"] {
        let other = if plan == "a" { "b" } else { "a" };
        let plan_dir = dir.path().join("plans").join(plan);
        std::fs::create_dir_all(&plan_dir).expect("plan dir");
        std::fs::write(
            plan_dir.join("tasks.toml"),
            format!(
                "[meta]\nplan = \"{plan}\"\n\n[[task]]\nid = \"T1\"\ntitle = \"Task\"\n\
                 role = \"implementer\"\nfiles = [\"src/{plan}.rs\"]\ndepends_on = []\n\
                 depends_on_plan = [\"{other}\"]\n\
                 verify = [{{ phase = \"test\", command = \"true\" }}]\n"
            ),
        )
        .expect("tasks.toml");
    }
    for args in [
        &["plan", "list", "--waves"][..],
        &["plan", "validate", "plans", "--dag"][..],
    ] {
        let (code, _, stderr) = run(dir.path(), args);
        assert_eq!(code, 1, "{args:?}: {stderr}");
        assert!(
            stderr.contains("cannot be ordered: dependency cycle detected"),
            "{args:?}: {stderr}"
        );
    }
}

/// CLI-07: an error that is not a classified failure still reaches a script
/// under `--json` as the error document, and exits 2: here a recipe that is
/// there but cannot be read.
#[test]
fn any_error_under_json_is_a_document() {
    let dir = workspace();
    std::fs::create_dir_all(dir.path().join(".roko/recipes")).expect("recipes");
    std::fs::write(dir.path().join(".roko/recipes/broken.toml"), "not = [toml").expect("recipe");
    let (code, stdout, stderr) = run(dir.path(), &["--json", "recipe", "show", "broken"]);
    assert_eq!(code, 2, "{stderr}");
    let error = document(&stdout);
    assert!(
        error["error"]
            .as_str()
            .is_some_and(|message| message.starts_with("load recipe 'broken'")),
        "{error}"
    );
    assert!(error.get("code").is_none(), "{error}");
    assert!(
        stderr.starts_with("error: load recipe 'broken'"),
        "{stderr}"
    );
}

/// find-d93b6c: a lookup that finds nothing answers the request, so it exits
/// 1 with a hint and, under `--json`, the code `not_found`, where a typo
/// exited 2 ("something outside the request stopped the command") and a
/// script keyed on 2 retried it. Each command here looks up something the
/// person named: a plan's run state, a signal, a recipe, a plan, a graph
/// file, the queue manifest, a work item, a job.
#[test]
fn a_lookup_that_finds_nothing_exits_one_with_a_hint() {
    let dir = workspace();
    let lookups: [(&[&str], &str); 14] = [
        (
            &["diagnose", "no-such-plan"],
            "No run state for plan 'no-such-plan'",
        ),
        (
            &["replay", "nothex"],
            "invalid hash (expected 64 hex chars): nothex",
        ),
        (&["recipe", "show", "nosuch"], "recipe 'nosuch' not found"),
        (
            &["recipe", "validate", "nosuch"],
            "recipe 'nosuch' not found",
        ),
        (&["recipe", "run", "nosuch"], "recipe 'nosuch' not found"),
        (&["plan", "show", "nosuch"], "plan 'nosuch' not found"),
        (
            &["plan", "validate", "plans/nosuch"],
            "plans/nosuch does not exist",
        ),
        (
            &["plan", "regenerate", "plans/nosuch"],
            "no tasks.toml found in",
        ),
        (&["plan", "queue", "validate"], "no queue manifest at"),
        (
            &["graph", "validate", "nosuch.toml"],
            "no graph file at nosuch.toml",
        ),
        (
            &["graph", "show", "nosuch.toml"],
            "no graph file at nosuch.toml",
        ),
        (&["show", "nosuch"], "`nosuch` is not a recognised subject"),
        (&["job", "show", "nosuch"], "job 'nosuch' not found"),
        (&["run", "plans/nosuch"], "no such plan directory"),
    ];
    for (args, message) in lookups {
        let (code, stdout, stderr) = run(dir.path(), args);
        assert_eq!(code, 1, "{args:?}: {stderr}");
        assert_eq!(stdout, "", "{args:?}");
        assert!(stderr.starts_with("error: "), "{args:?}: {stderr}");
        assert!(stderr.contains(message), "{args:?}: {stderr}");
        assert!(stderr.contains("\n\nhint: "), "{args:?}: {stderr}");

        let json_args: Vec<&str> = std::iter::once("--json")
            .chain(args.iter().copied())
            .collect();
        let (code, stdout, stderr) = run(dir.path(), &json_args);
        assert_eq!(code, 1, "{args:?} --json: {stderr}");
        let failure = document(&stdout);
        let code = if args[0] == "replay" {
            "replay_invalid_hash"
        } else {
            "not_found"
        };
        assert_eq!(failure["code"], code, "{args:?}: {failure}");
        assert!(failure["hint"].is_string(), "{args:?}: {failure}");
    }
}

/// bug-de9aa0: `roko run <word>`, when the word names a plan, runs nothing
/// (a prompt never runs a plan by accident, #278) and says how to run the
/// plan. It exited 0 having run nothing, and printed that text under
/// `--json`; it exits 1, and under `--json` the error document's details
/// say the same for a script.
#[test]
fn run_word_naming_a_plan_runs_nothing_and_says_so() {
    let dir = workspace();
    let plan = dir.path().join("plans/nightly");
    std::fs::create_dir_all(&plan).expect("plan dir");
    std::fs::write(plan.join("tasks.toml"), "[meta]\nplan = \"nightly\"\n").expect("tasks.toml");

    let (code, stdout, stderr) = run(dir.path(), &["run", "nightly"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "error: \"nightly\" names the plan at plans/nightly: nothing ran\n\nhint: `roko run \
         plans/nightly` runs the plan; a prompt of more than one word runs as a prompt\n"
    );

    let (code, stdout, stderr) = run(dir.path(), &["--json", "run", "nightly"]);
    assert_eq!(code, 1, "{stderr}");
    let failure = document(&stdout);
    assert_eq!(failure["code"], "names_a_plan", "{failure}");
    assert_eq!(
        failure["details"],
        serde_json::json!({ "ran": false, "plan_dir": "plans/nightly", "next": "roko run plans/nightly" })
    );
    assert!(
        !dir.path().join(".roko/state/graph/nightly").exists(),
        "the plan did not run"
    );
}

/// find-595223: `--json` is a global flag, and a command with no JSON form
/// printed its text under it and exited 0. A command whose answer a script
/// reads prints one JSON document; one whose output is a guide for the
/// person at the terminal (a wizard, the dashboard, the demo, a login that
/// asks) refuses the flag, exit 1, with the code `json_unsupported`.
#[test]
fn json_is_a_document_or_a_refusal() {
    let dir = workspace();
    let answers: [(&[&str], &str); 6] = [
        (&["whoami"], "logged_in"),
        (&["logout"], "removed"),
        (&["index", "stats"], "built"),
        (&["index", "search", "anything"], "results"),
        (&["run", "--dry-run", "fix the bug in the parser"], "ran"),
        (
            &[
                "run",
                "--dry-run",
                "--complexity",
                "standard",
                "fix the bug",
            ],
            "complexity_forced",
        ),
    ];
    for (args, key) in answers {
        let json_args: Vec<&str> = std::iter::once("--json")
            .chain(args.iter().copied())
            .collect();
        let (code, stdout, stderr) = run(dir.path(), &json_args);
        assert_eq!(code, 0, "{args:?}: {stderr}");
        let answer = document(&stdout);
        assert!(answer.get(key).is_some(), "{args:?}: {answer}");
    }

    for (args, command) in [
        (&["setup", "--yes"][..], "setup"),
        (&["init"][..], "init"),
        (&["demo", "setup"][..], "demo"),
        (&["dashboard", "--text"][..], "dashboard"),
        (&["login", "--api-key"][..], "login"),
    ] {
        let json_args: Vec<&str> = std::iter::once("--json")
            .chain(args.iter().copied())
            .collect();
        let (code, stdout, stderr) = run(dir.path(), &json_args);
        assert_eq!(code, 1, "{args:?}: {stderr}");
        let refusal = document(&stdout);
        assert_eq!(refusal["code"], "json_unsupported", "{args:?}: {refusal}");
        assert_eq!(
            refusal["error"],
            format!("`roko {command}` has no JSON output"),
            "{args:?}"
        );
    }
    // Nothing ran: `init` and `setup` left the workspace as it was.
    assert!(!dir.path().join(".roko/signals.jsonl").exists());
}

/// CLI-13: every `validate` answers "is this valid?" the same way: its
/// report (on stdout, `"valid": false` under `--json`) and exit 1 for an
/// invalid input, where `config validate` exited 2 and ignored `--json`,
/// `recipe` and `queue validate` printed nothing, and `graph validate`
/// printed text under `--json`.
#[test]
fn validators_report_an_invalid_input_alike() {
    // `config validate` checks a roko.toml of its own: the other commands
    // run in a workspace whose config loads.
    let config = workspace();
    std::fs::write(config.path().join("roko.toml"), "[nosuch]\nkey = 1\n").expect("roko.toml");
    let dir = workspace();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".roko/recipes")).expect("recipes");
    std::fs::write(
        root.join(".roko/recipes/bad.toml"),
        "id = \"bad\"\nname = \"Bad\"\nversion = 1\n\n[[nodes]]\nid = \"n1\"\n\
         operation = \"Clamp\"\n\n[[edges]]\nfrom = \"missing\"\nto = \"n1\"\n",
    )
    .expect("recipe");
    std::fs::write(
        root.join(".roko/queue.toml"),
        "[[milestone]]\nname = \"m1\"\nplans = [\"no-such-plan\"]\n",
    )
    .expect("queue");
    std::fs::write(
        root.join("bad-graph.toml"),
        "[graph]\nname = \"bad\"\n\n[[nodes]]\nid = \"root\"\ncell_type = \"no.such.cell\"\n",
    )
    .expect("graph");
    std::fs::create_dir_all(root.join("plans/schema")).expect("plan dir");
    std::fs::write(
        root.join("plans/schema/tasks.toml"),
        "[meta]\nplan = \"schema\"\n\n[[task]]\nid = \"T1\"\ntitle = \"No files\"\n\
         role = \"implementer\"\ndepends_on = []\n\
         verify = [{ phase = \"compile\", command = \"cargo check\" }]\n",
    )
    .expect("plan");

    let validators: [(&Path, &[&str], &str); 5] = [
        (
            config.path(),
            &["config", "validate", "--quick"],
            "unknown config key 'nosuch'",
        ),
        (
            root,
            &["recipe", "validate", "bad"],
            "edge source does not exist: missing",
        ),
        (root, &["plan", "queue", "validate"], "no-such-plan"),
        (
            root,
            &["graph", "validate", "bad-graph.toml"],
            "no.such.cell",
        ),
        (root, &["plan", "validate", "plans/schema"], "PLAN_035"),
    ];
    for (workdir, args, finding) in validators {
        let (code, stdout, stderr) = run(workdir, args);
        assert_eq!(code, 1, "{args:?}: {stdout}{stderr}");
        assert!(stdout.contains(finding), "{args:?}: {stdout}");

        let json_args: Vec<&str> = std::iter::once("--json")
            .chain(args.iter().copied())
            .collect();
        let (code, stdout, stderr) = run(workdir, &json_args);
        assert_eq!(code, 1, "{args:?} --json: {stdout}{stderr}");
        let report = document(&stdout);
        assert_eq!(report["valid"], false, "{args:?}: {report}");
        assert!(report.get("error").is_none(), "{args:?}: {report}");
        assert!(report.to_string().contains(finding), "{args:?}: {report}");
    }
}
