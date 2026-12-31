#![cfg(unix)]

//! The crash-recovery kill matrix (TQ-10): a real `roko run plans/<plan>`,
//! whose agent is the scripted fake Claude CLI, is killed with SIGKILL at the
//! kill points of round v7's matrix (`tmp/hermes-roko-v7/roko-recovery/`,
//! gap-d0c5d9), and `roko run plans/<plan> --resume-plan` finishes it.
//!
//! The kill is a power cut: roko and every process under it are frozen
//! first, so none of them sees another die, and then killed together
//! ([`power_cut`]). The points:
//!
//! - in an attempt: the second task's agent is at work, after the first
//!   task passed;
//! - in a check: the first task's check is running;
//! - in delivery, after the branch update: the plan's batch branch moved to
//!   the checked merge, and git holds roko in the move's
//!   `reference-transaction` hook, before roko could record the move.
//!
//! Each case waits for a file that the agent, the check or the hook writes
//! when it gets there, never for a time. After the resume the run ends as an
//! uninterrupted one does: the plan succeeded, its one batch branch holds the
//! two tasks' files and nothing else, the plan branch has one commit per
//! task, and the operator's checkout is as it was. Nothing is done twice: a
//! task that passed is neither run nor checked again, the plan check runs
//! again only when the kill cut it short, no attempt is billed twice, and
//! every attempt opened settles once. Nothing is lost from the books
//! either: the cost rows the daily ceiling reads bill what the plan's ledger
//! holds. At the check kill point they bill less, the call the cut-short
//! attempt finished (bug-055951), which
//! `a_call_finished_before_a_kill_in_its_check_is_billed` shows, red until
//! that is fixed.
//!
//! Canary C3 (`plan_branch_integration.rs`) kills roko alone, its children
//! left running, during a task; `a_resumed_delivery_continues_the_dead_runs_batch`
//! (`graph_execution/plan_runner.rs`) drops a run's future in process at the
//! delivery points. These cases kill the whole process tree, so whatever
//! roko had not written down is lost, as in a power cut. Each case runs the
//! debug binary twice or more, so they are ignored by default:
//! `cargo test -p roko-cli --test kill_matrix -- --ignored`.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use assert_cmd::cargo::cargo_bin;
use common::Isolated;
use common::scripted_provider::{Script, ScriptedProvider, Turn};
use serde_json::Value;

/// The plan every case runs: T1 writes `one.txt`, T2, after it, `two.txt`.
const PLAN: &str = "kills";

/// The batch branch a run of [`PLAN`] delivers into.
const BATCH: &str = "roko/work/kills";

/// The branch [`PLAN`]'s accepted attempts land on.
const PLAN_BRANCH: &str = "roko/plan/kills";

/// Longest a run may take, and longest a case waits for its kill point.
const LIMIT: Duration = Duration::from_secs(240);

/// Where a case kills its run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KillPoint {
    /// T2's agent is at work: it wrote `two.txt` and holds before it
    /// answers. T1 passed.
    InAttempt,
    /// T1's check is running.
    InCheck,
    /// The batch branch moved to the checked merge; the move's
    /// `reference-transaction` hook holds roko before it hears.
    InDelivery,
}

/// What one case expects the dead run and its resume to have done, all told.
#[derive(Debug, PartialEq, Eq)]
struct Counts {
    /// Agent calls per task.
    calls: BTreeMap<&'static str, usize>,
    /// Runs of each task's check.
    checks: BTreeMap<&'static str, usize>,
    /// Runs of the plan check.
    plan_checks: usize,
}

impl Counts {
    fn new(calls: [usize; 2], checks: [usize; 2], plan_checks: usize) -> Self {
        Self {
            calls: BTreeMap::from([("T1", calls[0]), ("T2", calls[1])]),
            checks: BTreeMap::from([("T1", checks[0]), ("T2", checks[1])]),
            plan_checks,
        }
    }
}

/// A repository holding [`PLAN`], whose agent is a [`ScriptedProvider`]
/// outside it. `marks` holds what the checks, the hook and the agent
/// record, and the files that hold them.
struct Fixture {
    _temp: tempfile::TempDir,
    repo: PathBuf,
    home: PathBuf,
    marks: PathBuf,
    provider: ScriptedProvider,
    /// The commit the operator's checkout had when the run started.
    base: String,
}

