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
//! It scripts a second record of a plan's next runs, around which SPENT's
//! parts move (design system §4.8): a run that stops and resumes, a fresh run
//! after it, and that run's plan run again before it ends.
//!
//! - `resume-events.jsonl`: its events, framed as above;
//! - `resume-states.jsonl`: one line per event, what a reloading portal reads
//!   of the hub's snapshot after it, as for the stops below (its plans, with
//!   their spend parts, `cost_usd`, `carried_usd` and `live_tries`, and the
//!   run time their earlier parts carried, `carried_ms`, which TIME adds; its
//!   plan set, tasks and agents, and how the run ended), with its
//!   [`DashboardSnapshot::run_spent_usd`], the SPENT that roko serve, the TUI
//!   and Hermes read.
//!
//! A third record holds the ways a run ends other than by passing: a stop,
//! a cleanup that left an agent running, a failed task blocking another, a
//! roko process dying mid-task, and a plan's start published twice.
//!
//! - `stops-events.jsonl`: its events, framed as above;
//! - `stops-states.jsonl`: one line per event, what a reloading portal reads
//!   of the hub's snapshot after it (`fromSnapshot`): its plans, plan set,
//!   tasks and agents, and how the run ended.
//!
//! And `task-outcomes.json` holds how the hub classes each task outcome roko
//! sends ([`classify_task_outcome`]) and what a plan counts once a task ends
//! with it, which the portal's own classification must match.
//!
//! The tests fail when the shapes or the figures no longer match those
//! files. The portal's `src/test/wire.test.ts` folds the same files and
//! checks the run card's readings, live and after a reload, its SPENT
//! against the hub's after every event of the resume, live and from a reload
//! at any event, and its whole picture of the resume and of the stops (each
//! task's status, each plan's phase, counts, times, plan check and SPENT,
//! each agent's activity, the run's end) against the hub's after every
//! event, so both sides read one record. After a deliberate
//! change to these shapes or to the hub's fold, rewrite the files with
//! `ROKO_UPDATE_PORTAL_WIRE=1 cargo test -p roko-core --test portal_wire`,
//! then run the portal's tests (`npx vitest run src/test/wire.test.ts` in
//! `apps/portal`).

use std::path::PathBuf;

