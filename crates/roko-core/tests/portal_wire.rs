//! The portal's golden runs, written from roko's own types.
//!
//! The portal (`apps/portal`) types roko serve's wire shapes by hand
//! (`src/api/contracts.ts`) and folds the dashboard event stream in its own
//! TypeScript (`src/lib/runState/`), so a change to a [`DashboardEvent`] or
//! [`DashboardSnapshot`] field can pass every Rust test and still break the
//! portal. This test scripts one Graph run of a two-task plan, with a retry
//! and a two-step plan check, and keeps it in `apps/portal/src/test/wire/`
//! as roko serve sends it:
//!
//! - `run-events.jsonl`: each event as a `GET /api/events` data frame: its
//!   JSON with the hub's `ts_millis` added (`routes/sse.rs`);
//! - `dashboard-snapshot.json`: the snapshot those events fold into, the
//!   `state` of `GET /api/statehub/snapshot`.
//!
//! It scripts a second record for SPENT (design system §4.8), whose parts
//! move around a resume: a run that stops and resumes, a fresh run after it,
//! and that run's plan run again before it ends.
//!
//! - `resume-events.jsonl`: its events, framed as above;
//! - `resume-spent.jsonl`: one line per event, what the hub's snapshot holds
//!   after it: its `plans` (each plan's spend parts: `cost_usd`,
//!   `carried_usd`, `live_tries`; and the run time its earlier parts carried,
//!   `carried_ms`, which TIME adds) and its
//!   [`DashboardSnapshot::run_spent_usd`], the SPENT that roko serve, the TUI
//!   and Hermes read.
//!
//! The test fails when the shapes or the figures no longer match those
//! files. The portal's `src/test/wire.test.ts` folds the same files and
//! checks the run card's readings, live and after a reload, and its SPENT
//! against the hub's after every event, so both sides read one record. After
//! a deliberate change to these shapes or to the hub's fold, rewrite the
//! files with `ROKO_UPDATE_PORTAL_WIRE=1 cargo test -p roko-core --test
//! portal_wire`, then run the portal's tests (`npx vitest run
//! src/test/wire.test.ts` in `apps/portal`).

use std::path::PathBuf;

use roko_core::dashboard_snapshot::{
    AttemptSettlement, DashboardEvent, DashboardSnapshot, FAILOVER_REFUSED_SIDE_CALL, PlanSetEntry,
    side_call_usd_metric,
};
use serde_json::Value;

const PLAN: &str = "greeting";
/// When the hub published the run's first event (Unix ms); roko accepted the
/// run 500 ms before, which the portal's golden plan detail says.
const T0: u64 = 1_780_000_000_000;
/// Rewrites the golden files instead of comparing with them.
const UPDATE_ENV: &str = "ROKO_UPDATE_PORTAL_WIRE";

fn wire_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/portal/src/test/wire")
}

fn task_started(task: &str, title: &str) -> DashboardEvent {
    DashboardEvent::TaskStarted {
        plan_id: PLAN.into(),
        task_id: task.into(),
        title: title.into(),
        phase: "implement".into(),
    }
}

fn agent_spawned(task: &str, attempt: u32) -> DashboardEvent {
    DashboardEvent::AgentSpawned {
        agent_id: format!("{PLAN}/{task}"),
        plan_id: PLAN.into(),
        task_id: task.into(),
        attempt,
        role: "implementer".into(),
        model: "glm-4.7".into(),
        provider: "fake-model".into(),
    }
}

fn agent_completed(task: &str, attempt: u32) -> DashboardEvent {
    DashboardEvent::AgentCompleted {
        agent_id: format!("{PLAN}/{task}"),
        plan_id: PLAN.into(),
        task_id: task.into(),
        attempt,
    }
}

/// A try's one model call; its cost is a binary fraction, so sums are exact.
fn call_cost(task: &str, attempt: u32, usd: f64) -> DashboardEvent {
    nth_call_cost(task, attempt, 1, usd, usd)
}

