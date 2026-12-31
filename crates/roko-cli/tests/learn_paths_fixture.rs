//! Regression coverage for learn-path alignment.
//!
//! These tests write fixture data to the canonical `.roko/episodes.jsonl`,
//! `.roko/learn/`, and `.roko/neuro/` locations that the `learn` command
//! reads, then assert the CLI summary output reflects the stored data.

mod common;
use common::Isolated;

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use chrono::{DateTime, Utc};
use roko_learn::cascade::CascadeStage;
use roko_learn::efficiency::AgentEfficiencyEvent;
use roko_learn::episode_logger::{Episode, Usage};
use roko_learn::error_pattern_store::{
    ERROR_PATTERNS_FILE, ErrorPatternStore, GateFailureObservation, GateFailureSource,
};
use roko_learn::telemetry::{
    AttemptIdentity, AttemptKey, AttemptLadder, AttemptOpenRecord, AttemptOutcome,
    AttemptVerdictRecord, CostSource, LadderReason, TelemetryWriter, TelemetryWriterConfig,
};
use tempfile::TempDir;

fn utc(timestamp: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(timestamp)
        .expect("valid RFC3339 timestamp")
        .with_timezone(&Utc)
}

fn write_jsonl(path: &Path, lines: &[String]) {
    fs::write(path, format!("{}\n", lines.join("\n"))).expect("write jsonl");
}

fn run_roko(workdir: &Path, args: &[&str]) -> String {
    let assert = Command::cargo_bin("roko")
        .expect("roko binary")
        .isolated()
        .current_dir(workdir)
        .args(args)
        .arg("--workdir")
        .arg(workdir)
        .assert()
        .success();

    String::from_utf8_lossy(&assert.get_output().stdout).into_owned()
}

