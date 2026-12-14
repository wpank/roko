//! The portal's golden run, written from roko's own types.
//!
//! The portal (`apps/portal`) types roko serve's wire shapes by hand
//! (`src/api/contracts.ts`) and folds the dashboard event stream in its own
//! TypeScript (`src/lib/runState.ts`), so a change to a [`DashboardEvent`] or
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
//! The test fails when the shapes no longer match those files. The portal's
//! `src/test/wire.test.ts` folds the same files and checks the run card's
//! readings, live and after a reload, so both sides read one record. After a
//! deliberate change to these shapes, rewrite the files with
//! `ROKO_UPDATE_PORTAL_WIRE=1 cargo test -p roko-core --test portal_wire`,
//! then run the portal's tests (`npx vitest run src/test/wire.test.ts` in
//! `apps/portal`).

use std::path::PathBuf;

use roko_core::dashboard_snapshot::{
    AttemptSettlement, DashboardEvent, DashboardSnapshot, PlanSetEntry,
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
    DashboardEvent::CallCost {
        plan_id: PLAN.into(),
        task_id: task.into(),
        attempt,
        call: 1,
        model: "glm-4.7".into(),
        input_tokens: 1_200,
        output_tokens: 300,
        cache_read_tokens: 0,
        cost_usd: Some(usd),
        attempt_cost_usd: usd,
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

fn task_completed(task: &str) -> DashboardEvent {
    DashboardEvent::TaskCompleted {
        plan_id: PLAN.into(),
        task_id: task.into(),
        outcome: "passed".into(),
    }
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
        DashboardEvent::PlanSetLoaded {
            plans: vec![PlanSetEntry {
                plan_id: PLAN.into(),
                title: "Say hello from the command line".into(),
                tasks_total: 2,
                ..PlanSetEntry::default()
            }],
        },
        DashboardEvent::PlanStarted {
            plan_id: PLAN.into(),
            tasks_total: 2,
        },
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
        task_completed("T1"),
        task_started("T2", "Add the command-line entry point"),
        agent_spawned("T2", 1),
        call_cost("T2", 1, 0.125),
        agent_completed("T2", 1),
        gate("T2", "verify[0:build]", true, "Finished `dev` profile"),
        cost_row("T2", 1, 0.125),
        settled("T2", 1, "passed", None, 0.125),
        task_completed("T2"),
    ];
    events.extend(plan_check(
        1,
        "cargo build",
        "cargo build --workspace",
        true,
    ));
    events.extend(plan_check(2, "cargo test", "cargo test --workspace", true));
    events.push(DashboardEvent::PlanCompleted {
        plan_id: PLAN.into(),
        success: true,
    });
    events.push(DashboardEvent::RunCompleted {
        run_id: Some("31e52490-4366-4ca8-9aa5-7e1e81b45fc1".into()),
        outcome: "succeeded".into(),
        // From roko accepting the run, 500 ms before T0, to this event.
        duration_ms: 7_750,
        cleanup_degraded: false,
        surviving_agent_ids: Vec::new(),
        surviving_agent_pids: Vec::new(),
    });
    // The hub stamps each event as it publishes it: here 250 ms apart.
    (0u64..)
        .zip(events)
        .map(|(i, event)| (T0 + 250 * i, event))
        .collect()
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

    // Each event as `GET /api/events` frames it (routes/sse.rs `event_frame`).
    let mut frames = String::new();
    for (ts, event) in &run {
        let mut frame = serde_json::to_value(event).expect("serialize an event");
        frame
            .as_object_mut()
            .expect("an event is a JSON object")
            .insert("ts_millis".into(), (*ts).into());
        frames.push_str(&sorted(frame).to_string());
        frames.push('\n');
    }
    check_golden("run-events.jsonl", &frames, json_lines);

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
