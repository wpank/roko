//! Phase 4 of plan generation: the candidate plans, and the one written.
//!
//! A candidate is a planner reply that [`DraftRepairs`] made a plan of, whose
//! answered open questions are folded into their tasks for an unattended
//! plan (bug-7a08a8), whose planner-written acceptance tests are all the
//! plan's `[task.accept]` names (3221), and that has no spec hard fail
//! (3218). [`choose`] asks again when the first reply holds none, escalating
//! the model (bug-f0d60c), within the spend cap (gap-18bfa2); then asks once
//! more, keeping the better plan, when a candidate hides its checks' output
//! (bug-59ed90), leaves out the source's checks, has a check that cannot pass
//! or a task no check can see (gap-dc5d7c, gap-ecafde, bug-27f00b), or scores
//! low on spec quality (3218). A plan that keeps fewer than half the checks
//! its source states is not written (bug-72dc0d).

use std::collections::HashMap;
use std::time::Instant;

use anyhow::{Result, anyhow};
use indexmap::IndexMap;
use roko_core::config::SpecQualityConfig;
use roko_core::config::schema::ModelProfile;
use roko_learn::runtime_feedback::GenerationSpecQuality;

use super::accept_blocks::{self, AcceptBlock};
use super::draft_repairs::DraftRepairs;
use super::pipeline::{
    PROGRESS_REASON_CHARS, extraction_retry_prompt, fold_answered_questions, hidden_output_lines,
    hidden_output_regeneration_prompt, keep_rejected_draft, next_tier_model,
    spec_regeneration_prompt, spec_scores,
};
use super::planner_call::Planner;
use super::{runnable, source_checks};
use crate::agent_exec::{AgentCrashClass, classify_agent_crash};
use crate::task_parser::TasksFile;

/// How a validation retry may move up the model chain (bug-f0d60c).
pub(super) struct Escalation<'a> {
    /// `[agent.escalation] escalate_model`.
    pub(super) enabled: bool,
    pub(super) tier_models: &'a HashMap<String, String>,
    pub(super) models: &'a IndexMap<String, ModelProfile>,
    /// The only models a chat host's retries may escalate to: those roko's
    /// own tool loop runs (bug-a0432b). `None` for any other caller.
    pub(super) chat_host_models: Option<&'a [String]>,
}

/// The plan [`choose`] settled on, or why there is none, with what goes
/// with it.
pub(super) struct Chosen {
    /// The plan's tasks.toml, or why the last draft was refused.
    pub(super) plan: std::result::Result<String, String>,
    /// The planner-written acceptance tests the plan names (3221).
    pub(super) accept: Vec<AcceptBlock>,
    /// The open questions moved into their tasks (bug-7a08a8).
    pub(super) folded: Vec<String>,
    /// What roko changed in the draft (gap-0fb7d9).
    pub(super) repairs: Vec<String>,
    /// The plan's spec-quality record (3218).
    pub(super) spec_quality: Option<GenerationSpecQuality>,
    /// What became of the source's checks (gap-dc5d7c).
    pub(super) source_coverage: Option<source_checks::SourceCoverage>,
    /// Whether the planner was asked again for the source's checks.
    pub(super) checks_regenerated: bool,
    /// How many replies were kept as rejected drafts (bug-f0d60c).
    pub(super) rejected_drafts: u32,
    /// Why the retries stopped early, when the cap stopped them (gap-18bfa2).
    pub(super) stopped_at_cap: Option<String>,
}

/// The candidates of one generation, by their tasks.toml: what goes with
/// each, and the replies kept as rejected drafts.
struct Candidates<'a> {
    drafts: &'a DraftRepairs<'a>,
    unattended: bool,
    spec_config: &'a SpecQualityConfig,
    /// 3221: each candidate's planner-written acceptance tests.
    accept_for: HashMap<String, Vec<AcceptBlock>>,
    /// bug-7a08a8: the open questions an unattended plan's planner answered
    /// itself, moved into their tasks.
    folded_for: HashMap<String, Vec<String>>,
    /// gap-0fb7d9: what roko changed in each candidate's draft.
    repairs_for: HashMap<String, Vec<String>>,
    /// bug-f0d60c: each reply that held no plan that validates is kept.
    rejected_drafts: u32,
}