/// A try's model call `call`, costing `usd`, after which the try's calls have
/// cost `so_far`.
fn nth_call_cost(task: &str, attempt: u32, call: u32, usd: f64, so_far: f64) -> DashboardEvent {
    DashboardEvent::CallCost {
        plan_id: PLAN.into(),
        task_id: task.into(),
        attempt,
        call,
        model: "glm-4.7".into(),
        input_tokens: 1_200,
        output_tokens: 300,
        cache_read_tokens: 0,
        cost_usd: Some(usd),
        attempt_cost_usd: so_far,
        reasoning_tokens: 0,
        finish_reason: Some("stop".into()),
        wall_ms: Some(900),
        first_token_ms: Some(200),
        outcome: Some("ok".into()),
    }
}

fn gate(task: &str, name: &str, passed: bool, output: &str) -> DashboardEvent {
    DashboardEvent::GateResult {
        plan_id: PLAN.into(),
        task_id: task.into(),
        gate: name.into(),
        passed,
        output_text: Some(output.into()),
    }
}

fn cost_row(task: &str, attempt: u32, usd: f64) -> DashboardEvent {
    DashboardEvent::EfficiencyEvent {
        plan_id: PLAN.into(),
        task_id: task.into(),
        attempt: Some(attempt),
        metric: "cost_usd".into(),
        value: usd,
    }
}

/// The cost row of a side call with `role` that a try made (bug-11e54b),
/// naming the try (gap-1430ea).
fn side_call_row(task: &str, attempt: u32, role: &str, usd: f64) -> DashboardEvent {
    DashboardEvent::EfficiencyEvent {
        plan_id: PLAN.into(),
        task_id: task.into(),
        attempt: Some(attempt),
        metric: side_call_usd_metric(role),
        value: usd,
    }
}

fn settled(
    task: &str,
    attempt: u32,
    verdict: &str,
    failed: Option<&str>,
    usd: f64,
) -> DashboardEvent {
    DashboardEvent::AttemptSettled {
        plan_id: PLAN.into(),
        task_id: task.into(),
        attempt,
        settled: Box::new(AttemptSettlement {
            verdict: verdict.into(),
            failed_check: failed.map(Into::into),
            detail: failed.map(|_| "1 test failed".into()),
            model: "glm-4.7".into(),
            provider: "fake-model".into(),
            cost_usd: Some(usd),
            duration_ms: Some(1_500),
            ..AttemptSettlement::default()
        }),
    }
}

fn task_completed(task: &str, outcome: &str) -> DashboardEvent {
    DashboardEvent::TaskCompleted {
        plan_id: PLAN.into(),
        task_id: task.into(),
        outcome: outcome.into(),
    }
}

/// A run announcing `greeting` as its one plan.
fn plan_set() -> DashboardEvent {
    DashboardEvent::PlanSetLoaded {
        plans: vec![PlanSetEntry {
            plan_id: PLAN.into(),
            title: "Say hello from the command line".into(),
            tasks_total: 2,
            ..PlanSetEntry::default()
        }],
    }
}

fn plan_started() -> DashboardEvent {
    DashboardEvent::PlanStarted {
        plan_id: PLAN.into(),
        tasks_total: 2,
    }
}

fn plan_completed(success: bool) -> DashboardEvent {
    DashboardEvent::PlanCompleted {
        plan_id: PLAN.into(),
        success,
        outcome: None,
    }
}

/// Run `run_id` ended with `outcome`, `duration_ms` after roko accepted it.
fn run_completed(run_id: &str, outcome: &str, duration_ms: u64) -> DashboardEvent {
    DashboardEvent::RunCompleted {
        run_id: Some(run_id.into()),
        outcome: outcome.into(),
        duration_ms,
        cleanup_degraded: false,
        surviving_agent_ids: Vec::new(),
        surviving_agent_pids: Vec::new(),
        reason: None,
    }
}