fn write_learn_fixture(workdir: &Path) {
    let learn_dir = workdir.join(".roko").join("learn");
    let neuro_dir = workdir.join(".roko").join("neuro");
    fs::create_dir_all(&learn_dir).expect("create learn dir");
    fs::create_dir_all(&neuro_dir).expect("create neuro dir");

    let router_first = utc("2026-04-10T08:00:00Z");
    let router_last = utc("2026-04-10T09:30:00Z");
    let router_path = learn_dir.join("cascade-router.json");
    let router_json = serde_json::json!({
        "model_slugs": ["claude-sonnet-4-6", "claude-haiku-4-5"],
        "total_observations": 75,
        "stage_transitions": [
            {
                "from": CascadeStage::Static,
                "to": CascadeStage::Confidence,
                "observations": 50,
                "timestamp": router_first.clone(),
            },
            {
                "from": CascadeStage::Confidence,
                "to": CascadeStage::Ucb,
                "observations": 75,
                "timestamp": router_last.clone(),
            }
        ]
    });
    fs::write(
        &router_path,
        serde_json::to_string(&router_json).expect("serialize router fixture"),
    )
    .expect("write router fixture");

    let efficiency_first = utc("2026-04-10T10:00:00Z");
    let efficiency_last = utc("2026-04-10T11:15:00Z");
    let mut efficiency_a = AgentEfficiencyEvent::default();
    efficiency_a.agent_id = "agent-a".into();
    efficiency_a.role = "Implementer".into();
    efficiency_a.backend = "claude_cli".into();
    efficiency_a.model = "claude-sonnet-4-6".into();
    efficiency_a.plan_id = "plan-a".into();
    efficiency_a.task_id = "task-a".into();
    efficiency_a.input_tokens = 100;
    efficiency_a.output_tokens = 25;
    efficiency_a.cache_read_tokens = 10;
    efficiency_a.cache_write_tokens = 5;
    efficiency_a.cost_usd = 0.0012;
    efficiency_a.cost_usd_without_cache = 0.0015;
    efficiency_a.total_prompt_tokens = 300;
    efficiency_a.system_prompt_tokens = 120;
    efficiency_a.tools_available = 4;
    efficiency_a.tools_used = 1;
    efficiency_a.wall_time_ms = 850;
    efficiency_a.time_to_first_token_ms = 175;
    efficiency_a.was_warm_start = true;
    efficiency_a.iteration = 1;
    efficiency_a.gate_passed = Some(true);
    efficiency_a.model_used = "claude-sonnet-4-6".into();
    efficiency_a.timestamp = efficiency_first.to_rfc3339();

    let mut efficiency_b = AgentEfficiencyEvent::default();
    efficiency_b.agent_id = "agent-b".into();
    efficiency_b.role = "Reviewer".into();
    efficiency_b.backend = "claude_cli".into();
    efficiency_b.model = "claude-haiku-4-5".into();
    efficiency_b.plan_id = "plan-b".into();
    efficiency_b.task_id = "task-b".into();
    efficiency_b.input_tokens = 80;
    efficiency_b.output_tokens = 20;
    efficiency_b.cache_read_tokens = 0;
    efficiency_b.cache_write_tokens = 0;
    efficiency_b.cost_usd = 0.0034;
    efficiency_b.cost_usd_without_cache = 0.0038;
    efficiency_b.total_prompt_tokens = 220;
    efficiency_b.system_prompt_tokens = 90;
    efficiency_b.tools_available = 2;
    efficiency_b.tools_used = 1;
    efficiency_b.wall_time_ms = 910;
    efficiency_b.time_to_first_token_ms = 200;
    efficiency_b.was_warm_start = false;
    efficiency_b.iteration = 2;
    efficiency_b.gate_passed = Some(false);
    efficiency_b.outcome = "gate_failure".into();
    efficiency_b.model_used = String::new();
    efficiency_b.timestamp = efficiency_last.to_rfc3339();

    let efficiency_path = learn_dir.join("efficiency.jsonl");
    write_jsonl(
        &efficiency_path,
        &[
            serde_json::to_string(&efficiency_a).expect("serialize efficiency fixture a"),
            serde_json::to_string(&efficiency_b).expect("serialize efficiency fixture b"),
        ],
    );

    let episodes_first = utc("2026-04-10T12:00:00Z");
    let episodes_last = utc("2026-04-10T12:45:00Z");
    let mut episode_a = Episode::new("agent-a", "task-a");
    episode_a.kind = "agent_turn".into();
    episode_a.id = "episode-a".into();
    episode_a.episode_id = "episode-a".into();
    episode_a.agent_id = "agent-a".into();
    episode_a.agent_template = "Implementer".into();
    episode_a.model = "claude-sonnet-4-6".into();
    episode_a.backend = "claude_cli".into();
    episode_a.turns = 1;
    episode_a.tokens_used = 125;
    episode_a.success = true;
    episode_a.usage = Usage {
        input_tokens: 100,
        output_tokens: 25,
        cache_read_tokens: 10,
        cache_write_tokens: 5,
        cost_usd: 0.0012,
        cost_usd_without_cache: 0.0015,
        wall_ms: 850,
    };
    episode_a.timestamp = episodes_first.clone();
    episode_a.started_at = episodes_first.clone();
    episode_a.completed_at = episodes_first.clone();

    let mut episode_b = Episode::new("agent-b", "task-b");
    episode_b.kind = "agent_turn".into();
    episode_b.id = "episode-b".into();
    episode_b.episode_id = "episode-b".into();
    episode_b.agent_id = "agent-b".into();
    episode_b.agent_template = "Reviewer".into();
    episode_b.model = "claude-haiku-4-5".into();
    episode_b.backend = "claude_cli".into();
    episode_b.turns = 1;
    episode_b.tokens_used = 100;
    episode_b.success = false;
    episode_b.failure_reason = Some("gate failed".into());
    episode_b.usage = Usage {
        input_tokens: 80,
        output_tokens: 20,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cost_usd: 0.0022,
        cost_usd_without_cache: 0.0026,
        wall_ms: 910,
    };
    episode_b.timestamp = episodes_last.clone();
    episode_b.started_at = episodes_last.clone();
    episode_b.completed_at = episodes_last.clone();

    let episodes_path = workdir.join(".roko").join("episodes.jsonl");
    write_jsonl(
        &episodes_path,
        &[
            serde_json::to_string(&episode_a).expect("serialize episode fixture a"),
            serde_json::to_string(&episode_b).expect("serialize episode fixture b"),
        ],
    );

    let knowledge_path = neuro_dir.join("knowledge.jsonl");
    write_jsonl(
        &knowledge_path,
        &[serde_json::to_string(&serde_json::json!({
            "id": "knowledge-1",
            "topic": "fixture"
        }))
        .expect("serialize knowledge fixture")],
    );
}

/// When `timestamp` was, as `roko learn` says it (the design system's §6.3
/// forms: `10 Apr`), so the test reads like the view in any time zone.
fn day(timestamp: DateTime<Utc>) -> String {
    roko_cli::status_view::ago(timestamp.timestamp_millis(), Utc::now().timestamp_millis())
}

