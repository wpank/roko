//! Materialized dashboard state driven by events.
//!
//! [`DashboardSnapshot`] is the single source of truth for all dashboard
//! consumers (TUI, WebSocket, SSE, REST). It is updated atomically via
//! [`apply`] when the `StateHub` (in `roko-cli`) receives events.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

/// Semantic category for an item requiring human attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InboxCategory {
    GateVerdict,
    AgentQuestion,
    BudgetAlert,
    TaskCompletion,
    StructuralChange,
    SecurityEvent,
    KnowledgeEvent,
    SystemEvent,
}

/// Human-attention priority used by every Inbox rendering target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UrgencyLevel {
    Notify,
    Question,
    Review,
}

/// Default routing policy for an Inbox category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InboxRouting {
    pub urgency: UrgencyLevel,
    pub transport_strip: bool,
    pub badge: bool,
    pub full_panel: bool,
}

/// Return the stable default urgency and visibility policy for a category.
#[must_use]
pub const fn inbox_routing(category: InboxCategory) -> InboxRouting {
    let urgency = match category {
        InboxCategory::GateVerdict
        | InboxCategory::StructuralChange
        | InboxCategory::SecurityEvent => UrgencyLevel::Review,
        InboxCategory::AgentQuestion | InboxCategory::BudgetAlert => UrgencyLevel::Question,
        InboxCategory::TaskCompletion
        | InboxCategory::KnowledgeEvent
        | InboxCategory::SystemEvent => UrgencyLevel::Notify,
    };
    InboxRouting {
        urgency,
        transport_strip: !matches!(urgency, UrgencyLevel::Notify),
        badge: true,
        full_panel: true,
    }
}

// ---------------------------------------------------------------------------
// Event type — the only thing DashboardSnapshot knows how to ingest
// ---------------------------------------------------------------------------

/// Events that mutate the dashboard snapshot.
///
/// These map 1:1 to the interesting subset of `ServerEvent` variants from
/// `roko-serve`. The conversion happens at the call-site so that `roko-core`
/// stays free of server dependencies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DashboardEvent {
    /// A plan execution started.
    PlanStarted {
        plan_id: String,
        /// Total number of tasks in the plan (0 if unknown at start).
        #[serde(default)]
        tasks_total: usize,
    },
    /// A plan execution completed.
    PlanCompleted { plan_id: String, success: bool },
    /// A runner selected its complete plan set, listed in execution order.
    ///
    /// Published once per invocation before any plan starts, so dashboards
    /// know every plan (pending ones included) and the whole-set task total
    /// up front, and keep one run clock across plan boundaries.
    PlanSetLoaded { plans: Vec<PlanSetEntry> },
    /// The owning runner reached a terminal outcome.  This is separate from
    /// per-plan completion so cancellation and hard deadlines can converge all
    /// live dashboard projections in one idempotent event.
    RunCompleted {
        /// The run that ended, when the publisher knows it (gap-6f0eca), so a
        /// client can match the end to the run it started.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        outcome: String,
        duration_ms: u64,
        #[serde(default)]
        cleanup_degraded: bool,
        #[serde(default)]
        surviving_agent_ids: Vec<String>,
        #[serde(default)]
        surviving_agent_pids: Vec<u32>,
    },
    /// A task started executing.
    TaskStarted {
        plan_id: String,
        task_id: String,
        #[serde(default)]
        title: String,
        phase: String,
    },
    /// A task completed.
    TaskCompleted {
        plan_id: String,
        task_id: String,
        outcome: String,
    },
    /// A task will not run: a task it depends on failed (`blocked_by` names
    /// it), or it did not start for `reason` (gap-f59fe9). It counts as
    /// neither done nor failed.
    TaskBlocked {
        plan_id: String,
        task_id: String,
        #[serde(default)]
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocked_by: Option<String>,
        #[serde(default)]
        reason: String,
    },
    /// A task changed phase.
    TaskPhaseChanged {
        plan_id: String,
        task_id: String,
        old_phase: String,
        new_phase: String,
    },
    /// An agent was spawned. Every attempt at a task keeps the task's agent
    /// id; `attempt` tells the attempts apart (bug-369c21).
    AgentSpawned {
        agent_id: String,
        /// Plan this agent is working on.
        #[serde(default)]
        plan_id: String,
        /// Task this agent is working on.
        #[serde(default)]
        task_id: String,
        /// Dispatch attempt number (1-based): the attempt key's ordinal of a
        /// Graph task's attempt. 0 from an emitter that does not number
        /// attempts.
        #[serde(default)]
        attempt: u32,
        role: String,
        #[serde(default)]
        model: String,
        /// Provider label (e.g. `"claude-cli"`, `"codex-cli"`); empty when the
        /// emitter does not know it.
        #[serde(default)]
        provider: String,
    },
    /// The router picked the model for a Graph attempt (gap-2a3298): the
    /// route row `decisions.jsonl` keeps, as it happens. Published before
    /// the attempt's `agent_spawned`, and again with `source: "failover"`
    /// when failover passes the planned model over for another one. It says
    /// where the attempt runs on the model ladder and why, and what the
    /// self-model forecast for it (gap-aaaaae).
    RouteDecided {
        plan_id: String,
        task_id: String,
        /// The attempt, from 1.
        #[serde(default)]
        attempt: u32,
        /// The model the route picked.
        model: String,
        /// The provider it runs on; empty when the route does not say.
        #[serde(default)]
        provider: String,
        /// The routing stage that decided (`routing_stage`), or `failover`.
        #[serde(default)]
        stage: String,
        /// Why, as the route row words it (`routing_reason`), or which
        /// model failover passed over and why.
        #[serde(default)]
        reason: String,
        /// Who produced the pick: `router`, `ladder`, `task_hint`,
        /// `override`, `fallback`, `default`, `explore`, `control`,
        /// `self_model`, or `failover`.
        #[serde(default)]
        source: String,
        /// The candidates the route weighed, the picked model first and the
        /// rest by score, at most [`ROUTE_EVENT_CANDIDATES`].
        #[serde(default)]
        candidates: Vec<RouteCandidate>,
        /// Where the attempt runs on the model ladder and why, and the
        /// self-model's forecast of it, as the event's own fields (`rung`,
        /// `ladder_step`, `ladder_reason`, `forecast`). Boxed, so every
        /// other event stays small.
        #[serde(flatten)]
        ladder: Box<RouteLadder>,
    },
    /// What a Graph attempt's prompt carried (gap-5f6d0b): the stored
    /// lessons (knowledge entries), playbooks and earlier episodes it used,
    /// what it retrieved and left out and why, and its sections. Published
    /// after the attempt's `route_decided`. `exposures.jsonl` keeps the same
    /// items with their ranks and scores.
    PromptAssembled {
        plan_id: String,
        task_id: String,
        /// The attempt, from 1.
        attempt: u32,
        /// The knowledge entries the prompt carried.
        #[serde(default)]
        knowledge_ids: Vec<String>,
        /// The playbooks it carried.
        #[serde(default)]
        playbook_ids: Vec<String>,
        /// The earlier episodes it cited.
        #[serde(default)]
        episode_ids: Vec<String>,
        /// What it retrieved and left out: knowledge entries, playbooks,
        /// episodes and sections.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        left_out: Vec<PromptLeftOut>,
        /// The sections it carried.
        #[serde(default)]
        included_sections: Vec<String>,
        /// The sections it dropped, for whatever reason.
        #[serde(default)]
        dropped_sections: Vec<String>,
        /// Its estimated size in tokens.
        #[serde(default)]
        estimated_tokens: u32,
    },
    /// What a failed check of a Graph attempt leaves for the task's next
    /// attempt (gap-655ea5): the diagnosis its prompt leads with, the
    /// failing steps and the key error lines. Published as the feedback is
    /// kept, before the next attempt's `route_decided`; `retry-feedback.json`
    /// keeps it for a resumed run.
    RetryFeedback {
        plan_id: String,
        task_id: String,
        /// The attempt that failed, from 1.
        attempt: u32,
        /// The attempt the feedback is for, from 1.
        next_attempt: u32,
        /// What failed: `verify` (the task's verify steps),
        /// `pre_verify:<check>` (the screen before them), `plan-branch` (its
        /// work conflicts with the plan's accepted work),
        /// `scratch-copy-back` or `review`.
        check: String,
        /// The failing steps, one line each, such as ``verify[0:test]
        /// (`cargo test`): exit code: 101``.
        #[serde(default)]
        failing_steps: Vec<String>,
        /// The diagnosis the next attempt's prompt leads with: a cheap
        /// model's reading of the failure, or the check's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diagnosis: Option<String>,
        /// The key error lines the prompt lists: compile errors, failed
        /// tests and warnings.
        #[serde(default)]
        errors: Vec<String>,
    },
    /// A Graph task's attempt settled (gap-4e852d): how it ended, who it is
    /// charged to, where it ran on the model ladder and why, the task's
    /// standing once it counts, and what it used. One per attempt, after its
    /// verdict is written to the run's `attempts.jsonl`.
    AttemptSettled {
        plan_id: String,
        task_id: String,
        /// The attempt, from 1.
        #[serde(default)]
        attempt: u32,
        /// How it ended, where it ran on the ladder and what it used, as the
        /// event's own fields. Boxed, so every other event stays small.
        #[serde(flatten)]
        settled: Box<AttemptSettlement>,
    },
    /// A Graph task failed on the top rung it can climb with no retries left
    /// (gap-22c4b1): nothing retries it, and a person should split or replan
    /// it. Published after that attempt's `attempt_settled`, beside the
    /// `ladder_exhausted:<plan>/<task>` diagnosis.
    LadderExhausted {
        plan_id: String,
        task_id: String,
        /// The attempt that exhausted it, from 1.
        #[serde(default)]
        attempt: u32,
        /// The rung it failed on.
        #[serde(default)]
        rung: Option<String>,
        /// The model that rung ran.
        #[serde(default)]
        model: String,
        /// Rungs the task climbed above its start rung.
        #[serde(default)]
        escalations: u32,
        /// What to do about it.
        #[serde(default)]
        suggestion: String,
    },
    /// A Graph task's passed attempt was merged onto its plan branch, or
    /// was not (gap-6a319c): the step after its `attempt_settled`.
    AttemptMerged {
        plan_id: String,
        task_id: String,
        /// The attempt, from 1.
        #[serde(default)]
        attempt: u32,
        /// How long the merge took, in ms.
        #[serde(default)]
        merge_ms: u64,
        /// `accepted` (on the plan branch), `conflict` (its work conflicts
        /// with the plan's accepted work, so the task starts over) or `kept`
        /// (its verdict does not let its work land; the checkout is kept).
        #[serde(default)]
        outcome: String,
    },
    /// A model call of a Graph task's attempt returned (gap-5c3347): what it
    /// used and cost, and what the attempt's calls have cost so far. Published
    /// as each call returns, so a run's spend moves during a try; the
    /// attempt's `attempt_settled` stays the record of what it spent.
    CallCost {
        plan_id: String,
        task_id: String,
        /// The attempt, from 1.
        #[serde(default)]
        attempt: u32,
        /// The call's number among the attempt's model calls, from 1.
        #[serde(default)]
        call: u32,
        /// The model that served it.
        #[serde(default)]
        model: String,
        #[serde(default)]
        input_tokens: u64,
        #[serde(default)]
        output_tokens: u64,
        #[serde(default)]
        cache_read_tokens: u64,
        /// What it cost, in USD; `None` when no rate prices its model.
        #[serde(default)]
        cost_usd: Option<f64>,
        /// What the attempt's priced calls have cost so far, this one
        /// included.
        #[serde(default)]
        attempt_cost_usd: f64,
        /// The reasoning tokens inside `output_tokens` (gap-1ba0ac).
        #[serde(default)]
        reasoning_tokens: u64,
        /// Why the call ended, as its provider named it; `None` when the
        /// loop did not say.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finish_reason: Option<String>,
        /// How long the call took, in ms; `None` when the loop did not say.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wall_ms: Option<u64>,
        /// How long after its request went the call's first token came (text,
        /// reasoning or a tool call), in ms (gap-0eb14e). Beside `wall_ms`,
        /// which also counts any wait before the request went, it tells a
        /// call slow to start from one slow to finish. `None` when the call
        /// was not streamed or its stream does not say when its request
        /// went: it is never estimated.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first_token_ms: Option<u64>,
        /// How the call ended (bug-8bcd98): `ok` when it returned a response;
        /// for one that failed past the loop's retries, `timeout`,
        /// `rate_limited`, `refused` or `error`, its usage what it streamed,
        /// else nothing. `None` on a row from before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outcome: Option<String>,
    },
    /// The plan-load spec gate started (gap-6a319c): before any task runs,
    /// it scores the plans' tasks and, with `[spec_quality] red_on_base`,
    /// runs each implementer task's checks on the unchanged base.
    SpecGateStarted {
        /// The plans it checks.
        #[serde(default)]
        plan_ids: Vec<String>,
        /// The tasks whose checks it runs on the base; 0 when it runs none.
        #[serde(default)]
        tasks_total: u32,
        /// At most how many check runs that takes: each task's steps, twice.
        #[serde(default)]
        steps_total: u32,
    },
    /// The plan-load spec gate ended (gap-6a319c).
    SpecGateFinished {
        /// How long it ran, in ms.
        #[serde(default)]
        elapsed_ms: u64,
        /// The tasks whose checks ran on the base; `None` when not counted.
        #[serde(default)]
        tasks_checked: Option<u32>,
        /// The check runs it made; `None` when not counted.
        #[serde(default)]
        steps_run: Option<u32>,
        /// The tasks whose result came from an earlier check; `None` when
        /// not counted.
        #[serde(default)]
        cached: Option<u32>,
        /// The tasks it refused, which stop the run before any dispatch.
        #[serde(default)]
        blocked: u32,
    },
    /// A step of the plan-load spec gate's red-on-base check ended
    /// (gap-e02ec4): one per step it ran on the base, and one per step of a
    /// task whose earlier runs the cache gave, so a host can show the check's
    /// progress against `spec_gate_started.steps_total`.
    SpecGateStep {
        plan_id: String,
        task_id: String,
        /// The run, from 1: each task's steps run twice.
        #[serde(default)]
        run: u32,
        /// The step's number among the task's steps, from 1.
        #[serde(default)]
        step: u32,
        /// Whether it exited 0.
        #[serde(default)]
        passed: bool,
        /// How long it ran, in ms.
        #[serde(default)]
        ms: u64,
        /// Whether its result came from an earlier check of the unchanged task.
        #[serde(default)]
        cached: bool,
    },
    /// roko's tool loop stopped a reply that had only reasoned, with no text
    /// and no tool call, at 3/8 of its output limit, and asked again
    /// (gap-f3f950). One per stopped reply, once its try's dispatch ends.
    ReasoningCut {
        /// The plan of the try the reply was in.
        plan_id: String,
        /// That try's task.
        task_id: String,
        /// That try's ordinal, from 1.
        #[serde(default)]
        attempt: u32,
        /// The reply's turn in the try's tool loop, from 1.
        #[serde(default)]
        turn: u32,
        /// The model that reasoned.
        #[serde(default)]
        model: String,
        /// The reasoning tokens it streamed before it was stopped, by
        /// estimate.
        #[serde(default)]
        reasoning_tokens: u64,
        /// The reasoning limit it reached: 3/8 of its output limit.
        #[serde(default)]
        limit_tokens: u64,
        /// How long its call ran, in seconds.
        #[serde(default)]
        secs: Option<f64>,
        /// The seconds the stop saved, by estimate: the rest of the output
        /// limit at the reply's own pace.
        #[serde(default)]
        saved_secs: Option<f64>,
        /// What the re-ask did: `acted` (a tool call), `answered` (text),
        /// `cut_again`, or `ended` (the try ended first).
        #[serde(default)]
        reask: String,
        /// The finding in words.
        #[serde(default)]
        detail: String,
    },
    /// A rung of the model ladder runs slow (gap-3217a0), once per run and
    /// rung: one of its tries reached the rung's time bound, or its tries
    /// spent more than `[routing.ladder] slow_call_secs` on each model call.
    RungSlow {
        /// The plan of the try that showed it.
        plan_id: String,
        /// That try's task.
        task_id: String,
        /// That try's ordinal, from 1.
        #[serde(default)]
        attempt: u32,
        /// The rung.
        rung: String,
        /// Its model.
        #[serde(default)]
        model: String,
        /// `time_bound` or `slow_calls`.
        reason: String,
        /// The rung's time bound, in seconds, for `time_bound`.
        #[serde(default)]
        bound_secs: Option<u64>,
        /// The seconds its tries spent on each model call, for `slow_calls`.
        #[serde(default)]
        secs_per_call: Option<f64>,
        /// The model calls that average counts.
        #[serde(default)]
        model_calls: Option<u32>,
        /// The finding in words, with the knob that changes it.
        #[serde(default)]
        detail: String,
    },
    /// A rung of the model ladder the run skips (gap-20301d): its model
    /// failed the tool-use probe roko gives each API rung at plan start, and
    /// the verdict stands until `until_ms`. A task that would start on the
    /// rung starts on the next one that runs. One per plan of the run and
    /// skipped rung, once the plan set is announced.
    RungSkipped {
        /// A plan of the run.
        plan_id: String,
        /// The rung.
        rung: String,
        /// Its model, as dispatch runs it.
        #[serde(default)]
        model: String,
        /// The model's provider.
        #[serde(default)]
        provider: String,
        /// Why the probe failed, in its own words.
        #[serde(default)]
        reason: String,
        /// When roko probes the rung again, unix ms: when it was probed, plus
        /// the day a verdict stands. Absent for a billing failure, which the
        /// next run probes again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until_ms: Option<i64>,
        /// The probe failed on the provider's billing or usage window (a 402,
        /// z.ai's 1113, an insufficient balance, an exhausted plan): it stands
        /// only for this run, and the next run probes the rung again
        /// (bug-374384).
        #[serde(default)]
        billing: bool,
        /// The finding in words, with how to probe the rung again now.
        #[serde(default)]
        detail: String,
    },
    /// A plan the run resumed carried over what earlier processes of its
    /// run spent (bug-b7f6a8): its budget counts it, so its ceiling caps the
    /// whole run, not each process. One per plan that resumed with spend.
    BudgetCarried {
        /// The plan.
        plan_id: String,
        /// What earlier processes of its run spent, in USD, the attempts a
        /// stopped process left included.
        carried_usd: f64,
        /// Of it, what this resume charged the attempts a stopped process
        /// left in flight: their finished model calls, and each call in
        /// flight at its estimate.
        #[serde(default)]
        settled_usd: f64,
        /// The plan's budget ceiling, when it has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ceiling_usd: Option<f64>,
        /// The finding in words.
        #[serde(default)]
        detail: String,
    },
    /// A provider refused a try's call because the account is out of usage
    /// or can't be billed (bug-390e4b): roko skips it until `until_ms`, and
    /// the try goes on with the next model, with no retry, no wait and no try
    /// spent on the refusal. One per refusal.
    ProviderExhausted {
        /// The plan of the try whose call it refused.
        plan_id: String,
        /// That try's task.
        task_id: String,
        /// That try's ordinal, from 1.
        #[serde(default)]
        attempt: u32,
        /// The provider.
        provider: String,
        /// The model the call ran.
        #[serde(default)]
        model: String,
        /// The provider can't bill the account (its balance or plan is used
        /// up), rather than a usage window that resets on its own.
        #[serde(default)]
        billing: bool,
        /// The provider's own words, as roko read them.
        #[serde(default)]
        reason: String,
        /// When roko calls it again, unix ms.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until_ms: Option<i64>,
        /// The finding in words, with what to do about it.
        #[serde(default)]
        detail: String,
    },
    /// A Graph task's `confirm` rung asked its person whether the outcome is
    /// what they asked for; the task waits until they answer or the rung
    /// times out (gap-7c6663). MCP `confirm_answer` names the attempt key.
    ConfirmWaiting {
        plan_id: String,
        task_id: String,
        /// The attempt, from 1.
        #[serde(default)]
        attempt: u32,
        /// The attempt key the answer names.
        attempt_key: String,
        /// The rung, as its gate results name it (`rung[<name>]`).
        rung: String,
        /// What the person is asked.
        question: String,
        /// How long the rung waits for an answer, in seconds.
        timeout_secs: u64,
        /// When the rung stops waiting (RFC 3339).
        deadline_at: String,
    },
    /// A `confirm` rung's wait ended (gap-7c6663).
    ConfirmResolved {
        plan_id: String,
        task_id: String,
        /// The attempt, from 1.
        #[serde(default)]
        attempt: u32,
        /// The attempt key the answer named.
        attempt_key: String,
        /// The rung, as its gate results name it.
        rung: String,
        /// `approved`, `rejected` (or another word the person answered with),
        /// `timed_out`, or `stopped` when the run began to stop.
        outcome: String,
        /// The person's note, when they gave one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// A run's agent proposed a call that acts on the outside world (a send,
    /// a post, a payment), and roko held it for a person's approval instead
    /// of running it (gap-f439c1). MCP `effect_decide` names the effect id.
    /// It names no run: a run's event log keeps it by its plan, since a run
    /// of several plans holds each plan's effects under that plan's own run.
    EffectStaged {
        effect_id: String,
        #[serde(default)]
        plan_id: String,
        #[serde(default)]
        task_id: String,
        /// The attempt, from 1; 0 when the call named none.
        #[serde(default)]
        attempt: u32,
        /// The tool, as the agent called it.
        tool: String,
        /// The MCP server of an MCP tool; empty otherwise.
        #[serde(default)]
        server: String,
        /// When the agent proposed the call (RFC 3339).
        #[serde(default)]
        proposed_at: String,
    },
    /// A held effect was decided (gap-f439c1).
    EffectDecided {
        effect_id: String,
        #[serde(default)]
        plan_id: String,
        #[serde(default)]
        task_id: String,
        #[serde(default)]
        tool: String,
        #[serde(default)]
        server: String,
        /// `applied`, `rejected`, `failed` (it ran and its checks did not
        /// pass), or `ambiguous` (it may have run).
        outcome: String,
        /// Who decided.
        #[serde(default)]
        decided_by: String,
    },
    /// A verified Graph attempt taught the knowledge store something
    /// (gap-7576c7): its stated lesson admitted or confirmed, the entries its
    /// prompt surfaced reinforced, tiers promoted. Published only when the
    /// ingestion changed something.
    KnowledgeWritten {
        plan_id: String,
        task_id: String,
        /// How admission handled the attempt's lesson: `light_admitted`,
        /// `full_admitted`, `full_deferred`, `full_rejected`,
        /// `full_suppressed`, `deferred`, `duplicate` (it confirmed a stored
        /// entry), or `no_candidate` (the attempt stated no lesson).
        admission: String,
        /// The entry admitted or confirmed, when one was.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry_id: Option<String>,
        /// Entries the attempt's prompt surfaced that its passed gates
        /// reinforced.
        #[serde(default)]
        reinforced: u32,
        /// Entries promoted to a higher tier.
        #[serde(default)]
        promoted: u32,
        /// The lesson admitted or confirmed, at most 160 characters.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lesson: Option<String>,
    },
    /// A verified Graph attempt wrote L-play's playbook store (gap-89f985):
    /// its tool calls became a new playbook, or one more success of the
    /// stored playbook whose topic and steps they match. Published only when
    /// the store changed.
    PlaybookWritten {
        plan_id: String,
        task_id: String,
        /// `created` (a new playbook) or `credited` (a stored one gained the
        /// success).
        admission: String,
        /// The playbook created or credited.
        playbook_id: String,
        /// Its goal, at most 160 characters.
        #[serde(default)]
        goal: String,
        /// Its steps.
        #[serde(default)]
        steps: u32,
    },
    /// Incremental agent output.
    AgentOutput {
        agent_id: String,
        /// Plan this agent is working on.
        #[serde(default)]
        plan_id: String,
        /// Task this agent is working on.
        #[serde(default)]
        task_id: String,
        /// Dispatch attempt number (1-based).
        #[serde(default)]
        attempt: u32,
        content: String,
    },
    /// A gate check completed.
    GateResult {
        plan_id: String,
        task_id: String,
        gate: String,
        passed: bool,
        /// Optional gate output text forwarded from the rung.
        #[serde(default)]
        output_text: Option<String>,
    },
    /// A single line of gate output for live streaming. A Graph task's verify
    /// steps publish each line as their command writes it (gap-f45a6d),
    /// bounded per step; a line from roko itself (`stream: "roko"`) says how
    /// many it did not stream.
    GateOutputLine {
        plan_id: String,
        task_id: String,
        /// The attempt, from 1; 0 when the publisher does not say.
        #[serde(default)]
        attempt: u32,
        gate: String,
        line: String,
        /// `stdout` or `stderr`, `roko` for roko's own note; empty when the
        /// publisher does not say.
        #[serde(default)]
        stream: String,
    },
    /// The plan transitioned between phases.
    PhaseTransition {
        plan_id: String,
        from: String,
        to: String,
    },
    /// An efficiency metric was recorded.
    EfficiencyEvent {
        plan_id: String,
        task_id: String,
        /// The try the metric is of, from 1, when it is one try's: a side
        /// call's cost names the try that made the call (gap-1430ea).
        /// `None`, and absent from the JSON, for a task's or a plan's metric.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt: Option<u32>,
        metric: String,
        value: f64,
    },
    /// A conductor diagnosis was recorded.
    Diagnosis {
        /// The summarized diagnosis payload to append to the ring buffer.
        summary: DiagnosisSummary,
    },
    /// Prompt experiment winners were refreshed from the learning store.
    ExperimentWinnersUpdated {
        /// Current concluded winners sorted for deterministic rendering.
        winners: Vec<ExperimentWinnerSummary>,
    },
    /// Recent c-factor trend buckets were refreshed from the learning store.
    CFactorTrendUpdated {
        /// Current rolling c-factor buckets for the Learning tab.
        buckets: Vec<CFactorBucket>,
    },
    /// A Lens-backed StateHub projection advanced to a new version.
    ///
    /// The projection value remains in StateHub's dedicated projection store;
    /// this lightweight event invalidates live HTTP/WS consumers.
    ProjectionUpdated {
        projection_id: String,
        version: u64,
        source_lens: String,
    },
    /// An episode was recorded by the learning subsystem.
    EpisodeRecorded {
        /// Agent that produced the episode.
        agent_id: String,
        /// Agent role (e.g. "implementer", "reviewer").
        role: String,
        /// Stable episode identifier.
        episode_id: String,
        /// Whether the episode was successful.
        passed: bool,
    },
    /// Live task output lines appended (item 72).
    TaskOutputAppended { task_id: String, lines: Vec<String> },
    /// Orchestrator event log entry (item 74).
    EventLogEntry {
        timestamp_ms: u64,
        event_type: String,
        plan_id: String,
        task_id: String,
        message: String,
    },
    /// Cascade router state updated (item 76d).
    CascadeRouterUpdated { snapshot_json: String },
    /// Adaptive gate thresholds updated (item 76e).
    GateThresholdsUpdated { snapshot_json: String },
    /// Agent completed execution (item 70).
    AgentCompleted {
        agent_id: String,
        /// Plan this agent was working on.
        #[serde(default)]
        plan_id: String,
        /// Task this agent was working on.
        #[serde(default)]
        task_id: String,
        /// Dispatch attempt number (1-based).
        #[serde(default)]
        attempt: u32,
    },
    /// Marketplace jobs were refreshed from disk.
    MarketplaceJobsUpdated {
        jobs: Vec<crate::job::MarketplaceJob>,
    },
    /// Knowledge entries were refreshed from the neuro store.
    KnowledgeEntriesUpdated { entries: Vec<KnowledgeBrowseEntry> },
    /// A job execution started.
    JobExecutionStarted {
        job_id: String,
        job_type: String,
        agent_id: String,
    },
    /// Job execution progress update.
    JobProgress {
        job_id: String,
        percent: u8,
        message: String,
    },
    /// Efficiency trend buckets were refreshed from the learning store.
    EfficiencyTrendUpdated {
        /// Current rolling efficiency buckets for the Learning tab.
        buckets: Vec<EfficiencyBucket>,
    },
    /// New block observed on the connected chain.
    ChainBlock {
        number: u64,
        hash: String,
        parent_hash: String,
        timestamp: u64,
        gas_used: u64,
        gas_limit: u64,
        tx_count: u32,
        base_fee_per_gas: Option<u64>,
    },
    /// Transaction included in a block.
    ChainTx {
        block_number: u64,
        tx_hash: String,
        from: String,
        to: Option<String>,
        value_wei: String,
        gas_used: u64,
        method_sig: Option<String>,
        success: bool,
    },
    /// Decoded contract event log.
    ChainContractEvent {
        block_number: u64,
        tx_hash: String,
        log_index: u32,
        contract: String,
        event_name: String,
        decoded: serde_json::Value,
    },
    /// A feed agent published new data.
    FeedTick {
        agent_id: String,
        feed_id: String,
        topic: String,
        payload: serde_json::Value,
        timestamp_ms: i64,
    },
    /// A feed agent came online.
    FeedAgentOnline {
        agent_id: String,
        name: String,
        feed_count: usize,
    },
    /// A feed agent went offline.
    FeedAgentOffline { agent_id: String },
    /// A paid feed request or metered usage charge was received.
    PaymentReceived {
        feed_id: String,
        protocol: String,
        amount_korai: f64,
        payer: String,
        payee: String,
    },
    /// A payment settlement batch or metered session completed.
    SettlementCompleted {
        protocol: String,
        batch_size: u32,
        total_korai: f64,
    },
    /// A new item entered the human-attention Inbox.
    InboxItemReceived {
        item_id: String,
        category: InboxCategory,
        urgency: UrgencyLevel,
        summary: String,
    },
    /// A human approved a pending Inbox item.
    InboxApprove { item_id: String },
    /// A human rejected a pending Inbox item.
    InboxReject { item_id: String, reason: String },
    /// A human deferred a pending Inbox item until an RFC 3339 timestamp.
    InboxDefer {
        item_id: String,
        defer_until: String,
    },
    /// A human dismissed a pending notification.
    InboxDismiss { item_id: String },
    /// Periodic heartbeat from a running agent (item 108).
    ///
    /// Emitted every ~15 seconds while an agent API call is in progress so the
    /// TUI can show elapsed time even when no streaming tokens arrive.
    AgentHeartbeat {
        agent_id: String,
        plan_id: String,
        task_id: String,
        /// Milliseconds since the agent was spawned.
        elapsed_ms: u64,
    },
    /// A gate rung started execution (item 108).
    ///
    /// Published before each rung in the gate pipeline so the TUI can show
    /// which rung is running and for how long.
    GateRungStarted {
        plan_id: String,
        task_id: String,
        /// Human-readable rung label (e.g. "compile", "clippy", "test").
        rung_name: String,
    },
    /// A step of a plan's whole-plan check started (gap-6b6ec1): its
    /// `[meta] verify`, or the default check of a Cargo workspace, which runs
    /// once the plan's tasks passed and can build the whole workspace for
    /// many minutes. A `plan_check_heartbeat` follows every 15 s while the
    /// step runs, and a `plan_check_finished` ends it.
    PlanCheckStarted {
        plan_id: String,
        /// Where the check runs: `regression` (the delivery's post-merge
        /// check, in the regression checkout) or `in_place` (the working tree
        /// the plan's tasks edited).
        stage: String,
        /// The step, from 1.
        step: u32,
        /// How many steps the check has.
        steps: u32,
        /// What the step runs, in a word or two: `cargo clippy`, `cargo
        /// test`, or the program it starts.
        name: String,
        /// The step's command.
        command: String,
        /// What the step builds: `workspace` (every Cargo package),
        /// `packages` (the ones `packages` names), or `command` (no Cargo
        /// build it names).
        scope: String,
        /// The Cargo packages of a `packages` step.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        packages: Vec<String>,
        /// Where the check came from: `authored` (`[meta] verify`) or
        /// `cargo-default`.
        source: String,
    },
    /// A whole-plan check step is still running (gap-6b6ec1).
    PlanCheckHeartbeat {
        plan_id: String,
        stage: String,
        step: u32,
        steps: u32,
        name: String,
        scope: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        packages: Vec<String>,
        /// Milliseconds since the step started.
        elapsed_ms: u64,
    },
    /// A whole-plan check step ended (gap-6b6ec1).
    PlanCheckFinished {
        plan_id: String,
        stage: String,
        step: u32,
        steps: u32,
        name: String,
        scope: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        packages: Vec<String>,
        /// Whether the step passed. A failed step ends the check.
        passed: bool,
        /// The step's exit code; `None` when it did not exit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        /// Why a step that did not exit ended, such as `timed out after
        /// 600 s`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// What stopped the step before it ended, such as `cancel` or
        /// `SIGINT`, when the run was asked to stop (bug-7b62ff): the check
        /// was stopped, it did not fail.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stopped_by: Option<String>,
        /// Milliseconds the step ran.
        elapsed_ms: u64,
    },
    /// A plan's delivery started (gap-4f6cbe): its verified work is merged
    /// into `target`, the run's batch branch, and the plan's regression
    /// check then runs on the merge. A `delivery_finished` ends it.
    DeliveryStarted {
        plan_id: String,
        /// The delivery's id, `<run>:<plan>`; the delivery of the verified
        /// part of a plan that did not finish ends in `:partial`.
        delivery_id: String,
        /// The branch the work is merged into.
        target: String,
        /// The branch the work is on, `roko/plan/<plan>`.
        branch: String,
        /// The commit delivered: the verified tip of `branch`.
        commit: String,
    },
    /// A plan's delivery ended (gap-4f6cbe).
    DeliveryFinished {
        plan_id: String,
        delivery_id: String,
        target: String,
        /// How it ended: `delivered`; `conflict` (the merge failed);
        /// `regression_failed` (the check on the merge failed);
        /// `cancelled` (a stop cut the check short: the delivery stopped,
        /// it did not fail); or `terminal_failed` (it could not finish).
        state: String,
        /// The merge, once it was made. A run's batch takes a
        /// `regression_failed` or `cancelled` merge back out of `target`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        merge_commit: Option<String>,
        /// Why it was not delivered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// What stopped a `cancelled` delivery, such as `cancel` or
        /// `SIGINT`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stopped_by: Option<String>,
    },
    /// Daimon affect state updated after a task turn.
    AffectUpdated {
        /// PAD pleasure dimension [-1.0, 1.0].
        pleasure: f64,
        /// PAD arousal dimension [-1.0, 1.0].
        arousal: f64,
        /// PAD dominance dimension [-1.0, 1.0].
        dominance: f64,
        /// Behavioral state name.
        behavioral_state: String,
        /// Motivational confidence [0.0, 1.0].
        confidence: f64,
        /// Recent somatic marker valences: (label, valence).
        #[serde(default)]
        recent_markers: Vec<(String, f64)>,
        /// Active behavioral bias names.
        #[serde(default)]
        active_biases: Vec<String>,
        /// P2-07: Cognitive energy level [0.0, 1.0].
        #[serde(default)]
        cognitive_energy: f64,
        /// P2-07: EFE belief tier (0-4).
        #[serde(default)]
        efe_tier: Option<u8>,
    },
    /// Agent topology updated (item 41).
    ///
    /// Published after `AgentSpawned` or `AgentCompleted` events so the TUI
    /// can display the current agent relationship graph.
    AgentTopologyUpdated { topology: crate::AgentTopology },
    /// Critical-path ETA updated after a task state change, and every minute
    /// while tasks run (gap-c1045f).
    CriticalPathEtaUpdated {
        plan_id: String,
        /// Remaining minutes on the critical path, the estimate's median.
        /// `None` clears the value.
        eta_minutes: Option<u32>,
        /// The same estimate's 90th percentile, when it has one: a reader
        /// shows "about `eta_minutes`, up to this".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eta_p90_minutes: Option<u32>,
        /// When it was computed, in ms since the Unix epoch, so a reader can
        /// show its age.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        computed_at_ms: Option<u64>,
        /// What it rests on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        basis: Option<EtaBasis>,
    },
    /// A cost anomaly (spike) was detected by the anomaly detector.
    CostAnomaly {
        /// Z-score of the cost observation relative to the EWMA baseline.
        z_score: f64,
        /// The cost observation that triggered the anomaly, in USD.
        cost_usd: f64,
    },
    /// P2-25: Cross-cut functor cascade telemetry event.
    CrossCutCascade {
        /// Functor type that ran (e.g. "memory", "daimon", "dreams", "safety").
        functor_type: String,
        /// Whether the cascade completed successfully.
        success: bool,
        /// Duration of the cascade in milliseconds.
        duration_ms: u64,
    },
    /// The materialized snapshot was wholesale-replaced (bootstrap or recovery).
    ///
    /// This event carries no payload because the full snapshot is already
    /// installed via the `watch` channel. Its only purpose is to advance the
    /// event-bus cursor so SSE/WS consumers know their cached state is stale
    /// and must re-fetch the current snapshot.
    SnapshotRebased {
        /// Provenance revision of the new baseline.
        revision: u64,
        /// Human-readable source label (e.g. "state-snapshot", "recovery").
        #[serde(default)]
        source: String,
    },
    /// M2's health of one learning loop (S03 §5, the `loop.health` row).
    LoopHealth {
        /// The loop, e.g. `L-know`.
        loop_id: String,
        /// `probation`, `live`, `flagged` or `demoted`.
        state: String,
        /// S03 §4.6's reason, e.g. `dormant:unlogged`.
        #[serde(default)]
        reason: Option<String>,
        /// Qualifiers, printed after the reason.
        #[serde(default)]
        qualifiers: Vec<String>,
        /// The loop's holdout rate.
        h: f64,
        /// ε̂, when measured.
        #[serde(default)]
        eps: Option<f64>,
        /// ι_net, when measured.
        #[serde(default)]
        iota_net: Option<f64>,
        /// β̂, when judged.
        #[serde(default)]
        beta: Option<f64>,
        /// β's interval, or why β is not judged, and the opportunities on
        /// each arm (gap-1ee8c4), as the event's own fields (`beta_lcb`,
        /// `beta_ucb`, `beta_reason`, `n_learned`, `n_default`). Boxed, so
        /// every other event stays small.
        #[serde(flatten)]
        detail: Box<LoopHealthDetail>,
        /// When the auditor evaluated it (RFC 3339).
        ts: String,
    },
    /// M2 moved a learning loop to another state (S03 §5, the
    /// `loop.transition` row).
    LoopTransition {
        /// The loop, e.g. `L-bid`.
        loop_id: String,
        /// The state it left.
        from: String,
        /// The state it entered.
        to: String,
        /// The new state's reason.
        #[serde(default)]
        reason: Option<String>,
        /// The rule that fired.
        rule: String,
        /// `auditor` or `human`.
        actor: String,
        /// When it moved (RFC 3339).
        ts: String,
    },
    /// One of M1's essential variables after a resolution (S06 §5).
    #[serde(rename = "ev.update")]
    EvUpdate {
        /// The variable: `pass_rate`, `usd_per_verified_success`,
        /// `false_green` or `latency_p90_s`.
        ev: String,
        /// Its estimate over M1's window; `None` before it has data.
        #[serde(default)]
        value: Option<f64>,
        /// The S5 bound it must stay inside.
        bound: f64,
        /// The inner band it recovers to.
        #[serde(default)]
        inner: Option<f64>,
        /// `breached` or `in_bounds`.
        state: String,
    },
    /// An M1 episode moved: it opened, changed θ, held or closed (S06 §5).
    #[serde(rename = "m1.episode")]
    M1Episode {
        /// The episode, e.g. `ep-0007`; `relax` for a relaxation.
        episode_id: String,
        /// The controller's phase after it: `idle`, `search` or `hold`.
        phase: String,
        /// The change it made, as `knob: from -> to`; `None` without one.
        #[serde(default)]
        change: Option<String>,
    },
    /// M3's calibration export changed (S04 §4.7, 6134): the gate report the
    /// self-model wrote to `.roko/learn/self-model/calibration.json`.
    #[serde(rename = "self_model.calibration")]
    SelfModelCalibration {
        /// The export, as written.
        report: serde_json::Value,
    },
    /// An error occurred.
    Error { message: String },
}