/// `events` stamped as the hub publishes them, 250 ms apart from [`T0`].
fn published(events: Vec<DashboardEvent>) -> Vec<(u64, DashboardEvent)> {
    (0u64..)
        .zip(events)
        .map(|(i, event)| (T0 + 250 * i, event))
        .collect()
}

fn plan_check(step: u32, name: &str, command: &str, passed: bool) -> [DashboardEvent; 2] {
    [
        DashboardEvent::PlanCheckStarted {
            plan_id: PLAN.into(),
            stage: "in_place".into(),
            step,
            steps: 2,
            name: name.into(),
            command: command.into(),
            scope: "workspace".into(),
            packages: Vec::new(),
            source: "authored".into(),
        },
        DashboardEvent::PlanCheckFinished {
            plan_id: PLAN.into(),
            stage: "in_place".into(),
            step,
            steps: 2,
            name: name.into(),
            scope: "workspace".into(),
            packages: Vec::new(),
            passed,
            exit_code: Some(i32::from(!passed)),
            reason: None,
            stopped_by: None,
            elapsed_ms: 500,
        },
    ]
}

/// One Graph run of `greeting`, in the order its hub publishes it, each
/// event with the time it was published: T1 fails its check once and passes
/// on a second try, T2 passes at once, and the plan's two-step check passes.
fn run() -> Vec<(u64, DashboardEvent)> {
    let mut events = vec![
        plan_set(),
        plan_started(),
        task_started("T1", "Write the greeting module"),
        agent_spawned("T1", 1),
        call_cost("T1", 1, 0.25),
        agent_completed("T1", 1),
        gate("T1", "verify[0:test]", false, "test greets ... FAILED"),
        cost_row("T1", 1, 0.25),
        settled("T1", 1, "gate_failed", Some("verify:0/test"), 0.25),
        agent_spawned("T1", 2),
        call_cost("T1", 2, 0.5),
        agent_completed("T1", 2),
        gate("T1", "verify[0:test]", true, "test greets ... ok"),
        cost_row("T1", 2, 0.5),
        settled("T1", 2, "passed", None, 0.5),
        task_completed("T1", "passed"),
        task_started("T2", "Add the command-line entry point"),
        agent_spawned("T2", 1),
        call_cost("T2", 1, 0.125),
        agent_completed("T2", 1),
        gate("T2", "verify[0:build]", true, "Finished `dev` profile"),
        cost_row("T2", 1, 0.125),
        settled("T2", 1, "passed", None, 0.125),
        task_completed("T2", "passed"),
    ];
    events.extend(plan_check(
        1,
        "cargo build",
        "cargo build --workspace",
        true,
    ));
    events.extend(plan_check(2, "cargo test", "cargo test --workspace", true));
    events.push(plan_completed(true));
    // From roko accepting the run, 500 ms before T0, to this event.
    events.push(run_completed(
        "31e52490-4366-4ca8-9aa5-7e1e81b45fc1",
        "succeeded",
        7_750,
    ));
    published(events)
}

/// The run that stops and resumes in [`resumed_run`].
const RESUMED_RUN: &str = "5f0e8a43-9a1c-4f6b-8d2e-2b7c1a9e4d10";