/// A span of days as `roko learn` says it: `10 Apr`, or `9 Apr to 10 Apr`.
fn span(first: DateTime<Utc>, last: DateTime<Utc>) -> String {
    let (first, last) = (day(first), day(last));
    if first == last {
        first
    } else {
        format!("{first} to {last}")
    }
}

/// The facts of `roko learn`'s part `label`, one per line: what its labelled
/// line says after the label, then each line under it, up to the next label
/// or the closing line.
fn part(stdout: &str, label: &str) -> Vec<String> {
    let mut lines = stdout.lines().skip_while(|line| {
        line.trim_start()
            .strip_prefix(label)
            .is_none_or(|rest| !rest.starts_with("  "))
    });
    let Some(first) = lines.next() else {
        panic!("no {label} part: {stdout}");
    };
    let indent = first.len() - first.trim_start().len();
    let first = first.trim_start().strip_prefix(label).unwrap_or_default();
    std::iter::once(first)
        .chain(lines.take_while(|line| line.len() - line.trim_start().len() > indent))
        .map(|line| line.trim().to_string())
        .collect()
}

/// The files `roko learn` names on its closing line.
fn read_from(stdout: &str) -> String {
    stdout
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("Read from "))
        .unwrap_or_else(|| panic!("no closing line naming the files read: {stdout}"))
        .to_string()
}

/// gap-cb1a87: `roko learn all` gives each fixture's facts in its part, in
/// the run view's style: the router's observations, models and stage changes,
/// the efficiency events and episodes with their span and latest one, and the
/// knowledge entries; the files read are named on its closing line, relative
/// to the workspace, and no part reads empty.
#[test]
fn learn_all_reads_the_expected_fixtures() {
    let tmp = TempDir::new().expect("tempdir");
    let workdir = tmp.path();
    write_learn_fixture(workdir);

    let stdout = run_roko(workdir, &["learn", "all"]);

    let router_first = utc("2026-04-10T08:00:00Z");
    let router_last = utc("2026-04-10T09:30:00Z");
    let efficiency_first = utc("2026-04-10T10:00:00Z");
    let efficiency_last = utc("2026-04-10T11:15:00Z");
    let episodes_first = utc("2026-04-10T12:00:00Z");
    let episodes_last = utc("2026-04-10T12:45:00Z");

    let routing = part(&stdout, "Routing");
    assert_eq!(
        routing[0],
        format!(
            "75 observations · 2 stage changes since {}, the last {}: confidence to ucb after 75 \
             observations",
            day(router_first),
            day(router_last)
        ),
        "router summary missing or incorrect: {stdout}"
    );
    for model in ["claude-sonnet-4-6", "claude-haiku-4-5"] {
        assert!(
            routing.iter().any(|fact| fact.contains(model)),
            "router model {model} missing: {stdout}"
        );
    }

    let efficiency = part(&stdout, "Efficiency");
    assert_eq!(
        efficiency[0],
        format!("2 events, {}", span(efficiency_first, efficiency_last)),
        "efficiency summary missing or incorrect: {stdout}"
    );
    assert_eq!(
        efficiency[1],
        format!(
            "latest: {}, claude-haiku-4-5 on plan-b task task-b, failed, <$0.01",
            day(efficiency_last)
        ),
        "efficiency latest line missing or incorrect: {stdout}"
    );

    let episodes = part(&stdout, "Episodes");
    assert_eq!(
        episodes[0],
        format!("2 episodes, {}", span(episodes_first, episodes_last)),
        "episode summary missing or incorrect: {stdout}"
    );
    assert_eq!(
        episodes[1],
        format!(
            "latest: {}, claude-haiku-4-5 on task task-b, failed, <$0.01",
            day(episodes_last)
        ),
        "episode latest line missing or incorrect: {stdout}"
    );

    assert!(
        part(&stdout, "Knowledge")[0].starts_with("1 live, 0 retired"),
        "knowledge summary missing or incorrect: {stdout}"
    );

    let read = read_from(&stdout);
    for path in [
        ".roko/learn/cascade-router.json",
        ".roko/learn/efficiency.jsonl",
        ".roko/episodes.jsonl",
        ".roko/neuro/knowledge.jsonl",
    ] {
        assert!(
            read.contains(path),
            "{path} missing from the files read: {stdout}"
        );
    }
    for empty in [
        "no router state yet",
        "no observations yet",
        "no events yet",
        "no episodes yet",
        "no lessons yet",
    ] {
        assert!(
            !stdout.contains(empty),
            "fixture should have satisfied every learn path: {stdout}"
        );
    }
}