// ---------------------------------------------------------------------------
// Snapshot types
// ---------------------------------------------------------------------------

/// Point-in-time snapshot of the Daimon affect state.
/// Populated by `DashboardEvent::AffectUpdated`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AffectSnapshot {
    /// PAD pleasure dimension [-1.0, 1.0].
    pub pleasure: f64,
    /// PAD arousal dimension [-1.0, 1.0].
    pub arousal: f64,
    /// PAD dominance dimension [-1.0, 1.0].
    pub dominance: f64,
    /// Behavioral state label (e.g. "Engaged", "Struggling").
    pub behavioral_state: String,
    /// Motivational confidence [0.0, 1.0].
    pub confidence: f64,
    /// Recent somatic marker valences: (label, valence) pairs, newest first.
    pub recent_markers: Vec<(String, f64)>,
    /// Active behavioral bias names (e.g. "Struggling", "Resting").
    pub active_biases: Vec<String>,
    /// Timestamp when this snapshot was recorded (unix ms).
    pub ts: u64,
    /// P2-07: Cognitive energy level [0.0, 1.0].
    #[serde(default)]
    pub cognitive_energy: f64,
    /// P2-07: EFE belief tier (0-4), None when unavailable.
    #[serde(default)]
    pub efe_tier: Option<u8>,
}

/// Lightweight display snapshot of a single plan's state, used by the TUI and
/// dashboard.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlanDisplayState {
    /// Plan identifier.
    pub plan_id: String,
    /// Current phase name.
    pub phase: String,
    /// Total tasks registered for this plan.
    pub tasks_total: usize,
    /// Tasks that finished without failing: passed, already satisfied,
    /// accepted with failures, unverified or skipped. Plan progress counts
    /// them; `tasks_passed` counts only the verified passes.
    pub tasks_done: usize,
    /// Tasks that failed.
    pub tasks_failed: usize,
    /// Tasks accepted although their verification failed. Plan progress treats
    /// them as done, so they are counted in `tasks_done` as well.
    #[serde(default)]
    pub tasks_accepted_with_failures: usize,
    /// Tasks that passed their verify steps. Also counted in `tasks_done`.
    #[serde(default)]
    pub tasks_passed: usize,
    /// Tasks whose work was already there: their attempt changed nothing and
    /// their verify steps passed on the tree as it was. Also counted in
    /// `tasks_done`, but not as passed.
    #[serde(default)]
    pub tasks_already_satisfied: usize,
    /// Tasks that completed without any verify step judging them. Also
    /// counted in `tasks_done`.
    #[serde(default)]
    pub tasks_unverified: usize,
    /// Tasks that never ran. Also counted in `tasks_done`.
    #[serde(default)]
    pub tasks_skipped: usize,
    /// Whether the plan is still executing.
    pub active: bool,
    /// When the plan's latest run started (Unix ms), stamped as its
    /// `PlanStarted` is applied. `None` until it starts.
    #[serde(default)]
    pub started_at_ms: Option<u64>,
    /// When the plan's latest run ended (Unix ms), stamped as its
    /// `PlanCompleted` or the run's `RunCompleted` is applied. `None` before
    /// it ends.
    #[serde(default)]
    pub finished_at_ms: Option<u64>,
    /// What the plan's latest run has cost so far, in USD: the sum of the
    /// `cost_usd` and side-call cost ([`SIDE_CALL_USD_METRIC_PREFIX`])
    /// efficiency events that name the plan while it runs. A try counts
    /// here once its cost row arrives; until then it counts in
    /// `live_tries`. [`Self::spent_usd`] is the plan's SPENT.
    #[serde(default)]
    pub cost_usd: f64,
    /// What earlier processes of the plan's run spent, in USD, as the
    /// latest [`DashboardEvent::BudgetCarried`] said (bug-b7f6a8): a resumed
    /// run counts it beside what this process spends. 0 for a run that did
    /// not resume.
    #[serde(default, skip_serializing_if = "is_zero_usd")]
    pub carried_usd: f64,
    /// The tries of the plan's latest run that are running, keyed
    /// `"<task>/<attempt>"`: what their model calls have cost so far, from
    /// their [`DashboardEvent::CallCost`] events. A try leaves when it
    /// settles, at its cost row (which names it) or its `attempt_settled`,
    /// whichever comes first, so `cost_usd` takes it over at one event and
    /// it counts once (bug-80c642). A try a stopped run never settled stays.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub live_tries: BTreeMap<String, LiveTry>,
    /// The plan's own check on its latest run (gap-6b6ec1): the latest
    /// result of each step that has ended, in step order, from
    /// [`DashboardEvent::PlanCheckFinished`]. A failed step ends the check,
    /// so no step after it reports. A client that loads the snapshot
    /// counts each step once from these (the run card's CHECKS), as the
    /// live events would have it. Empty until a step ends, and again when
    /// the plan's next run starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plan_checks: Vec<PlanCheckResult>,
}

impl PlanDisplayState {
    /// SPENT (design system §4.8) for the plan's latest run, in USD: each
    /// settled try's and side call's cost (`cost_usd`), each running try's
    /// calls so far (`live_tries`) and, on a resume, what earlier processes
    /// of the run spent (`carried_usd`). roko serve's run summary counts a
    /// run's events by the same rule (`metrics.cost_usd`, with
    /// `carried_usd` beside it), so the TUI, the portal and Hermes read one
    /// number.
    #[must_use]
    pub fn spent_usd(&self) -> f64 {
        let live: f64 = self.live_tries.values().map(LiveTry::spent_usd).sum();
        self.carried_usd + self.cost_usd + live
    }

    /// The `live_tries` key of `task_id`'s running try with the highest
    /// attempt, for a refused call's row that names no try.
    fn latest_live_try(&self, task_id: &str) -> Option<String> {
        self.live_tries
            .keys()
            .filter_map(|key| {
                let (task, attempt) = key.rsplit_once('/')?;
                let attempt = attempt.parse::<u32>().ok()?;
                (task == task_id).then_some((attempt, key))
            })
            .max_by_key(|(attempt, _)| *attempt)
            .map(|(_, key)| key.clone())
    }
}

/// The [`PlanDisplayState::live_tries`] key of `task_id`'s try `attempt`.
fn live_try_key(task_id: &str, attempt: u32) -> String {
    format!("{task_id}/{attempt}")
}

/// A running try of a plan's run, as [`PlanDisplayState::live_tries`] keeps
/// it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveTry {
    /// What the try's priced model calls have cost so far: the largest
    /// `attempt_cost_usd` its [`DashboardEvent::CallCost`] events carried.
    pub calls_usd: f64,
    /// What the calls its provider refused before the try failed over cost
    /// ([`FAILOVER_REFUSED_SIDE_CALL`] rows). `calls_usd` holds them too, and
    /// the plan's `cost_usd` counts them already as side calls.
    #[serde(default, skip_serializing_if = "is_zero_usd")]
    pub refused_usd: f64,
}

impl LiveTry {
    /// What the try adds to its plan's SPENT: its calls so far, less those
    /// the plan counts already as refused side calls.
    #[must_use]
    pub fn spent_usd(&self) -> f64 {
        (self.calls_usd - self.refused_usd).max(0.0)
    }
}

/// Whether an amount in USD is exactly zero, so the snapshot leaves it out.
fn is_zero_usd(usd: &f64) -> bool {
    *usd == 0.0
}

/// How one step of a plan's own check ended, as
/// [`PlanDisplayState::plan_checks`] keeps it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanCheckResult {
    /// The step, from 1.
    pub step: u32,
    /// How many steps the check has.
    pub steps: u32,
    /// What the step runs, in a word or two: `cargo test`, or the program
    /// it starts.
    pub name: String,
    /// Whether the step passed. A step that was stopped did not pass.
    pub passed: bool,
}

/// Backward-compatibility alias. Prefer `PlanDisplayState`.
pub type PlanState = PlanDisplayState;

/// Phase of a plan-set member that has not started yet.
pub const PLAN_SET_PENDING_PHASE: &str = "pending";

/// Most candidates a [`DashboardEvent::RouteDecided`] carries.
pub const ROUTE_EVENT_CANDIDATES: usize = 5;

/// The prefix of a [`DashboardEvent::EfficiencyEvent`] metric that reports
/// one side call's cost in USD (bug-11e54b): a model call an attempt makes
/// beside its own dispatch, such as a helper's, an audit check's or one its
/// provider refused before the attempt failed over. Its cost row bills the
/// plan, and the attempt's own `cost_usd` does not count it. The call's role
/// follows the prefix, as in `side_call_usd.failover_refused`.
pub const SIDE_CALL_USD_METRIC_PREFIX: &str = "side_call_usd.";

/// The side-call role of a call that an attempt's provider refused, with a
/// rate limit or a spent quota, before the attempt failed over to another
/// model: the role roko-cli's failover (`FAILOVER_REFUSED_ROLE`) gives its
/// cost rows. It is one of the attempt's own model calls, so the attempt's
/// `call_cost` figure holds its spend too until the attempt settles.
pub const FAILOVER_REFUSED_SIDE_CALL: &str = "failover_refused";

/// The [`SIDE_CALL_USD_METRIC_PREFIX`] metric of a side call with `role`.
#[must_use]
pub fn side_call_usd_metric(role: &str) -> String {
    format!("{SIDE_CALL_USD_METRIC_PREFIX}{role}")
}

/// The role that a side-call cost `metric` names, or `None` for any other
/// metric.
#[must_use]
pub fn side_call_role(metric: &str) -> Option<&str> {
    metric
        .strip_prefix(SIDE_CALL_USD_METRIC_PREFIX)
        .filter(|role| !role.is_empty())
}

/// What a run's time-left estimate rests on, as
/// [`DashboardEvent::CriticalPathEtaUpdated`] carries it (gap-c1045f), so a
/// reader can say "from 12 runs" or "a guess".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EtaBasis {
    /// The weakest source any unfinished task's duration came from:
    /// `history` (three or more past tasks of its start rung and tier),
    /// `scaled` (past tasks of other tiers or rungs, scaled by the tiers'
    /// size bounds) or `guess` (no past task: half the attempt timeout).
    pub source: String,
    /// The past tasks behind the estimate.
    pub tasks: u32,
    /// The runs they come from.
    pub runs: u32,
}

/// One candidate a route weighed, as [`DashboardEvent::RouteDecided`]
/// carries it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RouteCandidate {
    /// The model.
    pub model: String,
    /// The provider it runs on.
    #[serde(default)]
    pub provider: String,
    /// The stage's score for it.
    #[serde(default)]
    pub score: f64,
    /// The probability the route's policy gave it, when it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p: Option<f64>,
    /// Whether the guards let the policy pick it.
    #[serde(default)]
    pub eligible: bool,
    /// Why it could not be picked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ineligible_reason: Option<String>,
}

/// One item a prompt retrieved and left out, as
/// [`DashboardEvent::PromptAssembled`] carries it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptLeftOut {
    /// What it is: `knowledge`, `playbook`, `episode` or `section`.
    pub kind: String,
    /// Its id: a knowledge entry, playbook or episode id, or a section name.
    pub id: String,
    /// Why: `withheld_arm` (the attempt's control arm withholds its source),
    /// `bandit_excluded` (the section bandit left its section out),
    /// `token_budget` (its section did not fit), `role_filter` or
    /// `screened`.
    pub reason: String,
}

/// Where a Graph attempt runs on the model ladder and why, and the
/// self-model's forecast of it, as [`DashboardEvent::RouteDecided`] carries
/// them (gap-aaaaae).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RouteLadder {
    /// The `[routing.ladder]` rung the attempt runs on; `None` when the
    /// ladder did not route it, as for a pinned model.
    pub rung: Option<String>,
    /// Rungs the task has climbed above its start rung.
    pub ladder_step: u32,
    /// Why this try runs where it does: `start` (the task's first try),
    /// `retry` (another try on the rung its last try ran on), `climb` (its
    /// first try on a higher rung), `failover` (failover moved it to another
    /// model) or `pinned` (a pin chose its model). Empty from an emitter
    /// that does not say.
    pub ladder_reason: String,
    /// The self-model's forecast of the attempt, when it made one (M3); it
    /// never changes the route in shadow mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forecast: Option<RouteForecast>,
}

/// What a [`DashboardEvent::LoopHealth`] says of the loop's β besides β̂,
/// and of its opportunities on each arm (gap-1ee8c4): its ledger row's
/// `beta.lcb`, `beta.ucb`, `beta.reason`, `n_L` and `n_D`. Every field is
/// optional, so an event written before them still parses.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoopHealthDetail {
    /// The lower end of β's confidence sequence, when judged.
    pub beta_lcb: Option<f64>,
    /// The upper end of β's confidence sequence, when judged.
    pub beta_ucb: Option<f64>,
    /// Why β is not judged yet, e.g. `n_below_n_beta`.
    pub beta_reason: Option<String>,
    /// Learned-arm opportunities (the ledger row's `n_L`).
    pub n_learned: Option<u64>,
    /// Default-arm opportunities (the ledger row's `n_D`).
    pub n_default: Option<u64>,
}

/// How a Graph attempt ended, where it ran on the model ladder and what it
/// used, as [`DashboardEvent::AttemptSettled`] carries it (gap-4e852d).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AttemptSettlement {
    /// The `[routing.ladder]` rung it ran on; `None` when the ladder did
    /// not route it.
    #[serde(default)]
    pub rung: Option<String>,
    /// Rungs the task has climbed above its start rung once this try
    /// counts; for a pass, the rungs it had climbed when it ran.
    #[serde(default)]
    pub escalations: u32,
    /// The task's agent-blamed failures on the rung its next try runs
    /// on: 0 after a pass or a climb. A rung gives 2 tries.
    #[serde(default)]
    pub failures_on_rung: u32,
    /// Whether this try moved the task up a rung: its next try runs
    /// higher.
    #[serde(default)]
    pub climbed: bool,
    /// Why it ran where it did: `start`, `retry`, `climb`, `failover`
    /// or `pinned`, as its `route_decided` says.
    #[serde(default)]
    pub reason: String,
    /// How it ended: `passed`, `gate_failed`, `turn_cap` (a turn cap,
    /// or the rung's spend allowance), `timeout`, `provider_error`,
    /// `budget_exhausted`, `cancelled`, and so on.
    #[serde(default)]
    pub verdict: String,
    /// Who it is charged to: `none`, `agent`, `infra` or `harness`.
    /// Only an agent-blamed failure counts toward a climb.
    #[serde(default)]
    pub blame: String,
    /// The check that failed it (`verify:0/test`), when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_check: Option<String>,
    /// The first line of why it failed (`turn_cap: agent turn cap
    /// reached (turns=15, cap=15)`), when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The model that ran.
    #[serde(default)]
    pub model: String,
    /// The provider it ran on.
    #[serde(default)]
    pub provider: String,
    /// Its tokens.
    #[serde(default)]
    pub usage: AttemptTokens,
    /// What it cost in USD, as the plan's budget counted it; `None` when
    /// unknown.
    #[serde(default)]
    pub cost_usd: Option<f64>,
    /// From the attempt's start to its verdict, in ms.
    #[serde(default)]
    pub duration_ms: Option<u64>,
    /// Whether its failure exhausted the ladder: no rung or retry left.
    #[serde(default)]
    pub exhausted: bool,
    /// Where its time went (gap-6a319c); `None` from an emitter that does
    /// not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phases: Option<AttemptPhases>,
    /// The checkout it ran in (gap-6a319c); `None` from an emitter that does
    /// not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<AttemptWorkspace>,
}

/// Where a Graph attempt's time went (gap-6a319c), as its settlement and its
/// `roko.verdict/1` row (`timing.phases`) carry it. Times are in ms, and one
/// that was not measured is `None`, never 0. The phases of the try itself
/// add up to its `duration_ms`: `prompt_ms + model_ms + tools_ms + checks_ms
/// + other_ms`. Its whole wall time adds `queue_ms` and `workspace_ms`
/// before it and the merge (`attempt_merged`) after it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptPhases {
    /// Waiting before the try opened: for an agent slot, the plan's pause,
    /// its budget and disk admission.
    #[serde(default)]
    pub queue_ms: Option<u64>,
    /// Getting its checkout ready before it opened: a new worktree, with its
    /// warm build trees, or the task's earlier checkout.
    #[serde(default)]
    pub workspace_ms: Option<u64>,
    /// Assembling its prompt.
    #[serde(default)]
    pub prompt_ms: Option<u64>,
    /// From the provider call's start to its first streamed token. Part of
    /// `model_ms`.
    #[serde(default)]
    pub ttft_ms: Option<u64>,
    /// The provider call's time outside tool calls: the model's turns, and a
    /// wait for the provider's own concurrency limit.
    #[serde(default)]
    pub model_ms: Option<u64>,
    /// The model turns the provider call took.
    #[serde(default)]
    pub model_calls: Option<u32>,
    /// Time inside tool calls, overlapping calls counted once.
    #[serde(default)]
    pub tools_ms: Option<u64>,
    /// The tool calls the agent made.
    #[serde(default)]
    pub tool_calls: Option<u32>,
    /// The tools that took longest, at most [`ATTEMPT_PHASE_TOOLS`], the
    /// longest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools_by_name: Vec<ToolTime>,
    /// Its checks: the pre-verify screen and the verify steps.
    #[serde(default)]
    pub checks_ms: Option<u64>,
    /// Each verify step, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<CheckTime>,
    /// The rest of `duration_ms`: roko's own work between the phases.
    #[serde(default)]
    pub other_ms: Option<u64>,
}

/// Most tools [`AttemptPhases::tools_by_name`] lists.
pub const ATTEMPT_PHASE_TOOLS: usize = 5;

/// One tool's share of an attempt's tool time (gap-6a319c).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolTime {
    /// The tool, as the provider named it.
    pub tool: String,
    /// Its calls.
    pub calls: u32,
    /// Its calls' time together, in ms.
    pub ms: u64,
}

/// One verify step of an attempt (gap-6a319c).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckTime {
    /// The step, as its gate result names it (`verify[0:build]`).
    pub name: String,
    /// How long it ran, in ms.
    #[serde(default)]
    pub ms: Option<u64>,
    /// Whether it passed; `None` when it was skipped.
    #[serde(default)]
    pub passed: Option<bool>,
}

/// The checkout a Graph attempt ran in (gap-6a319c): what made its builds
/// warm, when they were.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptWorkspace {
    /// It ran in its task's checkout from an earlier try, whose builds it
    /// kept.
    #[serde(default)]
    pub reused: bool,
    /// The build trees its checkout held when it started: warm copies of
    /// the person's (gap-6754ab), or an earlier try's.
    #[serde(default)]
    pub warm_build_trees: u32,
}

/// The tokens of one attempt, as [`DashboardEvent::AttemptSettled`]
/// carries them (gap-4e852d); a count the provider did not report is
/// `None`, never 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptTokens {
    /// Uncached input.
    #[serde(rename = "in", default)]
    pub input: Option<u64>,
    /// Output, reasoning included.
    #[serde(rename = "out", default)]
    pub output: Option<u64>,
    /// Input read from the prompt cache.
    #[serde(default)]
    pub cache_read: Option<u64>,
    /// Reasoning tokens, already inside `out`.
    #[serde(default)]
    pub reasoning: Option<u64>,
}

/// The self-model's forecast of a Graph attempt, as
/// [`DashboardEvent::RouteDecided`] carries it (M3, gap-aaaaae).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RouteForecast {
    /// The routing mode the self-model ran in: `shadow` or `active`.
    #[serde(default)]
    pub mode: String,
    /// What it would do: `dispatch`, `climb`, `skip`, `retry`,
    /// `refine_spec` or `abandon`.
    #[serde(default)]
    pub action: String,
    /// The model it would choose; `None` when it would dispatch nothing.
    #[serde(default)]
    pub would_choose: Option<String>,
    /// Its forecast for each candidate, the likeliest verified success
    /// first, at most [`ROUTE_EVENT_CANDIDATES`].
    #[serde(default)]
    pub candidates: Vec<ForecastCandidate>,
}

/// One candidate of a [`RouteForecast`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ForecastCandidate {
    /// The model.
    pub model: String,
    /// The provider it runs on.
    #[serde(default)]
    pub provider: String,
    /// P(verified success): every check passes and the pass is not a false
    /// green.
    #[serde(default)]
    pub p_vs: f64,
    /// The median cost of an attempt, in USD at the run's price snapshot.
    #[serde(default)]
    pub cost_q50: f64,
}

/// One plan announced by [`DashboardEvent::PlanSetLoaded`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanSetEntry {
    /// Plan identifier.
    pub plan_id: String,
    /// Human-readable plan title (the plan ID when none is declared).
    #[serde(default)]
    pub title: String,
    /// Plan set (directory) containing the plan, relative to the workspace
    /// `plans/` directory and `/`-separated (e.g. `"portal-programme"`).
    /// `None` for a top-level plan or one outside `plans/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Total tasks declared by the plan.
    #[serde(default)]
    pub tasks_total: usize,
    /// Dependency wave: 0 without `depends_on_plan` prerequisites in the
    /// set, otherwise one more than its latest prerequisite's wave.
    #[serde(default)]
    pub wave: usize,
    /// Plans of the set that must succeed before this one starts.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Plans of the set this one never runs beside, because they write or
    /// build overlapping parts of the working tree. Empty when the run
    /// executes one plan at a time.
    #[serde(default)]
    pub conflicts_with: Vec<String>,
}

/// The plan set selected by the latest runner invocation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanSetState {
    /// Plans in execution order.
    pub plans: Vec<PlanSetEntry>,
    /// Sum of `tasks_total` across the set.
    pub tasks_total: usize,
    /// When the set was loaded (Unix ms); the origin of the run clock.
    pub loaded_at_ms: u64,
}

impl PlanSetState {
    /// Position of `plan_id` in the execution order, if it belongs to the set.
    #[must_use]
    pub fn position(&self, plan_id: &str) -> Option<usize> {
        self.plans.iter().position(|plan| plan.plan_id == plan_id)
    }

    /// Whether every plan in the set has reached a terminal phase.
    ///
    /// An empty set is complete. A member missing from `plans` (for example
    /// after a snapshot rebase) is treated as not yet terminal.
    #[must_use]
    pub fn is_complete(&self, plans: &HashMap<String, PlanState>) -> bool {
        self.plans.iter().all(|entry| {
            plans.get(&entry.plan_id).is_some_and(|plan| {
                !plan.active && (is_terminal_phase(&plan.phase) || plan.phase == "cancelled")
            })
        })
    }
}

/// A single task's live state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskState {
    /// Task identifier.
    pub task_id: String,
    /// Human-readable task title.
    #[serde(default)]
    pub title: String,
    /// Parent plan identifier.
    pub plan_id: String,
    /// Current phase name.
    pub phase: String,
    /// Outcome string, if completed.
    pub outcome: Option<String>,
    /// The failed task that blocked this one, when it will not run because
    /// of it (gap-f59fe9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_by: Option<String>,
    /// Why the task will not run, when it is blocked (gap-f59fe9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    /// When the task's latest run started (Unix ms), stamped as its
    /// `TaskStarted` is applied. `None` until it starts, and for a task that
    /// finished without one.
    #[serde(default)]
    pub started_at_ms: Option<u64>,
    /// When the task's latest run ended (Unix ms), stamped as its first
    /// `TaskCompleted` is applied. `None` before it ends.
    #[serde(default)]
    pub finished_at_ms: Option<u64>,
}

/// A single agent's live state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentState {
    /// Agent identifier.
    pub agent_id: String,
    /// Agent role.
    pub role: String,
    /// Whether the agent is still running.
    pub active: bool,
    /// Byte count of output received so far.
    pub output_bytes: usize,
    /// Model slug (e.g. "claude-sonnet-4-20250514").
    #[serde(default)]
    pub model: String,
    /// Provider label (e.g. "claude-cli", "codex-cli"); empty when unknown.
    #[serde(default)]
    pub provider: String,
    /// Cumulative input tokens.
    #[serde(default)]
    pub input_tokens: u64,
    /// Cumulative output tokens.
    #[serde(default)]
    pub output_tokens: u64,
    /// Cumulative cache-read tokens.
    #[serde(default)]
    pub cache_read_tokens: u64,
    /// Cumulative cache-write tokens.
    #[serde(default)]
    pub cache_write_tokens: u64,
    /// Cumulative cost in USD.
    #[serde(default)]
    pub cost_usd: f64,
    /// Current task being worked on.
    #[serde(default)]
    pub current_task: String,
    /// Current plan being worked on.
    #[serde(default)]
    pub current_plan: String,
    /// Current dispatch attempt number (1-based).
    #[serde(default)]
    pub attempt: u32,
    /// Timestamp (epoch ms) when agent was spawned.
    #[serde(default)]
    pub spawned_at_ms: u64,
    /// Timestamp (epoch ms) of the last event received from this agent.
    #[serde(default)]
    pub last_event_at_ms: u64,
    /// Elapsed milliseconds since the agent was spawned (updated by heartbeat).
    #[serde(default)]
    pub elapsed_ms: u64,
}

/// A single gate verdict projected for dashboard ring-view display.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateVerdictView {
    /// Plan identifier.
    pub plan_id: String,
    /// Task identifier.
    pub task_id: String,
    /// Verify name.
    pub gate: String,
    /// Whether the gate passed.
    pub passed: bool,
    /// Unix timestamp in milliseconds.
    pub ts_millis: u64,
}