impl Candidates<'_> {
    /// The candidate in planner reply `raw`, or why it is refused. 3218: a
    /// spec hard fail (a verify step that can never fail, a missing context
    /// file, ...) is a validation failure, so the retries name the task,
    /// the rule and the detail. 3221: the planner may write acceptance tests
    /// as `accept:<path>` blocks; every `[task.accept]` src must be one of
    /// them (or a test the plan already has).
    fn try_extract_and_validate(&mut self, raw: &str) -> std::result::Result<String, String> {
        let (validated, repairs) = self.drafts.extract_and_validate(raw)?;
        let validated = if self.unattended {
            let (plan, folded) =
                fold_answered_questions(&validated).map_err(|error| format!("{error:#}"))?;
            if !folded.is_empty() {
                self.folded_for.insert(plan.clone(), folded);
            }
            plan
        } else {
            validated
        };
        let accept = accept_blocks::extract(raw)?;
        accept_blocks::check_sources(&validated, &accept, self.drafts.plan_dir)?;
        match spec_scores(&validated, self.drafts.workdir, self.spec_config) {
            Some(scores) if !scores.hard_fails.is_empty() => Err(format!(
                "generated plan has spec hard fails; every check must be able to fail, \
                 every context file must exist, and no test or criterion may assert one \
                 call to two values:\n{}",
                scores
                    .hard_fails
                    .iter()
                    .map(|line| format!("  - {line}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )),
            _ => {
                self.accept_for.insert(validated.clone(), accept);
                self.repairs_for.insert(validated.clone(), repairs);
                Ok(validated)
            }
        }
    }

    /// gap-dc5d7c: what became of the source's checks in a candidate plan;
    /// gap-ecafde: which of its verify steps cannot pass as written;
    /// bug-27f00b: which of its tasks no check can see.
    fn assess(
        &self,
        candidate: &str,
    ) -> Option<(
        source_checks::SourceCoverage,
        Vec<runnable::Unrunnable>,
        Vec<runnable::Unchecked>,
    )> {
        let (workdir, probe) = (self.drafts.workdir, self.drafts.probe);
        TasksFile::parse_str(candidate).ok().map(|plan| {
            let unrunnable = runnable::problems(&plan, workdir, probe);
            let unchecked = runnable::unchecked(&plan, workdir, probe);
            let coverage =
                source_checks::SourceCoverage::of(self.drafts.checks, &plan, &unrunnable);
            (coverage, unrunnable, unchecked)
        })
    }

    /// How far a candidate falls short: the source checks it does not keep,
    /// then its steps that cannot pass and its tasks no check can see
    /// (everything when it does not parse). Fewer is better, checks first.
    fn missing_of(&self, candidate: &str) -> (usize, usize) {
        self.assess(candidate).map_or(
            (self.drafts.checks.len(), usize::MAX),
            |(coverage, unrunnable, unchecked)| {
                (coverage.unkept(), unrunnable.len() + unchecked.len())
            },
        )
    }

    /// Keep `reply`, which held no plan that validates, for `error`.
    fn keep_draft(&mut self, reply: &str, error: &str) {
        self.rejected_drafts += 1;
        if let Some(path) = keep_rejected_draft(
            self.drafts.workdir,
            self.drafts.slug,
            self.rejected_drafts,
            reply,
            error,
        ) {
            say!(
                self.drafts.quiet,
                "  Kept the rejected draft in {}",
                path.display()
            );
        }
    }
}

/// The plan the planner's `output`, the reply to `task_prompt`, leads to,
/// asking `planner` again as the module docs say. `source_kind` names the
/// source in a retry prompt, which quotes at most `source_chars` of it.
/// Returns an error only for a plan that keeps too few of its source's
/// checks (bug-72dc0d); a generation whose drafts all failed returns
/// [`Chosen::plan`] as the last draft's error.
#[allow(clippy::too_many_arguments)]
pub(super) async fn choose(
    planner: &Planner<'_>,
    drafts: &DraftRepairs<'_>,
    escalation: &Escalation<'_>,
    task_prompt: &str,
    source_kind: &str,
    source_chars: usize,
    output: &str,
    unattended: bool,
    spec_config: &SpecQualityConfig,
) -> Result<Chosen> {
    let mut candidates = Candidates {
        drafts,
        unattended,
        spec_config,
        accept_for: HashMap::new(),
        folded_for: HashMap::new(),
        repairs_for: HashMap::new(),
        rejected_drafts: 0,
    };

    // First attempt uses the output we already have.
    let mut validated_toml = candidates.try_extract_and_validate(output);
    if let Err(error) = &validated_toml {
        candidates.keep_draft(output, error);
    }

    // gap-18bfa2: why the retries stopped early, if the cap stopped them.
    let stopped_at_cap = if validated_toml.is_err() {
        let retry = Retry {
            escalation,
            task_prompt,
            source_kind,
            source_chars,
        };
        retry_until_valid(
            &mut candidates,
            planner,
            &retry,
            &mut validated_toml,
            output,
        )
        .await
    } else {
        None
    };
    unhide_checks(&mut candidates, planner, task_prompt, &mut validated_toml).await;
    let checks_regenerated =
        keep_source_checks(&mut candidates, planner, task_prompt, &mut validated_toml).await;
    let spec_quality =
        raise_spec_quality(&mut candidates, planner, task_prompt, &mut validated_toml).await;
    settle(
        candidates,
        validated_toml,
        checks_regenerated,
        spec_quality,
        stopped_at_cap,
    )
}

/// What a validation retry asks with (bug-f0d60c).
struct Retry<'a> {
    escalation: &'a Escalation<'a>,
    task_prompt: &'a str,
    source_kind: &'a str,
    source_chars: usize,
}

/// Ask the planner again, up to 2 times, while its replies hold no plan that
/// validates, escalating to a higher-tier model when validation keeps
/// failing; `validated_toml` ends as the last reply's plan or error. Returns
/// why the retries stopped early, when the spend cap stopped them.
async fn retry_until_valid(
    candidates: &mut Candidates<'_>,
    planner: &Planner<'_>,
    retry: &Retry<'_>,
    validated_toml: &mut std::result::Result<String, String>,
    output: &str,
) -> Option<String> {
    let quiet = candidates.drafts.quiet;
    let effective_model = planner.call.model;
    let escalation = retry.escalation;
    let max_retries = 2u32;
    let mut escalated_model: Option<String> = None;
    let mut last_output = output.to_string();

    for attempt in 1..=max_retries {
        let t_retry = Instant::now();
        if let Some(reached) = planner.cap_reached() {
            say!(quiet, "  {reached}; not asking the planner again");
            return Some(reached);
        }

        // Escalate model on format/validation failures (not auth/network),
        // only ever upward from the planner model, and only to a model
        // this workspace configures.
        let current_model = escalated_model.as_deref().or(effective_model);
        if escalation.enabled {
            if let Some(next) =
                next_tier_model(current_model, escalation.tier_models, escalation.models)
                && escalation
                    .chat_host_models
                    .is_none_or(|models| models.contains(&next))
            {
                tracing::info!(
                    from = current_model.unwrap_or("<default>"),
                    to = next.as_str(),
                    attempt,
                    "plan generate: escalating model tier on validation failure"
                );
                say!(
                    quiet,
                    "⬆️  Escalating model: {} → {next}",
                    current_model.unwrap_or("<default>"),
                );
                escalated_model = Some(next);
            }
        }
        let retry_model = escalated_model.as_deref().or(effective_model);

        tracing::warn!(
            attempt,
            max_retries,
            model = retry_model.unwrap_or("<default>"),
            err = validated_toml.as_ref().unwrap_err().as_str(),
            "plan generate: TOML extraction/validation failed, retrying"
        );
        say!(
            quiet,
            "⚠️  The planner's reply held no plan that validates (attempt {}/{}); asking \
             again with its errors…",
            attempt,
            max_retries + 1,
        );
        let error = validated_toml.as_ref().unwrap_err();
        planner.report(
            "fixing",
            (attempt, max_retries),
            Some(format!(
                "the reply held no plan that validates: {}",
                crate::run::truncate(error, PROGRESS_REASON_CHARS)
            )),
            retry_model.unwrap_or(planner.model),
        );
        let retry_prompt = extraction_retry_prompt(
            retry.task_prompt,
            retry.source_kind,
            &last_output,
            error,
            retry.source_chars,
        );
        let retry_result = planner.ask(&retry_prompt, retry_model, None).await;

        match retry_result.map(|retry| (retry.exit_code, retry.output)) {
            Ok((0, retry_output)) if !retry_output.trim().is_empty() => {
                *validated_toml = candidates.try_extract_and_validate(&retry_output);
                match &*validated_toml {
                    Ok(_) => {
                        tracing::info!(
                            attempt,
                            model = retry_model.unwrap_or("<default>"),
                            retry_ms = t_retry.elapsed().as_millis() as u64,
                            "plan generate: retry succeeded"
                        );
                        say!(quiet, "✅ Retry {attempt} succeeded");
                        break;
                    }
                    Err(error) => candidates.keep_draft(&retry_output, error),
                }
                last_output = retry_output;
            }
            // bug-187c5c: a retry stopped at what was left of the cap
            // is not made again.
            Ok((_, retry_output))
                if matches!(
                    classify_agent_crash(&retry_output),
                    AgentCrashClass::BudgetExhausted
                ) =>
            {
                let reached = format!(
                    "plan generation reached its spend cap: {}",
                    retry_output.trim()
                );
                say!(quiet, "  {reached}; not asking the planner again");
                return Some(reached);
            }
            // Non-zero exit (auth/network errors) — do NOT escalate model,
            // just log and retry with the same model.
            Ok((code, _)) => {
                tracing::warn!(
                    attempt,
                    code,
                    retry_ms = t_retry.elapsed().as_millis() as u64,
                    "plan generate: retry agent failed (not escalating — agent error)"
                );
                // Revert escalation: auth/network failures won't be fixed
                // by a different model.
                escalated_model = None;
            }
            Err(err) => {
                tracing::warn!(
                    attempt,
                    %err,
                    retry_ms = t_retry.elapsed().as_millis() as u64,
                    "plan generate: retry agent error (not escalating — transport error)"
                );
                escalated_model = None;
            }
        }
    }
    None
}

/// bug-59ed90: a check that hides its test runner's output fails without
/// saying why, so the planner is asked once more to rewrite such checks,
/// and the plan that hides fewer is kept.
async fn unhide_checks(
    candidates: &mut Candidates<'_>,
    planner: &Planner<'_>,
    task_prompt: &str,
    validated_toml: &mut std::result::Result<String, String>,
) {
    let Ok(candidate) = &*validated_toml else {
        return;
    };
    let hidden = hidden_output_lines(candidate);
    if hidden.is_empty() || planner.skip_for_cap("rewrite the checks that hide their output") {
        return;
    }
    say!(
        candidates.drafts.quiet,
        "  {} check(s) hide their test runner's output; asking the planner once more",
        hidden.len()
    );
    planner.report(
        "regenerating",
        (1, 1),
        Some(format!(
            "{} check(s) hide their test runner's output",
            hidden.len()
        )),
        planner.model,
    );
    let prompt = hidden_output_regeneration_prompt(task_prompt, candidate, &hidden);
    let retry = planner.ask(&prompt, None, None).await;
    if let Ok(retry) = retry
        && retry.exit_code == 0
        && let Ok(better) = candidates.try_extract_and_validate(&retry.output)
        && hidden_output_lines(&better).len() < hidden.len()
        && candidates.missing_of(&better) <= candidates.missing_of(candidate)
    {
        *validated_toml = Ok(better);
    }
}

/// gap-dc5d7c: a plan that does not keep some of the source's checks (no
/// step checks them, or only a grep or a build does, and no reason says why
/// no command can) is sent back once, naming them, and the plan that keeps
/// more is kept. gap-ecafde: so is a plan with a verify step that cannot
/// pass as written; bug-27f00b: and one with a task no check can see;
/// gap-5c7f9a: and one that splits its tasks other than the notes do.
/// Returns whether the planner was asked.
async fn keep_source_checks(
    candidates: &mut Candidates<'_>,
    planner: &Planner<'_>,
    task_prompt: &str,
    validated_toml: &mut std::result::Result<String, String>,
) -> bool {
    let drafts = candidates.drafts;
    let quiet = drafts.quiet;
    let Ok(candidate) = &*validated_toml else {
        return false;
    };
    let Some((coverage, unrunnable, unchecked)) = candidates.assess(candidate) else {
        return false;
    };
    if !(coverage.unkept() > 0
        || !unrunnable.is_empty()
        || !unchecked.is_empty()
        || drafts.count_off(candidate).is_some())
        || planner.skip_for_cap("keep the source checks it left out")
    {
        return false;
    }
    let missing = (coverage.unkept(), unrunnable.len() + unchecked.len());
    let tasks = drafts.count_off(candidate);
    let mut parts = Vec::new();
    if let Some((stated, drafted)) = tasks {
        parts.push(format!(
            "the plan has {drafted} task(s) where the source's notes state {stated}"
        ));
    }
    if coverage.unkept() > 0 {
        parts.push(format!(
            "{} of the source's {} checks are not kept as verify steps",
            coverage.unkept(),
            drafts.checks.len()
        ));
    }
    if !unrunnable.is_empty() {
        parts.push(format!(
            "{} verify step(s) cannot pass as written",
            unrunnable.len()
        ));
    }
    if !unchecked.is_empty() {
        parts.push(format!(
            "{} task(s) have no check that can see their work",
            unchecked.len()
        ));
    }
    let why = parts.join(", and ");
    say!(quiet, "  {why}; asking the planner once more");
    planner.report("regenerating", (1, 1), Some(why), planner.model);
    let prompt = source_checks::regeneration_prompt(
        task_prompt,
        candidate,
        &coverage,
        &unrunnable,
        &unchecked,
        tasks,
    );
    let retry = planner.ask(&prompt, None, None).await;
    // bug-72dc0d: the plan asked for is kept only when it does
    // better, and when it is not, the person is told why.
    let better = match retry {
        Err(error) => Err(format!("the planner call failed: {error:#}")),
        Ok(retry) if retry.exit_code != 0 => Err(format!(
            "the planner exited with status {}",
            retry.exit_code
        )),
        Ok(retry) => match candidates.try_extract_and_validate(&retry.output) {
            Err(error) => {
                candidates.keep_draft(&retry.output, &error);
                Err(format!("its plan does not validate: {error}"))
            }
            // gap-5c7f9a: as many checks kept and the notes' task
            // count met is better too.
            Ok(better)
                if (
                    candidates.missing_of(&better),
                    drafts.count_off(&better).is_some(),
                ) >= (missing, tasks.is_some()) =>
            {
                let (unkept, problems) = candidates.missing_of(&better);
                let count =
                    drafts
                        .count_off(&better)
                        .map_or_else(String::new, |(stated, drafted)| {
                            format!(", and {drafted} task(s) where the notes state {stated}")
                        });
                Err(format!(
                    "it leaves {unkept} source check(s) unkept and {problems} step(s) or \
                     task(s) that cannot pass or be seen{count}, against {} and {} before",
                    missing.0, missing.1
                ))
            }
            Ok(better)
                if hidden_output_lines(&better).len() > hidden_output_lines(candidate).len() =>
            {
                Err("more of its checks hide their test runner's output".to_string())
            }
            Ok(better) => Ok(better),
        },
    };
    match better {
        Ok(better) => *validated_toml = Ok(better),
        Err(why) => {
            say!(
                quiet,
                "  The plan written again is not kept, so the first stands: {why}"
            );
            tracing::warn!(slug = drafts.slug, %why, "plan generate: regeneration not kept");
        }
    }
    true
}

/// 3218: score the plan. A weak one (a mean below `[spec_quality]
/// allow_threshold`, or a task below `block_threshold`) is regenerated once
/// with each weak task's missing rules, and the better plan is kept: no hard
/// fail, a higher mean and no more checks that hide their runner's output
/// (bug-59ed90). Returns the kept plan's spec-quality record.
async fn raise_spec_quality(
    candidates: &mut Candidates<'_>,
    planner: &Planner<'_>,
    task_prompt: &str,
    validated_toml: &mut std::result::Result<String, String>,
) -> Option<GenerationSpecQuality> {
    let (quiet, workdir, spec_config) = (
        candidates.drafts.quiet,
        candidates.drafts.workdir,
        candidates.spec_config,
    );
    let Ok(candidate) = &*validated_toml else {
        return None;
    };
    let scores = spec_scores(candidate, workdir, spec_config)?;
    let mut kept = (candidate.clone(), scores);
    let weak = kept.1.is_weak(spec_config);
    if weak && !planner.skip_for_cap("raise the plan's spec quality") {
        say!(
            quiet,
            "  Spec quality is low (mean {:.1}, lowest task {:.1}); asking the planner \
             once more",
            kept.1.mean,
            kept.1.min
        );
        planner.report(
            "regenerating",
            (1, 1),
            Some(format!(
                "the plan's spec quality is low (mean {:.1}, lowest task {:.1})",
                kept.1.mean, kept.1.min
            )),
            planner.model,
        );
        let prompt = spec_regeneration_prompt(task_prompt, &kept.0, &kept.1);
        let retry = planner.ask(&prompt, None, None).await;
        if let Ok(retry) = retry
            && retry.exit_code == 0
            && let Ok(better) = candidates.try_extract_and_validate(&retry.output)
            && let Some(better_scores) = spec_scores(&better, workdir, spec_config)
            && better_scores.mean > kept.1.mean
            && hidden_output_lines(&better).len() <= hidden_output_lines(&kept.0).len()
            && candidates.missing_of(&better) <= candidates.missing_of(&kept.0)
        {
            kept = (better, better_scores);
        }
    }
    say_out!(quiet, "📋 {}", kept.1.summary_line());
    let record = kept.1.record(weak);
    *validated_toml = Ok(kept.0);
    Some(record)
}

/// What the candidates settled on: the plan with what goes with it, after
/// saying what became of the source's checks (gap-dc5d7c), each step that
/// still cannot pass (gap-ecafde) and each task no check can see
/// (bug-27f00b). A plan that keeps fewer than half the checks its source
/// states is not written (bug-72dc0d).
fn settle(
    mut candidates: Candidates<'_>,
    validated_toml: std::result::Result<String, String>,
    checks_regenerated: bool,
    spec_quality: Option<GenerationSpecQuality>,
    stopped_at_cap: Option<String>,
) -> Result<Chosen> {
    let drafts = candidates.drafts;
    let (quiet, checks) = (drafts.quiet, drafts.checks);
    let assessed = validated_toml
        .as_ref()
        .ok()
        .and_then(|plan| candidates.assess(plan));
    if let Some((_, unrunnable, unchecked)) = &assessed {
        for step in unrunnable {
            say!(
                quiet,
                "warning: {} step {} cannot pass as written: {}",
                step.task,
                step.step,
                step.why
            );
        }
        for task in unchecked {
            say!(
                quiet,
                "warning: no check of {} can see its work: {}",
                task.task,
                runnable::only_reads(&task.reads)
            );
        }
    }
    let source_coverage = assessed
        .map(|(coverage, _, _)| coverage)
        .filter(|_| !checks.is_empty());
    if let Some(coverage) = &source_coverage {
        say_out!(quiet, "📋 {}", coverage.summary_line());
        for line in coverage.detail_lines() {
            say_out!(quiet, "   {line}");
        }
        // bug-72dc0d: a plan that keeps fewer than half of the checks
        // its source states, after the planner was asked once more, is not
        // written: it would pass for work its source says is not done.
        if coverage.unkept() * 2 > checks.len() {
            if let Ok(plan) = &validated_toml {
                candidates.keep_draft(plan, &coverage.summary_line());
            }
            let asked = if checks_regenerated {
                ", after asking the planner once more"
            } else {
                ""
            };
            return Err(anyhow!(
                "plan generation wrote no plan for {}: it keeps {} of the {} checks its \
                 source states{asked} ({}). A check whose command the source gives runs in \
                 the task that owns it, the one whose files its command names; give each \
                 other check a task that runs it, or ask again.",
                drafts.slug,
                checks.len() - coverage.unkept(),
                checks.len(),
                coverage.summary_line()
            ));
        }
    }

    // gap-0fb7d9: what roko changed in the draft it writes.
    let mut repairs = validated_toml.as_ref().map_or_else(
        |_| Vec::new(),
        |validated| candidates.repairs_for.remove(validated).unwrap_or_default(),
    );
    // gap-5c7f9a: a plan that splits its tasks other than the notes do
    // is written, and says so.
    if let Ok(plan) = &validated_toml
        && let Some((stated, drafted)) = drafts.count_off(plan)
    {
        let asked = if checks_regenerated {
            ", after asking the planner once more"
        } else {
            ""
        };
        let line = format!(
            "the plan has {drafted} task(s) where the source's notes for the planner state \
             {stated}{asked}: check the split before it runs"
        );
        say!(quiet, "warning: {line}");
        repairs.push(line);
    }
    let (accept, folded) = match &validated_toml {
        Ok(plan) => (
            candidates.accept_for.remove(plan).unwrap_or_default(),
            candidates.folded_for.remove(plan).unwrap_or_default(),
        ),
        Err(_) => (Vec::new(), Vec::new()),
    };
    Ok(Chosen {
        plan: validated_toml,
        accept,
        folded,
        repairs,
        spec_quality,
        source_coverage,
        checks_regenerated,
        rejected_drafts: candidates.rejected_drafts,
        stopped_at_cap,
    })
}