/// gap-cb1a87: `roko learn efficiency` without an efficiency file says it has
/// no events, names the file it read, and makes up no count.
#[test]
fn learn_missing_efficiency_reports_no_data_instead_of_fake_counts() {
    let tmp = TempDir::new().expect("tempdir");
    let workdir = tmp.path();

    let stdout = run_roko(workdir, &["learn", "efficiency"]);

    assert_eq!(
        part(&stdout, "Efficiency"),
        ["no events yet: each try records what it spent"],
        "missing efficiency file should say it has no events: {stdout}"
    );
    assert!(
        read_from(&stdout).contains(".roko/learn/efficiency.jsonl"),
        "missing efficiency file should report the read path: {stdout}"
    );
    assert!(
        !stdout.contains(" events, ") && !stdout.contains("latest:"),
        "missing efficiency file must not produce a fake summary: {stdout}"
    );
}

/// The days of [`write_filter_fixture`]'s rows, oldest first.
const FILTER_DAYS: [&str; 3] = [
    "2026-04-10T12:00:00Z",
    "2026-04-11T12:00:00Z",
    "2026-04-12T12:00:00Z",
];

/// Three tries on three days, as episodes and as efficiency events: plan-a's
/// T1 passed, plan-a's T2 failed, plan-b's T1 passed. Their cost is unknown.
fn write_filter_fixture(workdir: &Path) {
    let learn_dir = workdir.join(".roko").join("learn");
    fs::create_dir_all(&learn_dir).expect("create learn dir");
    let tries = [
        ("plan-a", "T1", true),
        ("plan-a", "T2", false),
        ("plan-b", "T1", true),
    ];
    let mut episodes = Vec::new();
    let mut events = Vec::new();
    for (index, ((plan, task, passed), day)) in tries.into_iter().zip(FILTER_DAYS).enumerate() {
        let mut episode = Episode::new("agent", task);
        episode.id = format!("episode-{index}");
        episode.model = "claude-sonnet-4-6".into();
        episode.success = passed;
        episode.timestamp = utc(day);
        episode
            .extra
            .insert("plan_id".into(), serde_json::json!(plan));
        episodes.push(serde_json::to_string(&episode).expect("serialize an episode"));

        let mut event = AgentEfficiencyEvent::default();
        event.model = "claude-sonnet-4-6".into();
        event.plan_id = plan.into();
        event.task_id = task.into();
        event.gate_passed = Some(passed);
        event.outcome = if passed { "success" } else { "gate_failure" }.into();
        event.timestamp = utc(day).to_rfc3339();
        events.push(serde_json::to_string(&event).expect("serialize an event"));
    }
    write_jsonl(&workdir.join(".roko").join("episodes.jsonl"), &episodes);
    write_jsonl(&learn_dir.join("efficiency.jsonl"), &events);
}

