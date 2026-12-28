//! Phase 2 of plan generation: the planner calls.
//!
//! [`Planner`] makes every planner call of one generation the same way: the
//! strategist with read-only tools under the planner's own turn cap
//! (bug-09cc5f), within what is left of the generation's spend cap
//! (gap-18bfa2, bug-187c5c), its time counted as the planner's (gap-61c95c),
//! and its stage reported as the generation moves on (gap-11d870, bug-1602d4).
//! [`first_reply`] makes the first call and reads a failed one: an auth
//! failure, a planner that ran out of turns, the spend cap and a permanent
//! error end the generation; a transient failure is retried with back-off.
//! [`PlanEpisode`] records the call as the plan-authoring episode
//! (bug-41e2de).

use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Instant;

use anyhow::{Result, anyhow};

use super::pipeline::{
    AGENT_ERROR_PREVIEW_CHARS, PlanClock, PlanProgress, PlanProgressSink, agent_said,
    planner_call_failure,
};
use crate::agent_exec::{
    AgentCapture, AgentCrashClass, AgentExecOpts, SpendLimit, classify_agent_crash,
    persist_capture_episode_distilled_by, run_agent, timed_out_after_secs,
};
use crate::plan_authoring::AuthoringSpend;

/// The planner calls of one generation and what they share: the call they
/// start from, the spend they count against the cap, the clock their time
/// goes on, and where the generation reports each stage.
pub(super) struct Planner<'a> {
    /// The call every planner call starts from: a later call changes its
    /// prompt, and a validation retry its model.
    pub(super) call: AgentExecOpts<'a>,
    /// The planner model, which the progress reports name.
    pub(super) model: &'a str,
    /// What the planner calls cost so far.
    pub(super) spend: &'a AuthoringSpend,
    /// What they may cost together (gap-18bfa2); `None` sets no cap.
    pub(super) capped: Option<f64>,
    /// The costliest model call of the generation so far, which a planner
    /// call's model calls take as the next one's cost (bug-187c5c).
    costliest_model_call: Arc<AtomicU64>,
    pub(super) clock: &'a PlanClock,
    progress: Option<PlanProgressSink>,
    /// The stage last reported, which [`Self::report_spend`] reports again.
    last_stage: std::sync::Mutex<Option<PlanProgress>>,
    /// The caller shows the generation itself (gap-3436e7).
    pub(super) quiet: bool,
}

impl<'a> Planner<'a> {
    pub(super) fn new(
        call: AgentExecOpts<'a>,
        model: &'a str,
        spend: &'a AuthoringSpend,
        capped: Option<f64>,
        clock: &'a PlanClock,
        progress: Option<PlanProgressSink>,
        quiet: bool,
    ) -> Self {
        Self {
            call,
            model,
            spend,
            capped,
            costliest_model_call: Arc::new(AtomicU64::new(0)),
            clock,
            progress,
            last_stage: std::sync::Mutex::new(None),
            quiet,
        }
    }

    /// Why no further planner call is made, once one would pass the cap
    /// (bug-187c5c): what the calls so far cost, and what the costliest of
    /// them cost, must stay within it.
    pub(super) fn cap_reached(&self) -> Option<String> {
        let spend = self.spend;
        self.capped.and_then(|cap| {
            let (spent, next) = (spend.spent_usd(), spend.costliest_call_usd());
            if spent >= cap {
                Some(format!(
                    "plan generation reached its spend cap: its {} planner call(s) cost \
                     ${spent:.4} of ${cap:.2}",
                    spend.calls()
                ))
            } else if spent + next > cap {
                Some(format!(
                    "plan generation would pass its spend cap with another planner call: \
                     its {} call(s) cost ${spent:.4} of ${cap:.2}, and the next would cost \
                     about ${next:.4}, as much as its costliest",
                    spend.calls()
                ))
            } else {
                None
            }
        })
    }

    /// What the model calls of the next planner call may spend: what is left
    /// of the cap (bug-187c5c).
    fn call_limit(&self) -> Option<Arc<SpendLimit>> {
        self.capped.map(|cap| {
            Arc::new(SpendLimit::new(
                (cap - self.spend.spent_usd()).max(0.0),
                Arc::clone(&self.costliest_model_call),
            ))
        })
    }

    /// Whether an improvement is skipped because the cap is reached, which
    /// is said.
    pub(super) fn skip_for_cap(&self, improvement: &str) -> bool {
        match self.cap_reached() {
            Some(reached) => {
                say!(
                    self.quiet,
                    "  {reached}, so the planner is not asked to {improvement}"
                );
                true
            }
            None => false,
        }
    }

    fn emit(&self, stage: PlanProgress) {
        if let Some(progress) = &self.progress {
            progress(&stage);
        }
        *self
            .last_stage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(stage);
    }