/// Gate pipeline currently executing for the live dashboard.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveGateRung {
    pub plan_id: String,
    pub task_id: String,
    pub rung_name: String,
    pub started_at_ms: u64,
}

/// Context required to project a canonical [`foundation::GateVerdict`] into
/// the dashboard ring-view.
pub struct GateVerdictContext {
    /// Plan that owns the task.
    pub plan_id: String,
    /// Task within the plan.
    pub task_id: String,
    /// Event timestamp (epoch milliseconds).
    pub ts_millis: u64,
}

impl From<(&crate::foundation::GateVerdict, GateVerdictContext)> for GateVerdictView {
    fn from((v, ctx): (&crate::foundation::GateVerdict, GateVerdictContext)) -> Self {
        Self {
            plan_id: ctx.plan_id,
            task_id: ctx.task_id,
            gate: v.gate_name.clone(),
            passed: v.passed,
            ts_millis: ctx.ts_millis,
        }
    }
}

/// Recent episode summary for the dashboard.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpisodeSummary {
    /// Stable episode identifier.
    pub episode_id: String,
    /// Agent that produced the episode.
    pub agent_id: String,
    /// Agent role.
    pub role: String,
    /// Whether the episode was successful.
    pub passed: bool,
    /// Unix timestamp in milliseconds.
    pub ts_millis: u64,
}

/// Recent error entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorEntry {
    /// Error message.
    pub message: String,
    /// Unix timestamp in milliseconds.
    pub ts_millis: u64,
}

/// Operator-facing severity for conductor diagnoses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosisSeverity {
    /// Informational guidance.
    #[default]
    Info,
    /// Operator attention recommended.
    Warn,
    /// Immediate intervention recommended.
    Alert,
}

/// A summarized conductor diagnosis surfaced to the dashboard and HTTP API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagnosisSummary {
    /// Stable identifier for deduplication.
    #[serde(default)]
    pub id: String,
    /// When the diagnosis was produced.
    #[serde(default = "default_diagnosis_timestamp")]
    pub ts: DateTime<Utc>,
    /// Severity bucket for UI rendering.
    #[serde(default)]
    pub severity: DiagnosisSeverity,
    /// Short subject line describing what was diagnosed.
    #[serde(default)]
    pub subject: String,
    /// Human-readable detail or excerpt.
    #[serde(default)]
    pub detail: String,
    /// Suggested next action from the conductor.
    #[serde(default)]
    pub suggested_action: Option<String>,
    /// Action already taken automatically, if any.
    #[serde(default)]
    pub intervention_taken: Option<String>,
}

impl Default for DiagnosisSummary {
    fn default() -> Self {
        Self {
            id: String::new(),
            ts: default_diagnosis_timestamp(),
            severity: DiagnosisSeverity::default(),
            subject: String::new(),
            detail: String::new(),
            suggested_action: None,
            intervention_taken: None,
        }
    }
}

/// Summary row for one concluded prompt experiment winner.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExperimentWinnerSummary {
    /// Stable experiment identifier.
    #[serde(default)]
    pub experiment_id: String,
    /// Parameter under test, typically a prompt section or role name.
    #[serde(default)]
    pub parameter: String,
    /// Human-readable winner label shown to the operator.
    #[serde(default)]
    pub winner: String,
    /// Variant identifier for the winning arm.
    #[serde(default)]
    pub winner_variant_id: String,
    /// Winner empirical success rate in `[0.0, 1.0]`.
    #[serde(default)]
    pub win_rate: f64,
    /// Number of trials observed for the winning arm.
    #[serde(default)]
    pub sample_size: u64,
    /// Lower 95% confidence bound for the winner success rate.
    #[serde(default)]
    pub ci_lower: f64,
    /// Upper 95% confidence bound for the winner success rate.
    #[serde(default)]
    pub ci_upper: f64,
    /// Confidence score used to conclude the experiment.
    #[serde(default)]
    pub confidence: f64,
}

/// Shared agent-topology payload used by the TUI and HTTP API.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentTopology {
    /// Flat node roster reported by `roko-serve`.
    #[serde(default)]
    pub nodes: Vec<AgentTopologyNode>,
    /// Directed relationships between agent nodes, when available.
    #[serde(default)]
    pub edges: Vec<AgentTopologyEdge>,
    /// Unix timestamp in seconds for the snapshot.
    #[serde(default)]
    pub timestamp: u64,
}

impl AgentTopology {
    /// Returns `true` when the topology carries no nodes or edges.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.edges.is_empty()
    }
}

/// One node in the shared agent-topology payload.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentTopologyNode {
    /// Stable agent identifier.
    #[serde(default)]
    pub id: String,
    /// Reachable address or card URI, when known.
    #[serde(default)]
    pub address: String,
    /// Count of insights posted by this agent.
    #[serde(default)]
    pub insights_posted: usize,
    /// Count of confirmations emitted by this agent.
    #[serde(default)]
    pub confirmations_given: usize,
    /// Count of challenges emitted by this agent.
    #[serde(default)]
    pub challenges_given: usize,
    /// Aggregate routing weight.
    #[serde(default)]
    pub total_weight: f64,
}

/// One edge in the shared agent-topology payload.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentTopologyEdge {
    /// Source node identifier.
    #[serde(default)]
    pub from: String,
    /// Target node identifier.
    #[serde(default)]
    pub to: String,
    /// Integer edge weight.
    #[serde(default)]
    pub weight: usize,
    /// Logical edge type.
    #[serde(default, rename = "type")]
    pub edge_type: String,
}

/// One bucket of aggregated efficiency telemetry: a span of time, or one plan
/// run in the trend a Graph run publishes as it ends (gap-de0e96), whose
/// buckets carry the run's fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EfficiencyBucket {
    /// Bucket start timestamp in UTC.
    #[serde(default = "default_diagnosis_timestamp")]
    pub start: DateTime<Utc>,
    /// Number of turns recorded in the bucket.
    #[serde(default)]
    pub turns: u64,
    /// Sum of input tokens across the bucket.
    #[serde(default)]
    pub tokens_in: u64,
    /// Sum of output tokens across the bucket.
    #[serde(default)]
    pub tokens_out: u64,
    /// Sum of recorded cost in USD cents.
    #[serde(default)]
    pub cost_usd_cents: u64,
    /// Average latency in milliseconds for turns in the bucket.
    #[serde(default)]
    pub latency_ms_avg: f64,
    /// The plan run a run trend's bucket is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The run's cost in USD, unrounded: model calls and helper calls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// The run's tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks: Option<u64>,
    /// The run's tasks that passed every verify step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_tasks: Option<u64>,
    /// `cost_usd` per verified task; absent when no task passed its checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_per_verified_usd: Option<f64>,
}

impl Default for EfficiencyBucket {
    fn default() -> Self {
        Self {
            start: default_diagnosis_timestamp(),
            turns: 0,
            tokens_in: 0,
            tokens_out: 0,
            cost_usd_cents: 0,
            latency_ms_avg: 0.0,
            run_id: None,
            cost_usd: None,
            tasks: None,
            verified_tasks: None,
            cost_per_verified_usd: None,
        }
    }
}

/// One bucket of aggregated c-factor telemetry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CFactorBucket {
    /// Bucket start timestamp in UTC.
    #[serde(default = "default_diagnosis_timestamp")]
    pub start: DateTime<Utc>,
    /// Number of c-factor snapshots recorded in the bucket.
    #[serde(default)]
    pub samples: u32,
    /// Average overall c-factor score across snapshots in the bucket.
    #[serde(default)]
    pub avg: f64,
    /// Median overall c-factor score across snapshots in the bucket.
    #[serde(default)]
    pub p50: f64,
    /// p95 overall c-factor score across snapshots in the bucket.
    #[serde(default)]
    pub p95: f64,
}

impl Default for CFactorBucket {
    fn default() -> Self {
        Self {
            start: default_diagnosis_timestamp(),
            samples: 0,
            avg: 0.0,
            p50: 0.0,
            p95: 0.0,
        }
    }
}

/// One hourly gate-trend bucket capturing pass/fail counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrendBucket {
    /// Bucket start timestamp in UTC.
    #[serde(default = "default_diagnosis_timestamp")]
    pub start: DateTime<Utc>,
    /// Number of passing verdicts in the bucket.
    #[serde(default)]
    pub pass: u32,
    /// Number of failing verdicts in the bucket.
    #[serde(default)]
    pub fail: u32,
}

impl Default for TrendBucket {
    fn default() -> Self {
        Self {
            start: default_diagnosis_timestamp(),
            pass: 0,
            fail: 0,
        }
    }
}

/// Fixed-width rolling pass/fail buckets for one gate.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrendBuckets {
    /// Width of each bucket in seconds.
    #[serde(default)]
    pub bucket_size_secs: u64,
    /// Buckets ordered from oldest to newest.
    #[serde(default)]
    pub slots: VecDeque<TrendBucket>,
}

impl TrendBuckets {
    /// Create a fixed-width rolling window anchored to `reference`.
    #[must_use]
    pub fn new(bucket_size_secs: u64, bucket_count: usize, reference: DateTime<Utc>) -> Self {
        if bucket_size_secs == 0 || bucket_count == 0 {
            return Self::default();
        }

        let bucket_ms = i64::try_from(bucket_size_secs)
            .unwrap_or(i64::MAX / 1000)
            .saturating_mul(1000);
        let latest_start_ms = current_bucket_start_ms(reference.timestamp_millis(), bucket_ms);
        let oldest_start_ms = latest_start_ms
            .saturating_sub(i64::try_from(bucket_count.saturating_sub(1)).unwrap_or(0) * bucket_ms);

        let slots = (0..bucket_count)
            .map(|idx| TrendBucket {
                start: timestamp_from_millis(
                    oldest_start_ms + i64::try_from(idx).unwrap_or(0) * bucket_ms,
                ),
                ..TrendBucket::default()
            })
            .collect();

        Self {
            bucket_size_secs,
            slots,
        }
    }

    /// Shift the rolling window forward so it covers `reference`.
    pub fn align_to(&mut self, reference: DateTime<Utc>) {
        if self.bucket_size_secs == 0 {
            return;
        }

        let target_len = self.slots.len().max(GATE_TREND_BUCKET_COUNT);
        if self.slots.is_empty() {
            *self = Self::new(self.bucket_size_secs, target_len, reference);
            return;
        }

        let bucket_ms = i64::try_from(self.bucket_size_secs)
            .unwrap_or(i64::MAX / 1000)
            .saturating_mul(1000);
        let latest_start = trend_bucket_start(reference, self.bucket_size_secs);

        while self
            .slots
            .back()
            .is_some_and(|bucket| bucket.start < latest_start)
        {
            self.slots.pop_front();
            let next_start_ms = self
                .slots
                .back()
                .map(|bucket| bucket.start.timestamp_millis().saturating_add(bucket_ms))
                .unwrap_or_else(|| latest_start.timestamp_millis());
            self.slots.push_back(TrendBucket {
                start: timestamp_from_millis(next_start_ms),
                ..TrendBucket::default()
            });
        }

        while self.slots.len() < target_len {
            let first_start_ms = self
                .slots
                .front()
                .map(|bucket| bucket.start.timestamp_millis().saturating_sub(bucket_ms))
                .unwrap_or_else(|| latest_start.timestamp_millis());
            self.slots.push_front(TrendBucket {
                start: timestamp_from_millis(first_start_ms),
                ..TrendBucket::default()
            });
        }
    }

    /// Record a pass/fail observation in the matching bucket.
    pub fn record_gate_result(&mut self, ts: DateTime<Utc>, passed: bool) {
        if self.bucket_size_secs == 0 {
            *self = Self::new(GATE_TREND_BUCKET_SIZE_SECS, GATE_TREND_BUCKET_COUNT, ts);
        }
        self.align_to(ts);
        let bucket_start = trend_bucket_start(ts, self.bucket_size_secs);
        let Some(bucket) = self
            .slots
            .iter_mut()
            .find(|bucket| bucket.start == bucket_start)
        else {
            return;
        };

        if passed {
            bucket.pass = bucket.pass.saturating_add(1);
        } else {
            bucket.fail = bucket.fail.saturating_add(1);
        }
    }
}

/// Lightweight knowledge-entry summary for the dashboard.
///
/// Mirror of the TUI-side `KnowledgeBrowseEntry` that can travel through
/// `DashboardSnapshot` (and therefore through SSE/WS/REST) without pulling
/// heavy HDC vectors from `roko_neuro`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeBrowseEntry {
    /// Entry identifier.
    #[serde(default)]
    pub id: String,
    /// Knowledge category label (e.g. "insight", "heuristic", "pattern").
    #[serde(default)]
    pub kind: String,
    /// Truncated content for preview.
    #[serde(default)]
    pub content_preview: String,
    /// Confidence score 0.0..=1.0.
    #[serde(default)]
    pub confidence: f64,
    /// Tier label (transient, working, consolidated, persistent).
    #[serde(default)]
    pub tier: String,
    /// Topic tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// When the entry was created.
    #[serde(default = "default_diagnosis_timestamp")]
    pub created_at: DateTime<Utc>,
    /// Whether the entry is frozen (cold storage).
    #[serde(default)]
    pub frozen: bool,
}

/// `TaskCompleted` outcome for a task whose failing verification was
/// accepted anyway (a forced accept). Counted apart from passed tasks.
pub const TASK_OUTCOME_ACCEPTED_WITH_FAILURES: &str = "accepted_with_failures";

/// `TaskCompleted` outcome for a task that passed its verify steps.
pub const TASK_OUTCOME_PASSED: &str = "passed";

/// `TaskCompleted` outcome for a task that passed its verify steps apart from
/// tests that failed on the plan run's start commit too (gap-161be1). It
/// counts as passed; the outcome keeps those failures in view.
pub const TASK_OUTCOME_PASSED_WITH_PREEXISTING_FAILURES: &str = "passed_with_preexisting_failures";

/// `TaskCompleted` outcome for a task that completed without any verify step
/// judging it. Counted apart from passed tasks.
pub const TASK_OUTCOME_UNVERIFIED: &str = "unverified";

/// `TaskCompleted` outcome for a task whose work was already there: its
/// attempt changed nothing, and its verify steps passed on the tree as it was
/// (gap-9eb1e1). Counted apart from passed tasks.
pub const TASK_OUTCOME_ALREADY_SATISFIED: &str = "already_satisfied";

/// Outcome of a task that will not run: a task it depends on failed, or it
/// did not start (gap-f59fe9). Counted as neither done nor failed.
pub const TASK_OUTCOME_BLOCKED: &str = "blocked";

/// Outcome of a task that was still running when its run ended other than by
/// cancellation, which `RunCompleted` gives it (bug-60ccba). Counted as
/// failed: it did not finish.
pub const TASK_OUTCOME_INTERRUPTED: &str = "interrupted";

/// Outcome of a task that a stop cut off: its run was cancelled while it ran,
/// or the operator stopped it (bug-1d09e8). Counted as neither done nor
/// failed: a cancel is the person's choice, and a resume runs the task again.
pub const TASK_OUTCOME_CANCELLED: &str = "cancelled";

/// How a `TaskCompleted` outcome counts in the dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskOutcomeClass {
    /// The task completed and passed its verify steps.
    Passed,
    /// The task failed, errored, halted, or was interrupted by a run that
    /// ended other than by cancellation.
    Failed,
    /// The task completed although its verification failed.
    AcceptedWithFailures,
    /// The task's work was already there: its attempt changed nothing, and
    /// its verify steps passed on the tree as it was.
    AlreadySatisfied,
    /// The task completed, but no verify step judged it.
    Unverified,
    /// The task never ran: it was skipped or its condition was not met.
    Skipped,
    /// The task will not run: a task it depends on failed, or it did not
    /// start (gap-f59fe9). Neither done nor failed.
    Blocked,
    /// A stop cut the task off: its run was cancelled while it ran, or the
    /// operator stopped it (bug-1d09e8). Neither done nor failed.
    Cancelled,
}

/// Classify a `TaskCompleted` outcome string.
///
/// Only an outcome that names a pass (`passed`,
/// `passed_with_preexisting_failures`, or a legacy `success` or `succeeded`)
/// counts as passed. A skipped task is not a pass, a blocked or cancelled task
/// is neither done nor failed, a failure (an interrupted task included) is
/// failed, and any other outcome, `unverified` included, is unverified.
/// Accepted-with-failures, already-satisfied, blocked and the passes are
/// matched exactly before failures: two of them contain "fail".
#[must_use]
pub fn classify_task_outcome(outcome: &str) -> TaskOutcomeClass {
    let lower = outcome.to_ascii_lowercase();
    if lower == TASK_OUTCOME_ACCEPTED_WITH_FAILURES {
        TaskOutcomeClass::AcceptedWithFailures
    } else if lower == TASK_OUTCOME_ALREADY_SATISFIED {
        TaskOutcomeClass::AlreadySatisfied
    } else if lower == TASK_OUTCOME_BLOCKED {
        TaskOutcomeClass::Blocked
    } else if lower.contains("skipped") || lower == "unknown" {
        TaskOutcomeClass::Skipped
    } else if lower == TASK_OUTCOME_PASSED
        || lower == TASK_OUTCOME_PASSED_WITH_PREEXISTING_FAILURES
        || lower == "succeeded"
        || lower.starts_with("success")
    {
        TaskOutcomeClass::Passed
    } else if lower.contains("cancel") {
        TaskOutcomeClass::Cancelled
    } else if ["fail", "error", "halt", "interrupt"]
        .iter()
        .any(|word| lower.contains(word))
    {
        TaskOutcomeClass::Failed
    } else {
        TaskOutcomeClass::Unverified
    }
}

/// Latest output retained for one verify step (gate) of one task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskGateOutput {
    /// Parent plan identifier.
    pub plan_id: String,
    /// Task identifier.
    pub task_id: String,
    /// Gate (verify step) that produced the output.
    pub gate: String,
    /// Whether that gate passed.
    pub passed: bool,
    /// Bounded output: a leading `$ command` line (when published) plus tail.
    pub lines: Vec<String>,
}

/// One recent failing gate verdict surfaced in the dashboard.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FailureEntry {
    /// When the gate failed.
    #[serde(default = "default_diagnosis_timestamp")]
    pub ts: DateTime<Utc>,
    /// Parent plan identifier when known.
    #[serde(default)]
    pub plan_id: String,
    /// Task identifier when known.
    #[serde(default)]
    pub task_id: String,
    /// Verify name.
    #[serde(default)]
    pub gate: String,
    /// Short failure summary or reason when available.
    #[serde(default)]
    pub summary: String,
    /// Optional artifacts directory or file path associated with the failure.
    #[serde(default)]
    pub artifacts: Option<PathBuf>,
}

/// One entry in the dashboard event log (for the Events tab).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardEventLogEntry {
    /// Unix timestamp in milliseconds.
    #[serde(default)]
    pub timestamp_ms: u64,
    /// Event type label.
    #[serde(default)]
    pub event_type: String,
    /// Plan identifier when applicable.
    #[serde(default)]
    pub plan_id: String,
    /// Task identifier when applicable.
    #[serde(default)]
    pub task_id: String,
    /// Human-readable message.
    #[serde(default)]
    pub message: String,
}

/// One unresolved Inbox item retained in the materialized dashboard state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxItemState {
    pub item_id: String,
    pub category: InboxCategory,
    pub urgency: UrgencyLevel,
    pub summary: String,
    pub received_at_ms: u64,
    #[serde(default)]
    pub defer_until: Option<String>,
}

/// The full materialized dashboard state.
///
/// Updated atomically by `StateHub` (in `roko-cli`) via
/// `watch::Sender::send_modify`. Consumers (TUI, web, API) borrow this
/// through a `watch::Receiver` for zero-copy reads.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DashboardSnapshot {
    /// Immutable wall-clock duration once the latest runner invocation is
    /// terminal. `None` means the run is idle or still active.
    #[serde(default)]
    pub run_duration_ms: Option<u64>,
    /// Terminal outcome for the latest runner invocation.
    #[serde(default)]
    pub run_outcome: Option<String>,
    /// Whether terminal cleanup left exact runtime ownership for recovery.
    #[serde(default)]
    pub run_cleanup_degraded: bool,
    /// PIDs retained by terminal settlement for startup orphan cleanup.
    #[serde(default)]
    pub surviving_agent_pids: Vec<u32>,
    /// Plan set announced by the latest runner invocation, if any.
    #[serde(default)]
    pub plan_set: Option<PlanSetState>,
    /// Active and recently completed plans.
    pub plans: HashMap<String, PlanState>,
    /// Active tasks keyed by `"{plan_id}/{task_id}"`.
    pub tasks: HashMap<String, TaskState>,
    /// Active agents keyed by agent_id.
    pub agents: HashMap<String, AgentState>,
    /// Recent gate verdicts (ring of last 256).
    pub gates: Vec<GateVerdictView>,
    /// Recent conductor diagnoses (ring of last 50).
    #[serde(default)]
    pub diagnoses: VecDeque<DiagnosisSummary>,
    /// Concluded prompt experiment winners rendered on the Learning tab.
    #[serde(default)]
    pub experiment_winners: Vec<ExperimentWinnerSummary>,
    /// Latest fetched agent-topology payload for the Agents tab.
    #[serde(default)]
    pub agent_topology: AgentTopology,
    /// Recent efficiency trend buckets for dashboard charts.
    #[serde(default)]
    pub efficiency_trend: Vec<EfficiencyBucket>,
    /// Recent c-factor trend buckets for dashboard charts.
    #[serde(default)]
    pub cfactor_trend: Vec<CFactorBucket>,
    /// Rolling per-gate pass/fail timelines over the last 24 hours.
    #[serde(default)]
    pub gate_trends: HashMap<String, TrendBuckets>,
    /// Recent failing verdicts across all gates.
    #[serde(default)]
    pub gate_recent_failures: Vec<FailureEntry>,
    /// Recent episode summaries (ring of last 128).
    #[serde(default)]
    pub episodes: VecDeque<EpisodeSummary>,
    /// Recent errors (ring of last 64).
    pub errors: Vec<ErrorEntry>,
    /// Orchestrator event log (ring of last 200).
    #[serde(default)]
    pub event_log: VecDeque<DashboardEventLogEntry>,
    /// Live task output lines keyed by task_id (ring of 50 per task).
    #[serde(default)]
    pub task_outputs: HashMap<String, VecDeque<String>>,
    /// Cascade router state as opaque JSON (avoids roko-learn dep).
    #[serde(default)]
    pub cascade_router_json: String,
    /// Adaptive gate threshold state as opaque JSON.
    #[serde(default)]
    pub gate_thresholds_json: String,
    /// Marketplace jobs for the Marketplace (F8) tab.
    #[serde(default)]
    pub marketplace_jobs: Vec<crate::job::MarketplaceJob>,
    /// Knowledge entries for the Inspect (F7) tab.
    #[serde(default)]
    pub knowledge_entries: Vec<KnowledgeBrowseEntry>,
    /// Total paid feed and metered-session payments received.
    #[serde(default)]
    pub payment_count: u64,
    /// Cumulative KORAI received through payment protocols.
    #[serde(default)]
    pub total_payment_korai: f64,
    /// Payment count grouped by protocol name.
    #[serde(default)]
    pub payments_by_protocol: HashMap<String, u64>,
    /// Total completed settlement operations.
    #[serde(default)]
    pub settlement_count: u64,
    /// Unresolved human-attention items keyed by stable item id.
    #[serde(default)]
    pub inbox_items: HashMap<String, InboxItemState>,
    /// Terminal item ids retained to make replay and retry idempotent.
    #[serde(default)]
    pub inbox_resolved_ids: HashSet<String>,
    /// Number of unresolved Inbox items.
    #[serde(default)]
    pub inbox_pending_count: usize,
    /// Latest Daimon affect state from the runner.
    #[serde(default)]
    pub affect: Option<AffectSnapshot>,
    /// Gate output lines from rung executions (bounded to 500).
    #[serde(default)]
    pub gate_output_lines: VecDeque<String>,
    /// Latest output of each verify step, retained per task and gate
    /// (bounded), so a failure's detail outlives later gates of the same task
    /// and of other tasks. `gate_output_lines` remains the live view of the
    /// most recent rung.
    #[serde(default)]
    pub task_gate_outputs: VecDeque<TaskGateOutput>,
    /// Gate pipeline currently in progress, cleared on the next verdict.
    #[serde(default)]
    pub active_gate_rung: Option<ActiveGateRung>,
    /// Rolling ring of recent token counts from efficiency events (bounded to 120).
    #[serde(default)]
    pub token_event_ring: VecDeque<u64>,
    /// Remaining ETA minutes from the critical-path computation.
    #[serde(default)]
    pub critical_path_eta_minutes: Option<u32>,
    /// Overall counts.
    pub stats: SnapshotStats,
}

/// Aggregate counters.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SnapshotStats {
    /// Number of plans currently executing.
    pub plans_active: usize,
    /// Number of plans that completed successfully.
    pub plans_completed: usize,
    /// Number of plans that failed.
    pub plans_failed: usize,
    /// Number of tasks currently executing.
    pub tasks_active: usize,
    /// Number of tasks that passed their verify steps.
    pub tasks_completed: usize,
    /// Number of tasks that failed.
    pub tasks_failed: usize,
    /// Number of tasks accepted although their verification failed. Counted
    /// apart from `tasks_completed`; plan progress still treats them as done.
    #[serde(default)]
    pub tasks_accepted_with_failures: usize,
    /// Number of tasks whose work was already there: their attempt changed
    /// nothing and their verify steps passed on the tree as it was. Counted
    /// apart from `tasks_completed`.
    #[serde(default)]
    pub tasks_already_satisfied: usize,
    /// Number of tasks that completed without any verify step judging them.
    /// Counted apart from `tasks_completed`.
    #[serde(default)]
    pub tasks_unverified: usize,
    /// Number of tasks that never ran. Counted apart from `tasks_completed`.
    #[serde(default)]
    pub tasks_skipped: usize,
    /// Number of agents currently running.
    pub agents_active: usize,
    /// Number of gates that passed.
    pub gates_passed: usize,
    /// Number of gates that failed.
    pub gates_failed: usize,
    /// Total errors recorded.
    pub errors_total: usize,
    /// Total episodes recorded.
    #[serde(default)]
    pub episodes_total: usize,
    /// Cumulative cost in USD across all agents.
    #[serde(default)]
    pub cost_usd_total: f64,
    /// Cumulative input tokens across all agents.
    #[serde(default)]
    pub total_input_tokens: u64,
    /// Cumulative output tokens across all agents.
    #[serde(default)]
    pub total_output_tokens: u64,
    /// Cumulative cache-read tokens across all agents.
    #[serde(default)]
    pub total_cache_read_tokens: u64,
    /// Cumulative cache-write tokens across all agents.
    #[serde(default)]
    pub total_cache_write_tokens: u64,
}

// ---------------------------------------------------------------------------
// Ring buffer limits
// ---------------------------------------------------------------------------

const MAX_GATES: usize = 256;
const MAX_DIAGNOSES: usize = 50;
const MAX_ERRORS: usize = 64;
const MAX_GATE_FAILURES: usize = 50;
const MAX_EPISODES: usize = 128;
const MAX_EVENT_LOG: usize = 200;
const MAX_TASK_OUTPUT_LINES: usize = 50;
const MAX_GATE_OUTPUT_LINES: usize = 500;
/// Gate outputs retained in `task_gate_outputs`, one per task and verify step.
const MAX_TASK_GATE_OUTPUTS: usize = 128;
/// Verify steps whose output is retained per task.
const MAX_TASK_GATE_STEPS: usize = 8;
/// Output lines retained per verify step.
const MAX_TASK_GATE_OUTPUT_LINES: usize = 60;
/// Output tail lines folded into a failure summary.
const FAILURE_SUMMARY_TAIL_LINES: usize = 3;
/// Upper bound on a failure summary, in characters.
const FAILURE_SUMMARY_MAX_CHARS: usize = 400;
const MAX_TOKEN_EVENT_RING: usize = 120;
const GATE_TREND_BUCKET_SIZE_SECS: u64 = 60 * 60;
const GATE_TREND_BUCKET_COUNT: usize = 24;

// ---------------------------------------------------------------------------
// apply()
// ---------------------------------------------------------------------------

impl DashboardSnapshot {
    fn push_event_log(
        &mut self,
        timestamp_ms: u64,
        event_type: String,
        plan_id: String,
        task_id: String,
        message: String,
    ) {
        while self.event_log.len() >= MAX_EVENT_LOG {
            self.event_log.pop_front();
        }
        self.event_log.push_back(DashboardEventLogEntry {
            timestamp_ms,
            event_type,
            plan_id,
            task_id,
            message,
        });
    }

    /// Raise `plan_id`'s task total to the number of its tasks seen so far.
    ///
    /// `PlanStarted` is authoritative when it supplied a nonzero total. For
    /// legacy/partial streams that started at zero, unique observed tasks
    /// provide a monotonic lower bound without double-counting repeated
    /// starts.
    fn grow_plan_task_total(&mut self, plan_id: &str) {
        let observed_tasks = self
            .tasks
            .values()
            .filter(|task| task.plan_id == plan_id)
            .count();
        if let Some(plan) = self.plans.get_mut(plan_id) {
            plan.tasks_total = plan.tasks_total.max(observed_tasks);
        }
    }

    /// Count a task that settled in `class` into the run's and `plan_id`'s
    /// totals, or, when `add` is false, take it back out: a task first seen
    /// skipped can turn out to be blocked (gap-f59fe9). A blocked task counts
    /// as neither done nor failed.
    fn count_settled(&mut self, plan_id: &str, class: TaskOutcomeClass, add: bool) {
        let step = |count: &mut usize| {
            *count = if add {
                count.saturating_add(1)
            } else {
                count.saturating_sub(1)
            };
        };
        let stats = &mut self.stats;
        let plan = self.plans.get_mut(plan_id);
        match class {
            TaskOutcomeClass::Failed => {
                step(&mut stats.tasks_failed);
                if let Some(plan) = plan {
                    step(&mut plan.tasks_failed);
                }
            }
            TaskOutcomeClass::AcceptedWithFailures => {
                step(&mut stats.tasks_accepted_with_failures);
                if let Some(plan) = plan {
                    step(&mut plan.tasks_done);
                    step(&mut plan.tasks_accepted_with_failures);
                }
            }
            TaskOutcomeClass::Passed => {
                step(&mut stats.tasks_completed);
                if let Some(plan) = plan {
                    step(&mut plan.tasks_done);
                    step(&mut plan.tasks_passed);
                }
            }
            TaskOutcomeClass::AlreadySatisfied => {
                step(&mut stats.tasks_already_satisfied);
                if let Some(plan) = plan {
                    step(&mut plan.tasks_done);
                    step(&mut plan.tasks_already_satisfied);
                }
            }
            TaskOutcomeClass::Unverified => {
                step(&mut stats.tasks_unverified);
                if let Some(plan) = plan {
                    step(&mut plan.tasks_done);
                    step(&mut plan.tasks_unverified);
                }
            }
            TaskOutcomeClass::Skipped => {
                step(&mut stats.tasks_skipped);
                if let Some(plan) = plan {
                    step(&mut plan.tasks_done);
                    step(&mut plan.tasks_skipped);
                }
            }
            TaskOutcomeClass::Blocked | TaskOutcomeClass::Cancelled => {}
        }
    }

    /// Whether an announced plan set has every member in a terminal phase.
    ///
    /// `false` when no runner announced a plan set.
    #[must_use]
    pub fn plan_set_complete(&self) -> bool {
        self.plan_set
            .as_ref()
            .is_some_and(|set| set.is_complete(&self.plans))
    }

    /// SPENT (design system §4.8) for the run the snapshot shows, in USD:
    /// [`PlanDisplayState::spent_usd`] summed over the announced plan set's
    /// plans, or over every plan the snapshot knows when no runner announced
    /// a set. A long-lived hub keeps the plans of earlier runs; they are not
    /// this run's.
    #[must_use]
    pub fn run_spent_usd(&self) -> f64 {
        match &self.plan_set {
            Some(set) => set
                .plans
                .iter()
                .filter_map(|entry| self.plans.get(&entry.plan_id))
                .map(PlanDisplayState::spent_usd)
                .sum(),
            None => self.plans.values().map(PlanDisplayState::spent_usd).sum(),
        }
    }

    /// Apply a single event, mutating the snapshot in place.
    ///
    /// This is called inside `watch::Sender::send_modify` so that all
    /// subscribers see a consistent view after each event.
    pub fn apply(&mut self, event: &DashboardEvent) {
        self.apply_with_ts(event, current_ts_millis());
    }