use roko_core::dashboard_snapshot::{
    AttemptSettlement, DashboardEvent, DashboardSnapshot, FAILOVER_REFUSED_SIDE_CALL,
    PLAN_PHASE_INTERRUPTED, PlanSetEntry, TASK_OUTCOME_ACCEPTED_WITH_FAILURES,
    TASK_OUTCOME_ALREADY_SATISFIED, TASK_OUTCOME_BLOCKED, TASK_OUTCOME_CANCELLED,
    TASK_OUTCOME_INTERRUPTED, TASK_OUTCOME_PASSED, TASK_OUTCOME_PASSED_WITH_PREEXISTING_FAILURES,
    TASK_OUTCOME_UNVERIFIED, classify_task_outcome, side_call_usd_metric,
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

fn task_started(plan: &str, task: &str, title: &str) -> DashboardEvent {
    DashboardEvent::TaskStarted {
        plan_id: plan.into(),
        task_id: task.into(),
        title: title.into(),
        phase: "implement".into(),
    }
}

/// The agent that works `plan`'s `task`, named `<plan>/<task>`.
fn agent_id(plan: &str, task: &str) -> String {
    format!("{plan}/{task}")
}

fn agent_spawned(plan: &str, task: &str, attempt: u32) -> DashboardEvent {
    DashboardEvent::AgentSpawned {
        agent_id: agent_id(plan, task),
        plan_id: plan.into(),
        task_id: task.into(),
        attempt,
        role: "implementer".into(),
        model: "glm-4.7".into(),
        provider: "fake-model".into(),
    }
}

fn agent_completed(plan: &str, task: &str, attempt: u32) -> DashboardEvent {
    DashboardEvent::AgentCompleted {
        agent_id: agent_id(plan, task),
        plan_id: plan.into(),
        task_id: task.into(),
        attempt,
    }
}

/// A try's one model call; its cost is a binary fraction, so sums are exact.
fn call_cost(plan: &str, task: &str, attempt: u32, usd: f64) -> DashboardEvent {
    nth_call_cost(plan, task, attempt, 1, usd, usd)
}

/// A try's model call `call`, costing `usd`, after which the try's calls have
/// cost `so_far`.
fn nth_call_cost(
    plan: &str,
    task: &str,
    attempt: u32,
    call: u32,
    usd: f64,
    so_far: f64,
) -> DashboardEvent {
    DashboardEvent::CallCost {
        plan_id: plan.into(),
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

fn gate(plan: &str, task: &str, name: &str, passed: bool, output: &str) -> DashboardEvent {
    DashboardEvent::GateResult {
        plan_id: plan.into(),
        task_id: task.into(),
        gate: name.into(),
        passed,
        output_text: Some(output.into()),
    }
}

fn cost_row(plan: &str, task: &str, attempt: u32, usd: f64) -> DashboardEvent {
    DashboardEvent::EfficiencyEvent {
        plan_id: plan.into(),
        task_id: task.into(),
        attempt: Some(attempt),
        metric: "cost_usd".into(),
        value: usd,
    }
}

/// The cost row of a side call with `role` that a try made (bug-11e54b),
/// naming the try (gap-1430ea).
fn side_call_row(plan: &str, task: &str, attempt: u32, role: &str, usd: f64) -> DashboardEvent {
    DashboardEvent::EfficiencyEvent {
        plan_id: plan.into(),
        task_id: task.into(),
        attempt: Some(attempt),
        metric: side_call_usd_metric(role),
        value: usd,
    }
}

fn settled(
    plan: &str,
    task: &str,
    attempt: u32,
    verdict: &str,
    failed: Option<&str>,
    usd: f64,
) -> DashboardEvent {
    DashboardEvent::AttemptSettled {
        plan_id: plan.into(),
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

fn task_completed(plan: &str, task: &str, outcome: &str) -> DashboardEvent {
    DashboardEvent::TaskCompleted {
        plan_id: plan.into(),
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

fn plan_started(plan: &str, tasks_total: usize) -> DashboardEvent {
    DashboardEvent::PlanStarted {
        plan_id: plan.into(),
        tasks_total,
    }
}

/// `plan` ended, as a publisher that knows only whether it succeeded says.
fn plan_completed(plan: &str, success: bool) -> DashboardEvent {
    DashboardEvent::PlanCompleted {
        plan_id: plan.into(),
        success,
        outcome: None,
    }
}

/// `plan` ended with `outcome`, in its run's own words, as the Graph runner
/// says (bug-8f1297): only `succeeded` is a success.
fn plan_ended(plan: &str, outcome: &str) -> DashboardEvent {
    DashboardEvent::PlanCompleted {
        plan_id: plan.into(),
        success: outcome == "succeeded",
        outcome: Some(outcome.into()),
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

fn plan_check(
    plan: &str,
    step: u32,
    name: &str,
    command: &str,
    passed: bool,
) -> [DashboardEvent; 2] {
    [
        DashboardEvent::PlanCheckStarted {
            plan_id: plan.into(),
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
            plan_id: plan.into(),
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
        plan_started(PLAN, 2),
        task_started(PLAN, "T1", "Write the greeting module"),
        agent_spawned(PLAN, "T1", 1),
        call_cost(PLAN, "T1", 1, 0.25),
        agent_completed(PLAN, "T1", 1),
        gate(
            PLAN,
            "T1",
            "verify[0:test]",
            false,
            "test greets ... FAILED",
        ),
        cost_row(PLAN, "T1", 1, 0.25),
        settled(PLAN, "T1", 1, "gate_failed", Some("verify:0/test"), 0.25),
        agent_spawned(PLAN, "T1", 2),
        call_cost(PLAN, "T1", 2, 0.5),
        agent_completed(PLAN, "T1", 2),
        gate(PLAN, "T1", "verify[0:test]", true, "test greets ... ok"),
        cost_row(PLAN, "T1", 2, 0.5),
        settled(PLAN, "T1", 2, "passed", None, 0.5),
        task_completed(PLAN, "T1", "passed"),
        task_started(PLAN, "T2", "Add the command-line entry point"),
        agent_spawned(PLAN, "T2", 1),
        call_cost(PLAN, "T2", 1, 0.125),
        agent_completed(PLAN, "T2", 1),
        gate(
            PLAN,
            "T2",
            "verify[0:build]",
            true,
            "Finished `dev` profile",
        ),
        cost_row(PLAN, "T2", 1, 0.125),
        settled(PLAN, "T2", 1, "passed", None, 0.125),
        task_completed(PLAN, "T2", "passed"),
    ];
    events.extend(plan_check(
        PLAN,
        1,
        "cargo build",
        "cargo build --workspace",
        true,
    ));
    events.extend(plan_check(
        PLAN,
        2,
        "cargo test",
        "cargo test --workspace",
        true,
    ));
    events.push(plan_completed(PLAN, true));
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
///    said) between the plan set and the plan's start, and as the plan
///    starts it replays the verdict of T1, which the resume keeps
///    (bug-12b511). T2's try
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
        plan_started(PLAN, 2),
        task_started(PLAN, "T1", "Write the greeting module"),
        agent_spawned(PLAN, "T1", 1),
        call_cost(PLAN, "T1", 1, 0.25),
        agent_completed(PLAN, "T1", 1),
        gate(PLAN, "T1", "verify[0:test]", true, "test greets ... ok"),
        cost_row(PLAN, "T1", 1, 0.25),
        settled(PLAN, "T1", 1, "passed", None, 0.25),
        task_completed(PLAN, "T1", "passed"),
        task_started(PLAN, "T2", "Add the command-line entry point"),
        agent_spawned(PLAN, "T2", 1),
        call_cost(PLAN, "T2", 1, 0.125),
        run_completed(RESUMED_RUN, "cancelled", 3_750),
        // 2. The resume.
        plan_set(),
        carried,
        plan_started(PLAN, 2),
        task_completed(PLAN, "T1", "passed"),
        task_started(PLAN, "T2", "Add the command-line entry point"),
        agent_spawned(PLAN, "T2", 2),
        // Refused, and billed: the try's calls hold it, and its cost row
        // bills the plan as a side call.
        nth_call_cost(PLAN, "T2", 2, 1, 0.25, 0.25),
        side_call_row(PLAN, "T2", 2, FAILOVER_REFUSED_SIDE_CALL, 0.25),
        nth_call_cost(PLAN, "T2", 2, 2, 0.25, 0.5),
        side_call_row(PLAN, "T2", 2, "helper", 0.125),
        agent_completed(PLAN, "T2", 2),
        gate(
            PLAN,
            "T2",
            "verify[0:build]",
            true,
            "Finished `dev` profile",
        ),
        // The try's own cost leaves out the refused call.
        cost_row(PLAN, "T2", 2, 0.25),
        settled(PLAN, "T2", 2, "passed", None, 0.25),
        task_completed(PLAN, "T2", "passed"),
        plan_completed(PLAN, true),
        run_completed(RESUMED_RUN, "succeeded", 4_250),
        // 3. A fresh run, and the plan run again within it.
        plan_set(),
        plan_started(PLAN, 2),
        task_started(PLAN, "T1", "Write the greeting module"),
        agent_spawned(PLAN, "T1", 1),
        call_cost(PLAN, "T1", 1, 0.125),
        agent_completed(PLAN, "T1", 1),
        gate(
            PLAN,
            "T1",
            "verify[0:test]",
            false,
            "test greets ... FAILED",
        ),
        cost_row(PLAN, "T1", 1, 0.125),
        settled(PLAN, "T1", 1, "gate_failed", Some("verify:0/test"), 0.125),
        task_completed(PLAN, "T1", "gate_failed"),
        plan_completed(PLAN, false),
        plan_started(PLAN, 2),
        task_started(PLAN, "T1", "Write the greeting module"),
        agent_spawned(PLAN, "T1", 2),
        call_cost(PLAN, "T1", 2, 0.25),
    ])
}

/// The plan [`cancelled_run`] stops, which waits on `greeting`.
const FAREWELL: &str = "farewell";
/// The plan whose roko process dies in [`interrupted_run`].
const PARTING: &str = "parting";

/// Two runs on one long-lived hub, in the order it publishes them, each
/// event with the time it was published, and neither ending by passing:
/// [`cancelled_run`], then [`interrupted_run`]. Neither runs a plan the other
/// ran: a plan's next run is [`resumed_run`]'s.
fn stopped_runs() -> Vec<(u64, DashboardEvent)> {
    let mut events = cancelled_run();
    events.extend(interrupted_run());
    published(events)
}

/// `greeting`, then `farewell`, which waits on it. greeting's one task
/// passes; between the two steps of its plan check roko publishes its start
/// again, which a running plan ignores: its clock and the step that ended
/// stay. While farewell's two tasks run the operator stops the run: each
/// task the stop cut off ends `cancelled`, neither done nor failed
/// (bug-1d09e8), and so does the plan (bug-8f1297). The run's cleanup cannot
/// stop F2's agent process, so the run ends with its cleanup degraded and
/// that agent still running.
fn cancelled_run() -> Vec<DashboardEvent> {
    let mut events = vec![
        DashboardEvent::PlanSetLoaded {
            plans: vec![
                PlanSetEntry {
                    plan_id: PLAN.into(),
                    title: "Say hello from the command line".into(),
                    tasks_total: 1,
                    ..PlanSetEntry::default()
                },
                PlanSetEntry {
                    plan_id: FAREWELL.into(),
                    title: "Say goodbye on the way out".into(),
                    tasks_total: 2,
                    wave: 1,
                    depends_on: vec![PLAN.into()],
                    ..PlanSetEntry::default()
                },
            ],
        },
        plan_started(PLAN, 1),
        task_started(PLAN, "T1", "Write the greeting module"),
        agent_spawned(PLAN, "T1", 1),
        call_cost(PLAN, "T1", 1, 0.25),
        agent_completed(PLAN, "T1", 1),
        gate(PLAN, "T1", "verify[0:test]", true, "test greets ... ok"),
        cost_row(PLAN, "T1", 1, 0.25),
        settled(PLAN, "T1", 1, "passed", None, 0.25),
        task_completed(PLAN, "T1", TASK_OUTCOME_PASSED),
    ];
    events.extend(plan_check(
        PLAN,
        1,
        "cargo build",
        "cargo build --workspace",
        true,
    ));
    // The same start again: a duplicate publication.
    events.push(plan_started(PLAN, 1));
    events.extend(plan_check(
        PLAN,
        2,
        "cargo test",
        "cargo test --workspace",
        true,
    ));
    events.extend([
        plan_ended(PLAN, "succeeded"),
        plan_started(FAREWELL, 2),
        task_started(FAREWELL, "F1", "Write the farewell module"),
        agent_spawned(FAREWELL, "F1", 1),
        task_started(FAREWELL, "F2", "Print it on exit"),
        agent_spawned(FAREWELL, "F2", 1),
        call_cost(FAREWELL, "F2", 1, 0.125),
        // The stop: each task it cut off, then the plan, then the run.
        task_completed(FAREWELL, "F1", TASK_OUTCOME_CANCELLED),
        task_completed(FAREWELL, "F2", TASK_OUTCOME_CANCELLED),
        plan_ended(FAREWELL, "cancelled"),
        DashboardEvent::RunCompleted {
            run_id: Some("8c2d6f1e-3b7a-4e95-a0d4-6f1c2e9b7a35".into()),
            outcome: "cancelled".into(),
            duration_ms: 6_250,
            cleanup_degraded: true,
            surviving_agent_ids: vec![agent_id(FAREWELL, "F2")],
            surviving_agent_pids: vec![48_213],
            reason: None,
        },
    ]);
    events
}

/// `parting`: P1 fails its check, so P2, which waits on it, will not run:
/// the status poll reports it skipped, then roko says P1 blocked it
/// (gap-f59fe9). While P3 runs, the run's roko process dies, and roko serve
/// ends the run `interrupted` (bug-a4b5bd), saying why in its words
/// (`INTERRUPTED_REASON` in roko-serve's `interrupted_runs.rs`): P3 ends with
/// it, counted failed (bug-60ccba), and no agent runs any more, F2's from
/// [`cancelled_run`] included.
fn interrupted_run() -> Vec<DashboardEvent> {
    vec![
        DashboardEvent::PlanSetLoaded {
            plans: vec![PlanSetEntry {
                plan_id: PARTING.into(),
                title: "Part ways cleanly".into(),
                tasks_total: 3,
                ..PlanSetEntry::default()
            }],
        },
        plan_started(PARTING, 3),
        task_started(PARTING, "P1", "Close the open files"),
        agent_spawned(PARTING, "P1", 1),
        task_started(PARTING, "P3", "Flush the log"),
        agent_spawned(PARTING, "P3", 1),
        call_cost(PARTING, "P3", 1, 0.125),
        agent_completed(PARTING, "P1", 1),
        gate(
            PARTING,
            "P1",
            "verify[0:test]",
            false,
            "test closes ... FAILED",
        ),
        task_completed(PARTING, "P1", "failed"),
        task_completed(PARTING, "P2", "skipped"),
        DashboardEvent::TaskBlocked {
            plan_id: PARTING.into(),
            task_id: "P2".into(),
            title: "Remove the lock file".into(),
            blocked_by: Some("P1".into()),
            reason: "blocked by failed task 'P1'".into(),
        },
        DashboardEvent::RunCompleted {
            run_id: Some("b41e9a07-5c2f-4d8b-9e63-0a7f5d2c8e14".into()),
            outcome: PLAN_PHASE_INTERRUPTED.into(),
            duration_ms: 3_000,
            cleanup_degraded: false,
            surviving_agent_ids: Vec::new(),
            surviving_agent_pids: Vec::new(),
            reason: Some("roko stopped while this run was going (machine restart or crash)".into()),
        },
    ]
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

/// The parts of `snapshot` that a reloading portal builds its picture of the
/// run from (`fromSnapshot` in its `src/lib/runState/snapshot.ts`), as roko
/// serves them: the plans, the plan set, the tasks and agents, and how the
/// run ended. The checks, output and errors it also reads are left out: the
/// portal's parity check compares none of them.
fn reload_state(snapshot: &DashboardSnapshot) -> Value {
    let state = serde_json::to_value(snapshot).expect("serialize the snapshot");
    let read = [
        "plans",
        "plan_set",
        "tasks",
        "agents",
        "run_duration_ms",
        "run_outcome",
    ];
    sorted(Value::Object(
        read.into_iter()
            .map(|key| (key.to_owned(), state[key].clone()))
            .collect(),
    ))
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

/// bug-1b238f, bug-12b511: the record of a plan's next runs. After each event
/// of [`resumed_run`] it keeps what a reloading portal reads of the hub's
/// snapshot ([`reload_state`]), and the run's SPENT
/// ([`DashboardSnapshot::run_spent_usd`]). The portal folds the same frames
/// and must read, after every event, what it reads from that snapshot, its
/// plan's counts and tasks included, and the same SPENT, live and after a
/// reload.
#[test]
#[allow(clippy::float_cmp)] // the figures are binary fractions, so their sums are exact
fn the_portal_s_golden_resume_matches_what_roko_counts() {
    let run = resumed_run();
    check_golden("resume-events.jsonl", &frames(&run), json_lines);

    let mut snapshot = DashboardSnapshot::default();
    let mut lines = String::new();
    let mut hub = Vec::new();
    for (ts, event) in &run {
        snapshot.apply_with_ts(event, *ts);
        let mut line = reload_state(&snapshot);
        line["run_spent_usd"] = snapshot.run_spent_usd().into();
        lines.push_str(&sorted(line).to_string());
        lines.push('\n');
        hub.push(snapshot.clone());
    }

    // What the record says, in the readings' own terms.
    let after = |n: usize| &hub[n - 1];
    let spent = |n: usize| after(n).run_spent_usd();
    let plan = |n: usize| &after(n).plans[PLAN];
    let tasks = |n: usize| {
        let mut tasks: Vec<(&str, Option<&str>)> = after(n)
            .tasks
            .values()
            .map(|task| (task.task_id.as_str(), task.outcome.as_deref()))
            .collect();
        tasks.sort_unstable();
        tasks
    };
    // The stopped process: T1's settled try and T2's try it never settled.
    assert_eq!(spent(14), 0.375);
    // The resume counts what the stopped process spent from roko's word on
    // it, before the plan starts again.
    assert_eq!(spent(15), 0.0);
    assert_eq!(spent(16), 0.375);
    // It keeps T1, which passed, counted, and drops T2, which the stop cut
    // off; roko's replay of T1's verdict counts nothing more.
    assert_eq!(tasks(15), [("T1", Some(TASK_OUTCOME_PASSED))]);
    assert_eq!((plan(18).tasks_done, plan(18).tasks_passed), (1, 1));
    // The refused call counts once, the helper call too: carried $0.375,
    // refused $0.25, helper $0.125 and the try's own $0.25.
    assert_eq!(spent(24), 1.0);
    assert_eq!(spent(31), 1.0);
    assert_eq!((plan(31).tasks_done, plan(31).tasks_total), (2, 2));
    // A fresh run carries nothing, and keeps none of the tasks.
    assert_eq!(spent(32), 0.0);
    assert_eq!(spent(33), 0.0);
    assert!(tasks(32).is_empty());
    // Run again within the run, the plan keeps counting the run's spend: T1's
    // failed try and its next try's call so far. Its failed task goes, so it
    // counts once, when it ends again.
    assert_eq!(spent(43), 0.125);
    assert_eq!(plan(42).tasks_failed, 1);
    assert_eq!(plan(43).tasks_failed, 0);
    assert_eq!(spent(46), 0.375);
    assert_eq!(tasks(46), [("T1", None)]);
    assert_eq!(hub.len(), 46);

    check_golden("resume-states.jsonl", &lines, json_lines);
}

/// gap-08decf: the record of runs that end other than by passing. After each
/// event of [`stopped_runs`] it keeps what a reloading portal reads of the
/// hub's snapshot. The portal folds the same frames and must read, after
/// every event, what it reads from that snapshot: each task's status, each
/// plan's phase, counts, times, plan check and SPENT, each agent's activity.
#[test]
#[allow(clippy::float_cmp)] // the figures are binary fractions, so their sums are exact
fn the_portal_s_golden_stops_match_what_roko_folds() {
    let run = stopped_runs();
    check_golden("stops-events.jsonl", &frames(&run), json_lines);

    let mut snapshot = DashboardSnapshot::default();
    let mut lines = String::new();
    let mut hub = Vec::new();
    for (ts, event) in &run {
        snapshot.apply_with_ts(event, *ts);
        lines.push_str(&reload_state(&snapshot).to_string());
        lines.push('\n');
        hub.push(snapshot.clone());
    }

    // What the record says, in the hub's own terms.
    let after = |n: usize| &hub[n - 1];
    let started_at = run[1].0;
    // The start published again leaves the running plan its clock and the
    // plan check's step that ended.
    let greeting = &after(13).plans[PLAN];
    assert_eq!(greeting.started_at_ms, Some(started_at));
    assert_eq!(greeting.plan_checks.len(), 1);
    assert_eq!(after(15).plans[PLAN].plan_checks.len(), 2);
    // A task the stop cut off reads cancelled, counted neither done nor
    // failed; its try's calls stay in SPENT.
    let farewell = &after(25).plans[FAREWELL];
    assert_eq!(
        (
            farewell.phase.as_str(),
            farewell.tasks_done,
            farewell.tasks_failed
        ),
        ("cancelled", 0, 0)
    );
    assert_eq!(
        after(25).tasks["farewell/F1"].outcome.as_deref(),
        Some(TASK_OUTCOME_CANCELLED)
    );
    assert_eq!(farewell.spent_usd(), 0.125);
    // The degraded cleanup left F2's agent running, and only it.
    let active = |n: usize| {
        let mut ids: Vec<&str> = after(n)
            .agents
            .values()
            .filter(|agent| agent.active)
            .map(|agent| agent.agent_id.as_str())
            .collect();
        ids.sort_unstable();
        ids
    };
    assert_eq!(active(26), ["farewell/F2"]);
    // The status poll's skip counts until roko says P1 blocked P2.
    assert_eq!(after(37).plans[PARTING].tasks_done, 1);
    assert_eq!(after(38).plans[PARTING].tasks_done, 0);
    // The run's end interrupts P3, counted failed with P1, and ends every
    // agent: this cleanup did not degrade.
    let parting = &after(39).plans[PARTING];
    assert_eq!(
        (
            parting.phase.as_str(),
            parting.tasks_done,
            parting.tasks_failed
        ),
        (PLAN_PHASE_INTERRUPTED, 0, 2)
    );
    assert_eq!(
        after(39).tasks["parting/P3"].outcome.as_deref(),
        Some(TASK_OUTCOME_INTERRUPTED)
    );
    assert!(active(39).is_empty());
    assert_eq!(hub.len(), 39);

    check_golden("stops-states.jsonl", &lines, json_lines);
}

/// Each task outcome roko sends, and the other words the hub's
/// classification knows, in its branch order.
const OUTCOMES: [&str; 20] = [
    TASK_OUTCOME_ACCEPTED_WITH_FAILURES,
    TASK_OUTCOME_ALREADY_SATISFIED,
    TASK_OUTCOME_BLOCKED,
    "skipped",
    "condition-skipped",
    "unknown",
    TASK_OUTCOME_PASSED,
    TASK_OUTCOME_PASSED_WITH_PREEXISTING_FAILURES,
    "succeeded",
    "success",
    TASK_OUTCOME_CANCELLED,
    "canceled",
    "Cancelled",
    "failed",
    "gate_failed",
    "error",
    "halted",
    TASK_OUTCOME_INTERRUPTED,
    TASK_OUTCOME_UNVERIFIED,
    "completed",
];

/// gap-08decf: how the hub classes each task outcome
/// ([`classify_task_outcome`]) and what a plan counts once one task ends
/// with it. The portal classes outcomes in its own code
/// (`classifyOutcome`), which must agree.
#[test]
fn the_portal_s_outcome_classes_match_roko_s() {
    let mut rows = Vec::new();
    for outcome in OUTCOMES {
        let mut snapshot = DashboardSnapshot::default();
        for event in [
            plan_started(PLAN, 1),
            task_started(PLAN, "T1", "Write the greeting module"),
            task_completed(PLAN, "T1", outcome),
        ] {
            snapshot.apply_with_ts(&event, T0);
        }
        let plan = &snapshot.plans[PLAN];
        rows.push(serde_json::json!({
            "outcome": outcome,
            "class": format!("{:?}", classify_task_outcome(outcome)),
            "tasks_done": plan.tasks_done,
            "tasks_failed": plan.tasks_failed,
            "tasks_accepted_with_failures": plan.tasks_accepted_with_failures,
            "tasks_unverified": plan.tasks_unverified,
        }));
    }
    let mut document =
        serde_json::to_string_pretty(&sorted(Value::Array(rows))).expect("format the table");
    document.push('\n');
    check_golden("task-outcomes.json", &document, json_document);
}