/// Three runs of `greeting` on one long-lived hub, in the order it publishes
/// them, each event with the time it was published. Every SPENT part moves:
///
/// 1. The run's first process passes T1 and is cancelled while T2's first
///    try runs; that try never settles.
/// 2. A second process resumes the run. roko says what the first one spent
///    and how long it ran (`budget_carried`, the 3 750 ms its `run_completed`
///    said) between the plan set and the plan's start. T2's try
///    has a call its provider refused before the try failed over to another
///    model, and a helper call; it passes, and so does the plan.
/// 3. A fresh run, which carries nothing. T1 fails its check and the plan
///    fails; the operator runs the plan again before the run ends
///    (gap-c002bb), which starts it with no `plan_set_loaded` before it. The
///    record ends while T1's next try runs.
fn resumed_run() -> Vec<(u64, DashboardEvent)> {
    let carried = DashboardEvent::BudgetCarried {
        plan_id: PLAN.into(),
        carried_usd: 0.375,
        carried_ms: 3_750,
        settled_usd: 0.125,
        ceiling_usd: Some(3.0),
        detail: "Resumed with $0.3750 spent in 3s before the restart ($0.1250 of it by 1 attempt \
                 a stopped process left); $2.6250 of its $3.0000 budget is left"
            .into(),
    };
    published(vec![
        // 1. The run's first process, cancelled.
        plan_set(),
        plan_started(),
        task_started("T1", "Write the greeting module"),
        agent_spawned("T1", 1),
        call_cost("T1", 1, 0.25),
        agent_completed("T1", 1),
        gate("T1", "verify[0:test]", true, "test greets ... ok"),
        cost_row("T1", 1, 0.25),
        settled("T1", 1, "passed", None, 0.25),
        task_completed("T1", "passed"),
        task_started("T2", "Add the command-line entry point"),
        agent_spawned("T2", 1),
        call_cost("T2", 1, 0.125),
        run_completed(RESUMED_RUN, "cancelled", 3_750),
        // 2. The resume.
        plan_set(),
        carried,
        plan_started(),
        task_started("T2", "Add the command-line entry point"),
        agent_spawned("T2", 2),
        // Refused, and billed: the try's calls hold it, and its cost row
        // bills the plan as a side call.
        nth_call_cost("T2", 2, 1, 0.25, 0.25),
        side_call_row("T2", 2, FAILOVER_REFUSED_SIDE_CALL, 0.25),
        nth_call_cost("T2", 2, 2, 0.25, 0.5),
        side_call_row("T2", 2, "helper", 0.125),
        agent_completed("T2", 2),
        gate("T2", "verify[0:build]", true, "Finished `dev` profile"),
        // The try's own cost leaves out the refused call.
        cost_row("T2", 2, 0.25),
        settled("T2", 2, "passed", None, 0.25),
        task_completed("T2", "passed"),
        plan_completed(true),
        run_completed(RESUMED_RUN, "succeeded", 4_250),
        // 3. A fresh run, and the plan run again within it.
        plan_set(),
        plan_started(),
        task_started("T1", "Write the greeting module"),
        agent_spawned("T1", 1),
        call_cost("T1", 1, 0.125),
        agent_completed("T1", 1),
        gate("T1", "verify[0:test]", false, "test greets ... FAILED"),
        cost_row("T1", 1, 0.125),
        settled("T1", 1, "gate_failed", Some("verify:0/test"), 0.125),
        task_completed("T1", "gate_failed"),
        plan_completed(false),
        plan_started(),
        task_started("T1", "Write the greeting module"),
        agent_spawned("T1", 2),
        call_cost("T1", 2, 0.25),
    ])
}

/// Each event of `run` as `GET /api/events` frames it (routes/sse.rs
/// `event_frame`), one JSON line each.
fn frames(run: &[(u64, DashboardEvent)]) -> String {
    let mut frames = String::new();
    for (ts, event) in run {
        let mut frame = serde_json::to_value(event).expect("serialize an event");
        frame
            .as_object_mut()
            .expect("an event is a JSON object")
            .insert("ts_millis".into(), (*ts).into());
        frames.push_str(&sorted(frame).to_string());
        frames.push('\n');
    }
    frames
}

/// `value` with every object's keys sorted, so a file reads the same
/// whichever map order a build of serde_json keeps.
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