    /// Apply with an explicit timestamp (for testing).
    pub fn apply_with_ts(&mut self, event: &DashboardEvent, ts: u64) {
        match event {
            DashboardEvent::PlanStarted {
                plan_id,
                tasks_total,
            } => {
                self.run_duration_ms = None;
                self.run_outcome = None;
                self.run_cleanup_degraded = false;
                self.surviving_agent_pids.clear();
                let plan = self
                    .plans
                    .entry(plan_id.clone())
                    .or_insert_with(|| PlanState {
                        plan_id: plan_id.clone(),
                        ..Default::default()
                    });
                if !plan.active {
                    self.stats.plans_active += 1;
                    // The run's clock starts here; a repeated start of a
                    // running plan leaves it alone.
                    plan.started_at_ms = Some(ts);
                    plan.finished_at_ms = None;
                    plan.plan_checks.clear();
                }
                plan.phase = "started".into();
                plan.tasks_total = plan.tasks_total.max(*tasks_total);
                plan.active = true;
            }
            DashboardEvent::PlanSetLoaded { plans } => {
                // A new invocation: clear the previous terminal run state so
                // the run clock runs from this load until the run ends.
                self.run_duration_ms = None;
                self.run_outcome = None;
                self.run_cleanup_degraded = false;
                self.surviving_agent_pids.clear();
                for entry in plans {
                    let plan =
                        self.plans
                            .entry(entry.plan_id.clone())
                            .or_insert_with(|| PlanState {
                                plan_id: entry.plan_id.clone(),
                                ..Default::default()
                            });
                    // Never clobber a plan another runner is executing.
                    if plan.active {
                        continue;
                    }
                    plan.phase = PLAN_SET_PENDING_PHASE.into();
                    plan.tasks_total = entry.tasks_total;
                    plan.tasks_done = 0;
                    plan.tasks_failed = 0;
                    plan.tasks_accepted_with_failures = 0;
                    plan.tasks_passed = 0;
                    plan.tasks_already_satisfied = 0;
                    plan.tasks_unverified = 0;
                    plan.tasks_skipped = 0;
                    plan.started_at_ms = None;
                    plan.finished_at_ms = None;
                    plan.cost_usd = 0.0;
                    plan.carried_usd = 0.0;
                    plan.live_tries.clear();
                    plan.plan_checks.clear();
                }
                self.plan_set = Some(PlanSetState {
                    tasks_total: plans.iter().map(|entry| entry.tasks_total).sum(),
                    plans: plans.clone(),
                    loaded_at_ms: ts,
                });
            }
            DashboardEvent::PlanCompleted { plan_id, success } => {
                let mut was_active = false;
                let mut newly_terminal = false;
                if let Some(plan) = self.plans.get_mut(plan_id) {
                    was_active = plan.active;
                    // A plan-set member that never started (blocked by a
                    // failed prerequisite, or rejected before execution) is
                    // terminal too.
                    newly_terminal = plan.active || plan.phase == PLAN_SET_PENDING_PHASE;
                    // A repeated completion keeps the first end time.
                    if newly_terminal {
                        plan.finished_at_ms = Some(ts);
                    }
                    plan.active = false;
                    plan.phase = if *success {
                        "completed".into()
                    } else {
                        "failed".into()
                    };
                }
                if was_active {
                    self.stats.plans_active = self.stats.plans_active.saturating_sub(1);
                }
                if newly_terminal {
                    if *success {
                        self.stats.plans_completed += 1;
                    } else {
                        self.stats.plans_failed += 1;
                    }
                }
            }
            DashboardEvent::RunCompleted {
                outcome,
                duration_ms,
                cleanup_degraded,
                surviving_agent_ids,
                surviving_agent_pids,
                ..
            } => {
                // Preserve the first terminal duration for this invocation.
                // Duplicate terminal publications and event-log replay must
                // never make elapsed time move again.
                if self.run_duration_ms.is_none() {
                    self.run_duration_ms = Some(*duration_ms);
                    self.run_outcome = Some(outcome.clone());
                }
                self.run_cleanup_degraded = *cleanup_degraded;
                self.surviving_agent_pids.clone_from(surviving_agent_pids);
                for plan in self.plans.values_mut().filter(|plan| plan.active) {
                    plan.active = false;
                    plan.finished_at_ms = Some(ts);
                    plan.phase = match outcome.as_str() {
                        "succeeded" => "completed",
                        "cancelled" => "cancelled",
                        _ => "failed",
                    }
                    .into();
                }
                // A task still running when the run ends did not finish: it
                // ends with the run, cancelled or interrupted, never passed
                // (bug-60ccba). Only an interrupted one counts as failed
                // (bug-1d09e8).
                let task_outcome = if outcome == "cancelled" {
                    TASK_OUTCOME_CANCELLED
                } else {
                    TASK_OUTCOME_INTERRUPTED
                };
                let mut ended = Vec::new();
                for task in self.tasks.values_mut() {
                    if task.outcome.is_none() {
                        task.phase = task_outcome.into();
                        task.outcome = Some(task_outcome.into());
                        task.finished_at_ms = Some(ts);
                        ended.push(task.plan_id.clone());
                    }
                }
                self.stats.tasks_active = self.stats.tasks_active.saturating_sub(ended.len());
                for plan_id in ended {
                    self.count_settled(&plan_id, classify_task_outcome(task_outcome), true);
                }
                for agent in self.agents.values_mut() {
                    agent.active =
                        *cleanup_degraded && surviving_agent_ids.contains(&agent.agent_id);
                    agent.last_event_at_ms = ts;
                }
                self.stats.plans_active = 0;
                self.stats.agents_active =
                    self.agents.values().filter(|agent| agent.active).count();
            }
            DashboardEvent::TaskStarted {
                plan_id,
                task_id,
                title,
                phase,
            } => {
                let key = format!("{plan_id}/{task_id}");
                let newly_active = self
                    .tasks
                    .get(&key)
                    .is_none_or(|task| task.outcome.is_some());
                // A repeated start of a running task keeps its clock.
                let started_at_ms = self
                    .tasks
                    .get(&key)
                    .filter(|task| task.outcome.is_none())
                    .and_then(|task| task.started_at_ms)
                    .unwrap_or(ts);
                self.tasks.insert(
                    key,
                    TaskState {
                        task_id: task_id.clone(),
                        title: title.clone(),
                        plan_id: plan_id.clone(),
                        phase: phase.clone(),
                        outcome: None,
                        blocked_by: None,
                        blocked_reason: None,
                        started_at_ms: Some(started_at_ms),
                        finished_at_ms: None,
                    },
                );
                if newly_active {
                    self.stats.tasks_active += 1;
                }
                self.grow_plan_task_total(plan_id);
                // Note: current_task / current_plan are now set directly from
                // the structured fields in AgentSpawned, so we don't need the
                // stale heuristic that tried to match by prefix.
            }
            DashboardEvent::TaskCompleted {
                plan_id,
                task_id,
                outcome,
            } => {
                let key = format!("{plan_id}/{task_id}");
                let class = classify_task_outcome(outcome);
                // A task that never ran (skipped), or ran between two status
                // polls, finishes without a `TaskStarted`. It counts too.
                let (newly_terminal, was_active) = match self.tasks.get_mut(&key) {
                    Some(task) => {
                        let was_active = task.outcome.is_none();
                        // A blocked task counted nothing, so the outcome of a
                        // later run that settles it counts (gap-f59fe9).
                        let newly_terminal =
                            was_active || task.outcome.as_deref() == Some(TASK_OUTCOME_BLOCKED);
                        // A repeated completion keeps the first end time.
                        if newly_terminal {
                            task.finished_at_ms = Some(ts);
                        }
                        task.phase = "completed".into();
                        task.outcome = Some(outcome.clone());
                        task.blocked_by = None;
                        task.blocked_reason = None;
                        (newly_terminal, was_active)
                    }
                    None => {
                        self.tasks.insert(
                            key,
                            TaskState {
                                task_id: task_id.clone(),
                                title: String::new(),
                                plan_id: plan_id.clone(),
                                phase: "completed".into(),
                                outcome: Some(outcome.clone()),
                                blocked_by: None,
                                blocked_reason: None,
                                started_at_ms: None,
                                finished_at_ms: Some(ts),
                            },
                        );
                        self.grow_plan_task_total(plan_id);
                        (true, false)
                    }
                };
                if newly_terminal {
                    if was_active {
                        self.stats.tasks_active = self.stats.tasks_active.saturating_sub(1);
                    }
                    self.count_settled(plan_id, class, true);
                }
            }
            DashboardEvent::TaskBlocked {
                plan_id,
                task_id,
                title,
                blocked_by,
                reason,
            } => {
                let key = format!("{plan_id}/{task_id}");
                // The task may be listed already: as active, or as skipped
                // once the status poll saw its node settle. Take back what
                // that counted.
                let previous = self.tasks.get(&key).map(|task| task.outcome.clone());
                match &previous {
                    Some(None) => {
                        self.stats.tasks_active = self.stats.tasks_active.saturating_sub(1);
                    }
                    Some(Some(outcome)) => {
                        self.count_settled(plan_id, classify_task_outcome(outcome), false);
                    }
                    None => {}
                }
                let task = self.tasks.entry(key).or_insert_with(|| TaskState {
                    task_id: task_id.clone(),
                    title: String::new(),
                    plan_id: plan_id.clone(),
                    phase: String::new(),
                    outcome: None,
                    blocked_by: None,
                    blocked_reason: None,
                    started_at_ms: None,
                    finished_at_ms: None,
                });
                if task.title.is_empty() {
                    task.title.clone_from(title);
                }
                task.phase = TASK_OUTCOME_BLOCKED.into();
                task.outcome = Some(TASK_OUTCOME_BLOCKED.into());
                task.blocked_by.clone_from(blocked_by);
                task.blocked_reason = (!reason.is_empty()).then(|| reason.clone());
                if previous.is_none() {
                    self.grow_plan_task_total(plan_id);
                }
            }
            DashboardEvent::TaskPhaseChanged {
                plan_id,
                task_id,
                new_phase,
                ..
            } => {
                let key = format!("{plan_id}/{task_id}");
                if let Some(task) = self.tasks.get_mut(&key) {
                    task.phase = new_phase.clone();
                }
            }
            DashboardEvent::AgentSpawned {
                agent_id,
                plan_id,
                task_id,
                attempt,
                role,
                model,
                provider,
            } => {
                if model.trim().is_empty() {
                    self.push_event_log(
                        ts,
                        "validation_warning".to_string(),
                        String::new(),
                        String::new(),
                        format!("AgentSpawned for '{agent_id}' had an empty model"),
                    );
                }

                // Only increment the counter if this is a genuinely new agent,
                // or if an existing agent is being re-activated after completion.
                let entry = self.agents.entry(agent_id.clone());
                match entry {
                    std::collections::hash_map::Entry::Occupied(mut e) => {
                        let agent = e.get_mut();
                        if !agent.active {
                            self.stats.agents_active += 1;
                        }
                        agent.active = true;
                        if !role.is_empty() {
                            agent.role.clone_from(role);
                        } else if agent.role.is_empty() {
                            // Fallback: use model name so Token Burn doesn't show "unknown".
                            if !model.is_empty() {
                                agent.role.clone_from(model);
                            } else {
                                agent.role = "impl".to_string();
                            }
                        }
                        if !model.is_empty() {
                            agent.model.clone_from(model);
                        }
                        if !provider.is_empty() {
                            agent.provider.clone_from(provider);
                        }
                        // Re-stamp spawn time on reactivation; update liveness.
                        agent.spawned_at_ms = ts;
                        agent.last_event_at_ms = ts;
                        // Set structured identity from the event fields.
                        if !plan_id.is_empty() {
                            agent.current_plan.clone_from(plan_id);
                        }
                        if !task_id.is_empty() {
                            agent.current_task.clone_from(task_id);
                        }
                        if *attempt > 0 {
                            agent.attempt = *attempt;
                        }
                        // Preserve accumulated tokens/cost — don't reset.
                    }
                    std::collections::hash_map::Entry::Vacant(e) => {
                        self.stats.agents_active += 1;
                        let effective_role = if role.is_empty() {
                            if !model.is_empty() {
                                model.clone()
                            } else {
                                "impl".to_string()
                            }
                        } else {
                            role.clone()
                        };
                        e.insert(AgentState {
                            agent_id: agent_id.clone(),
                            role: effective_role,
                            active: true,
                            output_bytes: 0,
                            model: model.clone(),
                            provider: provider.clone(),
                            input_tokens: 0,
                            output_tokens: 0,
                            cache_read_tokens: 0,
                            cache_write_tokens: 0,
                            cost_usd: 0.0,
                            current_task: task_id.clone(),
                            current_plan: plan_id.clone(),
                            attempt: *attempt,
                            spawned_at_ms: ts,
                            last_event_at_ms: ts,
                            elapsed_ms: 0,
                        });
                    }
                }
            }
            DashboardEvent::AgentOutput {
                agent_id, content, ..
            } => {
                if let Some(agent) = self.agents.get_mut(agent_id) {
                    agent.output_bytes += content.len();
                    agent.last_event_at_ms = ts;
                    let task_key = agent.current_task.clone();
                    if !task_key.is_empty() {
                        let ring = self.task_outputs.entry(task_key).or_default();
                        for line in content.lines() {
                            if ring.len() >= MAX_TASK_OUTPUT_LINES {
                                ring.pop_front();
                            }
                            ring.push_back(line.to_string());
                        }
                    }
                }
            }
            DashboardEvent::GateResult {
                plan_id,
                task_id,
                gate,
                passed,
                output_text,
            } => {
                self.active_gate_rung = None;
                if let Some(output) = output_text {
                    retain_task_gate_output(self, plan_id, task_id, gate, *passed, output);
                    self.gate_output_lines.clear();
                    let lines = output
                        .lines()
                        .rev()
                        .take(MAX_GATE_OUTPUT_LINES)
                        .collect::<Vec<_>>();
                    for line in lines.into_iter().rev() {
                        self.gate_output_lines.push_back(line.to_string());
                    }
                }
                if *passed {
                    self.stats.gates_passed += 1;
                } else {
                    self.stats.gates_failed += 1;
                }
                if self.gates.len() >= MAX_GATES {
                    self.gates.remove(0);
                }
                self.gates.push(GateVerdictView {
                    plan_id: plan_id.clone(),
                    task_id: task_id.clone(),
                    gate: gate.clone(),
                    passed: *passed,
                    ts_millis: ts,
                });
                record_gate_trend(self, gate, diagnosis_timestamp_from_ms(ts), *passed);
                if !passed {
                    push_gate_failure(
                        self,
                        FailureEntry {
                            ts: diagnosis_timestamp_from_ms(ts),
                            plan_id: plan_id.clone(),
                            task_id: task_id.clone(),
                            gate: gate.clone(),
                            summary: gate_failure_summary(output_text.as_deref()),
                            artifacts: None,
                        },
                    );
                }
            }
            DashboardEvent::GateOutputLine { line, .. } => {
                if self.gate_output_lines.len() >= MAX_GATE_OUTPUT_LINES {
                    self.gate_output_lines.pop_front();
                }
                self.gate_output_lines.push_back(line.clone());
            }
            DashboardEvent::PhaseTransition { plan_id, to, .. } => {
                if let Some(plan) = self.plans.get_mut(plan_id) {
                    plan.phase = to.clone();
                }
            }
            DashboardEvent::EfficiencyEvent {
                plan_id,
                task_id,
                attempt,
                metric,
                value,
            } => {
                // Update per-agent token/cost stats when the metric carries them.
                // The metric field encodes the metric name; we match known names.
                let agent_key = self.find_agent_key_for_task_at(plan_id, task_id, ts);
                match metric.as_str() {
                    "input_tokens" => {
                        if let Some(agent) =
                            agent_key.as_deref().and_then(|k| self.agents.get_mut(k))
                        {
                            agent.input_tokens += *value as u64;
                            agent.last_event_at_ms = ts;
                        }
                        self.stats.total_input_tokens += *value as u64;
                        if self.token_event_ring.len() >= MAX_TOKEN_EVENT_RING {
                            self.token_event_ring.pop_front();
                        }
                        self.token_event_ring.push_back(*value as u64);
                    }
                    "output_tokens" => {
                        if let Some(agent) =
                            agent_key.as_deref().and_then(|k| self.agents.get_mut(k))
                        {
                            agent.output_tokens += *value as u64;
                            agent.last_event_at_ms = ts;
                        }
                        self.stats.total_output_tokens += *value as u64;
                        if self.token_event_ring.len() >= MAX_TOKEN_EVENT_RING {
                            self.token_event_ring.pop_front();
                        }
                        self.token_event_ring.push_back(*value as u64);
                    }
                    "cache_read_tokens" => {
                        if let Some(agent) =
                            agent_key.as_deref().and_then(|k| self.agents.get_mut(k))
                        {
                            agent.cache_read_tokens += *value as u64;
                        }
                        self.stats.total_cache_read_tokens += *value as u64;
                    }
                    "cache_write_tokens" => {
                        if let Some(agent) =
                            agent_key.as_deref().and_then(|k| self.agents.get_mut(k))
                        {
                            agent.cache_write_tokens += *value as u64;
                        }
                        self.stats.total_cache_write_tokens += *value as u64;
                    }
                    // A side call's cost is its task's and plan's spend too
                    // (bug-11e54b).
                    name if name == "cost_usd" || side_call_role(name).is_some() => {
                        if let Some(agent) =
                            agent_key.as_deref().and_then(|k| self.agents.get_mut(k))
                        {
                            agent.cost_usd += value;
                            agent.last_event_at_ms = ts;
                        }
                        // While a plan runs, every cost that names it is its
                        // run's, whatever spent it. Spend outside a run (a
                        // plan revision, say) counts only in the total.
                        if let Some(plan) = self.plans.get_mut(plan_id).filter(|plan| plan.active) {
                            plan.cost_usd += value;
                            if name == "cost_usd" {
                                // A try's cost row names it: from here its
                                // cost counts in place of its calls.
                                if let Some(attempt) = attempt {
                                    plan.live_tries.remove(&live_try_key(task_id, *attempt));
                                }
                            } else if side_call_role(name) == Some(FAILOVER_REFUSED_SIDE_CALL) {
                                // One of the try's own calls, which its
                                // calls so far hold too: count it once.
                                let key = attempt
                                    .map(|attempt| live_try_key(task_id, attempt))
                                    .or_else(|| plan.latest_live_try(task_id));
                                if let Some(key) = key {
                                    plan.live_tries.entry(key).or_default().refused_usd += value;
                                }
                            }
                        }
                        self.stats.cost_usd_total += value;
                    }
                    "model" => {
                        // model name encoded as hash — skip (set via AgentSpawned or direct).
                    }
                    _ => {}
                }
            }
            DashboardEvent::Diagnosis { summary } => {
                push_diagnosis(self, summary.clone());
            }
            DashboardEvent::ExperimentWinnersUpdated { winners } => {
                self.experiment_winners = winners.clone();
            }
            DashboardEvent::CFactorTrendUpdated { buckets } => {
                self.cfactor_trend = buckets.clone();
            }
            DashboardEvent::EpisodeRecorded {
                agent_id,
                role,
                episode_id,
                passed,
            } => {
                self.stats.episodes_total += 1;
                while self.episodes.len() >= MAX_EPISODES {
                    self.episodes.pop_front();
                }
                self.episodes.push_back(EpisodeSummary {
                    episode_id: episode_id.clone(),
                    agent_id: agent_id.clone(),
                    role: role.clone(),
                    passed: *passed,
                    ts_millis: ts,
                });
            }
            DashboardEvent::TaskOutputAppended { task_id, lines } => {
                let ring = self.task_outputs.entry(task_id.clone()).or_default();
                for line in lines {
                    if ring.len() >= MAX_TASK_OUTPUT_LINES {
                        ring.pop_front();
                    }
                    ring.push_back(line.clone());
                }
            }
            DashboardEvent::EventLogEntry {
                timestamp_ms,
                event_type,
                plan_id,
                task_id,
                message,
            } => {
                self.push_event_log(
                    *timestamp_ms,
                    event_type.clone(),
                    plan_id.clone(),
                    task_id.clone(),
                    message.clone(),
                );
            }
            DashboardEvent::CascadeRouterUpdated { snapshot_json } => {
                self.cascade_router_json = snapshot_json.clone();
            }
            DashboardEvent::GateThresholdsUpdated { snapshot_json } => {
                self.gate_thresholds_json = snapshot_json.clone();
            }
            DashboardEvent::AgentCompleted { agent_id, .. } => {
                if let Some(agent) = self.agents.get_mut(agent_id) {
                    if agent.active {
                        self.stats.agents_active = self.stats.agents_active.saturating_sub(1);
                    }
                    agent.active = false;
                    agent.last_event_at_ms = ts;
                }
            }
            DashboardEvent::Error { message } => {
                self.stats.errors_total += 1;
                if self.errors.len() >= MAX_ERRORS {
                    self.errors.remove(0);
                }
                self.errors.push(ErrorEntry {
                    message: message.clone(),
                    ts_millis: ts,
                });
            }
            DashboardEvent::MarketplaceJobsUpdated { jobs } => {
                self.marketplace_jobs = jobs.clone();
            }
            DashboardEvent::KnowledgeEntriesUpdated { entries } => {
                self.knowledge_entries = entries.clone();
            }
            DashboardEvent::EfficiencyTrendUpdated { buckets } => {
                self.efficiency_trend = buckets.clone();
            }
            DashboardEvent::JobExecutionStarted { .. }
            | DashboardEvent::JobProgress { .. }
            | DashboardEvent::ProjectionUpdated { .. } => {}
            DashboardEvent::ChainBlock { .. }
            | DashboardEvent::ChainTx { .. }
            | DashboardEvent::ChainContractEvent { .. } => {}
            DashboardEvent::FeedTick { .. }
            | DashboardEvent::FeedAgentOnline { .. }
            | DashboardEvent::FeedAgentOffline { .. } => {}
            DashboardEvent::PaymentReceived {
                protocol,
                amount_korai,
                ..
            } => {
                self.payment_count = self.payment_count.saturating_add(1);
                self.total_payment_korai += amount_korai;
                let count = self
                    .payments_by_protocol
                    .entry(protocol.clone())
                    .or_default();
                *count = count.saturating_add(1);
            }
            DashboardEvent::SettlementCompleted { .. } => {
                self.settlement_count = self.settlement_count.saturating_add(1);
            }
            DashboardEvent::InboxItemReceived {
                item_id,
                category,
                urgency,
                summary,
            } => {
                if !self.inbox_resolved_ids.contains(item_id) {
                    self.inbox_items
                        .entry(item_id.clone())
                        .and_modify(|item| {
                            item.category = *category;
                            item.urgency = *urgency;
                            item.summary.clone_from(summary);
                        })
                        .or_insert_with(|| InboxItemState {
                            item_id: item_id.clone(),
                            category: *category,
                            urgency: *urgency,
                            summary: summary.clone(),
                            received_at_ms: ts,
                            defer_until: None,
                        });
                }
                self.inbox_pending_count = self.inbox_items.len();
            }
            DashboardEvent::InboxDefer {
                item_id,
                defer_until,
            } => {
                if let Some(item) = self.inbox_items.get_mut(item_id) {
                    item.defer_until = Some(defer_until.clone());
                }
                self.inbox_pending_count = self.inbox_items.len();
            }
            DashboardEvent::InboxApprove { item_id }
            | DashboardEvent::InboxReject { item_id, .. }
            | DashboardEvent::InboxDismiss { item_id } => {
                self.inbox_items.remove(item_id);
                self.inbox_resolved_ids.insert(item_id.clone());
                self.inbox_pending_count = self.inbox_items.len();
            }
            DashboardEvent::AgentHeartbeat {
                agent_id,
                elapsed_ms,
                ..
            } => {
                if let Some(agent) = self.agents.get_mut(agent_id) {
                    agent.last_event_at_ms = ts;
                    agent.elapsed_ms = *elapsed_ms;
                }
            }
            DashboardEvent::GateRungStarted {
                plan_id,
                task_id,
                rung_name,
            } => {
                // Output belongs to the active rung. Do not display the
                // previous rung's tail while a new verification is running.
                self.gate_output_lines.clear();
                self.active_gate_rung = Some(ActiveGateRung {
                    plan_id: plan_id.clone(),
                    task_id: task_id.clone(),
                    rung_name: rung_name.clone(),
                    started_at_ms: ts,
                });
                self.push_event_log(
                    ts,
                    "gate_rung_started".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    format!("rung={rung_name}"),
                );
            }
            DashboardEvent::PlanCheckStarted {
                plan_id,
                step,
                steps,
                command,
                ..
            } => {
                self.push_event_log(
                    ts,
                    "plan_check_started".to_string(),
                    plan_id.clone(),
                    String::new(),
                    format!("plan check {step}/{steps}: {command}"),
                );
            }
            // The step's start and end are logged; a host shows its clock.
            DashboardEvent::PlanCheckHeartbeat { .. } => {}
            DashboardEvent::PlanCheckFinished {
                plan_id,
                step,
                steps,
                name,
                passed,
                stopped_by,
                elapsed_ms,
                ..
            } => {
                let verdict = match (passed, stopped_by) {
                    (true, _) => "passed",
                    (false, Some(_)) => "stopped",
                    (false, None) => "failed",
                };
                // The plan keeps each step's latest result, however late it
                // reports: the delivery's regression check runs after the
                // plan's own end.
                if let Some(plan) = self.plans.get_mut(plan_id) {
                    plan.plan_checks.retain(|result| result.step != *step);
                    plan.plan_checks.push(PlanCheckResult {
                        step: *step,
                        steps: *steps,
                        name: name.clone(),
                        passed: *passed,
                    });
                    plan.plan_checks.sort_by_key(|result| result.step);
                }
                self.push_event_log(
                    ts,
                    "plan_check_finished".to_string(),
                    plan_id.clone(),
                    String::new(),
                    format!(
                        "plan check {step}/{steps} {verdict}: {name} after {} s",
                        elapsed_ms / 1_000
                    ),
                );
            }
            DashboardEvent::DeliveryStarted {
                plan_id, target, ..
            } => {
                self.push_event_log(
                    ts,
                    "delivery_started".to_string(),
                    plan_id.clone(),
                    String::new(),
                    format!("delivering into {target}"),
                );
            }
            DashboardEvent::DeliveryFinished {
                plan_id,
                target,
                state,
                reason,
                ..
            } => {
                let message = match reason {
                    Some(reason) => format!("delivery into {target} {state}: {reason}"),
                    None => format!("delivery into {target} {state}"),
                };
                self.push_event_log(
                    ts,
                    "delivery_finished".to_string(),
                    plan_id.clone(),
                    String::new(),
                    message,
                );
            }
            DashboardEvent::AffectUpdated {
                pleasure,
                arousal,
                dominance,
                behavioral_state,
                confidence,
                recent_markers,
                active_biases,
                cognitive_energy,
                efe_tier,
            } => {
                self.affect = Some(AffectSnapshot {
                    pleasure: *pleasure,
                    arousal: *arousal,
                    dominance: *dominance,
                    behavioral_state: behavioral_state.clone(),
                    confidence: *confidence,
                    recent_markers: recent_markers.clone(),
                    active_biases: active_biases.clone(),
                    ts,
                    cognitive_energy: *cognitive_energy,
                    efe_tier: *efe_tier,
                });
            }
            DashboardEvent::AgentTopologyUpdated { topology } => {
                self.agent_topology = topology.clone();
            }
            DashboardEvent::CriticalPathEtaUpdated { eta_minutes, .. } => {
                self.critical_path_eta_minutes = *eta_minutes;
            }
            DashboardEvent::CostAnomaly { z_score, cost_usd } => {
                self.push_event_log(
                    ts,
                    "cost_anomaly".to_string(),
                    String::new(),
                    String::new(),
                    format!("Cost spike detected: ${cost_usd:.4} (z={z_score:.2})"),
                );
            }
            DashboardEvent::CrossCutCascade {
                functor_type,
                success,
                duration_ms,
            } => {
                let status = if *success { "ok" } else { "fail" };
                self.push_event_log(
                    ts,
                    "cross_cut_cascade".to_string(),
                    String::new(),
                    String::new(),
                    format!("{functor_type} cascade {status} ({duration_ms}ms)"),
                );
            }
            // The snapshot was already replaced via `watch::Sender::send`;
            // this event only exists to advance the event-bus cursor for
            // SSE/WS consumers.
            DashboardEvent::SnapshotRebased { .. } => {}
            // The Homeostat view reads EVs from the event stream; the
            // snapshot logs only M1's episode moves (8130).
            DashboardEvent::EvUpdate { .. } => {}
            DashboardEvent::M1Episode {
                episode_id,
                phase,
                change,
            } => {
                let change = change.as_deref().unwrap_or("no change");
                self.push_event_log(
                    ts,
                    "m1_episode".to_string(),
                    String::new(),
                    String::new(),
                    format!("M1 {episode_id}: {phase}, {change}"),
                );
            }
            // S10's calibration view reads the export from the event stream
            // (6134); the snapshot keeps none of it.
            DashboardEvent::SelfModelCalibration { .. } => {}
            // The timeline reads merges from the event stream (gap-6a319c).
            DashboardEvent::AttemptMerged { .. } => {}
            // A running try's calls count in its plan's SPENT as they return
            // (gap-5c3347), while the plan runs, as its cost rows do.
            DashboardEvent::CallCost {
                plan_id,
                task_id,
                attempt,
                attempt_cost_usd,
                ..
            } => {
                if let Some(plan) = self.plans.get_mut(plan_id).filter(|plan| plan.active) {
                    let live = plan
                        .live_tries
                        .entry(live_try_key(task_id, *attempt))
                        .or_default();
                    live.calls_usd = live.calls_usd.max(*attempt_cost_usd);
                }
            }
            DashboardEvent::SpecGateStarted {
                plan_ids,
                tasks_total,
                ..
            } => {
                let message = if *tasks_total == 0 {
                    "scoring the plans' tasks".to_string()
                } else {
                    format!("checking {tasks_total} tasks' checks on the unchanged base")
                };
                self.push_event_log(
                    ts,
                    "spec_gate_started".to_string(),
                    plan_ids.join(","),
                    String::new(),
                    message,
                );
            }
            DashboardEvent::SpecGateFinished {
                elapsed_ms,
                blocked,
                ..
            } => {
                #[allow(clippy::cast_precision_loss)]
                let secs = *elapsed_ms as f64 / 1000.0;
                self.push_event_log(
                    ts,
                    "spec_gate_finished".to_string(),
                    String::new(),
                    String::new(),
                    format!("done in {secs:.1} s; {blocked} tasks blocked"),
                );
            }
            // A host reads the check's progress from the event stream
            // (gap-e02ec4); the log keeps its start and end.
            DashboardEvent::SpecGateStep { .. } => {}
            DashboardEvent::ReasoningCut {
                plan_id,
                task_id,
                detail,
                ..
            } => {
                self.push_event_log(
                    ts,
                    "reasoning_cut".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    detail.clone(),
                );
            }
            DashboardEvent::RungSlow {
                plan_id,
                task_id,
                detail,
                ..
            } => {
                self.push_event_log(
                    ts,
                    "rung_slow".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    detail.clone(),
                );
            }
            DashboardEvent::RungSkipped {
                plan_id, detail, ..
            } => {
                self.push_event_log(
                    ts,
                    "rung_skipped".to_string(),
                    plan_id.clone(),
                    String::new(),
                    detail.clone(),
                );
            }
            DashboardEvent::BudgetCarried {
                plan_id,
                carried_usd,
                detail,
                ..
            } => {
                // Said just before the resumed plan starts.
                self.plans
                    .entry(plan_id.clone())
                    .or_insert_with(|| PlanState {
                        plan_id: plan_id.clone(),
                        ..Default::default()
                    })
                    .carried_usd = *carried_usd;
                self.push_event_log(
                    ts,
                    "budget_carried".to_string(),
                    plan_id.clone(),
                    String::new(),
                    detail.clone(),
                );
            }
            DashboardEvent::ProviderExhausted {
                plan_id,
                task_id,
                detail,
                ..
            } => {
                self.push_event_log(
                    ts,
                    "provider_exhausted".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    detail.clone(),
                );
            }
            DashboardEvent::ConfirmWaiting {
                plan_id,
                task_id,
                question,
                deadline_at,
                ..
            } => {
                self.push_event_log(
                    ts,
                    "confirm_waiting".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    format!("waits for a person until {deadline_at}: {question}"),
                );
            }
            DashboardEvent::ConfirmResolved {
                plan_id,
                task_id,
                outcome,
                ..
            } => {
                self.push_event_log(
                    ts,
                    "confirm_resolved".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    format!("confirmation {outcome}"),
                );
            }
            DashboardEvent::EffectStaged {
                plan_id,
                task_id,
                tool,
                server,
                effect_id,
                ..
            } => {
                let on = if server.is_empty() {
                    String::new()
                } else {
                    format!(" on {server}")
                };
                self.push_event_log(
                    ts,
                    "effect_staged".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    format!("{tool}{on} held for approval as {effect_id}"),
                );
            }
            DashboardEvent::EffectDecided {
                plan_id,
                task_id,
                effect_id,
                outcome,
                ..
            } => {
                self.push_event_log(
                    ts,
                    "effect_decided".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    format!("{effect_id}: {outcome}"),
                );
            }
            DashboardEvent::KnowledgeWritten {
                plan_id,
                task_id,
                admission,
                reinforced,
                promoted,
                lesson,
                ..
            } => {
                let lesson = lesson
                    .as_deref()
                    .map_or_else(String::new, |lesson| format!(": {lesson}"));
                self.push_event_log(
                    ts,
                    "knowledge_written".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    format!("{admission}, {reinforced} reinforced, {promoted} promoted{lesson}"),
                );
            }
            DashboardEvent::PlaybookWritten {
                plan_id,
                task_id,
                admission,
                playbook_id,
                goal,
                steps,
            } => {
                self.push_event_log(
                    ts,
                    "playbook_written".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    format!("{admission} {playbook_id} ({steps} steps): {goal}"),
                );
            }
            DashboardEvent::RouteDecided {
                plan_id,
                task_id,
                attempt,
                model,
                source,
                ..
            } => {
                let by = if source.is_empty() { "route" } else { source };
                self.push_event_log(
                    ts,
                    "route_decided".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    format!("attempt {attempt}: {model} ({by})"),
                );
            }
            DashboardEvent::PromptAssembled {
                plan_id,
                task_id,
                attempt,
                knowledge_ids,
                playbook_ids,
                episode_ids,
                left_out,
                ..
            } => {
                self.push_event_log(
                    ts,
                    "prompt_assembled".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    format!(
                        "attempt {attempt}: {} lesson(s), {} playbook(s), {} episode(s) in its \
                         prompt; {} left out",
                        knowledge_ids.len(),
                        playbook_ids.len(),
                        episode_ids.len(),
                        left_out.len()
                    ),
                );
            }
            DashboardEvent::RetryFeedback {
                plan_id,
                task_id,
                attempt,
                next_attempt,
                check,
                diagnosis,
                errors,
                ..
            } => {
                let gets = diagnosis
                    .as_deref()
                    .or_else(|| errors.first().map(String::as_str))
                    .unwrap_or("its output");
                self.push_event_log(
                    ts,
                    "retry_feedback".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    format!(
                        "attempt {attempt} failed {check}; attempt {next_attempt} gets: {gets}"
                    ),
                );
            }
            DashboardEvent::AttemptSettled {
                plan_id,
                task_id,
                attempt,
                settled,
            } => {
                // A try that settles before its cost row arrives stops
                // counting its calls here.
                if let Some(plan) = self.plans.get_mut(plan_id).filter(|plan| plan.active) {
                    plan.live_tries.remove(&live_try_key(task_id, *attempt));
                }
                let on = settled
                    .rung
                    .as_deref()
                    .map_or_else(String::new, |rung| format!(" on {rung}"));
                self.push_event_log(
                    ts,
                    "attempt_settled".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    format!(
                        "attempt {attempt}{on} ({}): {}",
                        settled.model, settled.verdict
                    ),
                );
            }
            DashboardEvent::LadderExhausted {
                plan_id,
                task_id,
                rung,
                model,
                suggestion,
                ..
            } => {
                let rung = rung.as_deref().unwrap_or("-");
                self.push_event_log(
                    ts,
                    "ladder_exhausted".to_string(),
                    plan_id.clone(),
                    task_id.clone(),
                    format!("failed on its top rung {rung} ({model}): {suggestion}"),
                );
            }
            // S10's Loop Health view reads health from the event stream; the
            // snapshot keeps no loop state, and logs only the transitions.
            DashboardEvent::LoopHealth { .. } => {}
            DashboardEvent::LoopTransition {
                loop_id,
                from,
                to,
                reason,
                actor,
                ..
            } => {
                let reason = reason.as_deref().unwrap_or("-");
                self.push_event_log(
                    ts,
                    "loop_transition".to_string(),
                    String::new(),
                    String::new(),
                    format!("{loop_id}: {from} → {to} ({reason}, by the {actor})"),
                );
            }
        }
    }