/// bug-ac770a: `roko learn episodes` applies `--plan`, `--task`, `--status`
/// and `--since` (a date is its midnight UTC), and every figure it gives is
/// of the episodes they keep; `--limit` and `--tail` keep the first or the
/// last N of those and list them. The head says how many of the log's
/// episodes the view covers, and why. `--json` covers the same episodes.
#[test]
fn learn_episodes_applies_its_filters() {
    let tmp = TempDir::new().expect("tempdir");
    let workdir = tmp.path();
    write_filter_fixture(workdir);
    let [first, second, third] = FILTER_DAYS.map(utc);
    let episodes = |args: &[&str]| {
        let stdout = run_roko(workdir, &[&["learn", "episodes"][..], args].concat());
        part(&stdout, "Episodes")
    };
    let row = |at: DateTime<Utc>, task: &str, ended: &str| {
        format!(
            "{}, claude-sonnet-4-6 on task {task}, {ended}, cost unknown",
            day(at)
        )
    };

    let plan_a = run_roko(workdir, &["learn", "episodes", "--plan", "plan-a"]);
    assert_eq!(
        part(&plan_a, "Episodes")[..2],
        [
            format!("2 of 3 episodes (plan plan-a), {}", span(first, second)),
            format!("latest: {}", row(second, "T2", "failed")),
        ],
        "{plan_a}"
    );
    assert_eq!(
        part(&plan_a, "Reuse")[0],
        "over the last 2 of these episodes:",
        "{plan_a}"
    );
    assert_eq!(
        episodes(&["--task", "T1"])[0],
        format!("2 of 3 episodes (task T1), {}", span(first, third))
    );
    assert_eq!(
        episodes(&["--status", "fail"])[0],
        format!("1 of 3 episodes (failed), {}", day(second))
    );
    assert_eq!(
        episodes(&["--since", "2026-04-11"])[0],
        format!(
            "2 of 3 episodes (since {}), {}",
            day(utc("2026-04-11T00:00:00Z")),
            span(second, third)
        )
    );
    assert_eq!(
        episodes(&["--limit", "2"])[..3],
        [
            format!("2 of 3 episodes (the first 2), {}", span(first, second)),
            row(first, "T1", "passed"),
            row(second, "T2", "failed"),
        ]
    );
    assert_eq!(
        episodes(&["--plan", "plan-a", "--tail", "1"])[..2],
        [
            format!("1 of 3 episodes (plan plan-a, the last 1), {}", day(second)),
            row(second, "T2", "failed"),
        ]
    );

    let json = |args: &[&str]| -> serde_json::Value {
        let stdout = run_roko(
            workdir,
            &[&["learn", "episodes", "--json"][..], args].concat(),
        );
        serde_json::from_str::<serde_json::Value>(&stdout).expect("JSON")["episodes"].clone()
    };
    let passed = json(&["--status", "pass"]);
    assert_eq!(
        (&passed["total"], &passed["passed"], &passed["failed"]),
        (
            &serde_json::json!(2),
            &serde_json::json!(2),
            &serde_json::json!(0)
        ),
        "{passed}"
    );
    let tasks: Vec<&str> = passed["latest"]
        .as_array()
        .expect("latest")
        .iter()
        .map(|entry| entry["task_id"].as_str().expect("a task"))
        .collect();
    assert_eq!(tasks, ["T1", "T1"], "{passed}");
    let last = json(&["--tail", "1"]);
    assert_eq!(last["total"], 1, "{last}");
    assert_eq!(last["latest"].as_array().map(Vec::len), Some(1), "{last}");
    assert_eq!(
        utc(last["latest"][0]["timestamp"].as_str().expect("a time")),
        third
    );
}

/// bug-ac770a: `roko learn efficiency` applies `--plan`, `--task` and
/// `--since`, `--limit` and `--tail` list the first or the last N matching
/// events, and `--json` covers the same events.
#[test]
fn learn_efficiency_applies_its_filters() {
    let tmp = TempDir::new().expect("tempdir");
    let workdir = tmp.path();
    write_filter_fixture(workdir);
    let [first, second, third] = FILTER_DAYS.map(utc);
    let efficiency = |args: &[&str]| {
        let stdout = run_roko(workdir, &[&["learn", "efficiency"][..], args].concat());
        part(&stdout, "Efficiency")
    };
    let row = |at: DateTime<Utc>, plan: &str, task: &str, ended: &str| {
        format!(
            "{}, claude-sonnet-4-6 on {plan} task {task}, {ended}, cost unknown",
            day(at)
        )
    };

    assert_eq!(
        efficiency(&["--plan", "plan-b"])[..2],
        [
            format!("1 of 3 events (plan plan-b), {}", day(third)),
            format!("latest: {}", row(third, "plan-b", "T1", "passed")),
        ]
    );
    assert_eq!(
        efficiency(&["--task", "T2"])[0],
        format!("1 of 3 events (task T2), {}", day(second))
    );
    assert_eq!(
        efficiency(&["--since", "2026-04-12T00:00:00Z"])[0],
        format!(
            "1 of 3 events (since {}), {}",
            day(utc("2026-04-12T00:00:00Z")),
            day(third)
        )
    );
    assert_eq!(
        efficiency(&["--limit", "1"])[..2],
        [
            format!("1 of 3 events (the first 1), {}", day(first)),
            row(first, "plan-a", "T1", "passed"),
        ]
    );
    assert_eq!(
        efficiency(&["--tail", "2"])[..3],
        [
            format!("2 of 3 events (the last 2), {}", span(second, third)),
            row(second, "plan-a", "T2", "failed"),
            row(third, "plan-b", "T1", "passed"),
        ]
    );

    let stdout = run_roko(
        workdir,
        &["learn", "efficiency", "--json", "--plan", "plan-a"],
    );
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("JSON");
    let efficiency = &json["efficiency"];
    assert_eq!(efficiency["total_events"], 2, "{efficiency}");
    let tasks: Vec<&str> = efficiency["latest"]
        .as_array()
        .expect("latest")
        .iter()
        .map(|entry| entry["task_id"].as_str().expect("a task"))
        .collect();
    assert_eq!(tasks, ["T1", "T2"], "{efficiency}");
}