impl Fixture {
    fn new(kill: KillPoint) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        // Canonical, so paths roko prints and paths the test builds agree.
        let root = temp.path().canonicalize().expect("canonical tempdir");
        let [repo, home, marks] = ["repo", "home", "marks"].map(|name| root.join(name));
        for dir in [&repo, &home, &marks] {
            fs::create_dir_all(dir).expect("create a fixture directory");
        }

        // The agent writes its task's file. At the attempt kill point, T2's
        // first agent writes it, says it got there and holds; the next one
        // only writes it.
        let write = |name: &str| Turn::reply().write(&format!("{name}.txt"), &format!("{name}\n"));
        let t2 = match kill {
            KillPoint::InAttempt => vec![
                write("two").hold_while(&marks.join("hold"), &marks.join("reached"), 120),
                write("two"),
            ],
            KillPoint::InCheck | KillPoint::InDelivery => vec![write("two")],
        };
        let script = Script::new().task("T1", [write("one")]).task("T2", t2);
        let provider = ScriptedProvider::install(&root.join("provider"), &script);

        // Every check counts its runs. At the check kill point, T1's says it
        // got there and holds.
        let count = |name: &str| format!("echo ran >> '{}'", marks.join(name).display());
        let hold = format!(
            "touch '{reached}' && i=0 && while [ -e '{hold}' ] && [ $i -lt 2400 ]; do sleep 0.05; \
             i=$((i+1)); done",
            reached = marks.join("reached").display(),
            hold = marks.join("hold").display(),
        );
        let t1_check = match kill {
            KillPoint::InCheck => format!("{} && {hold} && test -f one.txt", count("checks-T1")),
            KillPoint::InAttempt | KillPoint::InDelivery => {
                format!("{} && test -f one.txt", count("checks-T1"))
            }
        };
        let t2_check = format!("{} && test -f two.txt", count("checks-T2"));
        let plan_check = format!(
            "{} && test -f one.txt && test -f two.txt",
            count("checks-plan")
        );
        let tasks = format!(
            r#"[meta]
plan = "{PLAN}"
max_parallel = 1
skip_enrichment = true

[[meta.verify]]
command = {plan_check:?}

[[task]]
id = "T1"
title = "Write one.txt"
description = "Write one.txt."
role = "implementer"
status = "ready"
tier = "focused"
files = ["one.txt"]
timeout_secs = 600
max_retries = 1
verify = [{{ phase = "structural", command = {t1_check:?} }}]

[[task]]
id = "T2"
title = "Write two.txt"
description = "Write two.txt."
role = "implementer"
status = "ready"
tier = "focused"
files = ["two.txt"]
depends_on = ["T1"]
timeout_secs = 600
max_retries = 1
verify = [{{ phase = "structural", command = {t2_check:?} }}]
"#
        );
        let config = format!(
            r#"[agent]
default_model = "scripted"

[providers.scripted-cli]
kind = "claude_cli"
command = {command:?}

[models.scripted]
provider = "scripted-cli"
slug = "claude-sonnet-4-6"
context_window = 200000

[gates]
cargo_fix_enabled = false
sibling_settle_secs = 0

[spec_quality]
red_on_base = false
"#,
            command = provider.command().display().to_string()
        );
        for (path, text) in [
            (repo.join(".gitignore"), ".roko/\n".to_string()),
            (repo.join("roko.toml"), config),
            (repo.join("plans").join(PLAN).join("tasks.toml"), tasks),
            (
                repo.join("plans").join(PLAN).join("plan.md"),
                format!("# Plan: {PLAN}\n"),
            ),
        ] {
            fs::create_dir_all(path.parent().expect("parent")).expect("create a directory");
            fs::write(&path, text).expect("write a fixture file");
        }
        let fixture = Self {
            _temp: temp,
            repo,
            home,
            marks,
            provider,
            base: String::new(),
        };
        fixture.git(&["init", "--quiet", "--initial-branch=main"]);
        fixture.git(&["config", "user.name", "Operator"]);
        fixture.git(&["config", "user.email", "operator@example.test"]);
        fixture.git(&["config", "commit.gpgsign", "false"]);
        fixture.git(&["add", "--all"]);
        fixture.git(&["commit", "--quiet", "-m", "fixture"]);
        let base = fixture.git(&["rev-parse", "HEAD"]);