    /// Load a best-effort snapshot from a workspace root.
    ///
    /// This seeds the live hub from persisted `.roko/` state when it is
    /// available. Missing files are treated as an empty snapshot.
    /// Find the agent currently assigned to a task (by matching `current_plan`/`current_task`
    /// or by iterating active agents). Also searches recently-inactive agents
    /// (within 5 seconds) to handle cost events that fire after `AgentCompleted`.
    fn find_agent_key_for_task_at(
        &self,
        plan_id: &str,
        task_id: &str,
        now_ms: u64,
    ) -> Option<String> {
        // First try exact match on active agents.
        if let Some((key, _)) = self
            .agents
            .iter()
            .find(|(_, a)| a.active && a.current_plan == plan_id && a.current_task == task_id)
        {
            return Some(key.clone());
        }
        // Search recently-inactive agents (completed within the last 5 seconds)
        // to handle cost events that fire after AgentCompleted.
        const RECENT_WINDOW_MS: u64 = 5_000;
        if let Some((key, _)) = self.agents.iter().find(|(_, a)| {
            !a.active
                && a.current_plan == plan_id
                && a.current_task == task_id
                && now_ms.saturating_sub(a.last_event_at_ms) <= RECENT_WINDOW_MS
        }) {
            return Some(key.clone());
        }
        // Fall back: if there's only one active agent, use it.
        let active: Vec<_> = self.agents.iter().filter(|(_, a)| a.active).collect();
        if active.len() == 1 {
            return Some(active[0].0.clone());
        }
        None
    }

    #[cfg(test)]
    pub(crate) fn load_from_workdir(workdir: &Path) -> Result<Self, io::Error> {
        let root = resolve_snapshot_root(workdir);
        let state = read_json_value(&root.join(".roko/state/executor.json"))?
            .unwrap_or(serde_json::Value::Null);
        Self::load_from_workdir_with_runner_projection(&root, &state, None)
    }

    /// Build a dashboard snapshot from an already validated Runner projection.
    ///
    /// Higher layers own the unified Runner-v2 snapshot format and checksum.
    /// Supplying its parsed executor and gate-threshold payloads here keeps the
    /// domain projection in `roko-core` without introducing an upward crate
    /// dependency. Other durable dashboard inputs retain their normal paths.
    pub fn load_from_workdir_with_runner_projection(
        workdir: &Path,
        executor_state: &serde_json::Value,
        gate_thresholds_json: Option<&str>,
    ) -> Result<Self, io::Error> {
        let root = resolve_snapshot_root(workdir);

        let layout = crate::layout::RokoLayout::for_project(&root);
        let (roko_dir, state_dir, learn_dir, engrams_path) = (
            layout.root().to_path_buf(),
            layout.state_dir(),
            layout.learn_dir(),
            layout.signals_path(),
        );

        let task_trackers = if executor_state.get("_runner_projection").is_some() {
            HashMap::new()
        } else {
            read_task_trackers(&state_dir.join("task-trackers.json")).unwrap_or_else(|error| {
                tracing::warn!(%error, "dashboard auxiliary task tracker unavailable");
                HashMap::new()
            })
        };
        let signal_gates = read_signal_gates(&engrams_path).unwrap_or_else(|error| {
            tracing::warn!(%error, "dashboard auxiliary signal gates unavailable");
            Vec::new()
        });
        let event_entries =
            read_event_entries(&state_dir.join("events.json")).unwrap_or_else(|error| {
                tracing::warn!(%error, "dashboard auxiliary event snapshot unavailable");
                Vec::new()
            });
        let experiment_winners = read_experiment_winners(&learn_dir.join("experiments.json"))
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "dashboard auxiliary experiment store unavailable");
                Vec::new()
            });
        let cfactor_trend =
            read_cfactor_trend(&learn_dir.join("c-factor.jsonl")).unwrap_or_else(|error| {
                tracing::warn!(%error, "dashboard auxiliary c-factor history unavailable");
                Vec::new()
            });

        let mut snapshot = snapshot_from_workdir_parts(
            executor_state,
            &task_trackers,
            &signal_gates,
            &event_entries,
            &experiment_winners,
            &cfactor_trend,
        );

        // Bootstrap new fields from persisted files.
        snapshot.cascade_router_json =
            read_bounded_dashboard_text(&learn_dir.join("cascade-router.json")).unwrap_or_default();
        snapshot.gate_thresholds_json = gate_thresholds_json.map_or_else(
            || {
                read_bounded_dashboard_text(&learn_dir.join("gate-thresholds.json"))
                    .unwrap_or_default()
            },
            ToOwned::to_owned,
        );

        // Bootstrap episodes from JSONL.
        bootstrap_episodes(&mut snapshot, &roko_dir);

        // Bootstrap efficiency stats (aggregate token/cost) from JSONL.
        bootstrap_efficiency_stats(&mut snapshot, &learn_dir);

        Ok(snapshot)
    }
}

#[allow(clippy::cast_possible_truncation)]
fn current_ts_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn read_json_value(path: &Path) -> Result<Option<serde_json::Value>, io::Error> {
    match read_bounded_dashboard_text(path) {
        Ok(text) => {
            let value = serde_json::from_str::<serde_json::Value>(&text).map_err(|err| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("parse {}: {err}", path.display()),
                )
            })?;
            Ok(Some(value))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

const MAX_DASHBOARD_AUX_BYTES: u64 = 16 * 1024 * 1024;

fn read_bounded_dashboard_text(path: &Path) -> Result<String, io::Error> {
    use std::io::Read as _;

    let file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    if len > MAX_DASHBOARD_AUX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{} is {len} bytes; maximum is {MAX_DASHBOARD_AUX_BYTES}",
                path.display()
            ),
        ));
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(MAX_DASHBOARD_AUX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_DASHBOARD_AUX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{} exceeded maximum {MAX_DASHBOARD_AUX_BYTES}",
                path.display()
            ),
        ));
    }
    String::from_utf8(bytes).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not UTF-8: {error}", path.display()),
        )
    })
}

#[derive(Debug, Default)]
struct TaskTrackerSnapshot {
    completed: Vec<String>,
    failed: Vec<String>,
}

fn snapshot_from_workdir_parts(
    state: &serde_json::Value,
    task_trackers: &HashMap<String, TaskTrackerSnapshot>,
    signal_gates: &[GateVerdictView],
    event_entries: &[serde_json::Value],
    experiment_winners: &[ExperimentWinnerSummary],
    cfactor_trend: &[CFactorBucket],
) -> DashboardSnapshot {
    let mut snapshot = DashboardSnapshot {
        experiment_winners: experiment_winners.to_vec(),
        cfactor_trend: cfactor_trend.to_vec(),
        ..DashboardSnapshot::default()
    };
    let Some(plan_states) = state
        .get("plan_states")
        .and_then(serde_json::Value::as_object)
    else {
        for gate in signal_gates {
            push_gate(&mut snapshot, gate.clone());
        }
        append_event_diagnoses(&mut snapshot, event_entries);
        append_event_errors(&mut snapshot, event_entries);
        return snapshot;
    };

    let agent_roles = collect_agent_roles(event_entries);
    let mut plan_ids = plan_states.keys().cloned().collect::<Vec<_>>();
    plan_ids.sort();
    let mut plan_gate_results = 0usize;

    for plan_id in plan_ids {
        if let Some(plan_state) = plan_states.get(&plan_id) {
            bootstrap_plan_state(
                &mut snapshot,
                &plan_id,
                plan_state,
                state
                    .get("_runner_projection")
                    .is_none()
                    .then(|| task_trackers.get(&plan_id))
                    .flatten(),
                &agent_roles,
                &mut plan_gate_results,
            );
        }
    }

    apply_runner_lifecycle_projection(&mut snapshot, state, &agent_roles);

    if plan_gate_results == 0 {
        for gate in signal_gates {
            push_gate(&mut snapshot, gate.clone());
        }
    }
    append_event_diagnoses(&mut snapshot, event_entries);
    append_event_errors(&mut snapshot, event_entries);
    let fallback_gates = if signal_gates.is_empty() {
        snapshot.gates.clone()
    } else {
        signal_gates.to_vec()
    };
    rebuild_gate_observability(&mut snapshot, &fallback_gates);
    snapshot
}

#[derive(Debug, Default, Deserialize)]
struct PersistedExperimentStore {
    #[serde(default)]
    experiments: HashMap<String, PersistedPromptExperiment>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
enum PersistedExperimentStatus {
    #[default]
    Running,
    Concluded,
}

#[derive(Debug, Default, Deserialize)]
struct PersistedPromptExperiment {
    #[serde(default)]
    experiment_id: String,
    #[serde(default)]
    section_name: String,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    variants: Vec<PersistedPromptVariant>,
    #[serde(default)]
    stats: HashMap<String, PersistedVariantStats>,
    #[serde(default)]
    status: PersistedExperimentStatus,
    #[serde(default)]
    winner_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct PersistedPromptVariant {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    active: bool,
}

#[derive(Debug, Default, Deserialize)]
struct PersistedVariantStats {
    #[serde(default)]
    trials: u64,
    #[serde(default)]
    successes: u64,
}

fn read_experiment_winners(path: &Path) -> Result<Vec<ExperimentWinnerSummary>, io::Error> {
    let Some(value) = read_json_value(path)? else {
        return Ok(Vec::new());
    };
    let store = serde_json::from_value::<PersistedExperimentStore>(value).map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("parse {}: {err}", path.display()),
        )
    })?;
    Ok(experiment_winner_summaries(&store))
}

fn read_cfactor_trend(path: &Path) -> Result<Vec<CFactorBucket>, io::Error> {
    const CFACTOR_TREND_BUCKETS: usize = 24;
    const CFACTOR_TREND_BUCKET_MS: i64 = 60 * 60 * 1000;

    let content = match read_bounded_dashboard_text(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };

    let now = Utc::now();
    let oldest_start_ms = current_bucket_start_ms(now.timestamp_millis(), CFACTOR_TREND_BUCKET_MS)
        - i64::try_from(CFACTOR_TREND_BUCKETS.saturating_sub(1)).unwrap_or(0)
            * CFACTOR_TREND_BUCKET_MS;
    let mut buckets = (0..CFACTOR_TREND_BUCKETS)
        .map(|idx| CFactorBucket {
            start: timestamp_from_millis(
                oldest_start_ms + i64::try_from(idx).unwrap_or(0) * CFACTOR_TREND_BUCKET_MS,
            ),
            ..CFactorBucket::default()
        })
        .collect::<Vec<_>>();
    let mut bucket_values = vec![Vec::new(); CFACTOR_TREND_BUCKETS];

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let Ok(snapshot) = serde_json::from_str::<PersistedCFactorSnapshot>(trimmed) else {
            continue;
        };
        let bucket_start_ms = current_bucket_start_ms(
            snapshot.computed_at.timestamp_millis(),
            CFACTOR_TREND_BUCKET_MS,
        );
        if bucket_start_ms < oldest_start_ms {
            continue;
        }
        let idx = usize::try_from((bucket_start_ms - oldest_start_ms) / CFACTOR_TREND_BUCKET_MS)
            .unwrap_or(usize::MAX);
        let Some(values) = bucket_values.get_mut(idx) else {
            continue;
        };
        values.push(snapshot.overall);
    }

    for (bucket, values) in buckets.iter_mut().zip(bucket_values.iter_mut()) {
        finalize_cfactor_bucket(bucket, values);
    }

    Ok(buckets)
}

#[derive(Debug, Deserialize)]
struct PersistedCFactorSnapshot {
    computed_at: DateTime<Utc>,
    overall: f64,
}

fn finalize_cfactor_bucket(bucket: &mut CFactorBucket, values: &mut [f64]) {
    if values.is_empty() {
        return;
    }

    values.sort_by(|lhs, rhs| lhs.total_cmp(rhs));
    let sample_count = values.len();
    let sum = values.iter().sum::<f64>();

    bucket.samples = u32::try_from(sample_count).unwrap_or(u32::MAX);
    bucket.avg = sum / sample_count as f64;
    bucket.p50 = quantile(values, 0.50);
    bucket.p95 = quantile(values, 0.95);
}

fn quantile(sorted_values: &[f64], quantile: f64) -> f64 {
    if sorted_values.is_empty() {
        return 0.0;
    }

    let clamped = quantile.clamp(0.0, 1.0);
    let last_idx = sorted_values.len().saturating_sub(1);
    let position = clamped * last_idx as f64;
    let lower_idx = position.floor() as usize;
    let upper_idx = position.ceil() as usize;

    if lower_idx == upper_idx {
        return sorted_values[lower_idx];
    }

    let lower = sorted_values[lower_idx];
    let upper = sorted_values[upper_idx];
    let weight = position - lower_idx as f64;
    lower + (upper - lower) * weight
}

fn current_bucket_start_ms(timestamp_ms: i64, bucket_ms: i64) -> i64 {
    timestamp_ms.div_euclid(bucket_ms) * bucket_ms
}

fn timestamp_from_millis(timestamp_ms: i64) -> DateTime<Utc> {
    Utc.timestamp_millis_opt(timestamp_ms)
        .single()
        .unwrap_or_else(default_diagnosis_timestamp)
}

fn experiment_winner_summaries(store: &PersistedExperimentStore) -> Vec<ExperimentWinnerSummary> {
    let mut winners = store
        .experiments
        .values()
        .filter_map(persisted_experiment_winner_summary)
        .collect::<Vec<_>>();
    winners.sort_by(|lhs, rhs| lhs.experiment_id.cmp(&rhs.experiment_id));
    winners
}

fn persisted_experiment_winner_summary(
    experiment: &PersistedPromptExperiment,
) -> Option<ExperimentWinnerSummary> {
    if experiment.status != PersistedExperimentStatus::Concluded {
        return None;
    }

    let winner_id = experiment.winner_id.as_deref()?;
    let winner_variant = experiment
        .variants
        .iter()
        .find(|variant| variant.id == winner_id)?;
    let winner_stats = experiment.stats.get(winner_id)?;
    let confidence = persisted_winner_confidence(experiment, winner_id)?;
    if confidence < 0.95 {
        return None;
    }

    let (ci_lower, ci_upper) = wilson_confidence_interval(winner_stats);

    Some(ExperimentWinnerSummary {
        experiment_id: experiment.experiment_id.clone(),
        parameter: experiment
            .role
            .clone()
            .unwrap_or_else(|| experiment.section_name.clone()),
        winner: winner_variant_label(winner_variant),
        winner_variant_id: winner_variant.id.clone(),
        win_rate: variant_success_rate(winner_stats),
        sample_size: winner_stats.trials,
        ci_lower,
        ci_upper,
        confidence,
    })
}

fn winner_variant_label(variant: &PersistedPromptVariant) -> String {
    variant
        .slug
        .clone()
        .filter(|slug| !slug.trim().is_empty())
        .or_else(|| (!variant.name.trim().is_empty()).then(|| variant.name.clone()))
        .unwrap_or_else(|| variant.id.clone())
}

fn persisted_winner_confidence(
    experiment: &PersistedPromptExperiment,
    winner_id: &str,
) -> Option<f64> {
    let mut ranked = experiment
        .variants
        .iter()
        .filter(|variant| variant.active)
        .filter_map(|variant| {
            experiment
                .stats
                .get(&variant.id)
                .map(|stats| (variant.id.as_str(), stats, variant_success_rate(stats)))
        })
        .collect::<Vec<_>>();
    if ranked.is_empty() {
        return None;
    }

    ranked.sort_by(|lhs, rhs| rhs.2.total_cmp(&lhs.2));
    let (winner_ranked_id, winner_stats, winner_rate) = ranked
        .iter()
        .find(|(id, _, _)| *id == winner_id)
        .copied()
        .unwrap_or(ranked[0]);
    let second = ranked.iter().find(|(id, _, _)| *id != winner_ranked_id);
    let second_rate = second.map_or(0.0, |(_, _, rate)| *rate);
    let second_stats = second.map(|(_, stats, _)| *stats);

    let se = match second_stats {
        Some(second_stats) => {
            let winner_trials = winner_stats.trials.max(1) as f64;
            let second_trials = second_stats.trials.max(1) as f64;
            let winner_var = winner_rate * (1.0 - winner_rate) / winner_trials;
            let second_var = second_rate * (1.0 - second_rate) / second_trials;
            (winner_var + second_var).sqrt()
        }
        None => 0.0,
    };
    let gap = (winner_rate - second_rate).max(0.0);
    if se == 0.0 {
        Some(1.0)
    } else {
        Some((gap / (gap + se)).clamp(0.0, 1.0))
    }
}

#[allow(clippy::cast_precision_loss)]
fn variant_success_rate(stats: &PersistedVariantStats) -> f64 {
    if stats.trials == 0 {
        0.0
    } else {
        stats.successes as f64 / stats.trials as f64
    }
}

#[allow(clippy::cast_precision_loss)]
fn wilson_confidence_interval(stats: &PersistedVariantStats) -> (f64, f64) {
    if stats.trials == 0 {
        return (0.0, 0.0);
    }

    let n = stats.trials as f64;
    let p = stats.successes as f64 / n;
    let z = 1.96_f64;
    let z_sq = z * z;
    let denom = 1.0 + z_sq / n;
    let center = (p + z_sq / (2.0 * n)) / denom;
    let margin = (z / denom) * ((p * (1.0 - p) / n + z_sq / (4.0 * n * n)).sqrt());
    (
        (center - margin).clamp(0.0, 1.0),
        (center + margin).clamp(0.0, 1.0),
    )
}

fn bootstrap_plan_state(
    snapshot: &mut DashboardSnapshot,
    plan_id: &str,
    plan_state: &serde_json::Value,
    task_tracker: Option<&TaskTrackerSnapshot>,
    agent_roles: &HashMap<String, String>,
    plan_gate_results: &mut usize,
) {
    let phase = current_phase_label(plan_state).unwrap_or_else(|| String::from("pending"));
    let terminal = is_terminal_phase(&phase);
    let paused = plan_state
        .get("paused")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let active = !terminal && !paused && !phase.eq_ignore_ascii_case("queued");
    let active_task_id = plan_state
        .get("task_id")
        .and_then(serde_json::Value::as_str)
        .or_else(|| plan_state.get("id").and_then(serde_json::Value::as_str))
        .filter(|task_id| !task_id.trim().is_empty());
    let completed_tasks = task_tracker
        .map(|tracker| tracker.completed.clone())
        .unwrap_or_default();
    let failed_tasks = task_tracker
        .map(|tracker| tracker.failed.clone())
        .unwrap_or_default();
    let mut seen_task_ids = HashSet::new();
    let mut tasks_done = 0usize;
    let mut tasks_failed = 0usize;

    for task_id in completed_tasks {
        if !seen_task_ids.insert(task_id.clone()) {
            continue;
        }
        tasks_done += 1;
        snapshot.stats.tasks_completed += 1;
        snapshot.tasks.insert(
            format!("{plan_id}/{task_id}"),
            TaskState {
                task_id,
                title: String::new(),
                plan_id: plan_id.to_string(),
                phase: String::from("completed"),
                outcome: Some(String::from("success")),
                blocked_by: None,
                blocked_reason: None,
                started_at_ms: None,
                finished_at_ms: None,
            },
        );
    }

    for task_id in failed_tasks {
        if !seen_task_ids.insert(task_id.clone()) {
            continue;
        }
        tasks_failed += 1;
        snapshot.stats.tasks_failed += 1;
        snapshot.tasks.insert(
            format!("{plan_id}/{task_id}"),
            TaskState {
                task_id,
                title: String::new(),
                plan_id: plan_id.to_string(),
                phase: String::from("completed"),
                outcome: Some(String::from("failed")),
                blocked_by: None,
                blocked_reason: None,
                started_at_ms: None,
                finished_at_ms: None,
            },
        );
    }

    if active {
        if let Some(task_id) = active_task_id
            && seen_task_ids.insert(task_id.to_string())
        {
            snapshot.stats.tasks_active += 1;
            snapshot.tasks.insert(
                format!("{plan_id}/{task_id}"),
                TaskState {
                    task_id: task_id.to_string(),
                    title: String::new(),
                    plan_id: plan_id.to_string(),
                    phase: phase.clone(),
                    outcome: None,
                    blocked_by: None,
                    blocked_reason: None,
                    started_at_ms: None,
                    finished_at_ms: None,
                },
            );
        }
    } else if terminal
        && let Some(task_id) = active_task_id
        && seen_task_ids.insert(task_id.to_string())
    {
        let failed = phase.eq_ignore_ascii_case("failed") || phase.eq_ignore_ascii_case("error");
        if failed {
            tasks_failed += 1;
            snapshot.stats.tasks_failed += 1;
        } else {
            tasks_done += 1;
            snapshot.stats.tasks_completed += 1;
        }
        snapshot.tasks.insert(
            format!("{plan_id}/{task_id}"),
            TaskState {
                task_id: task_id.to_string(),
                title: String::new(),
                plan_id: plan_id.to_string(),
                phase: String::from("completed"),
                outcome: Some(if failed {
                    String::from("failed")
                } else {
                    String::from("success")
                }),
                blocked_by: None,
                blocked_reason: None,
                started_at_ms: None,
                finished_at_ms: None,
            },
        );
    }

    snapshot.plans.insert(
        plan_id.to_string(),
        PlanState {
            plan_id: plan_id.to_string(),
            phase: phase.clone(),
            tasks_total: seen_task_ids.len(),
            tasks_done,
            tasks_failed,
            // Every done task of a legacy state file is a success.
            tasks_passed: tasks_done,
            active,
            ..PlanState::default()
        },
    );

    if active {
        snapshot.stats.plans_active += 1;
    } else if phase.eq_ignore_ascii_case("failed") || phase.eq_ignore_ascii_case("error") {
        snapshot.stats.plans_failed += 1;
    } else if terminal {
        snapshot.stats.plans_completed += 1;
    }

    if let Some(agents) = plan_state
        .get("assigned_agents")
        .and_then(serde_json::Value::as_array)
    {
        for agent in agents {
            let Some(agent_id) = agent.as_str() else {
                continue;
            };
            let role = agent_roles
                .get(agent_id)
                .cloned()
                .unwrap_or_else(|| String::from("unknown"));
            let entry = snapshot
                .agents
                .entry(agent_id.to_string())
                .or_insert_with(|| AgentState {
                    agent_id: agent_id.to_string(),
                    role: role.clone(),
                    active: false,
                    output_bytes: 0,
                    model: String::new(),
                    provider: String::new(),
                    input_tokens: 0,
                    output_tokens: 0,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    cost_usd: 0.0,
                    current_task: String::new(),
                    current_plan: String::new(),
                    attempt: 0,
                    spawned_at_ms: 0,
                    last_event_at_ms: 0,
                    elapsed_ms: 0,
                });
            if entry.role == "unknown" && role != "unknown" {
                entry.role = role;
            }
            if active && !entry.active {
                entry.active = true;
                entry.current_plan = plan_id.to_string();
                entry.current_task = active_task_id.unwrap_or_default().to_string();
                snapshot.stats.agents_active += 1;
            }
        }
    }

    if let Some(results) = plan_state
        .get("gate_results")
        .and_then(serde_json::Value::as_array)
    {
        for result in results {
            *plan_gate_results += 1;
            push_gate(
                snapshot,
                GateVerdictView {
                    plan_id: plan_id.to_string(),
                    task_id: result
                        .get("task_id")
                        .and_then(serde_json::Value::as_str)
                        .or(active_task_id)
                        .unwrap_or(plan_id)
                        .to_string(),
                    gate: result
                        .get("gate_name")
                        .and_then(serde_json::Value::as_str)
                        .or_else(|| result.get("gate").and_then(serde_json::Value::as_str))
                        .unwrap_or("unknown")
                        .to_string(),
                    passed: result
                        .get("passed")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false),
                    ts_millis: result
                        .get("timestamp_ms")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or_default(),
                },
            );
        }
    }

    if let Some(message) = plan_state
        .get("last_error")
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            plan_state
                .pointer("/error/message")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| plan_state.get("error").and_then(serde_json::Value::as_str))
        .filter(|message| !message.trim().is_empty())
    {
        push_error(
            snapshot,
            ErrorEntry {
                message: message.to_string(),
                ts_millis: plan_state
                    .get("timestamp_ms")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default(),
            },
        );
    }
}

fn current_phase_label(plan_state: &serde_json::Value) -> Option<String> {
    plan_state
        .pointer("/current_phase/kind")
        .and_then(serde_json::Value::as_str)
        .map(ToOwned::to_owned)
        .or_else(|| {
            plan_state
                .get("current_phase")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        })
        .or_else(|| {
            plan_state
                .pointer("/phase/kind")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        })
        .or_else(|| {
            plan_state
                .get("phase")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        })
}

fn is_terminal_phase(phase: &str) -> bool {
    matches!(
        phase.trim().to_ascii_lowercase().as_str(),
        "completed" | "complete" | "failed" | "skipped"
    )
}