/// One try of a fixture run: task `task`'s `attempt` on `rung` (`index` on
/// the implementer ladder) and `model`, `secs` long and costing `usd`.
struct Try {
    task: &'static str,
    attempt: u32,
    rung: &'static str,
    index: u32,
    model: &'static str,
    outcome: AttemptOutcome,
    secs: i64,
    usd: f64,
}

/// Write `tries` as run `run`'s attempt records, each try's open line and
/// its verdict, with roko's own telemetry writer.
fn write_run(workdir: &Path, run: &str, tries: &[Try]) {
    let run_dir = workdir.join(".roko").join("runs").join(run);
    let writer = TelemetryWriter::spawn(run_dir, TelemetryWriterConfig::default())
        .expect("start the telemetry writer");
    for t in tries {
        let identity = AttemptIdentity::new(&AttemptKey::new(run, "plan-a", t.task, t.attempt));
        let mut open = AttemptOpenRecord::new(identity.clone(), 1_000);
        open.role = Some("implementer".to_string());
        assert!(writer.submit(open), "queue the open line");
        let mut verdict = AttemptVerdictRecord::settle(identity, t.outcome, true);
        verdict.ladder = Some(AttemptLadder {
            rung: Some(t.rung.to_string()),
            index: Some(t.index),
            step: 0,
            reason: LadderReason::Start,
            exhausted: false,
            router_pick: None,
        });
        verdict.executed.model_dispatched = Some(t.model.to_string());
        verdict.timing.attempt_started_at = Some(1_000);
        verdict.timing.settled_at = Some(1_000 + t.secs * 1_000);
        verdict.cost.api_equiv_usd = Some(t.usd);
        verdict.cost.source = CostSource::ProviderUsage;
        assert!(writer.submit(verdict), "queue the verdict");
    }
    let stats = writer.close();
    assert_eq!(stats.written, 2 * tries.len() as u64, "{stats:?}");
}

/// The failure patterns of two failed verify steps, keyed as roko keys
/// them: one seen three times in two plans with the fix a try found, one
/// seen once with a key of its own.
fn write_patterns(workdir: &Path, at: DateTime<Utc>) {
    let learn_dir = workdir.join(".roko").join("learn");
    fs::create_dir_all(&learn_dir).expect("create learn dir");
    let mut store = ErrorPatternStore::empty();
    let digest = "verify[0:test] (`cargo test -p beta`): exit code: 101";
    for plan in ["plan-a", "plan-a", "plan-b"] {
        store.observe_gate_failure_at(
            GateFailureObservation::new(
                format!("verify::{digest}"),
                plan,
                Some("T1".to_string()),
                "cargo test -p beta",
                "verify",
                digest,
                GateFailureSource::GateClassification,
            ),
            at,
        );
    }
    assert!(store.record_resolution(
        &format!("verify::{digest}"),
        "Lesson: import the trait before calling its method. (files: crates/beta/src/lib.rs)",
        "run-a:plan-b:T1:2",
    ));
    store.observe_gate_failure_at(
        GateFailureObservation::new(
            "verify::E0425",
            "plan-a",
            Some("T2".to_string()),
            "cargo clippy -p beta",
            "verify",
            "error[E0425]: cannot find value `total` in this scope",
            GateFailureSource::GateClassification,
        ),
        at,
    );
    store
        .save(&learn_dir.join(ERROR_PATTERNS_FILE))
        .expect("save the failure patterns");
}