/// Compare `actual` with the golden file `name`, or rewrite the file when
/// [`UPDATE_ENV`] is set.
fn check_golden(name: &str, actual: &str, parse: fn(&str) -> Vec<Value>) {
    let path = wire_dir().join(name);
    if std::env::var_os(UPDATE_ENV).is_some() {
        std::fs::create_dir_all(wire_dir()).expect("create the portal's wire dir");
        std::fs::write(&path, actual).expect("write a golden file");
        return;
    }
    let golden = std::fs::read_to_string(&path).unwrap_or_else(|err| {
        panic!(
            "{}: {err}; write it with {UPDATE_ENV}=1 cargo test -p roko-core --test portal_wire",
            path.display()
        )
    });
    // Compared as JSON, not text: a map's key order is not part of the wire.
    assert!(
        parse(&golden) == parse(actual),
        "{} no longer matches what roko sends. If the change is deliberate, rewrite it with \
         {UPDATE_ENV}=1 cargo test -p roko-core --test portal_wire, then run the portal's tests \
         (npx vitest run src/test/wire.test.ts in apps/portal); the portal may need the change too.",
        path.display()
    );
}

fn json_lines(text: &str) -> Vec<Value> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("a JSON line"))
        .collect()
}

fn json_document(text: &str) -> Vec<Value> {
    vec![serde_json::from_str(text).expect("a JSON document")]
}

#[test]
fn the_portal_s_golden_run_matches_what_roko_sends() {
    let run = run();
    check_golden("run-events.jsonl", &frames(&run), json_lines);

    // The snapshot the hub folds from the same events at the same times.
    let mut snapshot = DashboardSnapshot::default();
    for (ts, event) in &run {
        snapshot.apply_with_ts(event, *ts);
    }
    let state = serde_json::to_value(&snapshot).expect("serialize the snapshot");
    let mut document = serde_json::to_string_pretty(&sorted(state)).expect("format the snapshot");
    document.push('\n');
    check_golden("dashboard-snapshot.json", &document, json_document);
}

/// bug-1b238f: the record of SPENT around a resume. After each event of
/// [`resumed_run`] it keeps what the hub's snapshot says: each plan's spend
/// parts, which a reloading client reads, and the run's SPENT
/// ([`DashboardSnapshot::run_spent_usd`]). The portal folds the same frames
/// and must read the same SPENT after every event, live and after a reload.
#[test]
#[allow(clippy::float_cmp)] // the figures are binary fractions, so their sums are exact
fn the_portal_s_golden_resume_matches_what_roko_counts() {
    let run = resumed_run();
    check_golden("resume-events.jsonl", &frames(&run), json_lines);

    let mut snapshot = DashboardSnapshot::default();
    let mut lines = String::new();
    let mut spent = Vec::new();
    for (ts, event) in &run {
        snapshot.apply_with_ts(event, *ts);
        let state = serde_json::to_value(&snapshot).expect("serialize the snapshot");
        let line = serde_json::json!({
            "plans": state["plans"],
            "run_spent_usd": snapshot.run_spent_usd(),
        });
        lines.push_str(&sorted(line).to_string());
        lines.push('\n');
        spent.push(snapshot.run_spent_usd());
    }

    // What the record says, in the readings' own terms.
    let after = |n: usize| spent[n - 1];
    // The stopped process: T1's settled try and T2's try it never settled.
    assert_eq!(after(14), 0.375, "{spent:?}");
    // The resume counts what the stopped process spent from roko's word on
    // it, before the plan starts again.
    assert_eq!(after(15), 0.0, "{spent:?}");
    assert_eq!(after(16), 0.375, "{spent:?}");
    // The refused call counts once, the helper call too: carried $0.375,
    // refused $0.25, helper $0.125 and the try's own $0.25.
    assert_eq!(after(23), 1.0, "{spent:?}");
    assert_eq!(after(30), 1.0, "{spent:?}");
    // A fresh run carries nothing.
    assert_eq!(after(31), 0.0, "{spent:?}");
    assert_eq!(after(32), 0.0, "{spent:?}");
    // Run again within the run, the plan keeps counting the run's spend: T1's
    // failed try and its next try's call so far.
    assert_eq!(after(42), 0.125, "{spent:?}");
    assert_eq!(after(45), 0.375, "{spent:?}");
    assert_eq!(spent.len(), 45);

    check_golden("resume-spent.jsonl", &lines, json_lines);
}