        if kill == KillPoint::InDelivery {
            // The batch branch's first update that is not its creation is
            // the delivery's move to the checked merge: the ref is written,
            // and git waits on the hook, so roko does too.
            let hook = fixture.repo.join(".git/hooks/reference-transaction");
            fs::write(
                &hook,
                format!(
                    "#!/bin/sh\n[ \"$1\" = committed ] || exit 0\n\
                     while read -r old new ref; do\n\
                     if [ \"$ref\" = refs/heads/{BATCH} ] && [ \"$old\" != {zero} ]; then\n\
                     {hold}\nfi\ndone\nexit 0\n",
                    zero = "0".repeat(40),
                ),
            )
            .expect("write the hook");
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("chmod the hook");
        }
        fs::write(fixture.marks.join("hold"), "").expect("hold");
        Self { base, ..fixture }
    }

    /// Run git in the repository, as the operator; its trimmed stdout.
    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(&self.repo)
            .args(args)
            .env("HOME", &self.home)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// `roko --json run plans/<PLAN>` with `extra`, isolated from the
    /// machine, its output in `marks/<name>.out` and `.err`.
    fn roko_run(&self, extra: &[&str], name: &str) -> Command {
        let file = |suffix: &str| {
            fs::File::create(self.marks.join(format!("{name}.{suffix}"))).expect("output file")
        };
        let mut command = Command::new(cargo_bin("roko"));
        command
            .isolated()
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("ROKO_LOG", "warn")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .args(["--json", "run", &format!("plans/{PLAN}")])
            .args(extra)
            .arg("--workdir")
            .arg(&self.repo)
            .stdin(Stdio::null())
            .stdout(file("out"))
            .stderr(file("err"));
        command
    }

    /// What run `name` printed, for failure messages: its stdout and the
    /// tail of its stderr.
    fn output_of(&self, name: &str) -> String {
        let read = |suffix: &str| {
            fs::read_to_string(self.marks.join(format!("{name}.{suffix}"))).unwrap_or_default()
        };
        let stderr = read("err");
        let tail = stderr
            .get(stderr.len().saturating_sub(4000)..)
            .unwrap_or(&stderr);
        format!(
            "{name} stdout:\n{}\n{name} stderr (tail):\n{tail}",
            read("out")
        )
    }

    /// The lines of the mark file `name`.
    fn mark_lines(&self, name: &str) -> usize {
        fs::read_to_string(self.marks.join(name))
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// Agent calls, task checks and plan checks so far.
    fn counts(&self) -> Counts {
        Counts::new(
            ["T1", "T2"].map(|task| self.provider.calls_for(task).len()),
            ["T1", "T2"].map(|task| self.mark_lines(&format!("checks-{task}"))),
            self.mark_lines("checks-plan"),
        )
    }

    /// The JSON lines of the file at `path`; none when it does not exist.
    fn json_rows(&self, path: &Path) -> Vec<Value> {
        fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    /// The cost rows of [`PLAN`]'s tasks, in the order they were written.
    fn cost_rows(&self) -> Vec<Value> {
        self.json_rows(&self.repo.join(".roko/learn/costs.jsonl"))
            .into_iter()
            .filter(|row| row["task_id"] == "T1" || row["task_id"] == "T2")
            .collect()
    }

    /// Every attempt record of every run, in file order.
    fn attempt_records(&self) -> Vec<Value> {
        let Ok(runs) = fs::read_dir(self.repo.join(".roko/runs")) else {
            return Vec::new();
        };
        let mut paths: Vec<PathBuf> = runs
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("attempts.jsonl"))
            .filter(|path| path.is_file())
            .collect();
        paths.sort();
        paths.iter().flat_map(|path| self.json_rows(path)).collect()
    }

    /// The status [`PLAN`]'s checkpoint records.
    fn checkpoint_status(&self) -> String {
        let path = self
            .repo
            .join(".roko/state/graph")
            .join(PLAN)
            .join("checkpoint.json");
        let checkpoint: Value =
            serde_json::from_slice(&fs::read(&path).expect("read the checkpoint"))
                .expect("checkpoint json");
        checkpoint["status"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// The batch branches, by short name.
    fn batch_branches(&self) -> Vec<String> {
        self.git(&[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads/roko/work/",
            "refs/heads/roko/batch/",
        ])
        .lines()
        .map(str::to_string)
        .collect()
    }

    /// The operator's checkout: its `HEAD`, its index and its status, but
    /// `plans/INDEX.md`, which roko rewrites after a command that can change
    /// plans.
    fn operator_state(&self) -> [String; 3] {
        let status = self
            .git(&["status", "--porcelain", "--untracked-files=all"])
            .lines()
            .filter(|line| !line.ends_with(" plans/INDEX.md"))
            .collect::<Vec<_>>()
            .join("\n");
        [
            self.git(&["rev-parse", "HEAD"]),
            self.git(&["ls-files", "--stage"]),
            status,
        ]
    }
}

/// Every process under `root`, `root` included, from one listing.
fn process_tree(root: u32) -> BTreeSet<u32> {
    let listing = Command::new("ps")
        .args(["-A", "-o", "pid=", "-o", "ppid="])
        .output()
        .expect("run ps");
    let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for line in String::from_utf8_lossy(&listing.stdout).lines() {
        let mut fields = line.split_whitespace().map(str::parse::<u32>);
        if let (Some(Ok(pid)), Some(Ok(ppid))) = (fields.next(), fields.next()) {
            children.entry(ppid).or_default().push(pid);
        }
    }
    let mut tree = BTreeSet::from([root]);
    let mut todo = vec![root];
    while let Some(pid) = todo.pop() {
        for child in children.get(&pid).into_iter().flatten() {
            if tree.insert(*child) {
                todo.push(*child);
            }
        }
    }
    tree
}

/// Send `signal` to `pid`; a process already gone is no error.
fn signal(pid: u32, signal: libc::c_int) {
    let pid = libc::pid_t::try_from(pid).expect("a pid");
    // SAFETY: kill(2) on a process of the run this test started.
    #[allow(unsafe_code)]
    unsafe {
        libc::kill(pid, signal);
    }
}

/// Whether `pid` is gone. A process this test did not start is reaped by
/// init once its parent died; until then it shows as a zombie.
fn gone(pid: u32) -> bool {
    let listing = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("run ps");
    let stat = String::from_utf8_lossy(&listing.stdout);
    stat.trim().is_empty() || stat.trim_start().starts_with('Z')
}

/// Kill `run` and every process under it as a power cut would: freeze
/// `run`, then each process under it until no new one shows up, so none of
/// them sees another die or starts another, then kill them all. Returns
/// once all of them are gone.
fn power_cut(run: &mut Child) {
    let root = run.id();
    signal(root, libc::SIGSTOP);
    let mut frozen = BTreeSet::from([root]);
    loop {
        let fresh: Vec<u32> = process_tree(root)
            .into_iter()
            .filter(|pid| !frozen.contains(pid))
            .collect();
        if fresh.is_empty() {
            break;
        }
        for pid in fresh {
            signal(pid, libc::SIGSTOP);
            frozen.insert(pid);
        }
    }
    for pid in &frozen {
        signal(*pid, libc::SIGKILL);
    }
    for pid in &frozen {
        signal(*pid, libc::SIGCONT);
    }
    run.wait().expect("reap roko");
    let started = Instant::now();
    while let Some(pid) = frozen.iter().find(|pid| !gone(**pid)) {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "process {pid} of the killed run lives on"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Kills the run it holds when a case ends before its own kill, so no
/// `roko` outlives the test.
struct Guard(Option<Child>);

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(run) = &mut self.0
            && run.try_wait().ok().flatten().is_none()
        {
            power_cut(run);
        }
    }
}

/// Wait for the mark `reached`, failing if `run` exits first or it does not
/// come within [`LIMIT`].
fn wait_for_kill_point(fixture: &Fixture, run: &mut Child) {
    let reached = fixture.marks.join("reached");
    let started = Instant::now();
    while !reached.exists() {
        if let Some(status) = run.try_wait().expect("poll roko") {
            panic!(
                "the run ended ({status}) before its kill point\n{}",
                fixture.output_of("dead")
            );
        }
        assert!(
            started.elapsed() < LIMIT,
            "the run never reached its kill point\n{}",
            fixture.output_of("dead")
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Run `command` to its end, within [`LIMIT`].
fn run_to_end(command: &mut Command, fixture: &Fixture, name: &str) -> ExitStatus {
    let mut guard = Guard(Some(command.spawn().expect("start roko")));
    let started = Instant::now();
    loop {
        let run = guard.0.as_mut().expect("the run");
        if let Some(status) = run.try_wait().expect("poll roko") {
            guard.0 = None;
            return status;
        }
        assert!(
            started.elapsed() < LIMIT,
            "{name} ran past {LIMIT:?}\n{}",
            fixture.output_of(name)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Kill a run of [`PLAN`] at `kill`, resume it with `--resume-plan`, and
/// check that the resume finished it as an uninterrupted run would, having
/// done nothing twice. `expected` is what the dead run and the resume did,
/// all told. Returns the fixture as the resume left it, and what the two
/// runs printed, for a failure message.
fn kill_and_resume(kill: KillPoint, expected: &Counts) -> (Fixture, String) {
    let fixture = Fixture::new(kill);
    let before = fixture.operator_state();

    let mut guard = Guard(Some(
        fixture.roko_run(&[], "dead").spawn().expect("start roko"),
    ));
    wait_for_kill_point(&fixture, guard.0.as_mut().expect("the run"));
    power_cut(guard.0.as_mut().expect("the run"));
    guard.0 = None;
    // What the dead run held goes, and the hook with it.
    fs::remove_file(fixture.marks.join("hold")).expect("release the hold");
    let _ = fs::remove_file(fixture.repo.join(".git/hooks/reference-transaction"));
    let dead_rows = fixture.cost_rows();
    let dead_counts = fixture.counts();
    let status = run_to_end(
        &mut fixture.roko_run(&["--resume-plan"], "resume"),
        &fixture,
        "resume",
    );
    let context = format!(
        "{kill:?}\n{}\n{}",
        fixture.output_of("dead"),
        fixture.output_of("resume")
    );
    assert!(status.success(), "the resume failed: {status}\n{context}");

    // The run ends as an uninterrupted one does.
    assert_eq!(fixture.checkpoint_status(), "succeeded", "{context}");
    assert_eq!(fixture.batch_branches(), [BATCH], "one batch\n{context}");
    let base = &fixture.base;
    assert_eq!(
        fixture.git(&["diff", "--name-only", base, BATCH]),
        "one.txt\ntwo.txt",
        "the batch holds the plan's work and nothing else\n{context}"
    );
    for name in ["one", "two"] {
        assert_eq!(
            fixture.git(&["show", &format!("{BATCH}:{name}.txt")]),
            name,
            "{context}"
        );
    }
    let commits = fixture.git(&["rev-list", "--reverse", &format!("{base}..{PLAN_BRANCH}")]);
    let touched: Vec<String> = commits
        .lines()
        .map(|commit| fixture.git(&["show", "--name-only", "--format=", commit]))
        .collect();
    assert_eq!(
        touched,
        ["one.txt", "two.txt"],
        "one commit per task on the plan branch\n{context}"
    );
    assert_eq!(fixture.operator_state(), before, "{context}");

    // Nothing is done twice.
    assert_eq!(
        &fixture.counts(),
        expected,
        "agent calls and checks, after the kill: {dead_counts:?}\n{context}"
    );
    let rows = fixture.cost_rows();
    assert_eq!(
        rows[..dead_rows.len()],
        dead_rows[..],
        "the dead run's cost rows stand\n{context}"
    );
    let mut billed = BTreeSet::new();
    for row in &rows {
        let attempt = row["attempt_key"].as_str().unwrap_or_default().to_string();
        assert!(
            billed.insert(attempt.clone()),
            "attempt {attempt} is billed twice: {rows:#?}\n{context}"
        );
    }
    let records = fixture.attempt_records();
    let of_schema = |schema: &str| -> Vec<String> {
        records
            .iter()
            .filter(|record| record["schema_version"] == schema)
            .map(|record| {
                record["attempt_key"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    };
    let opened = of_schema("roko.attempt_open/1");
    let settled = of_schema("roko.verdict/1");
    assert_eq!(
        opened.iter().collect::<BTreeSet<_>>().len(),
        opened.len(),
        "an attempt opened twice: {records:#?}\n{context}"
    );
    assert_eq!(
        settled.iter().collect::<BTreeSet<_>>(),
        opened.iter().collect::<BTreeSet<_>>(),
        "every attempt opened settles, once: {records:#?}\n{context}"
    );
    assert_eq!(settled.len(), opened.len(), "{records:#?}\n{context}");
    assert_eq!(
        opened.len(),
        expected.calls.values().sum::<usize>(),
        "one attempt per agent call: {records:#?}\n{context}"
    );
    let passed: BTreeSet<String> = records
        .iter()
        .filter(|record| record["schema_version"] == "roko.verdict/1")
        .filter(|record| record["outcome"] == "passed")
        .map(|record| {
            record["attempt_key"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    assert!(
        passed.len() == 2 && passed.is_subset(&billed),
        "each task passed once, billed: {rows:#?}\n{records:#?}\n{context}"
    );
    (fixture, context)
}

/// What the plan's tasks' cost rows bill, in millionths of one USD.
fn billed_micro_usd(rows: &[Value]) -> u64 {
    rows.iter()
        .map(|row| (row["cost_usd"].as_f64().unwrap_or_default() * 1_000_000.0).round() as u64)
        .sum()
}

/// The cost rows bill what the plan's ledger (its checkpoint's committed
/// spend) holds: one spend, read the same by the daily ceiling, which reads
/// the rows, and by the run's views.
fn assert_the_ledgers_agree(fixture: &Fixture, context: &str) {
    let path = fixture
        .repo
        .join(".roko/state/graph")
        .join(PLAN)
        .join("checkpoint.json");
    let checkpoint: Value = serde_json::from_slice(&fs::read(&path).expect("read the checkpoint"))
        .expect("checkpoint json");
    let rows = fixture.cost_rows();
    assert_eq!(
        billed_micro_usd(&rows),
        checkpoint["committed"]["spent_micro_usd"]
            .as_u64()
            .expect("the committed spend"),
        "the cost rows and the plan's ledger disagree: {rows:#?}\n{context}"
    );
}

/// Killed while T2's agent works, after T1 passed: the resume runs T2
/// again and leaves T1, and the plan's delivery is the resume's.
#[test]
#[ignore = "slow: kill matrix"]
fn a_run_killed_in_an_attempt_resumes() {
    let (fixture, context) = kill_and_resume(KillPoint::InAttempt, &Counts::new([1, 2], [1, 1], 1));
    assert_the_ledgers_agree(&fixture, &context);
}

/// Killed while T1's check runs: the attempt the kill cut short never
/// settled, so the resume settles it abandoned and tries T1 again, agent
/// and check; T2 runs once.
#[test]
#[ignore = "slow: kill matrix"]
fn a_run_killed_in_a_check_resumes() {
    kill_and_resume(KillPoint::InCheck, &Counts::new([2, 1], [2, 1], 1));
}

/// bug-055951: the attempt a kill cut short in its check had finished its
/// agent's call, which the plan's ledger holds; the resume settles the
/// attempt abandoned and must bill that call in the cost rows too, once.
/// The rows bill only the resume's calls.
#[test]
#[ignore = "slow: kill matrix; red until bug-055951 is fixed"]
fn a_call_finished_before_a_kill_in_its_check_is_billed() {
    let (fixture, context) = kill_and_resume(KillPoint::InCheck, &Counts::new([2, 1], [2, 1], 1));
    let first_try = fixture
        .cost_rows()
        .into_iter()
        .filter(|row| {
            row["attempt_key"]
                .as_str()
                .is_some_and(|key| key.ends_with(":T1:1"))
        })
        .count();
    assert_eq!(first_try, 1, "T1's first try is billed once\n{context}");
    assert_the_ledgers_agree(&fixture, &context);
}

/// Killed after the delivery moved the batch branch, before roko recorded
/// the move: the resume finds the batch moved, so it neither merges nor
/// checks the plan again.
#[test]
#[ignore = "slow: kill matrix"]
fn a_run_killed_in_delivery_after_the_branch_update_resumes() {
    let (fixture, context) =
        kill_and_resume(KillPoint::InDelivery, &Counts::new([1, 1], [1, 1], 1));
    assert_the_ledgers_agree(&fixture, &context);
}