/// gap-407f38: `roko learn rungs`, `roko learn patterns` and its
/// `--graduate` list read like the other learn views, from a real run's
/// records and a real pattern file: the header and its line of context, a
/// part per rung or pattern with the facts the old formats gave, and the
/// files read on the closing line. Neither old format is left: no "Rungs
/// over" line, no prompt text.
#[test]
fn learn_rungs_and_patterns_read_as_learn_views() {
    let tmp = TempDir::new().expect("tempdir");
    let workdir = tmp.path();
    let try_on = |task, attempt, rung, index, model, outcome, secs, usd| Try {
        task,
        attempt,
        rung,
        index,
        model,
        outcome,
        secs,
        usd,
    };
    write_run(
        workdir,
        "run-a",
        &[
            try_on(
                "T1",
                1,
                "cheap",
                0,
                "cerebras-gptoss",
                AttemptOutcome::GateFailed,
                40,
                0.002,
            ),
            try_on(
                "T1",
                2,
                "mid",
                1,
                "glm-4.7",
                AttemptOutcome::Passed,
                90,
                0.03,
            ),
            try_on(
                "T2",
                1,
                "cheap",
                0,
                "cerebras-gptoss",
                AttemptOutcome::Passed,
                20,
                0.001,
            ),
        ],
    );

    let rungs = run_roko(workdir, &["learn", "rungs"]);
    let lines: Vec<&str> = rungs.lines().collect();
    assert_eq!(
        lines[..2],
        [
            "◆ roko  learn rungs",
            "  how each rung of the model ladder did, over 1 run"
        ],
        "{rungs}"
    );
    assert_eq!(
        part(&rungs, "cheap"),
        [
            "cerebras-gptoss, implementer: 2 tries · 1 verified pass",
            "median 30s a try · 20s per verified pass",
            "<$0.01 a try · <$0.01 per verified pass",
        ],
        "{rungs}"
    );
    assert_eq!(
        part(&rungs, "mid"),
        [
            "glm-4.7, implementer: 1 try · 1 verified pass",
            "median 1m 30s a try · 1m 30s per verified pass",
            "$0.03 a try · $0.03 per verified pass",
        ],
        "{rungs}"
    );
    assert_eq!(
        read_from(&rungs),
        "Read from .roko/runs/ and .roko/learn/costs.jsonl.",
        "{rungs}"
    );
    assert!(!rungs.contains("Rungs over"), "{rungs}");

    let seen_at = Utc::now() - chrono::Duration::hours(3);
    write_patterns(workdir, seen_at);
    let last = day(seen_at);
    let digest = "verify[0:test] (`cargo test -p beta`): exit code: 101";
    let fix =
        "fix: Lesson: import the trait before calling its method. (files: crates/beta/src/lib.rs)";

    let patterns = run_roko(workdir, &["learn", "patterns"]);
    let lines: Vec<&str> = patterns.lines().collect();
    assert_eq!(
        lines[..2],
        [
            "◆ roko  learn patterns",
            "  the failures roko's checks found, most frequent first · 2 patterns"
        ],
        "{patterns}"
    );
    assert_eq!(
        part(&patterns, "1"),
        [
            digest.to_string(),
            format!("verify · 3 times in 2 plans · last seen {last}"),
            fix.to_string(),
        ],
        "{patterns}"
    );
    assert_eq!(
        part(&patterns, "2"),
        [
            "error[E0425]: cannot find value `total` in this scope".to_string(),
            format!("verify · 1 time in 1 plan · last seen {last}"),
            "check: cargo clippy -p beta".to_string(),
            "key: verify::E0425".to_string(),
        ],
        "{patterns}"
    );
    assert_eq!(
        read_from(&patterns),
        "Read from .roko/learn/error-patterns.json.",
        "{patterns}"
    );
    assert_eq!(
        lines.last().map(|line| line.trim()),
        Some("Next  roko learn patterns --graduate"),
        "{patterns}"
    );
    assert!(
        !patterns.contains("Prior Verify Failure Patterns"),
        "{patterns}"
    );

    let graduate = run_roko(workdir, &["learn", "patterns", "--graduate"]);
    let lines: Vec<&str> = graduate.lines().collect();
    assert_eq!(
        lines[..2],
        [
            "◆ roko  learn patterns --graduate",
            "  failures ready to become a check: 3+ times in 2+ plans, with a verified fix"
        ],
        "{graduate}"
    );
    assert_eq!(
        part(&graduate, "1"),
        [
            digest,
            "3 times in 2 plans",
            fix,
            "suggested check: a regression test for this failure that `cargo test -p beta` runs",
        ],
        "{graduate}"
    );
    assert!(
        !graduate.contains("  2  "),
        "only one pattern is ready: {graduate}"
    );
    assert_eq!(
        read_from(&graduate),
        "Read from .roko/learn/error-patterns.json.",
        "{graduate}"
    );
}