    /// Say what the generation is doing as it moves on (gap-11d870). A stage
    /// that makes a planner call counts that call.
    pub(super) fn report(
        &self,
        stage: &'static str,
        (attempt, attempts): (u32, u32),
        reason: Option<String>,
        model: &str,
    ) {
        let calling = !matches!(stage, "writing" | "recording");
        let (elapsed_ms, phases) = self.clock.read();
        self.emit(PlanProgress {
            stage,
            attempt,
            attempts,
            reason,
            model: model.to_string(),
            calls: self.spend.calls() + u32::from(calling),
            cost_usd: self.spend.spent_usd(),
            max_usd: self.capped,
            elapsed_ms,
            phases,
        });
    }

    /// The stage again once its planner call has ended, with the call
    /// counted and its spend in, rather than only when the next stage starts
    /// (bug-1602d4).
    fn report_spend(&self) {
        let last = self
            .last_stage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(stage) = last {
            let (elapsed_ms, phases) = self.clock.read();
            self.emit(PlanProgress {
                calls: self.spend.calls(),
                cost_usd: self.spend.spent_usd(),
                elapsed_ms,
                phases,
                ..stage
            });
        }
    }

    /// One planner call with `prompt` on `model` (the planner model when
    /// `None`), within what is left of the cap, after waiting `backoff`: the
    /// wait is the planner's time, as its call is. Its spend is recorded
    /// and reported once it returns.
    pub(super) async fn ask(
        &self,
        prompt: &str,
        model: Option<&str>,
        backoff: Option<std::time::Duration>,
    ) -> Result<AgentCapture> {
        let limit = self.call_limit();
        let call = self
            .clock
            .planner(async {
                if let Some(backoff) = backoff {
                    tokio::time::sleep(backoff).await;
                }
                run_agent(
                    AgentExecOpts {
                        prompt,
                        model: model.or(self.call.model),
                        spend_limit: limit.as_ref(),
                        ..self.call
                    },
                    None,
                )
                .await
            })
            .await;
        if let Ok(call) = &call {
            self.spend.record(call).await;
            self.report_spend();
        }
        call
    }
}

/// The plan-authoring episode of one generation (bug-41e2de): the planner
/// call it records, from when it started.
pub(super) struct PlanEpisode<'a> {
    pub(super) workdir: &'a std::path::Path,
    /// The `[agent] command`, or `claude` when no config layer sets one.
    pub(super) agent_command: String,
    pub(super) model: Option<&'a str>,
    pub(super) task_kind: &'static str,
    pub(super) task_id: String,
    pub(super) prompt: &'a str,
    pub(super) started_at: chrono::DateTime<chrono::Utc>,
    pub(super) started: Instant,
    /// A chat host's plan writing is distilled by its planner (bug-a0432b).
    pub(super) distiller: Option<&'a str>,
}

impl PlanEpisode<'_> {
    /// Record the episode with the planner's `output`.
    pub(super) async fn record(&self, output: &str, success: bool) {
        let _ = persist_capture_episode_distilled_by(
            self.workdir,
            &self.agent_command,
            self.model,
            self.task_kind,
            &self.task_id,
            self.prompt,
            output,
            success,
            self.started_at,
            self.started.elapsed().as_millis() as u64,
            None,
            self.distiller,
        )
        .await;
    }
}