fn apply_runner_lifecycle_projection(
    snapshot: &mut DashboardSnapshot,
    state: &serde_json::Value,
    agent_roles: &HashMap<String, String>,
) {
    let Some(runner) = state
        .get("_runner_projection")
        .and_then(serde_json::Value::as_object)
    else {
        return;
    };

    snapshot.tasks.clear();
    snapshot.agents.clear();
    snapshot.stats.tasks_active = 0;
    snapshot.stats.tasks_completed = 0;
    snapshot.stats.tasks_failed = 0;
    snapshot.stats.tasks_already_satisfied = 0;
    snapshot.stats.tasks_unverified = 0;
    snapshot.stats.tasks_skipped = 0;
    snapshot.stats.agents_active = 0;
    for plan in snapshot.plans.values_mut() {
        plan.tasks_total = 0;
        plan.tasks_done = 0;
        plan.tasks_failed = 0;
        plan.tasks_accepted_with_failures = 0;
        plan.tasks_passed = 0;
        plan.tasks_already_satisfied = 0;
        plan.tasks_unverified = 0;
        plan.tasks_skipped = 0;
    }

    let lifecycle = runner
        .get("lifecycle")
        .and_then(serde_json::Value::as_object);
    if let Some(plan_lifecycle) = lifecycle
        .and_then(|lifecycle| lifecycle.get("plans"))
        .and_then(serde_json::Value::as_object)
    {
        snapshot.stats.plans_active = 0;
        snapshot.stats.plans_completed = 0;
        snapshot.stats.plans_failed = 0;
        for (plan_id, plan) in &mut snapshot.plans {
            let paused = !plan.active
                && !is_terminal_phase(&plan.phase)
                && !plan.phase.eq_ignore_ascii_case("queued");
            match plan_lifecycle
                .get(plan_id)
                .and_then(serde_json::Value::as_str)
            {
                Some("started") => {
                    plan.active = !paused;
                    if plan.active {
                        snapshot.stats.plans_active += 1;
                    }
                }
                Some("succeeded") => {
                    plan.active = false;
                    plan.phase = "complete".to_string();
                    snapshot.stats.plans_completed += 1;
                }
                Some("failed") => {
                    plan.active = false;
                    plan.phase = "failed".to_string();
                    snapshot.stats.plans_failed += 1;
                }
                Some("skipped") => {
                    plan.active = false;
                    plan.phase = "skipped".to_string();
                    snapshot.stats.plans_completed += 1;
                }
                _ if plan.active => snapshot.stats.plans_active += 1,
                _ if plan.phase.eq_ignore_ascii_case("failed") => {
                    snapshot.stats.plans_failed += 1;
                }
                _ if is_terminal_phase(&plan.phase) => snapshot.stats.plans_completed += 1,
                _ => {}
            }
        }
    }
    let tasks = lifecycle
        .and_then(|lifecycle| lifecycle.get("tasks"))
        .and_then(serde_json::Value::as_object);
    if let Some(tasks) = tasks {
        let mut task_keys = tasks.keys().collect::<Vec<_>>();
        task_keys.sort();
        for key in task_keys {
            let task = &tasks[key];
            let Some(plan_id) = task.get("plan_id").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let Some(task_id) = task.get("task_id").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let status = task
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("started");
            let paused = snapshot
                .plans
                .get(plan_id)
                .is_some_and(|plan| !plan.active && !is_terminal_phase(&plan.phase));
            let active = matches!(status, "started" | "running" | "retrying") && !paused;
            let outcome = runner_terminal_task_outcome(runner, plan_id, task_id).or(match status {
                "passed" => Some("success"),
                "failed" | "exhausted" | "timed_out" => Some("failed"),
                "cancelled" => Some("cancelled"),
                _ => None,
            });
            snapshot.tasks.insert(
                format!("{plan_id}/{task_id}"),
                TaskState {
                    task_id: task_id.to_string(),
                    title: String::new(),
                    plan_id: plan_id.to_string(),
                    phase: if paused { "paused" } else { status }.to_string(),
                    outcome: outcome.map(str::to_string),
                    blocked_by: None,
                    blocked_reason: None,
                    started_at_ms: None,
                    finished_at_ms: None,
                },
            );
            if let Some(plan) = snapshot.plans.get_mut(plan_id) {
                plan.tasks_total += 1;
                match outcome {
                    Some("success") => {
                        plan.tasks_done += 1;
                        plan.tasks_passed += 1;
                    }
                    Some("failed" | "cancelled") => plan.tasks_failed += 1,
                    _ => {}
                }
            }
            if active {
                snapshot.stats.tasks_active += 1;
            } else {
                match outcome {
                    Some("success") => snapshot.stats.tasks_completed += 1,
                    Some("failed" | "cancelled") => snapshot.stats.tasks_failed += 1,
                    _ => {}
                }
            }
        }
    } else {
        apply_runner_terminal_task_maps(snapshot, runner);
    }

    let attempts = lifecycle
        .and_then(|lifecycle| lifecycle.get("task_attempts"))
        .and_then(serde_json::Value::as_object);
    let Some(attempts) = attempts else {
        return;
    };
    let mut latest = HashMap::<String, &serde_json::Value>::new();
    for attempt in attempts.values() {
        let Some(plan_id) = attempt.get("plan_id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(task_id) = attempt.get("task_id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let attempt_number = attempt
            .get("attempt")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default();
        if tasks
            .and_then(|tasks| tasks.get(&format!("{plan_id}:{task_id}")))
            .and_then(|task| task.get("current_attempt"))
            .and_then(serde_json::Value::as_u64)
            != Some(attempt_number)
        {
            continue;
        }
        let Some(agent_id) = attempt.get("agent_id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let replace = latest.get(agent_id).is_none_or(|current| {
            let current_rank = (
                current
                    .get("started_at_ms")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default(),
                current
                    .get("attempt")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default(),
                current
                    .get("plan_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default(),
                current
                    .get("task_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default(),
            );
            let next_rank = (
                attempt
                    .get("started_at_ms")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default(),
                attempt_number,
                attempt
                    .get("plan_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default(),
                attempt
                    .get("task_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default(),
            );
            current_rank <= next_rank
        });
        if replace {
            latest.insert(agent_id.to_string(), attempt);
        }
    }
    let mut agent_ids = latest.keys().cloned().collect::<Vec<_>>();
    agent_ids.sort();
    for agent_id in agent_ids {
        let attempt = latest[&agent_id];
        let plan_id = attempt
            .get("plan_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let task_id = attempt
            .get("task_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let status = attempt
            .get("status")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("started");
        let task_active = snapshot
            .tasks
            .get(&format!("{plan_id}/{task_id}"))
            .is_some_and(|task| task.outcome.is_none() && task.phase != "paused");
        let active = matches!(
            status,
            "agent_running" | "cancelling" | "cancellation_failed"
        ) && task_active;
        snapshot.agents.insert(
            agent_id.clone(),
            AgentState {
                agent_id: agent_id.clone(),
                role: agent_roles
                    .get(&agent_id)
                    .cloned()
                    .unwrap_or_else(|| "unknown".to_string()),
                active,
                output_bytes: 0,
                model: String::new(),
                provider: String::new(),
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                cost_usd: 0.0,
                current_task: task_id.to_string(),
                current_plan: plan_id.to_string(),
                attempt: attempt
                    .get("attempt")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|attempt| u32::try_from(attempt).ok())
                    .unwrap_or_default(),
                spawned_at_ms: attempt
                    .get("started_at_ms")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default(),
                last_event_at_ms: attempt
                    .get("completed_at_ms")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default(),
                elapsed_ms: 0,
            },
        );
        if active {
            snapshot.stats.agents_active += 1;
        }
    }
}

fn runner_terminal_task_outcome<'a>(
    runner: &'a serde_json::Map<String, serde_json::Value>,
    plan_id: &str,
    task_id: &str,
) -> Option<&'a str> {
    if runner
        .get("completed_tasks")
        .and_then(|plans| plans.get(plan_id))
        .and_then(serde_json::Value::as_array)
        .is_some_and(|tasks| tasks.iter().any(|task| task.as_str() == Some(task_id)))
    {
        return Some("success");
    }
    if runner
        .get("failed_tasks")
        .and_then(|plans| plans.get(plan_id))
        .and_then(serde_json::Value::as_array)
        .is_some_and(|tasks| tasks.iter().any(|task| task.as_str() == Some(task_id)))
    {
        return Some("failed");
    }
    runner
        .get("skipped_tasks")
        .and_then(|plans| plans.get(plan_id))
        .and_then(serde_json::Value::as_object)
        .filter(|tasks| tasks.contains_key(task_id))
        .map(|_| "skipped")
}

fn apply_runner_terminal_task_maps(
    snapshot: &mut DashboardSnapshot,
    runner: &serde_json::Map<String, serde_json::Value>,
) {
    for (field, outcome) in [("completed_tasks", "success"), ("failed_tasks", "failed")] {
        let Some(plans) = runner.get(field).and_then(serde_json::Value::as_object) else {
            continue;
        };
        for (plan_id, tasks) in plans {
            let Some(tasks) = tasks.as_array() else {
                continue;
            };
            for task_id in tasks.iter().filter_map(serde_json::Value::as_str) {
                snapshot.tasks.insert(
                    format!("{plan_id}/{task_id}"),
                    TaskState {
                        task_id: task_id.to_string(),
                        title: String::new(),
                        plan_id: plan_id.clone(),
                        phase: "completed".to_string(),
                        outcome: Some(outcome.to_string()),
                        blocked_by: None,
                        blocked_reason: None,
                        started_at_ms: None,
                        finished_at_ms: None,
                    },
                );
                if let Some(plan) = snapshot.plans.get_mut(plan_id) {
                    plan.tasks_total += 1;
                    if outcome == "success" {
                        plan.tasks_done += 1;
                        plan.tasks_passed += 1;
                        snapshot.stats.tasks_completed += 1;
                    } else {
                        plan.tasks_failed += 1;
                        snapshot.stats.tasks_failed += 1;
                    }
                }
            }
        }
    }
    let Some(plans) = runner
        .get("skipped_tasks")
        .and_then(serde_json::Value::as_object)
    else {
        return;
    };
    for (plan_id, tasks) in plans {
        let Some(tasks) = tasks.as_object() else {
            continue;
        };
        for task_id in tasks.keys() {
            snapshot.tasks.insert(
                format!("{plan_id}/{task_id}"),
                TaskState {
                    task_id: task_id.clone(),
                    title: String::new(),
                    plan_id: plan_id.clone(),
                    phase: "completed".to_string(),
                    outcome: Some("skipped".to_string()),
                    blocked_by: None,
                    blocked_reason: None,
                    started_at_ms: None,
                    finished_at_ms: None,
                },
            );
            if let Some(plan) = snapshot.plans.get_mut(plan_id) {
                plan.tasks_total += 1;
            }
        }
    }
}

fn resolve_snapshot_root(start: &Path) -> PathBuf {
    let mut cursor = Some(start);
    while let Some(dir) = cursor {
        if dir.join(".roko").is_dir() {
            return dir.to_path_buf();
        }
        cursor = dir.parent();
    }
    start.to_path_buf()
}

fn read_task_trackers(path: &Path) -> Result<HashMap<String, TaskTrackerSnapshot>, io::Error> {
    let mut trackers = HashMap::new();
    let Some(value) = read_json_value(path)? else {
        return Ok(trackers);
    };
    let Some(entries) = value.as_array() else {
        return Ok(trackers);
    };

    for entry in entries {
        let Some(plan_id) = entry.get("plan_id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if plan_id.trim().is_empty() {
            continue;
        }
        let completed = entry
            .get("completed")
            .and_then(serde_json::Value::as_array)
            .map(|values| string_array(values))
            .unwrap_or_default();
        let failed = entry
            .get("failed")
            .and_then(serde_json::Value::as_array)
            .map(|values| string_array(values))
            .unwrap_or_default();
        trackers.insert(
            plan_id.to_string(),
            TaskTrackerSnapshot { completed, failed },
        );
    }

    Ok(trackers)
}

fn read_signal_gates(path: &Path) -> Result<Vec<GateVerdictView>, io::Error> {
    let Some(values) = read_jsonl_values(path)? else {
        return Ok(Vec::new());
    };

    let mut gates = Vec::new();
    for value in values {
        let Some(kind) = value.get("kind").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if !is_gate_result_kind(kind) {
            continue;
        }
        let Some(gate) = extract_gate_name(&value) else {
            continue;
        };
        let Some(passed) = extract_gate_passed(&value) else {
            continue;
        };
        gates.push(GateVerdictView {
            plan_id: value
                .pointer("/tags/plan_id")
                .and_then(serde_json::Value::as_str)
                .or_else(|| {
                    value
                        .pointer("/body/data/plan_id")
                        .and_then(serde_json::Value::as_str)
                })
                .or_else(|| {
                    value
                        .pointer("/body/plan_id")
                        .and_then(serde_json::Value::as_str)
                })
                .unwrap_or("unknown")
                .to_string(),
            task_id: value
                .pointer("/tags/task_id")
                .and_then(serde_json::Value::as_str)
                .or_else(|| {
                    value
                        .pointer("/body/data/task_id")
                        .and_then(serde_json::Value::as_str)
                })
                .or_else(|| {
                    value
                        .pointer("/body/task_id")
                        .and_then(serde_json::Value::as_str)
                })
                .unwrap_or_default()
                .to_string(),
            gate,
            passed,
            ts_millis: entry_timestamp_ms(&value).unwrap_or_default(),
        });
    }

    Ok(gates)
}

fn read_jsonl_values(path: &Path) -> Result<Option<Vec<serde_json::Value>>, io::Error> {
    match read_bounded_dashboard_text(path) {
        Ok(text) => Ok(Some(
            text.lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| {
                    serde_json::from_str::<serde_json::Value>(line).map_err(|err| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("parse {}: {err}", path.display()),
                        )
                    })
                })
                .collect::<Result<Vec<_>, _>>()?,
        )),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn read_event_entries(path: &Path) -> Result<Vec<serde_json::Value>, io::Error> {
    let Some(value) = read_json_value(path)? else {
        return Ok(Vec::new());
    };
    Ok(extract_event_entries(&value))
}

fn extract_event_entries(value: &serde_json::Value) -> Vec<serde_json::Value> {
    if let Some(entries) = value.get("entries").and_then(serde_json::Value::as_array) {
        return entries.clone();
    }
    if let Some(entries) = value.as_array() {
        return entries.clone();
    }
    vec![value.clone()]
}

fn collect_agent_roles(event_entries: &[serde_json::Value]) -> HashMap<String, String> {
    let mut roles = HashMap::new();

    for entry in event_entries {
        let event_kind = event_kind_label(entry);
        if !matches!(
            event_kind.as_deref(),
            Some("AgentSpawned" | "agent.spawned" | "agent_spawned")
        ) {
            continue;
        }

        let payload = entry.get("payload").unwrap_or(entry);
        let plan_id = payload
            .get("plan_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let task = payload
            .get("task")
            .or_else(|| payload.get("task_id"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let agent_id = payload
            .get("agent_id")
            .and_then(serde_json::Value::as_str)
            .filter(|agent_id| !agent_id.trim().is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                if plan_id.is_empty() || task.is_empty() {
                    None
                } else {
                    Some(format!("{plan_id}:{task}"))
                }
            });
        let role = payload
            .get("role")
            .and_then(serde_json::Value::as_str)
            .filter(|role| !role.trim().is_empty());

        if let (Some(agent_id), Some(role)) = (agent_id, role) {
            roles.insert(agent_id, role.to_string());
        }
    }

    roles
}

fn append_event_errors(snapshot: &mut DashboardSnapshot, event_entries: &[serde_json::Value]) {
    for entry in event_entries {
        let event_kind = event_kind_label(entry);
        if !matches!(
            event_kind.as_deref(),
            Some("ErrorOccurred" | "error.occurred" | "error_occurred" | "error")
        ) {
            continue;
        }
        let payload = entry.get("payload").unwrap_or(entry);
        let message = payload
            .get("message")
            .or_else(|| payload.get("detail"))
            .or_else(|| payload.get("description"))
            .or_else(|| payload.get("reason"))
            .or_else(|| payload.get("err"))
            .and_then(serde_json::Value::as_str)
            .filter(|message| !message.trim().is_empty());
        if let Some(message) = message {
            push_error(
                snapshot,
                ErrorEntry {
                    message: message.to_string(),
                    ts_millis: event_timestamp_ms(entry),
                },
            );
        }
    }
}

fn append_event_diagnoses(snapshot: &mut DashboardSnapshot, event_entries: &[serde_json::Value]) {
    for entry in event_entries {
        let event_kind = event_kind_label(entry);
        if !matches!(
            event_kind.as_deref(),
            Some("InterventionFired" | "intervention.fired" | "intervention_fired")
        ) {
            continue;
        }

        if let Some(summary) = diagnosis_from_event_entry(entry) {
            push_diagnosis(snapshot, summary);
        }
    }
}

fn event_kind_label(entry: &serde_json::Value) -> Option<String> {
    entry
        .get("event_kind")
        .or_else(|| entry.get("event_type"))
        .or_else(|| entry.get("type"))
        .or_else(|| entry.get("kind"))
        .and_then(serde_json::Value::as_str)
        .map(ToOwned::to_owned)
}

fn event_timestamp_ms(entry: &serde_json::Value) -> u64 {
    entry
        .get("timestamp_ms")
        .and_then(serde_json::Value::as_u64)
        .or_else(|| entry.get("timestamp").and_then(serde_json::Value::as_u64))
        .unwrap_or_default()
}

fn push_gate(snapshot: &mut DashboardSnapshot, gate: GateVerdictView) {
    if gate.passed {
        snapshot.stats.gates_passed += 1;
    } else {
        snapshot.stats.gates_failed += 1;
    }
    if snapshot.gates.len() >= MAX_GATES {
        snapshot.gates.remove(0);
    }
    snapshot.gates.push(gate);
}

fn record_gate_trend(
    snapshot: &mut DashboardSnapshot,
    gate_name: &str,
    ts: DateTime<Utc>,
    passed: bool,
) {
    snapshot
        .gate_trends
        .entry(gate_name.to_string())
        .or_insert_with(|| {
            TrendBuckets::new(GATE_TREND_BUCKET_SIZE_SECS, GATE_TREND_BUCKET_COUNT, ts)
        })
        .record_gate_result(ts, passed);
}

impl DashboardSnapshot {
    /// Latest retained gate output for `plan_id/task_id`, of any verify step.
    #[must_use]
    pub fn task_gate_output(&self, plan_id: &str, task_id: &str) -> Option<&TaskGateOutput> {
        self.task_gate_outputs
            .iter()
            .rev()
            .find(|output| output.plan_id == plan_id && output.task_id == task_id)
    }

    /// Retained output of the `gate` verify step of `plan_id/task_id`, if any.
    #[must_use]
    pub fn task_gate_step_output(
        &self,
        plan_id: &str,
        task_id: &str,
        gate: &str,
    ) -> Option<&TaskGateOutput> {
        self.task_gate_outputs.iter().rev().find(|output| {
            output.plan_id == plan_id && output.task_id == task_id && output.gate == gate
        })
    }
}

/// Retain the latest output of one verify step of one task, bounded in steps
/// per task, in entries overall and in lines.
///
/// A rerun of a step replaces that step's output; the task's other steps
/// keep theirs. A leading `$ command` line survives truncation so the
/// failing command stays attributable.
fn retain_task_gate_output(
    snapshot: &mut DashboardSnapshot,
    plan_id: &str,
    task_id: &str,
    gate: &str,
    passed: bool,
    output: &str,
) {
    let is_task = |entry: &TaskGateOutput| entry.plan_id == plan_id && entry.task_id == task_id;
    snapshot
        .task_gate_outputs
        .retain(|entry| !is_task(entry) || entry.gate != gate);
    let task_steps = snapshot
        .task_gate_outputs
        .iter()
        .filter(|&entry| is_task(entry))
        .count();
    if task_steps >= MAX_TASK_GATE_STEPS
        && let Some(oldest) = snapshot.task_gate_outputs.iter().position(is_task)
    {
        snapshot.task_gate_outputs.remove(oldest);
    }
    if snapshot.task_gate_outputs.len() >= MAX_TASK_GATE_OUTPUTS {
        snapshot.task_gate_outputs.pop_front();
    }
    let lines: Vec<&str> = output.lines().collect();
    let (command, rest) = match lines.split_first() {
        Some((first, rest)) if first.starts_with("$ ") => (Some(*first), rest),
        _ => (None, lines.as_slice()),
    };
    let keep = MAX_TASK_GATE_OUTPUT_LINES.saturating_sub(usize::from(command.is_some()));
    let lines = command
        .into_iter()
        .chain(rest[rest.len().saturating_sub(keep)..].iter().copied())
        .map(str::to_string)
        .collect();
    snapshot.task_gate_outputs.push_back(TaskGateOutput {
        plan_id: plan_id.to_string(),
        task_id: task_id.to_string(),
        gate: gate.to_string(),
        passed,
        lines,
    });
}

/// One-line failure summary: the `$ command` line (when published) plus a
/// short tail of the gate output.
fn gate_failure_summary(output: Option<&str>) -> String {
    output
        .map(|output| summarize_gate_lines(output.lines()))
        .unwrap_or_default()
}

fn summarize_gate_lines<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    let lines: Vec<&str> = lines
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let (command, rest) = match lines.split_first() {
        Some((first, rest)) if first.starts_with("$ ") => (Some(*first), rest),
        _ => (None, lines.as_slice()),
    };
    let tail = &rest[rest.len().saturating_sub(FAILURE_SUMMARY_TAIL_LINES)..];
    let summary = command
        .into_iter()
        .chain(tail.iter().copied())
        .collect::<Vec<_>>()
        .join(" | ");
    if summary.chars().count() > FAILURE_SUMMARY_MAX_CHARS {
        let mut truncated: String = summary
            .chars()
            .take(FAILURE_SUMMARY_MAX_CHARS.saturating_sub(1))
            .collect();
        truncated.push('…');
        truncated
    } else {
        summary
    }
}

fn push_gate_failure(snapshot: &mut DashboardSnapshot, failure: FailureEntry) {
    if snapshot.gate_recent_failures.len() >= MAX_GATE_FAILURES {
        snapshot.gate_recent_failures.remove(0);
    }
    snapshot.gate_recent_failures.push(failure);
}

fn rebuild_gate_observability(snapshot: &mut DashboardSnapshot, gates: &[GateVerdictView]) {
    snapshot.gate_trends.clear();
    snapshot.gate_recent_failures.clear();

    let reference = Utc::now();
    for gate in gates {
        let ts = timestamp_from_millis(i64::try_from(gate.ts_millis).unwrap_or_default());
        record_gate_trend(snapshot, &gate.gate, ts, gate.passed);
        if !gate.passed {
            let summary = snapshot
                .task_gate_step_output(&gate.plan_id, &gate.task_id, &gate.gate)
                .filter(|output| !output.passed)
                .map(|output| summarize_gate_lines(output.lines.iter().map(String::as_str)))
                .unwrap_or_default();
            push_gate_failure(
                snapshot,
                FailureEntry {
                    ts,
                    plan_id: gate.plan_id.clone(),
                    task_id: gate.task_id.clone(),
                    gate: gate.gate.clone(),
                    summary,
                    artifacts: None,
                },
            );
        }
    }

    for trend in snapshot.gate_trends.values_mut() {
        trend.align_to(reference);
    }
}

fn push_error(snapshot: &mut DashboardSnapshot, error: ErrorEntry) {
    snapshot.stats.errors_total += 1;
    if snapshot.errors.len() >= MAX_ERRORS {
        snapshot.errors.remove(0);
    }
    snapshot.errors.push(error);
}

fn push_diagnosis(snapshot: &mut DashboardSnapshot, mut diagnosis: DiagnosisSummary) {
    if diagnosis.id.trim().is_empty() {
        diagnosis.id = format!(
            "{}:{}:{}",
            diagnosis.subject,
            diagnosis.suggested_action.as_deref().unwrap_or_default(),
            diagnosis.ts.timestamp_millis()
        );
    }

    if let Some(existing_idx) = snapshot
        .diagnoses
        .iter()
        .position(|existing| existing.id == diagnosis.id)
    {
        snapshot.diagnoses.remove(existing_idx);
    }
    while snapshot.diagnoses.len() >= MAX_DIAGNOSES {
        snapshot.diagnoses.pop_front();
    }
    snapshot.diagnoses.push_back(diagnosis);
}

fn diagnosis_from_event_entry(entry: &serde_json::Value) -> Option<DiagnosisSummary> {
    let payload = entry.get("payload").unwrap_or(entry);
    let plan_id = payload
        .get("plan_id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    let watcher = payload
        .get("watcher")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("conductor");
    let action = payload
        .get("action")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("observe");
    let ts = diagnosis_timestamp_from_ms(event_timestamp_ms(entry));

    if let Some(primary) = payload.get("primary_diagnosis") {
        let pattern_name = primary
            .get("pattern_name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown");
        let detail = primary
            .get("matched_excerpt")
            .and_then(serde_json::Value::as_str)
            .filter(|detail| !detail.trim().is_empty())
            .or_else(|| {
                payload
                    .get("error_output")
                    .and_then(serde_json::Value::as_str)
                    .filter(|detail| !detail.trim().is_empty())
            })
            .unwrap_or_default()
            .to_string();

        return Some(DiagnosisSummary {
            id: format!("plan:{plan_id}:watcher:{watcher}:pattern:{pattern_name}"),
            ts,
            severity: diagnosis_severity_from_payload(primary, action),
            subject: format!(
                "{}: {}",
                titleize_token(watcher),
                titleize_token(pattern_name)
            ),
            detail,
            suggested_action: primary
                .get("suggested_intervention")
                .and_then(serde_json::Value::as_str)
                .map(titleize_token),
            intervention_taken: Some(titleize_token(action)),
        });
    }

    let reason = payload
        .get("reason")
        .or_else(|| payload.get("message"))
        .and_then(serde_json::Value::as_str)
        .filter(|reason| !reason.trim().is_empty())?;

    Some(DiagnosisSummary {
        id: format!("plan:{plan_id}:watcher:{watcher}:action:{action}"),
        ts,
        severity: diagnosis_severity_from_action(action),
        subject: titleize_token(watcher),
        detail: reason.to_string(),
        suggested_action: Some(titleize_token(action)),
        intervention_taken: None,
    })
}

fn diagnosis_severity_from_payload(
    diagnosis: &serde_json::Value,
    action: &str,
) -> DiagnosisSeverity {
    match diagnosis
        .get("suggested_intervention")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
    {
        "abort_plan" | "restart_agent" | "switch_model" | "merge_resolution" => {
            DiagnosisSeverity::Alert
        }
        "autofix" | "backoff_retry" | "reduce_context" => DiagnosisSeverity::Warn,
        _ => diagnosis_severity_from_action(action),
    }
}

fn diagnosis_severity_from_action(action: &str) -> DiagnosisSeverity {
    match action {
        "fail" | "pause" | "abort" | "restart" => DiagnosisSeverity::Alert,
        "retry" | "warn" | "backoff" => DiagnosisSeverity::Warn,
        _ => DiagnosisSeverity::Info,
    }
}

fn default_diagnosis_timestamp() -> DateTime<Utc> {
    diagnosis_timestamp_from_ms(0)
}

fn trend_bucket_start(timestamp: DateTime<Utc>, bucket_size_secs: u64) -> DateTime<Utc> {
    let bucket_ms = i64::try_from(bucket_size_secs)
        .unwrap_or(i64::MAX / 1000)
        .saturating_mul(1000);
    timestamp_from_millis(current_bucket_start_ms(
        timestamp.timestamp_millis(),
        bucket_ms,
    ))
}

fn diagnosis_timestamp_from_ms(ts_millis: u64) -> DateTime<Utc> {
    Utc.timestamp_millis_opt(i64::try_from(ts_millis).unwrap_or_default())
        .single()
        .unwrap_or_else(default_epoch)
}

fn default_epoch() -> DateTime<Utc> {
    Utc.timestamp_opt(0, 0).single().unwrap_or_else(Utc::now)
}

fn titleize_token(value: &str) -> String {
    value
        .split(['.', '-', '_', ':'])
        .filter(|part| !part.trim().is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut title = String::new();
                    title.extend(first.to_uppercase());
                    title.push_str(chars.as_str());
                    title
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn string_array(values: &[serde_json::Value]) -> Vec<String> {
    values
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(ToOwned::to_owned)
        .collect()
}

fn is_gate_result_kind(kind: &str) -> bool {
    kind == "gate_verdict" || kind.starts_with("gate:") || kind.starts_with("gate_")
}

fn extract_gate_name(entry: &serde_json::Value) -> Option<String> {
    entry
        .pointer("/tags/gate")
        .and_then(serde_json::Value::as_str)
        .map(ToOwned::to_owned)
        .or_else(|| {
            entry
                .pointer("/body/data/gate")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        })
        .or_else(|| {
            entry
                .pointer("/body/gate")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        })
        .or_else(|| {
            entry
                .get("kind")
                .and_then(serde_json::Value::as_str)
                .and_then(|kind| kind.strip_prefix("gate:").or(kind.strip_prefix("gate_")))
                .map(ToOwned::to_owned)
        })
}

fn extract_gate_passed(entry: &serde_json::Value) -> Option<bool> {
    entry
        .pointer("/tags/passed")
        .and_then(serde_json::Value::as_str)
        .and_then(|value| match value {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        })
        .or_else(|| {
            entry
                .pointer("/body/data/passed")
                .and_then(serde_json::Value::as_bool)
        })
        .or_else(|| {
            entry
                .pointer("/body/passed")
                .and_then(serde_json::Value::as_bool)
        })
}

fn entry_timestamp_ms(entry: &serde_json::Value) -> Option<u64> {
    entry
        .get("created_at_ms")
        .and_then(serde_json::Value::as_u64)
        .or_else(|| {
            entry
                .get("created_at_ms")
                .and_then(serde_json::Value::as_i64)
                .and_then(|value| u64::try_from(value).ok())
        })
}

/// Bootstrap episodes from known episode JSONL locations into the snapshot.
///
/// Reads canonical paths first (root episodes, learn dir), then falls back to
/// legacy `.roko/memory/episodes.jsonl` only if canonical locations are empty.
fn bootstrap_episodes(snapshot: &mut DashboardSnapshot, roko_dir: &Path) {
    // Canonical: .roko/episodes.jsonl
    let candidates = [
        roko_dir.join("episodes.jsonl"),
        roko_dir.join("learn").join("episodes.jsonl"),
        // Legacy fallback — only tried if canonical paths have no data.
        roko_dir.join("memory").join("episodes.jsonl"),
    ];
    let content = {
        let mut found = None;
        for path in &candidates {
            if let Ok(text) = read_bounded_dashboard_text(path)
                && !text.trim().is_empty()
            {
                found = Some(text);
                break;
            }
        }
        match found {
            Some(text) => text,
            None => return,
        }
    };

    for line in content.lines().rev().take(MAX_EPISODES) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        #[derive(Deserialize)]
        struct EpisodeRow {
            #[serde(default)]
            agent_id: String,
            #[serde(default)]
            role: String,
            #[serde(default)]
            episode_id: String,
            #[serde(default)]
            passed: Option<bool>,
            #[serde(default)]
            outcome: Option<String>,
            #[serde(default)]
            timestamp_ms: Option<u64>,
            #[serde(default)]
            created_at: Option<String>,
        }
        let Ok(row) = serde_json::from_str::<EpisodeRow>(trimmed) else {
            continue;
        };
        let passed = row.passed.unwrap_or_else(|| {
            row.outcome
                .as_deref()
                .is_some_and(|o| o.contains("pass") || o.contains("success"))
        });
        let ts_millis = row.timestamp_ms.unwrap_or_else(|| {
            row.created_at
                .as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.timestamp_millis() as u64)
                .unwrap_or(0)
        });
        snapshot.episodes.push_front(EpisodeSummary {
            episode_id: row.episode_id,
            agent_id: row.agent_id,
            role: row.role,
            passed,
            ts_millis,
        });
        snapshot.stats.episodes_total += 1;
    }
}

/// Bootstrap aggregate token/cost stats from `.roko/learn/efficiency.jsonl`.
fn bootstrap_efficiency_stats(snapshot: &mut DashboardSnapshot, learn_dir: &Path) {
    let path = learn_dir.join("efficiency.jsonl");
    let content = match read_bounded_dashboard_text(&path) {
        Ok(text) => text,
        Err(_) => return,
    };

    let mut total_cost = 0.0_f64;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        #[derive(Deserialize)]
        struct EffRow {
            #[serde(default)]
            cost_usd: Option<f64>,
        }
        if let Ok(row) = serde_json::from_str::<EffRow>(trimmed) {
            total_cost += row.cost_usd.unwrap_or(0.0);
        }
    }
    snapshot.stats.cost_usd_total = total_cost;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    /// S03 §5: M2's loop events carry the `loop_health` and
    /// `loop_transition` kinds, round-trip through serde, and a transition
    /// lands in the snapshot's event log. A health event carries β's
    /// interval or why β is not judged, and the arm counts, as its own
    /// fields (gap-1ee8c4); one written before them still parses.
    #[test]
    fn loop_events_serialize_with_kind() {
        let health = DashboardEvent::LoopHealth {
            loop_id: "L-know".into(),
            state: "flagged".into(),
            reason: Some("dormant:unlogged".into()),
            qualifiers: vec!["pre_instrumentation".into()],
            h: 0.5,
            eps: Some(0.0),
            iota_net: Some(0.94),
            beta: None,
            detail: Box::new(LoopHealthDetail {
                beta_reason: Some("eps_below_min".into()),
                n_learned: Some(32),
                n_default: Some(8),
                ..LoopHealthDetail::default()
            }),
            ts: "2026-10-03T10:00:00Z".into(),
        };
        let transition = DashboardEvent::LoopTransition {
            loop_id: "L-bid".into(),
            from: "probation".into(),
            to: "flagged".into(),
            reason: Some("dormant:degenerate".into()),
            rule: "degeneracy: posterior spread 0 over 7 sections".into(),
            actor: "auditor".into(),
            ts: "2026-10-03T10:05:00Z".into(),
        };
        for (event, kind) in [(&health, "loop_health"), (&transition, "loop_transition")] {
            let json = serde_json::to_value(event).expect("serialize a loop event");
            assert_eq!(json["type"], kind);
            let again: DashboardEvent = serde_json::from_value(json).expect("parse a loop event");
            assert_eq!(&again, event);
        }
        let mut older = serde_json::to_value(&health).expect("serialize the health event");
        let fields = older.as_object_mut().expect("a JSON object");
        assert_eq!(fields["beta_reason"], "eps_below_min");
        let arms = (fields["n_learned"].as_u64(), fields["n_default"].as_u64());
        assert_eq!(arms, (Some(32), Some(8)));
        for added in [
            "beta_lcb",
            "beta_ucb",
            "beta_reason",
            "n_learned",
            "n_default",
        ] {
            fields.remove(added);
        }
        let parsed: DashboardEvent = serde_json::from_value(older).expect("parse an older event");
        let DashboardEvent::LoopHealth { detail, .. } = &parsed else {
            panic!("a loop_health event: {parsed:?}");
        };
        assert_eq!(**detail, LoopHealthDetail::default());

        let mut snap = DashboardSnapshot::default();
        snap.apply_with_ts(&health, 1);
        snap.apply_with_ts(&transition, 2);
        let logged: Vec<&str> = snap
            .event_log
            .iter()
            .map(|entry| entry.event_type.as_str())
            .collect();
        assert_eq!(logged, ["loop_transition"]);
    }

    /// gap-f59fe9: a task blocked by a failed one never starts. It is listed
    /// with its blocker and title, and counts as neither done nor failed,
    /// also when the status poll first reported it as skipped.
    #[test]
    fn a_task_blocked_before_it_started_is_listed() {
        let mut snap = DashboardSnapshot::default();
        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "p1".into(),
            tasks_total: 3,
        });
        snap.apply(&DashboardEvent::TaskStarted {
            plan_id: "p1".into(),
            task_id: "T1".into(),
            title: "First".into(),
            phase: "implementer".into(),
        });
        snap.apply(&DashboardEvent::TaskCompleted {
            plan_id: "p1".into(),
            task_id: "T1".into(),
            outcome: "failed".into(),
        });
        // The status poll saw T4's node settle before its blocker was known.
        snap.apply(&DashboardEvent::TaskCompleted {
            plan_id: "p1".into(),
            task_id: "T4".into(),
            outcome: "skipped".into(),
        });
        for task_id in ["T4", "T5"] {
            snap.apply(&DashboardEvent::TaskBlocked {
                plan_id: "p1".into(),
                task_id: task_id.into(),
                title: format!("Task {task_id}"),
                blocked_by: Some("T1".into()),
                reason: "blocked by failed task 'T1'".into(),
            });
        }

        for task_id in ["T4", "T5"] {
            let task = &snap.tasks[&format!("p1/{task_id}")];
            assert_eq!(
                task.outcome.as_deref(),
                Some(TASK_OUTCOME_BLOCKED),
                "{task_id}"
            );
            assert_eq!(task.blocked_by.as_deref(), Some("T1"), "{task_id}");
            assert_eq!(
                task.blocked_reason.as_deref(),
                Some("blocked by failed task 'T1'"),
                "{task_id}"
            );
            assert_eq!(task.title, format!("Task {task_id}"));
        }
        assert_eq!(
            classify_task_outcome(TASK_OUTCOME_BLOCKED),
            TaskOutcomeClass::Blocked
        );
        let plan = &snap.plans["p1"];
        assert_eq!(plan.tasks_done, 0, "a blocked task is not done");
        assert_eq!(plan.tasks_skipped, 0);
        assert_eq!(plan.tasks_failed, 1);
        assert_eq!(plan.tasks_total, 3);
        assert_eq!(snap.stats.tasks_skipped, 0);
        assert_eq!(snap.stats.tasks_active, 0);

        // A repeat counts nothing.
        snap.apply(&DashboardEvent::TaskBlocked {
            plan_id: "p1".into(),
            task_id: "T4".into(),
            title: String::new(),
            blocked_by: Some("T1".into()),
            reason: String::new(),
        });
        let plan = &snap.plans["p1"];
        assert_eq!((plan.tasks_done, plan.tasks_failed), (0, 1));
        assert_eq!(snap.tasks["p1/T4"].title, "Task T4");

        // A later run that settles a blocked task counts its outcome.
        snap.apply(&DashboardEvent::TaskCompleted {
            plan_id: "p1".into(),
            task_id: "T5".into(),
            outcome: TASK_OUTCOME_PASSED.into(),
        });
        let task = &snap.tasks["p1/T5"];
        assert_eq!(task.outcome.as_deref(), Some(TASK_OUTCOME_PASSED));
        assert_eq!(task.blocked_by, None);
        let plan = &snap.plans["p1"];
        assert_eq!((plan.tasks_done, plan.tasks_passed), (1, 1));
        assert_eq!(snap.stats.tasks_completed, 1);
    }

    #[test]
    fn plan_lifecycle() {
        let mut snap = DashboardSnapshot::default();

        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "p1".into(),
            tasks_total: 0,
        });
        assert_eq!(snap.stats.plans_active, 1);
        assert!(snap.plans["p1"].active);

        snap.apply(&DashboardEvent::TaskStarted {
            plan_id: "p1".into(),
            task_id: "t1".into(),
            title: "Test task".into(),
            phase: "compose".into(),
        });
        assert_eq!(snap.stats.tasks_active, 1);
        assert_eq!(snap.plans["p1"].tasks_total, 1);

        snap.apply(&DashboardEvent::GateResult {
            plan_id: "p1".into(),
            task_id: "t1".into(),
            gate: "compile".into(),
            passed: true,
            output_text: None,
        });
        assert_eq!(snap.stats.gates_passed, 1);

        snap.apply(&DashboardEvent::TaskCompleted {
            plan_id: "p1".into(),
            task_id: "t1".into(),
            outcome: "success".into(),
        });
        assert_eq!(snap.stats.tasks_completed, 1);
        assert_eq!(snap.plans["p1"].tasks_done, 1);

        snap.apply(&DashboardEvent::PlanCompleted {
            plan_id: "p1".into(),
            success: true,
        });
        assert_eq!(snap.stats.plans_active, 0);
        assert_eq!(snap.stats.plans_completed, 1);
        assert!(!snap.plans["p1"].active);
    }

    fn plan_set_event(plans: &[(&str, usize)]) -> DashboardEvent {
        DashboardEvent::PlanSetLoaded {
            plans: plans
                .iter()
                .map(|(plan_id, tasks_total)| PlanSetEntry {
                    plan_id: (*plan_id).into(),
                    title: (*plan_id).into(),
                    tasks_total: *tasks_total,
                    ..PlanSetEntry::default()
                })
                .collect(),
        }
    }

    #[test]
    fn plan_set_loaded_wire_shape_is_snake_case() {
        let json = serde_json::to_value(plan_set_event(&[("01-a", 10)])).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "plan_set_loaded",
                "plans": [{
                    "plan_id": "01-a",
                    "title": "01-a",
                    "tasks_total": 10,
                    "wave": 0,
                    "depends_on": [],
                    "conflicts_with": [],
                }],
            })
        );
        let decoded: DashboardEvent = serde_json::from_value(serde_json::json!({
            "type": "plan_set_loaded",
            "plans": [{"plan_id": "01-a"}],
        }))
        .unwrap();
        assert_eq!(
            decoded,
            DashboardEvent::PlanSetLoaded {
                plans: vec![PlanSetEntry {
                    plan_id: "01-a".into(),
                    ..PlanSetEntry::default()
                }],
            }
        );
    }

    #[test]
    fn plan_set_entry_names_its_group_only_when_it_has_one() {
        let nested = PlanSetEntry {
            plan_id: "01-backend".into(),
            group: Some("portal-programme".into()),
            ..PlanSetEntry::default()
        };
        let json = serde_json::to_value(&nested).unwrap();
        assert_eq!(json["group"], "portal-programme");
        assert_eq!(
            serde_json::from_value::<PlanSetEntry>(json).unwrap(),
            nested
        );

        let top_level = serde_json::to_value(PlanSetEntry::default()).unwrap();
        assert!(top_level.get("group").is_none(), "{top_level}");
    }

    #[test]
    fn plan_set_loaded_seeds_pending_plans_and_whole_set_total() {
        let mut snap = DashboardSnapshot {
            run_duration_ms: Some(9),
            run_outcome: Some("succeeded".into()),
            ..DashboardSnapshot::default()
        };

        snap.apply_with_ts(&plan_set_event(&[("01-a", 10), ("02-b", 7)]), 1_000);

        let set = snap.plan_set.as_ref().expect("plan set");
        assert_eq!(set.tasks_total, 17);
        assert_eq!(set.loaded_at_ms, 1_000);
        assert_eq!(set.position("02-b"), Some(1));
        assert_eq!(snap.plans["02-b"].phase, PLAN_SET_PENDING_PHASE);
        assert_eq!(snap.plans["02-b"].tasks_total, 7);
        assert!(!snap.plans["02-b"].active);
        assert_eq!(snap.stats.plans_active, 0);
        assert!(snap.run_duration_ms.is_none() && snap.run_outcome.is_none());
        assert!(!snap.plan_set_complete());
    }

    #[test]
    fn plan_set_completes_only_when_every_member_is_terminal() {
        let mut snap = DashboardSnapshot::default();
        snap.apply(&plan_set_event(&[("01-a", 1), ("02-b", 1), ("03-c", 1)]));

        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "01-a".into(),
            tasks_total: 1,
        });
        snap.apply(&DashboardEvent::PlanCompleted {
            plan_id: "01-a".into(),
            success: false,
        });
        // Between plans nothing is active, but the set is not done.
        assert_eq!(snap.stats.plans_active, 0);
        assert!(!snap.plan_set_complete());

        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "02-b".into(),
            tasks_total: 1,
        });
        snap.apply(&DashboardEvent::PlanCompleted {
            plan_id: "02-b".into(),
            success: true,
        });
        assert!(!snap.plan_set_complete());

        // A member blocked by a failed prerequisite never starts; its
        // terminal event still counts once and closes the set.
        snap.apply(&DashboardEvent::PlanCompleted {
            plan_id: "03-c".into(),
            success: false,
        });
        snap.apply(&DashboardEvent::PlanCompleted {
            plan_id: "03-c".into(),
            success: false,
        });
        assert!(snap.plan_set_complete());
        assert_eq!(snap.stats.plans_active, 0);
        assert_eq!(snap.stats.plans_completed, 1);
        assert_eq!(snap.stats.plans_failed, 2);
    }

    #[test]
    fn plan_set_loaded_does_not_reset_an_active_plan() {
        let mut snap = DashboardSnapshot::default();
        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "live".into(),
            tasks_total: 3,
        });
        snap.apply(&plan_set_event(&[("live", 9)]));
        assert!(snap.plans["live"].active);
        assert_eq!(snap.plans["live"].phase, "started");
        assert_eq!(snap.stats.plans_active, 1);
    }

    #[test]
    fn plan_display_state_carries_times_cost_and_accepted() {
        let mut snap = DashboardSnapshot::default();
        snap.apply_with_ts(&plan_set_event(&[("p1", 2)]), 1_000);
        snap.apply_with_ts(
            &DashboardEvent::PlanStarted {
                plan_id: "p1".into(),
                tasks_total: 2,
            },
            2_000,
        );
        for task_id in ["t1", "t2"] {
            snap.apply_with_ts(
                &DashboardEvent::TaskStarted {
                    plan_id: "p1".into(),
                    task_id: task_id.into(),
                    title: task_id.into(),
                    phase: "implement".into(),
                },
                2_100,
            );
        }
        let usage = |plan_id: &str, metric: &str, value: f64| DashboardEvent::EfficiencyEvent {
            plan_id: plan_id.into(),
            task_id: "t1".into(),
            attempt: None,
            metric: metric.into(),
            value,
        };
        snap.apply_with_ts(&usage("p1", "cost_usd", 0.25), 2_200);
        snap.apply_with_ts(&usage("p1", "cost_usd", 0.5), 2_300);
        // Tokens, and what another plan spends, are not this plan's cost.
        snap.apply_with_ts(&usage("p1", "input_tokens", 900.0), 2_400);
        snap.apply_with_ts(&usage("other", "cost_usd", 4.0), 2_500);
        for (task_id, outcome, ts) in [
            ("t1", "passed", 3_000),
            ("t2", TASK_OUTCOME_ACCEPTED_WITH_FAILURES, 3_500),
        ] {
            snap.apply_with_ts(
                &DashboardEvent::TaskCompleted {
                    plan_id: "p1".into(),
                    task_id: task_id.into(),
                    outcome: outcome.into(),
                },
                ts,
            );
        }
        assert_eq!(snap.plans["p1"].started_at_ms, Some(2_000));
        assert_eq!(snap.plans["p1"].finished_at_ms, None);

        snap.apply_with_ts(
            &DashboardEvent::PlanCompleted {
                plan_id: "p1".into(),
                success: true,
            },
            4_000,
        );
        // A repeated completion does not move the end.
        snap.apply_with_ts(
            &DashboardEvent::PlanCompleted {
                plan_id: "p1".into(),
                success: true,
            },
            9_000,
        );

        let plan = &snap.plans["p1"];
        assert_eq!(plan.started_at_ms, Some(2_000));
        assert_eq!(plan.finished_at_ms, Some(4_000));
        assert_eq!(plan.cost_usd, 0.75);
        assert_eq!(plan.tasks_done, 2);
        assert_eq!(plan.tasks_accepted_with_failures, 1);
        assert_eq!(snap.stats.cost_usd_total, 4.75);

        // The snapshot a reloading client fetches carries them.
        let wire = serde_json::to_value(&snap).expect("serialize snapshot");
        let wire_plan = &wire["plans"]["p1"];
        assert_eq!(wire_plan["started_at_ms"], 2_000);
        assert_eq!(wire_plan["finished_at_ms"], 4_000);
        assert_eq!(wire_plan["cost_usd"], 0.75);
        assert_eq!(wire_plan["tasks_accepted_with_failures"], 1);

        // The plan's next run starts from nothing.
        snap.apply_with_ts(&plan_set_event(&[("p1", 2)]), 10_000);
        let next = &snap.plans["p1"];
        assert_eq!((next.started_at_ms, next.finished_at_ms), (None, None));
        assert_eq!(next.cost_usd, 0.0);
        assert_eq!(next.tasks_accepted_with_failures, 0);
    }

    /// A plan's own check reports each step as it ends (gap-6b6ec1). The
    /// snapshot keeps the latest result of each step on the plan, so a
    /// client that reloads after the check ran counts each step once, as
    /// the live events had it; the plan's next run starts with none.
    #[test]
    fn plan_check_results_are_kept_by_step_and_cleared_by_a_new_run() {
        let finished = |step: u32, passed: bool| DashboardEvent::PlanCheckFinished {
            plan_id: "p1".into(),
            stage: "in_place".into(),
            step,
            steps: 3,
            name: format!("step {step}"),
            scope: "command".into(),
            packages: Vec::new(),
            passed,
            exit_code: Some(i32::from(!passed)),
            reason: None,
            stopped_by: None,
            elapsed_ms: 1_000,
        };
        let started = DashboardEvent::PlanStarted {
            plan_id: "p1".into(),
            tasks_total: 1,
        };
        let completed = |success: bool| DashboardEvent::PlanCompleted {
            plan_id: "p1".into(),
            success,
        };
        let result = |step: u32, passed: bool| PlanCheckResult {
            step,
            steps: 3,
            name: format!("step {step}"),
            passed,
        };

        let mut snap = DashboardSnapshot::default();
        snap.apply_with_ts(&plan_set_event(&[("p1", 1)]), 1_000);
        snap.apply_with_ts(&started, 2_000);
        // Until a step ends the snapshot keeps the shape older clients read.
        let wire = serde_json::to_value(&snap).expect("serialize snapshot");
        assert!(wire["plans"]["p1"].get("plan_checks").is_none(), "{wire}");

        snap.apply_with_ts(&finished(1, true), 3_000);
        snap.apply_with_ts(&finished(2, true), 4_000);
        // A step that reports again counts once, with its latest result.
        snap.apply_with_ts(&finished(2, false), 4_500);
        snap.apply_with_ts(&completed(false), 5_000);
        assert_eq!(
            snap.plans["p1"].plan_checks,
            [result(1, true), result(2, false)]
        );

        // The snapshot a reloading client fetches carries them.
        let wire = serde_json::to_value(&snap).expect("serialize snapshot");
        assert_eq!(
            wire["plans"]["p1"]["plan_checks"],
            serde_json::json!([
                {"step": 1, "steps": 3, "name": "step 1", "passed": true},
                {"step": 2, "steps": 3, "name": "step 2", "passed": false},
            ])
        );
        // A snapshot written before the field existed still loads.
        let mut older = wire;
        older["plans"]["p1"]
            .as_object_mut()
            .expect("a plan object")
            .remove("plan_checks");
        let loaded: DashboardSnapshot =
            serde_json::from_value(older).expect("load an older snapshot");
        assert!(loaded.plans["p1"].plan_checks.is_empty());

        // The plan's next run starts with none, whether it starts the plan
        // directly or announces a plan set first.
        snap.apply_with_ts(&started, 6_000);
        assert!(snap.plans["p1"].plan_checks.is_empty());
        snap.apply_with_ts(&finished(1, true), 7_000);
        snap.apply_with_ts(&completed(true), 8_000);
        assert_eq!(snap.plans["p1"].plan_checks, [result(1, true)]);
        snap.apply_with_ts(&plan_set_event(&[("p1", 1)]), 9_000);
        assert!(snap.plans["p1"].plan_checks.is_empty());

        // A check that reports after its plan ended (the delivery's
        // regression check runs then) is the plan's too.
        snap.apply_with_ts(&started, 10_000);
        snap.apply_with_ts(&completed(true), 11_000);
        snap.apply_with_ts(&finished(1, true), 12_000);
        assert_eq!(snap.plans["p1"].plan_checks, [result(1, true)]);
    }

    /// gap-8a1fb3: the snapshot stamps when each task started and ended, so a
    /// client that reloads mid-run still has every task's times.
    #[test]
    fn task_state_carries_start_and_end_times() {
        let mut snap = DashboardSnapshot::default();
        let started = |task_id: &str| DashboardEvent::TaskStarted {
            plan_id: "p1".into(),
            task_id: task_id.into(),
            title: task_id.into(),
            phase: "implement".into(),
        };
        let completed = |task_id: &str| DashboardEvent::TaskCompleted {
            plan_id: "p1".into(),
            task_id: task_id.into(),
            outcome: "passed".into(),
        };

        snap.apply_with_ts(&started("t1"), 1_000);
        // A repeated start of a running task keeps its clock.
        snap.apply_with_ts(&started("t1"), 1_500);
        assert_eq!(snap.tasks["p1/t1"].started_at_ms, Some(1_000));
        assert_eq!(snap.tasks["p1/t1"].finished_at_ms, None);

        snap.apply_with_ts(&completed("t1"), 3_000);
        // A repeated completion keeps the first end time.
        snap.apply_with_ts(&completed("t1"), 9_000);
        assert_eq!(snap.tasks["p1/t1"].started_at_ms, Some(1_000));
        assert_eq!(snap.tasks["p1/t1"].finished_at_ms, Some(3_000));

        // A task that ends without a start has only an end time.
        snap.apply_with_ts(&completed("t2"), 4_000);
        assert_eq!(snap.tasks["p1/t2"].started_at_ms, None);
        assert_eq!(snap.tasks["p1/t2"].finished_at_ms, Some(4_000));

        // The snapshot a reloading client fetches carries them.
        let wire = serde_json::to_value(&snap).expect("serialize snapshot");
        assert_eq!(wire["tasks"]["p1/t1"]["started_at_ms"], 1_000);
        assert_eq!(wire["tasks"]["p1/t1"]["finished_at_ms"], 3_000);

        // A retry starts a new clock.
        snap.apply_with_ts(&started("t1"), 5_000);
        assert_eq!(snap.tasks["p1/t1"].started_at_ms, Some(5_000));
        assert_eq!(snap.tasks["p1/t1"].finished_at_ms, None);
    }

    #[test]
    fn run_completed_ends_the_clock_of_the_plans_it_stops() {
        let mut snap = DashboardSnapshot::default();
        snap.apply_with_ts(&plan_set_event(&[("a", 1), ("b", 1)]), 1_000);
        snap.apply_with_ts(
            &DashboardEvent::PlanStarted {
                plan_id: "a".into(),
                tasks_total: 1,
            },
            2_000,
        );
        snap.apply_with_ts(
            &DashboardEvent::RunCompleted {
                run_id: None,
                outcome: "cancelled".into(),
                duration_ms: 5_000,
                cleanup_degraded: false,
                surviving_agent_ids: Vec::new(),
                surviving_agent_pids: Vec::new(),
            },
            6_000,
        );
        assert_eq!(snap.plans["a"].started_at_ms, Some(2_000));
        assert_eq!(snap.plans["a"].finished_at_ms, Some(6_000));
        // A member that never started has neither time.
        assert_eq!(snap.plans["b"].started_at_ms, None);
        assert_eq!(snap.plans["b"].finished_at_ms, None);
    }

    /// gap-6f0eca: a run's end names the run when its publisher knows it, and an
    /// older end without a run id still reads.
    #[test]
    fn run_completed_carries_its_run_id() {
        let named = DashboardEvent::RunCompleted {
            run_id: Some("run-1".into()),
            outcome: "succeeded".into(),
            duration_ms: 5,
            cleanup_degraded: false,
            surviving_agent_ids: Vec::new(),
            surviving_agent_pids: Vec::new(),
        };
        let json = serde_json::to_value(&named).expect("serialize");
        assert_eq!(json["type"], "run_completed");
        assert_eq!(json["run_id"], "run-1");
        let back: DashboardEvent = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back, named);

        let older: DashboardEvent = serde_json::from_value(serde_json::json!({
            "type": "run_completed",
            "outcome": "failed",
            "duration_ms": 1,
        }))
        .expect("an end without a run id");
        assert!(matches!(
            older,
            DashboardEvent::RunCompleted { run_id: None, .. }
        ));
        let unnamed = serde_json::to_value(&older).expect("serialize");
        assert!(unnamed.get("run_id").is_none(), "{unnamed}");
    }

    /// bug-60ccba: a run that ends while tasks still run ends them too, at its
    /// time and never as passed: interrupted, or cancelled when the run was
    /// cancelled, which is not a failure (bug-1d09e8). A task that finished
    /// keeps its outcome and time.
    #[test]
    fn run_completed_ends_running_tasks() {
        let started = |task_id: &str| DashboardEvent::TaskStarted {
            plan_id: "p1".into(),
            task_id: task_id.into(),
            title: task_id.into(),
            phase: "implement".into(),
        };
        let run_completed = |outcome: &str| DashboardEvent::RunCompleted {
            run_id: None,
            outcome: outcome.into(),
            duration_ms: 2_000,
            cleanup_degraded: false,
            surviving_agent_ids: Vec::new(),
            surviving_agent_pids: Vec::new(),
        };

        let mut snap = DashboardSnapshot::default();
        snap.apply_with_ts(&plan_set_event(&[("p1", 2)]), 500);
        snap.apply_with_ts(
            &DashboardEvent::PlanStarted {
                plan_id: "p1".into(),
                tasks_total: 2,
            },
            1_000,
        );
        snap.apply_with_ts(&started("t1"), 1_100);
        snap.apply_with_ts(&started("t2"), 1_100);
        snap.apply_with_ts(
            &DashboardEvent::TaskCompleted {
                plan_id: "p1".into(),
                task_id: "t1".into(),
                outcome: TASK_OUTCOME_PASSED.into(),
            },
            2_000,
        );
        snap.apply_with_ts(&run_completed("failed"), 3_000);

        let t2 = &snap.tasks["p1/t2"];
        assert_eq!(t2.outcome.as_deref(), Some(TASK_OUTCOME_INTERRUPTED));
        assert_eq!(t2.finished_at_ms, Some(3_000));
        assert_eq!(
            classify_task_outcome(TASK_OUTCOME_INTERRUPTED),
            TaskOutcomeClass::Failed
        );
        assert_eq!(snap.stats.tasks_active, 0);
        assert_eq!(snap.plans["p1"].tasks_failed, 1);
        assert_eq!(snap.plans["p1"].tasks_passed, 1);
        let t1 = &snap.tasks["p1/t1"];
        assert_eq!(t1.outcome.as_deref(), Some(TASK_OUTCOME_PASSED));
        assert_eq!(t1.finished_at_ms, Some(2_000));

        // A cancelled run's running tasks end cancelled, and no failure is
        // counted.
        let mut snap = DashboardSnapshot::default();
        snap.apply_with_ts(&started("t1"), 1_000);
        snap.apply_with_ts(&run_completed("cancelled"), 2_000);
        assert_eq!(
            snap.tasks["p1/t1"].outcome.as_deref(),
            Some(TASK_OUTCOME_CANCELLED)
        );
        assert_eq!(snap.stats.tasks_failed, 0);
        assert_eq!(snap.stats.tasks_active, 0);
    }

    #[test]
    fn spend_outside_a_plans_run_counts_only_in_the_total() {
        let spend = |task_id: &str, value: f64| DashboardEvent::EfficiencyEvent {
            plan_id: "p1".into(),
            task_id: task_id.into(),
            attempt: None,
            metric: "cost_usd".into(),
            value,
        };
        let mut snap = DashboardSnapshot::default();
        snap.apply(&plan_set_event(&[("p1", 1)]));
        // Generating the plan before it starts.
        snap.apply(&spend("generate", 0.5));
        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "p1".into(),
            tasks_total: 1,
        });
        snap.apply(&spend("t1", 0.25));
        snap.apply(&DashboardEvent::PlanCompleted {
            plan_id: "p1".into(),
            success: true,
        });
        // Revising it afterwards.
        snap.apply(&spend("revise", 1.0));

        assert_eq!(snap.plans["p1"].cost_usd, 0.25);
        assert_eq!(snap.stats.cost_usd_total, 1.75);
    }

    /// bug-11e54b: a side call's cost, such as a call refused before a
    /// failover, counts in its plan's run and the total, as `cost_usd` does;
    /// other metrics with a `_usd` name do not.
    #[test]
    fn side_call_costs_count_in_the_plans_spend() {
        let metric = |metric: &str, value: f64| DashboardEvent::EfficiencyEvent {
            plan_id: "p1".into(),
            task_id: "t1".into(),
            attempt: None,
            metric: metric.into(),
            value,
        };
        let refused = side_call_usd_metric(FAILOVER_REFUSED_SIDE_CALL);
        assert_eq!(refused, "side_call_usd.failover_refused");
        assert_eq!(side_call_role(&refused), Some(FAILOVER_REFUSED_SIDE_CALL));
        assert_eq!(side_call_role("side_call_usd."), None);
        assert_eq!(side_call_role("cost_usd"), None);

        let mut snap = DashboardSnapshot::default();
        snap.apply(&plan_set_event(&[("p1", 1)]));
        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "p1".into(),
            tasks_total: 1,
        });
        snap.apply(&metric(&refused, 0.25));
        snap.apply(&metric("cost_usd", 0.5));
        snap.apply(&metric(&side_call_usd_metric("helper"), 0.125));
        snap.apply(&metric("budget_remaining_usd", 4.0));

        assert_eq!(snap.plans["p1"].cost_usd, 0.875);
        assert_eq!(snap.stats.cost_usd_total, 0.875);
    }

    /// A model call of `task`'s try `attempt` in plan `p1` returned; the
    /// try's calls have cost `so_far`.
    fn call_cost(task: &str, attempt: u32, so_far: f64) -> DashboardEvent {
        DashboardEvent::CallCost {
            plan_id: "p1".into(),
            task_id: task.into(),
            attempt,
            call: 1,
            model: "glm-4.7".into(),
            input_tokens: 1_000,
            output_tokens: 100,
            cache_read_tokens: 0,
            cost_usd: Some(0.125),
            attempt_cost_usd: so_far,
            reasoning_tokens: 0,
            finish_reason: None,
            wall_ms: None,
            first_token_ms: None,
            outcome: None,
        }
    }

    /// `task`'s cost row in plan `p1`: `metric` costing `usd`, naming try
    /// `attempt` when it has one.
    fn cost_metric(task: &str, attempt: Option<u32>, metric: &str, usd: f64) -> DashboardEvent {
        DashboardEvent::EfficiencyEvent {
            plan_id: "p1".into(),
            task_id: task.into(),
            attempt,
            metric: metric.into(),
            value: usd,
        }
    }

    /// `task`'s try `attempt` in plan `p1` settled.
    fn attempt_settled(task: &str, attempt: u32) -> DashboardEvent {
        DashboardEvent::AttemptSettled {
            plan_id: "p1".into(),
            task_id: task.into(),
            attempt,
            settled: Box::new(AttemptSettlement {
                verdict: "passed".into(),
                ..AttemptSettlement::default()
            }),
        }
    }

    /// A snapshot with plan `p1` running, as a Graph run starts it.
    fn running_plan() -> DashboardSnapshot {
        let mut snap = DashboardSnapshot::default();
        snap.apply(&plan_set_event(&[("p1", 2)]));
        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "p1".into(),
            tasks_total: 2,
        });
        snap
    }

    /// gap-ae2586: SPENT counts a running try's calls as they return, and
    /// the try once as it settles: from its cost row, which names it and
    /// comes before its `attempt_settled`, its cost counts in place of its
    /// calls, so SPENT neither doubles nor drops (bug-80c642). The figures
    /// are roko serve's `a_settling_try_counts_once`, in binary fractions.
    #[test]
    fn run_spent_counts_a_running_tries_calls_until_it_settles() {
        let mut snap = running_plan();
        // T1 settled at $0.25 after two calls; T2's try has made two calls,
        // $0.375 so far.
        snap.apply(&call_cost("T1", 1, 0.125));
        assert_eq!(snap.run_spent_usd(), 0.125, "a try's first call");
        snap.apply(&call_cost("T1", 1, 0.25));
        snap.apply(&cost_metric("T1", Some(1), "cost_usd", 0.25));
        snap.apply(&attempt_settled("T1", 1));
        snap.apply(&call_cost("T2", 1, 0.125));
        snap.apply(&call_cost("T2", 1, 0.375));
        let mut seen = vec![snap.run_spent_usd()];
        assert_eq!(snap.plans["p1"].live_tries.len(), 1, "T2 runs");
        // T2's cost row, then its settlement.
        snap.apply(&cost_metric("T2", Some(1), "cost_usd", 0.375));
        seen.push(snap.run_spent_usd());
        snap.apply(&attempt_settled("T2", 1));
        seen.push(snap.run_spent_usd());
        assert_eq!(seen, [0.625, 0.625, 0.625]);
        assert!(snap.plans["p1"].live_tries.is_empty());

        // A try whose settlement comes first leaves then; its cost row,
        // naming no try, still counts.
        snap.apply(&call_cost("T2", 2, 0.125));
        assert_eq!(snap.run_spent_usd(), 0.75);
        snap.apply(&attempt_settled("T2", 2));
        assert_eq!(snap.run_spent_usd(), 0.625);
        snap.apply(&cost_metric("T2", None, "cost_usd", 0.125));
        assert_eq!(snap.run_spent_usd(), 0.75);
        assert_eq!(snap.plans["p1"].spent_usd(), 0.75);

        // The snapshot a reloading client fetches carries the running tries.
        snap.apply(&call_cost("T1", 2, 0.5));
        let wire = serde_json::to_value(&snap).expect("serialize snapshot");
        assert_eq!(
            wire["plans"]["p1"]["live_tries"],
            serde_json::json!({"T1/2": {"calls_usd": 0.5}})
        );
        let reloaded: DashboardSnapshot = serde_json::from_value(wire).expect("deserialize");
        assert_eq!(reloaded.run_spent_usd(), 1.25);

        // The run ends with that try unsettled: it still counts. The plan's
        // next run starts from nothing.
        snap.apply(&DashboardEvent::PlanCompleted {
            plan_id: "p1".into(),
            success: false,
        });
        assert_eq!(snap.run_spent_usd(), 1.25);
        snap.apply(&plan_set_event(&[("p1", 2)]));
        assert!(snap.plans["p1"].live_tries.is_empty());
        assert_eq!(snap.run_spent_usd(), 0.0);
    }

    /// gap-ae2586, bug-b7f6a8: a resumed run's SPENT counts what earlier
    /// processes of the run spent, which roko says just before the plan
    /// starts again; a run that does not resume carries nothing.
    #[test]
    fn run_spent_carries_what_a_resumes_earlier_processes_spent() {
        let mut snap = DashboardSnapshot::default();
        snap.apply(&plan_set_event(&[("p1", 2)]));
        snap.apply(&DashboardEvent::BudgetCarried {
            plan_id: "p1".into(),
            carried_usd: 0.5,
            settled_usd: 0.125,
            ceiling_usd: Some(2.0),
            detail: "carried $0.50".into(),
        });
        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "p1".into(),
            tasks_total: 2,
        });
        snap.apply(&call_cost("T2", 2, 0.125));
        assert_eq!(snap.run_spent_usd(), 0.625);
        snap.apply(&cost_metric("T2", Some(2), "cost_usd", 0.25));
        assert_eq!(snap.plans["p1"].spent_usd(), 0.75);
        let wire = serde_json::to_value(&snap).expect("serialize snapshot");
        assert_eq!(wire["plans"]["p1"]["carried_usd"], 0.5);

        // The next run, not a resume, carries nothing.
        snap.apply(&DashboardEvent::PlanCompleted {
            plan_id: "p1".into(),
            success: true,
        });
        snap.apply(&plan_set_event(&[("p1", 2)]));
        assert_eq!(snap.plans["p1"].carried_usd, 0.0);
        assert_eq!(snap.run_spent_usd(), 0.0);
        let wire = serde_json::to_value(&snap).expect("serialize snapshot");
        assert!(wire["plans"]["p1"].get("carried_usd").is_none(), "{wire}");
    }

    /// gap-ae2586: a call the try's provider refused before the try failed
    /// over is among the try's calls and, as a side call (bug-11e54b), in
    /// the plan's cost already: SPENT counts it once, as roko serve's
    /// summary does (gap-1430ea), whether its row names the try or not.
    #[test]
    fn run_spent_counts_a_call_refused_before_failover_once() {
        let refused = side_call_usd_metric(FAILOVER_REFUSED_SIDE_CALL);
        for attempt in [Some(1), None] {
            let mut snap = running_plan();
            // T2's first try: refused at $0.25, then its substitute's call
            // brought the try to $0.375.
            snap.apply(&call_cost("T2", 1, 0.25));
            snap.apply(&cost_metric("T2", attempt, &refused, 0.25));
            assert_eq!(snap.run_spent_usd(), 0.25, "{attempt:?}");
            snap.apply(&call_cost("T2", 1, 0.375));
            assert_eq!(snap.run_spent_usd(), 0.375, "{attempt:?}");
            // It settles at $0.125, its own calls without the refused one.
            snap.apply(&attempt_settled("T2", 1));
            snap.apply(&cost_metric("T2", None, "cost_usd", 0.125));
            assert_eq!(snap.run_spent_usd(), 0.375, "{attempt:?}");
            // The second try has spent $0.5 so far.
            snap.apply(&call_cost("T2", 2, 0.5));
            assert_eq!(snap.run_spent_usd(), 0.875, "{attempt:?}");
        }
    }

    /// gap-ae2586: the run's SPENT is its plan set's, not that of the plans
    /// of earlier runs a long-lived hub still holds; with no plan set
    /// announced it is every plan's.
    #[test]
    fn run_spent_is_the_announced_plan_sets() {
        let mut snap = DashboardSnapshot::default();
        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "earlier".into(),
            tasks_total: 1,
        });
        snap.apply(&DashboardEvent::EfficiencyEvent {
            plan_id: "earlier".into(),
            task_id: "T1".into(),
            attempt: Some(1),
            metric: "cost_usd".into(),
            value: 4.0,
        });
        snap.apply(&DashboardEvent::PlanCompleted {
            plan_id: "earlier".into(),
            success: true,
        });
        assert_eq!(snap.run_spent_usd(), 4.0, "no plan set: every plan");

        snap.apply(&plan_set_event(&[("p1", 2)]));
        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "p1".into(),
            tasks_total: 2,
        });
        snap.apply(&call_cost("T1", 1, 0.25));
        assert_eq!(snap.run_spent_usd(), 0.25);
    }

    /// gap-1430ea: an efficiency event names its try when it is one try's,
    /// and one without a try reads and writes as before.
    #[test]
    fn an_efficiency_event_names_its_try_when_it_has_one() {
        let event = |attempt| DashboardEvent::EfficiencyEvent {
            plan_id: "p1".into(),
            task_id: "t1".into(),
            attempt,
            metric: side_call_usd_metric(FAILOVER_REFUSED_SIDE_CALL),
            value: 0.25,
        };
        let named = serde_json::to_value(event(Some(2))).expect("serialize");
        assert_eq!(named["type"], "efficiency_event");
        assert_eq!(named["attempt"], 2);
        let unnamed = serde_json::to_value(event(None)).expect("serialize");
        assert!(unnamed.get("attempt").is_none(), "{unnamed}");
        let older: DashboardEvent = serde_json::from_value(serde_json::json!({
            "type": "efficiency_event",
            "plan_id": "p1",
            "task_id": "t1",
            "metric": "cost_usd",
            "value": 0.5,
        }))
        .expect("an event written before the field");
        assert!(matches!(
            older,
            DashboardEvent::EfficiencyEvent { attempt: None, .. }
        ));
    }

    #[test]
    fn plan_display_state_reads_snapshots_written_before_run_stats() {
        let plan: PlanDisplayState = serde_json::from_value(serde_json::json!({
            "plan_id": "p1",
            "phase": "completed",
            "tasks_total": 2,
            "tasks_done": 2,
            "tasks_failed": 0,
            "active": false,
        }))
        .expect("older plan state");
        assert_eq!(plan.tasks_done, 2);
        assert_eq!(plan.tasks_accepted_with_failures, 0);
        assert_eq!((plan.started_at_ms, plan.finished_at_ms), (None, None));
        assert_eq!(plan.cost_usd, 0.0);
    }

    #[test]
    fn task_started_preserves_known_total_and_grows_unknown_total() {
        let mut snap = DashboardSnapshot::default();
        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "known".into(),
            tasks_total: 7,
        });
        snap.apply(&DashboardEvent::TaskStarted {
            plan_id: "known".into(),
            task_id: "t1".into(),
            title: "First".into(),
            phase: "compose".into(),
        });
        assert_eq!(snap.plans["known"].tasks_total, 7);

        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "unknown".into(),
            tasks_total: 0,
        });
        for task_id in ["t1", "t2"] {
            snap.apply(&DashboardEvent::TaskStarted {
                plan_id: "unknown".into(),
                task_id: task_id.into(),
                title: task_id.into(),
                phase: "compose".into(),
            });
        }
        assert_eq!(snap.plans["unknown"].tasks_total, 2);
    }

    #[test]
    fn payment_events_update_dashboard_totals_and_preserve_event_contracts() {
        let mut snap = DashboardSnapshot::default();
        let x402 = DashboardEvent::PaymentReceived {
            feed_id: "feed-1".into(),
            protocol: "x402".into(),
            amount_korai: 2.5,
            payer: "subscriber-1".into(),
            payee: "provider-1".into(),
        };
        let mpp = DashboardEvent::PaymentReceived {
            feed_id: "feed-2".into(),
            protocol: "mpp".into(),
            amount_korai: 4.25,
            payer: "subscriber-2".into(),
            payee: "provider-2".into(),
        };
        let settlement = DashboardEvent::SettlementCompleted {
            protocol: "x402".into(),
            batch_size: 2,
            total_korai: 6.75,
        };

        assert_eq!(
            serde_json::to_value(&x402).expect("serialize payment")["type"],
            "payment_received"
        );
        assert_eq!(
            serde_json::to_value(&settlement).expect("serialize settlement")["type"],
            "settlement_completed"
        );

        snap.apply(&x402);
        snap.apply(&x402);
        snap.apply(&mpp);
        snap.apply(&settlement);
        assert_eq!(snap.payment_count, 3);
        assert!((snap.total_payment_korai - 9.25).abs() < f64::EPSILON);
        assert_eq!(snap.payments_by_protocol.get("x402"), Some(&2));
        assert_eq!(snap.payments_by_protocol.get("mpp"), Some(&1));
        assert_eq!(snap.settlement_count, 1);
    }

    #[test]
    fn inbox_lifecycle_is_idempotent_and_defer_remains_pending() {
        let mut snap = DashboardSnapshot::default();
        let received = DashboardEvent::InboxItemReceived {
            item_id: "pulse-1".into(),
            category: InboxCategory::AgentQuestion,
            urgency: UrgencyLevel::Question,
            summary: "Which deployment target?".into(),
        };
        snap.apply_with_ts(&received, 1_000);
        snap.apply_with_ts(&received, 2_000);
        assert_eq!(snap.inbox_pending_count, 1);
        assert_eq!(snap.inbox_items["pulse-1"].received_at_ms, 1_000);

        snap.apply(&DashboardEvent::InboxDefer {
            item_id: "pulse-1".into(),
            defer_until: "2026-08-16T12:00:00Z".into(),
        });
        assert_eq!(snap.inbox_pending_count, 1);
        assert_eq!(
            snap.inbox_items["pulse-1"].defer_until.as_deref(),
            Some("2026-08-16T12:00:00Z")
        );

        snap.apply(&DashboardEvent::InboxApprove {
            item_id: "pulse-1".into(),
        });
        snap.apply(&DashboardEvent::InboxDismiss {
            item_id: "pulse-1".into(),
        });
        snap.apply_with_ts(&received, 3_000);
        assert_eq!(snap.inbox_pending_count, 0);
        assert!(snap.inbox_items.is_empty());
        assert!(snap.inbox_resolved_ids.contains("pulse-1"));
    }

    #[test]
    fn inbox_routing_matches_attention_policy() {
        for category in [
            InboxCategory::GateVerdict,
            InboxCategory::StructuralChange,
            InboxCategory::SecurityEvent,
        ] {
            let route = inbox_routing(category);
            assert_eq!(route.urgency, UrgencyLevel::Review);
            assert!(route.transport_strip && route.badge && route.full_panel);
        }
        for category in [InboxCategory::AgentQuestion, InboxCategory::BudgetAlert] {
            let route = inbox_routing(category);
            assert_eq!(route.urgency, UrgencyLevel::Question);
            assert!(route.transport_strip);
        }
        for category in [
            InboxCategory::TaskCompletion,
            InboxCategory::KnowledgeEvent,
            InboxCategory::SystemEvent,
        ] {
            let route = inbox_routing(category);
            assert_eq!(route.urgency, UrgencyLevel::Notify);
            assert!(!route.transport_strip);
            assert!(route.badge && route.full_panel);
        }
    }

    #[test]
    fn gate_ring_eviction() {
        let mut snap = DashboardSnapshot::default();
        for i in 0..300 {
            snap.apply(&DashboardEvent::GateResult {
                plan_id: "p1".into(),
                task_id: format!("t{i}"),
                gate: "compile".into(),
                passed: true,
                output_text: None,
            });
        }
        assert_eq!(snap.gates.len(), MAX_GATES);
        assert_eq!(snap.stats.gates_passed, 300);
    }

    #[test]
    fn active_gate_rung_and_output_follow_gate_lifecycle() {
        let mut snap = DashboardSnapshot::default();
        snap.apply_with_ts(
            &DashboardEvent::GateRungStarted {
                plan_id: "plan-a".into(),
                task_id: "task-1".into(),
                rung_name: "compile, test".into(),
            },
            1_000,
        );
        assert_eq!(
            snap.active_gate_rung
                .as_ref()
                .map(|rung| (rung.rung_name.as_str(), rung.started_at_ms)),
            Some(("compile, test", 1_000))
        );

        snap.apply(&DashboardEvent::GateOutputLine {
            plan_id: "plan-a".into(),
            task_id: "task-1".into(),
            attempt: 1,
            gate: "compile".into(),
            line: "Checking roko-core".into(),
            stream: "stderr".into(),
        });
        assert_eq!(
            snap.gate_output_lines.back().map(String::as_str),
            Some("Checking roko-core")
        );

        snap.apply(&DashboardEvent::GateResult {
            plan_id: "plan-a".into(),
            task_id: "task-1".into(),
            gate: "compile".into(),
            passed: true,
            output_text: Some("Checking roko-core".into()),
        });
        assert!(snap.active_gate_rung.is_none());
    }

    #[test]
    fn accepted_with_failures_is_counted_apart_from_passed_and_failed() {
        let mut snap = DashboardSnapshot::default();
        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "p1".into(),
            tasks_total: 0,
        });
        for task_id in ["t1", "t2", "t3"] {
            snap.apply(&DashboardEvent::TaskStarted {
                plan_id: "p1".into(),
                task_id: task_id.into(),
                title: task_id.into(),
                phase: "verify".into(),
            });
        }
        for (task_id, outcome) in [
            ("t1", "passed"),
            ("t2", TASK_OUTCOME_ACCEPTED_WITH_FAILURES),
            ("t3", "failed"),
        ] {
            snap.apply(&DashboardEvent::TaskCompleted {
                plan_id: "p1".into(),
                task_id: task_id.into(),
                outcome: outcome.into(),
            });
        }
        assert_eq!(snap.stats.tasks_completed, 1);
        assert_eq!(snap.stats.tasks_accepted_with_failures, 1);
        assert_eq!(snap.stats.tasks_failed, 1);
        assert_eq!(snap.plans["p1"].tasks_done, 2);
        assert_eq!(snap.plans["p1"].tasks_failed, 1);
        assert_eq!(
            classify_task_outcome("gate_failed"),
            TaskOutcomeClass::Failed
        );
    }

    /// bug-7e1b6b: only a task that passed its verify steps counts as
    /// passed. Unverified and skipped tasks get counts of their own, and a
    /// task that finishes without a `TaskStarted` (it never ran, or ran
    /// between two status polls) is counted all the same.
    #[test]
    fn skipped_and_unverified_tasks_are_not_counted_as_passed() {
        let mut snap = DashboardSnapshot::default();
        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "p1".into(),
            tasks_total: 0,
        });
        for task_id in ["t1", "t2", "t3"] {
            snap.apply(&DashboardEvent::TaskStarted {
                plan_id: "p1".into(),
                task_id: task_id.into(),
                title: task_id.into(),
                phase: "verify".into(),
            });
        }
        for (task_id, outcome) in [
            ("t1", TASK_OUTCOME_PASSED),
            ("t2", TASK_OUTCOME_UNVERIFIED),
            ("t3", "failed"),
            ("t4", "skipped"),
            ("t5", "condition-skipped"),
            ("t6", "failed"),
        ] {
            snap.apply(&DashboardEvent::TaskCompleted {
                plan_id: "p1".into(),
                task_id: task_id.into(),
                outcome: outcome.into(),
            });
        }

        let stats = &snap.stats;
        assert_eq!(stats.tasks_completed, 1);
        assert_eq!(stats.tasks_unverified, 1);
        assert_eq!(stats.tasks_skipped, 2);
        assert_eq!(stats.tasks_failed, 2);
        assert_eq!(stats.tasks_active, 0);
        let plan = &snap.plans["p1"];
        assert_eq!(plan.tasks_passed, 1);
        assert_eq!(plan.tasks_unverified, 1);
        assert_eq!(plan.tasks_skipped, 2);
        assert_eq!(plan.tasks_failed, 2);
        // Progress counts every task that finished without failing.
        assert_eq!(plan.tasks_done, 4);
        assert_eq!(plan.tasks_total, 6);
        assert_eq!(snap.tasks["p1/t4"].outcome.as_deref(), Some("skipped"));
    }

    #[test]
    fn classify_task_outcome_counts_only_verified_passes() {
        use TaskOutcomeClass::{
            AcceptedWithFailures, AlreadySatisfied, Cancelled, Failed, Passed, Skipped, Unverified,
        };
        for (outcome, class) in [
            (TASK_OUTCOME_PASSED, Passed),
            (TASK_OUTCOME_PASSED_WITH_PREEXISTING_FAILURES, Passed),
            ("success", Passed),
            ("succeeded", Passed),
            (TASK_OUTCOME_UNVERIFIED, Unverified),
            (TASK_OUTCOME_ALREADY_SATISFIED, AlreadySatisfied),
            ("completed", Unverified),
            ("skipped", Skipped),
            ("condition-skipped", Skipped),
            ("failed", Failed),
            ("gate_failed", Failed),
            ("error", Failed),
            (TASK_OUTCOME_INTERRUPTED, Failed),
            (TASK_OUTCOME_CANCELLED, Cancelled),
            ("canceled", Cancelled),
            (TASK_OUTCOME_ACCEPTED_WITH_FAILURES, AcceptedWithFailures),
        ] {
            assert_eq!(classify_task_outcome(outcome), class, "{outcome}");
        }
    }

    /// gap-9eb1e1: a task whose work was already there counts as done, apart
    /// from the passes.
    #[test]
    fn already_satisfied_tasks_count_as_done_but_not_as_passed() {
        let mut snap = DashboardSnapshot::default();
        snap.apply(&DashboardEvent::PlanStarted {
            plan_id: "p1".into(),
            tasks_total: 2,
        });
        for (task_id, outcome) in [
            ("t1", TASK_OUTCOME_PASSED),
            ("t2", TASK_OUTCOME_ALREADY_SATISFIED),
        ] {
            snap.apply(&DashboardEvent::TaskCompleted {
                plan_id: "p1".into(),
                task_id: task_id.into(),
                outcome: outcome.into(),
            });
        }

        let stats = &snap.stats;
        assert_eq!(
            (stats.tasks_completed, stats.tasks_already_satisfied),
            (1, 1)
        );
        let plan = &snap.plans["p1"];
        assert_eq!(
            (
                plan.tasks_passed,
                plan.tasks_already_satisfied,
                plan.tasks_done
            ),
            (1, 1, 2)
        );
    }

    #[test]
    fn failing_gate_summary_names_the_command_and_survives_other_tasks() {
        let mut snap = DashboardSnapshot::default();
        snap.apply(&DashboardEvent::GateResult {
            plan_id: "p1".into(),
            task_id: "t1".into(),
            gate: "verify[0:structural]".into(),
            passed: false,
            output_text: Some(
                "$ grep -q PlanSource src/lib.rs\nnoise\nmore noise\nexit status 1".into(),
            ),
        });
        snap.apply(&DashboardEvent::GateResult {
            plan_id: "p1".into(),
            task_id: "t2".into(),
            gate: "verify[0:compile]".into(),
            passed: true,
            output_text: Some("$ cargo check\nFinished".into()),
        });

        let failure = &snap.gate_recent_failures[0];
        assert_eq!(
            failure.summary,
            "$ grep -q PlanSource src/lib.rs | noise | more noise | exit status 1"
        );
        // The live view moved on to t2, but t1's failing output is retained.
        assert_eq!(
            snap.gate_output_lines.front().map(String::as_str),
            Some("$ cargo check")
        );
        let retained = snap.task_gate_output("p1", "t1").expect("t1 output");
        assert!(!retained.passed);
        assert_eq!(retained.lines[0], "$ grep -q PlanSource src/lib.rs");
        assert_eq!(gate_failure_summary(None), "");
    }

    #[test]
    fn task_gate_outputs_keep_each_verify_step() {
        let mut snap = DashboardSnapshot::default();
        let gate_result = |gate: &str, passed: bool, output: &str| DashboardEvent::GateResult {
            plan_id: "p1".into(),
            task_id: "t1".into(),
            gate: gate.into(),
            passed,
            output_text: Some(output.into()),
        };
        let step = |snap: &DashboardSnapshot, gate: &str| {
            snap.task_gate_step_output("p1", "t1", gate).cloned()
        };
        snap.apply(&gate_result("compile", true, "$ cargo check\nFinished"));
        snap.apply(&gate_result("test", false, "$ cargo test\n1 failed"));

        // The failing step did not displace the earlier step's output.
        let compile = step(&snap, "compile").expect("compile");
        assert_eq!(compile.lines, ["$ cargo check", "Finished"]);
        assert!(!step(&snap, "test").expect("test").passed);
        let latest = snap.task_gate_output("p1", "t1").expect("latest");
        assert_eq!(latest.gate, "test");

        // A rerun replaces only that step's output.
        snap.apply(&gate_result("test", true, "$ cargo test\nok"));
        assert_eq!(snap.task_gate_outputs.len(), 2);
        assert!(step(&snap, "test").expect("rerun").passed);
        assert!(step(&snap, "compile").is_some());

        // Steps are bounded per task; the oldest step's output goes first.
        for extra in 2..=MAX_TASK_GATE_STEPS {
            snap.apply(&gate_result(&format!("extra-{extra}"), true, "$ true"));
        }
        assert_eq!(snap.task_gate_outputs.len(), MAX_TASK_GATE_STEPS);
        assert!(step(&snap, "compile").is_none());
        assert!(step(&snap, "test").is_some());
    }

    #[test]
    fn gate_results_update_trends_and_recent_failures() {
        let mut snap = DashboardSnapshot::default();

        snap.apply(&DashboardEvent::GateResult {
            plan_id: "plan-a".into(),
            task_id: "task-1".into(),
            gate: "compile".into(),
            passed: true,
            output_text: None,
        });
        snap.apply(&DashboardEvent::GateResult {
            plan_id: "plan-a".into(),
            task_id: "task-2".into(),
            gate: "compile".into(),
            passed: false,
            output_text: None,
        });

        let trend = snap.gate_trends.get("compile").expect("compile trend");
        assert_eq!(trend.bucket_size_secs, GATE_TREND_BUCKET_SIZE_SECS);
        assert_eq!(trend.slots.len(), GATE_TREND_BUCKET_COUNT);
        let latest = trend.slots.back().expect("latest bucket");
        assert_eq!(latest.pass, 1);
        assert_eq!(latest.fail, 1);

        assert_eq!(snap.gate_recent_failures.len(), 1);
        assert_eq!(snap.gate_recent_failures[0].gate, "compile");
        assert_eq!(snap.gate_recent_failures[0].task_id, "task-2");
    }

    #[test]
    fn error_ring_eviction() {
        let mut snap = DashboardSnapshot::default();
        for i in 0..100 {
            snap.apply(&DashboardEvent::Error {
                message: format!("err {i}"),
            });
        }
        assert_eq!(snap.errors.len(), MAX_ERRORS);
        assert_eq!(snap.stats.errors_total, 100);
    }

    #[test]
    fn diagnosis_ring_dedupes_by_id_and_keeps_latest_copy() {
        let mut snap = DashboardSnapshot::default();

        snap.apply(&DashboardEvent::Diagnosis {
            summary: DiagnosisSummary {
                id: "diag-1".into(),
                ts: diagnosis_timestamp_from_ms(10),
                severity: DiagnosisSeverity::Warn,
                subject: "Circuit Breaker".into(),
                detail: "first copy".into(),
                suggested_action: Some("Restart Agent".into()),
                intervention_taken: Some("Paused plan".into()),
            },
        });
        snap.apply(&DashboardEvent::Diagnosis {
            summary: DiagnosisSummary {
                id: "diag-1".into(),
                ts: diagnosis_timestamp_from_ms(20),
                severity: DiagnosisSeverity::Alert,
                subject: "Circuit Breaker".into(),
                detail: "latest copy".into(),
                suggested_action: Some("Abort Plan".into()),
                intervention_taken: Some("Paused plan".into()),
            },
        });

        assert_eq!(snap.diagnoses.len(), 1);
        assert_eq!(snap.diagnoses[0].detail, "latest copy");
        assert_eq!(snap.diagnoses[0].severity, DiagnosisSeverity::Alert);
    }

    #[test]
    fn agent_output_accumulates() {
        let mut snap = DashboardSnapshot::default();
        snap.apply(&DashboardEvent::AgentSpawned {
            agent_id: "a1".into(),
            plan_id: String::new(),
            task_id: String::new(),
            attempt: 0,
            role: "coder".into(),
            model: String::new(),
            provider: String::new(),
        });
        snap.apply(&DashboardEvent::AgentOutput {
            agent_id: "a1".into(),
            plan_id: String::new(),
            task_id: String::new(),
            attempt: 0,
            content: "hello world".into(),
        });
        assert_eq!(snap.agents["a1"].output_bytes, 11);
    }

    #[test]
    fn agent_spawned_empty_model_records_validation_warning() {
        let mut snap = DashboardSnapshot::default();
        snap.apply_with_ts(
            &DashboardEvent::AgentSpawned {
                agent_id: "a1".into(),
                plan_id: String::new(),
                task_id: String::new(),
                attempt: 0,
                role: "coder".into(),
                model: String::new(),
                provider: String::new(),
            },
            42,
        );

        let warning = snap.event_log.back().expect("validation warning");
        assert_eq!(warning.timestamp_ms, 42);
        assert_eq!(warning.event_type, "validation_warning");
        assert!(warning.message.contains("empty model"));
    }

    #[test]
    fn agent_spawned_records_and_refreshes_provider() {
        let mut snap = DashboardSnapshot::default();
        let spawned = |provider: &str| DashboardEvent::AgentSpawned {
            agent_id: "a1".into(),
            plan_id: String::new(),
            task_id: String::new(),
            attempt: 1,
            role: "coder".into(),
            model: "gpt-5.6-sol".into(),
            provider: provider.into(),
        };
        snap.apply(&spawned("codex-cli"));
        assert_eq!(snap.agents["a1"].provider, "codex-cli");
        // A re-spawn with a different provider replaces it; an empty provider
        // never wipes the recorded one (mirrors the model handling).
        snap.apply(&spawned("openai_compat"));
        assert_eq!(snap.agents["a1"].provider, "openai_compat");
        snap.apply(&spawned(""));
        assert_eq!(snap.agents["a1"].provider, "openai_compat");
    }

    #[test]
    fn load_from_workdir_bootstraps_executor_trackers_and_events() {
        let dir = tempdir().unwrap();
        let roko_dir = dir.path().join(".roko");
        let state_dir = roko_dir.join("state");
        std::fs::create_dir_all(&state_dir).unwrap();

        std::fs::write(
            state_dir.join("executor.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "plan_states": {
                    "plan-1": {
                        "current_phase": { "kind": "implementing" },
                        "task_id": "task-2",
                        "assigned_agents": ["plan-1:task-2"],
                        "gate_results": [
                            { "gate_name": "compile", "passed": true, "timestamp_ms": 42 }
                        ]
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            state_dir.join("task-trackers.json"),
            serde_json::to_vec_pretty(&serde_json::json!([
                {
                    "plan_id": "plan-1",
                    "completed": ["task-0"],
                    "failed": ["task-1"]
                }
            ]))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            state_dir.join("events.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "entries": [
                    {
                        "timestamp_ms": 99,
                        "event_kind": "AgentSpawned",
                        "payload": { "plan_id": "plan-1", "task": "task-2", "role": "Implementer" }
                    },
                    {
                        "timestamp_ms": 100,
                        "event_kind": "ErrorOccurred",
                        "payload": { "message": "boom" }
                    },
                    {
                        "timestamp_ms": 101,
                        "event_kind": "intervention.fired",
                        "payload": {
                            "plan_id": "plan-1",
                            "watcher": "circuit-breaker",
                            "action": "pause",
                            "error_output": "tool timeout",
                            "primary_diagnosis": {
                                "pattern_name": "timeout_error",
                                "suggested_intervention": "restart_agent",
                                "matched_excerpt": "tool timeout"
                            }
                        }
                    }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let snapshot = DashboardSnapshot::load_from_workdir(dir.path()).unwrap();
        assert_eq!(snapshot.stats.plans_active, 1);
        assert_eq!(snapshot.stats.tasks_active, 1);
        assert_eq!(snapshot.stats.tasks_completed, 1);
        assert_eq!(snapshot.stats.tasks_failed, 1);
        assert_eq!(snapshot.stats.agents_active, 1);
        assert_eq!(snapshot.stats.gates_passed, 1);
        assert_eq!(snapshot.stats.errors_total, 1);
        assert_eq!(snapshot.plans["plan-1"].tasks_total, 3);
        assert_eq!(snapshot.agents["plan-1:task-2"].role, "Implementer");
        assert_eq!(snapshot.tasks["plan-1/task-2"].phase, "implementing");
        assert_eq!(snapshot.errors[0].message, "boom");
        assert_eq!(snapshot.diagnoses.len(), 1);
        assert_eq!(snapshot.diagnoses[0].severity, DiagnosisSeverity::Alert);
        assert!(snapshot.diagnoses[0].subject.contains("Circuit Breaker"));
    }

    #[test]
    fn supplied_runner_projection_bypasses_conflicting_legacy_executor() {
        let dir = tempdir().unwrap();
        let state_dir = dir.path().join(".roko/state");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::write(
            state_dir.join("executor.json"),
            serde_json::json!({
                "plan_states": {"legacy": {"current_phase": {"kind": "implementing"}}}
            })
            .to_string(),
        )
        .unwrap();
        let canonical = serde_json::json!({
            "plan_states": {
                "canonical": {
                    "current_phase": {"kind": "implementing"},
                    "task_id": "task-1",
                    "assigned_agents": ["agent-1"]
                }
            }
        });
        let gate_thresholds = serde_json::json!({"rungs": {"compile": 0.9}}).to_string();

        let snapshot = DashboardSnapshot::load_from_workdir_with_runner_projection(
            dir.path(),
            &canonical,
            Some(&gate_thresholds),
        )
        .unwrap();
        assert!(snapshot.plans.contains_key("canonical"));
        assert!(!snapshot.plans.contains_key("legacy"));
        assert_eq!(snapshot.gate_thresholds_json, gate_thresholds);
    }

    #[test]
    fn runner_projection_aligns_queued_started_terminal_and_skipped_semantics() {
        let dir = tempdir().unwrap();
        let runner = serde_json::json!({
            "plan_states": {
                "queued": {"plan_id": "queued", "current_phase": {"kind": "queued"}},
                "started": {"plan_id": "started", "current_phase": {"kind": "implementing"}},
                "terminal": {"plan_id": "terminal", "current_phase": {"kind": "done"}}
            },
            "_runner_projection": {
                "completed_tasks": {"terminal": ["passed"]},
                "failed_tasks": {"terminal": ["failed"]},
                "skipped_tasks": {"terminal": {"skipped": {"PrerequisiteFailed": {"prerequisite": "failed"}}}},
                "lifecycle": {
                    "plans": {"started": "started", "terminal": "succeeded"},
                    "tasks": {
                        "terminal:passed": {"plan_id": "terminal", "task_id": "passed", "status": "passed"},
                        "terminal:failed": {"plan_id": "terminal", "task_id": "failed", "status": "failed"},
                        "terminal:skipped": {"plan_id": "terminal", "task_id": "skipped", "status": "cancelled"}
                    },
                    "task_attempts": {}
                }
            }
        });
        let snapshot =
            DashboardSnapshot::load_from_workdir_with_runner_projection(dir.path(), &runner, None)
                .unwrap();

        assert!(!snapshot.plans["queued"].active);
        assert!(snapshot.plans["started"].active);
        assert!(!snapshot.plans["terminal"].active);
        assert_eq!(snapshot.stats.plans_active, 1);
        assert_eq!(snapshot.plans["terminal"].tasks_total, 3);
        assert_eq!(snapshot.plans["terminal"].tasks_done, 1);
        assert_eq!(snapshot.plans["terminal"].tasks_failed, 1);
        assert_eq!(snapshot.stats.tasks_completed, 1);
        assert_eq!(snapshot.stats.tasks_failed, 1);
        assert_eq!(
            snapshot.tasks["terminal/skipped"].outcome.as_deref(),
            Some("skipped")
        );
    }

    #[test]
    fn load_from_workdir_uses_signal_gates_when_executor_has_none() {
        let dir = tempdir().unwrap();
        let roko_dir = dir.path().join(".roko");
        let state_dir = roko_dir.join("state");
        std::fs::create_dir_all(&state_dir).unwrap();

        std::fs::write(
            state_dir.join("executor.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "plan_states": {
                    "plan-1": {
                        "current_phase": { "kind": "failed" },
                        "task_id": "task-1"
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        // The canonical signal file is signals.jsonl (Workspace::signals_path).
        std::fs::write(
            roko_dir.join("signals.jsonl"),
            format!(
                "{}\n",
                serde_json::json!({
                    "kind": "gate:compile",
                    "created_at_ms": 7,
                    "tags": {
                        "plan_id": "plan-1",
                        "task_id": "task-1",
                        "passed": "false"
                    }
                })
            ),
        )
        .unwrap();

        let snapshot = DashboardSnapshot::load_from_workdir(dir.path()).unwrap();
        assert_eq!(snapshot.stats.plans_failed, 1);
        assert_eq!(snapshot.stats.gates_failed, 1);
        assert_eq!(snapshot.gates.len(), 1);
        assert_eq!(snapshot.gates[0].gate, "compile");
    }

    #[test]
    fn load_from_workdir_bootstraps_experiment_winners() {
        let dir = tempdir().unwrap();
        let learn_dir = dir.path().join(".roko").join("learn");
        std::fs::create_dir_all(&learn_dir).unwrap();

        std::fs::write(
            learn_dir.join("experiments.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "experiments": {
                    "exp-01": {
                        "experiment_id": "exp-01",
                        "section_name": "constraints",
                        "role": "implementer",
                        "variants": [
                            {
                                "id": "winner",
                                "name": "Winner",
                                "slug": "claude-opus-4-6",
                                "active": true
                            },
                            {
                                "id": "runner-up",
                                "name": "Runner Up",
                                "slug": "gpt-5.4",
                                "active": true
                            }
                        ],
                        "stats": {
                            "winner": { "trials": 120, "successes": 114 },
                            "runner-up": { "trials": 120, "successes": 18 }
                        },
                        "status": "Concluded",
                        "winner_id": "winner"
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let snapshot = DashboardSnapshot::load_from_workdir(dir.path()).unwrap();
        assert_eq!(snapshot.experiment_winners.len(), 1);
        assert_eq!(snapshot.experiment_winners[0].experiment_id, "exp-01");
        assert_eq!(snapshot.experiment_winners[0].winner, "claude-opus-4-6");
        assert_eq!(snapshot.experiment_winners[0].sample_size, 120);
        assert!(snapshot.experiment_winners[0].ci_lower <= snapshot.experiment_winners[0].win_rate);
        assert!(snapshot.experiment_winners[0].ci_upper >= snapshot.experiment_winners[0].win_rate);
    }

    /// S06 §5 (8130): M1's live events serialize as `ev.update` and
    /// `m1.episode` and read back the same.
    #[test]
    fn homeostasis_dashboard_events_serialize() {
        let events = [
            DashboardEvent::EvUpdate {
                ev: "pass_rate".to_string(),
                value: Some(0.62),
                bound: 0.70,
                inner: Some(0.75),
                state: "breached".to_string(),
            },
            DashboardEvent::M1Episode {
                episode_id: "ep-0007".to_string(),
                phase: "search".to_string(),
                change: Some("tier_floor.focused: \"cheap\" -> \"mid\"".to_string()),
            },
        ];
        for (event, kind) in events.into_iter().zip(["ev.update", "m1.episode"]) {
            let json = serde_json::to_value(&event).expect("the event serializes");
            assert_eq!(json["type"], kind, "{json}");
            let back: DashboardEvent = serde_json::from_value(json).expect("it reads back");
            assert_eq!(back, event);
        }
        let quiet: DashboardEvent =
            serde_json::from_str(r#"{"type":"m1.episode","episode_id":"ep-1","phase":"idle"}"#)
                .expect("an episode move without a change");
        assert!(matches!(
            quiet,
            DashboardEvent::M1Episode { change: None, .. }
        ));
    }
}