/// The planner's first reply to the task prompt. A call that fails is read
/// for why: an auth failure, a planner out of turns (bug-09cc5f), the spend
/// cap (bug-187c5c) and a permanent error end the generation; a transient
/// failure is retried with exponential back-off. A reply with no output ends
/// it too.
pub(super) async fn first_reply(
    planner: &Planner<'_>,
    episode: &PlanEpisode<'_>,
    slug: &str,
) -> Result<String> {
    let quiet = planner.quiet;
    let planner_model = planner.model;
    let spend = planner.spend;
    say!(quiet, "  Generating plan: {slug}");
    planner.clock.lifted();
    planner.report("planning", (1, 1), None, planner_model);
    let call = planner.ask(episode.prompt, None, None).await?;
    let (exit_code, output) = (call.exit_code, call.output);
    if exit_code == 0 {
        say!(quiet, "  ✓ Plan generated for: {slug}");
    } else {
        say!(quiet, "  ✗ Plan generation failed");
    }
    tracing::info!(
        exit_code,
        output_len = output.len(),
        output_trimmed_len = output.trim().len(),
        "plan generate: agent returned"
    );
    // ── Crash classification and retry for non-zero exit codes ──────
    let (_exit_code, output) = if exit_code != 0 {
        let crash_class = classify_agent_crash(&output);
        episode.record(&output, false).await;

        // Auth errors: fail fast with actionable message.
        if matches!(crash_class, AgentCrashClass::AuthenticationError) {
            return Err(anyhow!(
                "plan generation agent auth failure (exit code {exit_code}): {}{}\n\
                 Hint: check the API key of the planner model `{planner_model}`'s provider \
                 in roko.toml or ~/.roko/.env",
                crash_class.recovery_hint(),
                agent_said(&output)
            ));
        }

        // bug-09cc5f: a planner that used every turn it had is not asked
        // again; the same prompt under the same cap would most likely
        // stop there too.
        if matches!(crash_class, AgentCrashClass::TurnCapReached) {
            return Err(anyhow!(
                "plan generation stopped: the planner ran out of turns before it wrote the \
                 plan. Hint: {}{}",
                crash_class.recovery_hint(),
                agent_said(&output)
            ));
        }

        // bug-187c5c: a planner call stopped at what was left of the cap
        // is not made again, and no plan was written. So is one the day's
        // ceiling stopped (bug-219ca7).
        if matches!(crash_class, AgentCrashClass::BudgetExhausted) {
            let hint = if output.contains(roko_learn::spend_ceilings::DAILY_KEY) {
                "raise `[budget] max_daily_usd`, or plan again on the next UTC day"
            } else {
                "raise `[authoring] max_generation_usd`, or pass `--max-usd` to `roko plan \
                 generate`"
            };
            return Err(anyhow!(
                "plan generation reached its spend cap: its {} planner call(s) cost ${:.4}, \
                 and the planner stopped before it wrote the plan: {}; no plan was written. \
                 Hint: {hint}",
                spend.calls(),
                spend.spent_usd(),
                output.trim()
            ));
        }

        // Non-retriable errors (model not found, context overflow): fail
        // immediately because a retry will hit the same permanent error.
        if !crash_class.is_retriable() {
            let preview = crate::run::truncate(&output, AGENT_ERROR_PREVIEW_CHARS);
            return Err(anyhow!(
                "plan generation agent failed (exit code {exit_code}, {crash_class:?}): \
                 {preview}\nHint: {}",
                crash_class.recovery_hint()
            ));
        }

        // Retriable errors (rate limit, network, timeout, unknown): retry
        // with exponential back-off. Unknown crashes (signal/OOM/transient)
        // get 2 attempts; rate-limit / network get 3. A call that ran into
        // the time limit gets 1: each attempt can take that long again
        // (gap-11d870).
        let max_crash_retries: u32 = match crash_class {
            AgentCrashClass::Timeout => 1,
            AgentCrashClass::Unknown => 2,
            _ => 3,
        };
        let mut last_exit_code = exit_code;
        let mut last_output = output;

        for attempt in 1..=max_crash_retries {
            let retry_class = classify_agent_crash(&last_output);
            if let Some(reached) = planner.cap_reached() {
                return Err(anyhow!(
                    "{reached}, so it stopped before retrying a planner call that failed: \
                     {}{}\nHint: raise `[authoring] max_generation_usd`, or pass \
                     `--max-usd` to `roko plan generate`",
                    retry_class.recovery_hint(),
                    agent_said(&last_output)
                ));
            }
            planner.report(
                "retrying",
                (attempt + 1, max_crash_retries + 1),
                Some(planner_call_failure(retry_class, &last_output)),
                planner_model,
            );
            // Exponential back-off: 1 s, 2 s, 4 s …
            let backoff_secs = 1u64 << (attempt - 1).min(3);
            say!(
                quiet,
                "  plan generation agent {} (attempt {}/{}) \u{2014} \
                 waiting {backoff_secs}s then retrying\u{2026}",
                retry_class.recovery_hint(),
                attempt,
                max_crash_retries + 1,
            );
            // The backoff is the planner's time, as its retry is.
            let retry = planner
                .ask(
                    episode.prompt,
                    None,
                    Some(std::time::Duration::from_secs(backoff_secs)),
                )
                .await?;
            last_exit_code = retry.exit_code;
            last_output = retry.output;
            if last_exit_code == 0 {
                say!(quiet, "  \u{2713} Retry {attempt} succeeded");
                break;
            }
        }

        if last_exit_code != 0 {
            let final_class = classify_agent_crash(&last_output);
            if let Some(limit) = timed_out_after_secs(&last_output) {
                return Err(anyhow!(
                    "plan generation stopped after {} planner calls: the last ran into \
                     roko's {limit} s limit for one call and was stopped. Hint: {}",
                    max_crash_retries + 1,
                    final_class.recovery_hint(),
                ));
            }
            return Err(anyhow!(
                "plan generation agent failed after {} attempts \
                 (last exit code {last_exit_code}): {}{}",
                max_crash_retries + 1,
                final_class.recovery_hint(),
                agent_said(&last_output)
            ));
        }

        (last_exit_code, last_output)
    } else {
        (exit_code, output)
    };
    if output.trim().is_empty() {
        episode.record(&output, false).await;
        return Err(anyhow!(
            "plan generation agent returned empty output for {slug} — \
             the model may not support the required output format"
        ));
    }
    Ok(output)
}
