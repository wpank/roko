//! Pipeline runner — executes the state machine by performing side effects.
//!
//! This module drives a [`WorkflowRun`] by:
//! 1. Starting the pipeline state machine
//! 2. Performing actions (spawn agents, run gates, commit)
//! 3. Feeding results back as events
//! 4. Emitting ACP session updates (plan entries, tool calls) through the event channel

use std::path::Path;
use std::time::Duration;

use roko_agent::process::apply_credential_scrub;
use roko_agent::provider::{AgentOptions, ClaudeCliAdapter, ProviderAdapter};
use roko_agent::safety::contract::AgentContract;
use roko_agent::safety::{DispatchSafetyContext, SafetyLayer, SafetyViolation, ViolationSeverity};
use roko_core::agent::ProviderKind;
use roko_core::child_env::CredentialScrub;
use roko_core::config::GatesConfig;
use roko_core::config::schema::{ModelProfile, ProviderConfig, RunnerSandboxLevel};
use roko_core::{Body, Context, Kind, Signal, Verify};
use roko_gate::{
    AdaptiveThresholds, ClippyGate, CompileGate, GatePayload, Rung, ShellGate, TestGate,
    parse_structured_review_verdict, review_verdict::ReviewVerdictContext,
};
use tokio::process::Command;
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use crate::bridge_events::CognitiveEvent;
use crate::knowledge::prepend_context;
use crate::pipeline::{PipelineAction, PipelineEvent, PipelinePhase, WorkflowTemplate};
use crate::session::{CancelToken, SharedWorkflowRun};
use crate::types::{
    ContentBlock, FileChangeNotification, FileChangeType, PlanEntry, PlanEntryStatus, Priority,
    StopReason, ToolCallKind, ToolCallStatus,
};
use crate::workflow::WorkflowRun;

/// Configuration passed from the ACP session to the pipeline runner.
#[derive(Debug, Clone)]
pub struct PipelineConfig {
    pub template: WorkflowTemplate,
    pub max_iterations: u32,
    pub clippy_enabled: bool,
    pub tests_enabled: bool,
    /// Review strictness: "none", "quick", "standard", "thorough".
    pub review_strictness: String,
    /// Resolved model slug used for agent phases.
    pub model_slug: String,
    /// Optional MCP server config path written for the session.
    pub mcp_config: Option<std::path::PathBuf>,
    /// Sandbox level inherited from the authoritative workspace config.
    pub sandbox_level: RunnerSandboxLevel,
    /// What the prompt's model calls are held to: the session's cap and the
    /// day's ceiling, asked before each step (bug-219ca7). Each phase's cost
    /// counts on it as the phase ends (gap-9580c8), so the prompt's cost row
    /// and the session count the pipeline's spend. `None` holds it to
    /// nothing and counts nothing.
    pub spend: Option<std::sync::Arc<roko_learn::spend_ceilings::SpendGuard>>,
    /// The Claude CLI each phase runs ([`pipeline_claude_command`]).
    pub claude_command: String,
}

pub(crate) const CLAUDE_CLI_BIN: &str = "claude";

/// The Claude CLI a pipeline's phases run for a prompt on `resolved`.
///
/// It is the provider's `command` when that provider is a Claude CLI that
/// names one, as one agent dispatch on the model runs it, else `claude` from
/// `PATH`.
#[must_use]
pub fn pipeline_claude_command(resolved: &roko_core::agent::ResolvedModel) -> String {
    resolved
        .provider_config
        .as_ref()
        .filter(|provider| provider.kind == ProviderKind::ClaudeCli)
        .and_then(|provider| provider.command.clone())
        .filter(|command| !command.trim().is_empty())
        .unwrap_or_else(|| CLAUDE_CLI_BIN.to_string())
}
const NO_CHANGES_TO_COMMIT_MESSAGE: &str = "(no changes to commit)";

/// Exact git-visible worktree state used to identify files changed by one
/// opaque provider phase, including phases that create commits internally.
#[derive(Debug, Clone, Default)]
pub(crate) struct WorktreeChangeSnapshot {
    head: Option<String>,
    dirty: std::collections::BTreeMap<String, Option<String>>,
}

impl WorktreeChangeSnapshot {
    /// Capture the current HEAD and content signatures for every dirty path.
    #[must_use]
    pub(crate) fn capture(workdir: &Path) -> Self {
        let head = git_stdout(workdir, &["rev-parse", "--verify", "HEAD"])
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let dirty = git_dirty_paths(workdir)
            .into_iter()
            .map(|path| {
                let signature = git_stdout(
                    workdir,
                    &["hash-object", "--no-filters", "--", path.as_str()],
                )
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
                (path, signature)
            })
            .collect();
        Self { head, dirty }
    }

    /// Return net paths whose content or commit state changed since capture.
    #[must_use]
    pub(crate) fn changed_files(&self, workdir: &Path) -> Vec<String> {
        let after = Self::capture(workdir);
        let mut changed = std::collections::BTreeSet::new();

        for (path, signature) in &after.dirty {
            if self.dirty.get(path) != Some(signature) {
                changed.insert(path.clone());
            }
        }

        if self.head != after.head
            && let (Some(before), Some(current)) = (&self.head, &after.head)
        {
            for path in git_nul_paths(
                workdir,
                &[
                    "diff",
                    "--name-only",
                    "-z",
                    &format!("{before}..{current}"),
                    "--",
                ],
            ) {
                changed.insert(path);
            }
        }

        changed.into_iter().take(1_000).collect()
    }
}

fn git_stdout(workdir: &Path, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(workdir)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_nul_paths(workdir: &Path, args: &[&str]) -> Vec<String> {
    git_stdout(workdir, args)
        .map(|output| {
            output
                .split('\0')
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn git_dirty_paths(workdir: &Path) -> std::collections::BTreeSet<String> {
    let mut paths = std::collections::BTreeSet::new();
    let tracked_args: &[&str] = if git_stdout(workdir, &["rev-parse", "--verify", "HEAD"]).is_some()
    {
        &["diff", "--name-only", "-z", "HEAD", "--"]
    } else {
        &["diff", "--name-only", "-z", "--"]
    };
    paths.extend(git_nul_paths(workdir, tracked_args));
    paths.extend(git_nul_paths(
        workdir,
        &["diff", "--name-only", "-z", "--cached", "--"],
    ));
    paths.extend(git_nul_paths(
        workdir,
        &["ls-files", "--others", "--exclude-standard", "-z", "--"],
    ));
    paths.into_iter().take(1_000).collect()
}

/// Classification of the gate failure cause.
#[derive(Debug)]
enum GateErrorType {
    CompileError {
        file: String,
        line: u32,
        message: String,
    },
    TestFailure {
        test_name: String,
        expected: Option<String>,
        actual: Option<String>,
    },
    ClippyWarning {
        lint: String,
        location: String,
    },
    RuntimePanic {
        message: String,
    },
    Unknown,
}

impl GateErrorType {
    fn description(&self) -> &'static str {
        match self {
            Self::CompileError { .. } => "compile error",
            Self::TestFailure { .. } => "test failure",
            Self::ClippyWarning { .. } => "clippy warning",
            Self::RuntimePanic { .. } => "runtime panic",
            Self::Unknown => "unknown error",
        }
    }
}

/// Forensic analysis of a gate failure.
#[derive(Debug)]
struct GateAutopsy {
    error_type: GateErrorType,
    root_cause: String,
    causal_chain: Vec<String>,
    similar_past: Option<(String, String)>,
    confidence: f64,
}

/// Detect files changed in the most recent commit via `git diff --name-status HEAD~1 HEAD`.
/// Returns an empty vec if git is unavailable or the repo has no prior commits.
async fn detect_file_changes(workdir: &Path) -> Vec<FileChangeNotification> {
    let output = match Command::new("git")
        .args(["diff", "--name-status", "HEAD~1", "HEAD"])
        .current_dir(workdir)
        .output()
        .await
    {
        Ok(output) if output.status.success() => output,
        _ => return Vec::new(),
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut changes = Vec::new();

    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }

        let fields: Vec<&str> = line.split('\t').collect();
        let status = match fields.first() {
            Some(status) => status.trim(),
            None => continue,
        };
        let status_code = status.chars().next();
        let path = match status_code {
            Some('R') | Some('C') if fields.len() >= 3 => fields[2].trim().to_string(),
            _ => match fields.get(1) {
                Some(path) => path.trim().to_string(),
                None => continue,
            },
        };

        if path.ends_with(".lock")
            || path.ends_with(".png")
            || path.ends_with(".jpg")
            || path.ends_with(".jpeg")
            || path.ends_with(".gif")
            || path.ends_with(".ico")
        {
            continue;
        }

        let change_type = match status_code {
            Some('A') | Some('C') => FileChangeType::Added,
            Some('M') => FileChangeType::Modified,
            Some('D') => FileChangeType::Deleted,
            Some('R') => FileChangeType::Renamed,
            _ => FileChangeType::Modified,
        };

        changes.push(FileChangeNotification { path, change_type });
    }

    changes
}

/// Split a combined `git diff` output into per-file chunks keyed by `b/` path.
fn split_diff_by_file(combined: &str) -> std::collections::HashMap<String, String> {
    let mut result = std::collections::HashMap::new();
    let mut current_file: Option<String> = None;
    let mut current_chunk = String::new();
    for line in combined.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(file) = current_file.take()
                && !current_chunk.is_empty()
            {
                result.insert(file, std::mem::take(&mut current_chunk));
            }
            if let Some(b_path) = rest.split(" b/").last() {
                current_file = Some(b_path.to_string());
            }
        }
        current_chunk.push_str(line);
        current_chunk.push('\n');
    }
    if let Some(file) = current_file
        && !current_chunk.is_empty()
    {
        result.insert(file, current_chunk);
    }
    result
}

/// What kind of failure a gate's `output` shows. Compiler errors are read
/// from rustc's diagnostics, JSON (the compile gate's
/// `--message-format=json`) or text, and test failures from libtest's
/// summary and failed tests, by roko-gate's `tool_output` readers
/// (find-03b24a, find-8dbd5b).
fn classify_gate_error(output: &str) -> GateErrorType {
    if let Some(error) = roko_gate::tool_output::rustc::diagnostics(output)
        .errors
        .into_iter()
        .find(|error| error.code.is_some())
    {
        return GateErrorType::CompileError {
            file: error.file.unwrap_or_default(),
            line: error.line.unwrap_or(0),
            message: error.message.chars().take(120).collect(),
        };
    }

    if output.contains("panicked at")
        || output
            .lines()
            .any(|line| line.starts_with("thread '") && line.contains("panicked"))
    {
        let message = output
            .lines()
            .find(|line| line.contains("panicked at") || line.contains("panicked"))
            .map(|line| line.chars().take(120).collect())
            .unwrap_or_default();
        return GateErrorType::RuntimePanic { message };
    }

    if roko_gate::tool_output::libtest::failed(output) {
        let test_name = roko_gate::tool_output::libtest::failed_tests(output)
            .and_then(|failed| failed.into_iter().next())
            .unwrap_or_else(|| "unknown".to_string());
        let expected = output
            .lines()
            .find(|line| {
                let trimmed = line.trim();
                trimmed.starts_with("left =")
                    || trimmed.starts_with("left:")
                    || trimmed.starts_with("expected =")
                    || trimmed.starts_with("expected:")
            })
            .map(|line| line.trim().chars().take(80).collect());
        let actual = output
            .lines()
            .find(|line| {
                let trimmed = line.trim();
                trimmed.starts_with("right =")
                    || trimmed.starts_with("right:")
                    || trimmed.starts_with("actual =")
                    || trimmed.starts_with("actual:")
                    || trimmed.starts_with("got =")
                    || trimmed.starts_with("got:")
            })
            .map(|line| line.trim().chars().take(80).collect());
        return GateErrorType::TestFailure {
            test_name,
            expected,
            actual,
        };
    }

    if output.contains("warning:") && output.contains("error: could not compile") {
        let lint = output
            .lines()
            .find(|line| line.trim().starts_with("warning:"))
            .and_then(|line| line.strip_prefix("warning:"))
            .map(|line| line.trim().chars().take(60).collect())
            .unwrap_or_default();
        let location = output
            .lines()
            .find(|line| line.contains("-->") && line.contains(".rs:"))
            .and_then(|line| line.split_once("-->").map(|(_, location)| location.trim()))
            .map(|location| location.chars().take(60).collect())
            .unwrap_or_default();
        return GateErrorType::ClippyWarning { lint, location };
    }

    GateErrorType::Unknown
}

fn extract_root_cause(output: &str) -> String {
    output
        .lines()
        .find(|line| {
            line.contains("error[E")
                || line.contains("panicked at")
                || (line.starts_with("thread '") && line.contains("panicked"))
                || line.contains("FAILED")
                || line.contains("error:")
        })
        .unwrap_or("could not determine root cause")
        .trim()
        .chars()
        .take(200)
        .collect()
}

async fn analyze_gate_failure(error_output: &str, workdir: &Path, _iteration: u32) -> GateAutopsy {
    use roko_learn::episode_logger::EpisodeLogger;

    let error_type = classify_gate_error(error_output);
    let root_cause = extract_root_cause(error_output);
    let mut causal_chain = Vec::new();

    if let Ok(output) = Command::new("git")
        .args(["diff", "--stat", "HEAD"])
        .current_dir(workdir)
        .output()
        .await
        && output.status.success()
    {
        let stat = String::from_utf8_lossy(&output.stdout);
        if let Some(summary) = stat
            .lines()
            .last()
            .map(str::trim)
            .filter(|summary| !summary.is_empty())
        {
            causal_chain.push(format!("Changes: {summary}"));
        }
    }

    match &error_type {
        GateErrorType::CompileError {
            file,
            line,
            message,
        } => {
            if !file.is_empty() {
                causal_chain.push(format!("Compile error at {file}:{line}"));
            }
            causal_chain.push(format!("Message: {message}"));
        }
        GateErrorType::TestFailure {
            test_name,
            expected,
            actual,
        } => {
            causal_chain.push(format!("Test `{test_name}` failed"));
            if let (Some(expected), Some(actual)) = (expected, actual) {
                causal_chain.push(format!("Expected: {expected}"));
                causal_chain.push(format!("Got: {actual}"));
            }
        }
        GateErrorType::ClippyWarning { lint, location } => {
            causal_chain.push(format!("Clippy: {lint}"));
            if !location.is_empty() {
                causal_chain.push(format!("In: {location}"));
            }
        }
        GateErrorType::RuntimePanic { message } => {
            causal_chain.push(format!("Panic: {message}"));
        }
        GateErrorType::Unknown => {
            causal_chain.push("Error type: unclassified".to_string());
        }
    }

    if causal_chain.is_empty() {
        causal_chain.push("No additional causal evidence found".to_string());
    }

    let mut similar_past: Option<(String, String)> = None;
    let episodes_path = roko_core::layout::RokoLayout::for_project(workdir).episodes_path();

    if let Ok(episodes) = EpisodeLogger::read_all_lossy(&episodes_path).await {
        let error_sig: String = root_cause.chars().take(60).collect();
        for episode in episodes.iter().rev().take(50) {
            if episode.success {
                continue;
            }

            let past_text = episode
                .reflection
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .or_else(|| {
                    episode
                        .failure_reason
                        .as_deref()
                        .filter(|value| !value.trim().is_empty())
                });

            if let Some(text) = past_text.filter(|text| {
                !error_sig.is_empty()
                    && (text.contains(&error_sig) || similar_strings(text, &error_sig))
            }) {
                let task_id = if episode.task_id.trim().is_empty() {
                    "unknown-task".to_string()
                } else {
                    episode.task_id.clone()
                };
                similar_past = Some((task_id, text.chars().take(120).collect()));
                break;
            }
        }
    }

    let confidence = match (&error_type, &similar_past) {
        (GateErrorType::Unknown, None) => 0.30,
        (GateErrorType::Unknown, Some(_)) => 0.60,
        (_, None) => 0.65,
        (_, Some(_)) => 0.89,
    };

    GateAutopsy {
        error_type,
        root_cause,
        causal_chain,
        similar_past,
        confidence,
    }
}

fn similar_strings(a: &str, b: &str) -> bool {
    use std::collections::HashSet;

    let words_a: HashSet<&str> = a.split_whitespace().collect();
    let words_b: HashSet<&str> = b.split_whitespace().collect();
    let overlap = words_a.intersection(&words_b).count();
    let total = words_a.len().max(words_b.len());
    total > 3 && (overlap as f64 / total as f64) > 0.5
}

fn text_block(text: String) -> ContentBlock {
    ContentBlock::Text { text }
}

/// The `SafetyLayer` of a pipeline phase, by the phase's role name
/// (`Strategist`, `Implementer`, `AutoFixer`, `Reviewer`, `Architect`,
/// `Auditor`): the contract of that role. A role without a bundled contract
/// gets the deny-all restricted fallback.
fn safety_layer_for_pipeline_role(role: &str) -> SafetyLayer {
    let role = role.trim().to_ascii_lowercase();
    if role.is_empty() {
        return SafetyLayer::with_defaults().with_contract(AgentContract::restricted("default"));
    }
    let role = match role.as_str() {
        "autofixer" | "auto_fixer" => "auto-fixer",
        other => other,
    };
    SafetyLayer::with_defaults().with_role(role)
}

fn safety_layer_for_pipeline_role_with_sandbox(
    role: &str,
    sandbox_level: RunnerSandboxLevel,
) -> SafetyLayer {
    safety_layer_for_pipeline_role(role).with_sandbox_level(sandbox_level.into())
}

fn log_safety_violations(role: &str, violations: &[SafetyViolation]) {
    for violation in violations {
        match violation.severity {
            ViolationSeverity::Block => {
                error!(
                    role,
                    violation = ?violation.violation_type,
                    message = %violation.message,
                    "ACP pipeline safety violation (BLOCK)"
                );
            }
            ViolationSeverity::Warn => {
                warn!(
                    role,
                    violation = ?violation.violation_type,
                    message = %violation.message,
                    "ACP pipeline safety violation (warn)"
                );
            }
        }
    }
}

/// Run a workflow pipeline, emitting ACP events as it progresses.
///
/// This is the main entry point called from `bridge_events.rs` when
/// the session workflow config is not "none".
#[allow(clippy::too_many_arguments)]
pub async fn run_workflow_pipeline(
    session_id: &str,
    prompt: &str,
    knowledge_context: String,
    mut provenance_card: Option<String>,
    workdir: &Path,
    config: PipelineConfig,
    cancel_token: CancelToken,
    event_sender: mpsc::Sender<CognitiveEvent>,
    shared_run: SharedWorkflowRun,
) -> anyhow::Result<()> {
    let mut run = WorkflowRun::new(
        config.template.clone(),
        prompt.to_owned(),
        config.max_iterations,
    );

    info!(
        run_id = %run.run_id,
        template = run.template_name(),
        "starting workflow pipeline"
    );

    // Publish initial state and emit plan update.
    sync_shared_run(&shared_run, &run).await;
    emit_plan_update(&run, &event_sender).await;

    // Start the state machine.
    let mut action = run.pipeline.step(PipelineEvent::Start);

    loop {
        if cancel_token.is_cancelled() {
            action = run.pipeline.step(PipelineEvent::UserCancel);
        } else if let Some(stop) = config.spend.as_ref().and_then(|spend| spend.admit().err()) {
            warn!(run_id = %run.run_id, %stop, "the spend ceiling stops the workflow pipeline");
            action = run.pipeline.step(PipelineEvent::BudgetExceeded);
        }

        debug!(
            run_id = %run.run_id,
            phase = ?run.pipeline.phase,
            action = ?action,
            "pipeline step"
        );

        // Emit plan update, shared state, and inline phase badge after each transition.
        // Phase narratives are emitted by the matched arm before the next loop badge.
        sync_shared_run(&shared_run, &run).await;
        emit_plan_update(&run, &event_sender).await;
        if let Some(badge) = phase_badge(&run.pipeline.phase, run.pipeline.iteration) {
            let _ = event_sender.send(CognitiveEvent::TokenChunk(badge)).await;
        }

        match action {
            PipelineAction::SpawnStrategist { ref prompt } => {
                run.agents_spawned += 1;
                if let Some(card_text) = provenance_card.take() {
                    let tool_call_id = format!("decision-provenance-{}", run.run_id);
                    let _ = event_sender
                        .send(CognitiveEvent::ToolCallStart {
                            tool_call_id: tool_call_id.clone(),
                            title: "Decision provenance".into(),
                            kind: ToolCallKind::Other,
                            locations: None,
                        })
                        .await;
                    let _ = event_sender
                        .send(CognitiveEvent::ToolCallComplete {
                            tool_call_id,
                            status: ToolCallStatus::Completed,
                            content: vec![text_block(card_text)],
                        })
                        .await;
                }
                let full_prompt = prepend_context(prompt, &knowledge_context);
                let result = run_agent_phase(
                    session_id,
                    "Strategist",
                    &full_prompt,
                    workdir,
                    &config,
                    &mut run,
                    &cancel_token,
                    &event_sender,
                )
                .await;
                action = match result {
                    Ok(output) => {
                        let narrative = narrate_strategy(&output);
                        emit_narrative(&narrative, &event_sender).await;
                        run.pipeline
                            .step(PipelineEvent::StrategyComplete { brief: output })
                    }
                    Err(e) => run.pipeline.step(PipelineEvent::AgentFailed {
                        error: e.to_string(),
                    }),
                };
            }

            PipelineAction::SpawnImplementer {
                ref prompt,
                ref context,
            } => {
                run.agents_spawned += 1;
                let full_prompt = if context.is_empty() {
                    prompt.clone()
                } else {
                    format!("{context}\n\n{prompt}")
                };
                let full_prompt = prepend_context(&full_prompt, &knowledge_context);
                let result = run_agent_phase(
                    session_id,
                    "Implementer",
                    &full_prompt,
                    workdir,
                    &config,
                    &mut run,
                    &cancel_token,
                    &event_sender,
                )
                .await;
                action = match result {
                    Ok(output) => run.pipeline.step(PipelineEvent::AgentCompleted {
                        output,
                        files_changed: 0,
                    }),
                    Err(e) => run.pipeline.step(PipelineEvent::AgentFailed {
                        error: e.to_string(),
                    }),
                };
            }

            PipelineAction::SpawnAutoFixer { ref error_output } => {
                run.agents_spawned += 1;
                let fix_prompt = prepend_context(
                    &format!("Fix the following errors. Make minimal changes:\n\n{error_output}"),
                    &knowledge_context,
                );
                let result = run_agent_phase(
                    session_id,
                    "AutoFixer",
                    &fix_prompt,
                    workdir,
                    &config,
                    &mut run,
                    &cancel_token,
                    &event_sender,
                )
                .await;
                action = match result {
                    Ok(output) => run.pipeline.step(PipelineEvent::AgentCompleted {
                        output,
                        files_changed: 0,
                    }),
                    Err(e) => run.pipeline.step(PipelineEvent::AgentFailed {
                        error: e.to_string(),
                    }),
                };
            }

            PipelineAction::RunGates => {
                let gate_result = run_gates(
                    workdir,
                    config.clippy_enabled,
                    config.tests_enabled,
                    &cancel_token,
                    &event_sender,
                )
                .await;
                action = match gate_result {
                    Ok(checks_run) => {
                        emit_narrative(narrate_gates_passed(checks_run), &event_sender).await;
                        run.pipeline.step(PipelineEvent::GatesPassed)
                    }
                    Err(e) => {
                        let error_str = e.to_string();
                        let attempt = run.pipeline.iteration + 1;
                        let narrative = narrate_gate_failure(&error_str, attempt);
                        emit_narrative(&narrative, &event_sender).await;
                        let autopsy =
                            analyze_gate_failure(&error_str, workdir, run.pipeline.iteration).await;
                        let GateAutopsy {
                            error_type,
                            root_cause,
                            causal_chain,
                            similar_past,
                            confidence,
                        } = autopsy;

                        let autopsy_id = format!("gate-autopsy-{}", run.pipeline.iteration);
                        let _ = event_sender
                            .send(CognitiveEvent::ToolCallStart {
                                tool_call_id: autopsy_id.clone(),
                                title: format!("Gate autopsy: {}", error_type.description()),
                                kind: ToolCallKind::Other,
                                locations: None,
                            })
                            .await;

                        let mut card_text =
                            format!("**Root cause:** {root_cause}\n\n**Causal chain:**\n");
                        for (index, step) in causal_chain.iter().enumerate() {
                            card_text.push_str(&format!("  {}. {}\n", index + 1, step));
                        }
                        if let Some((task_id, resolution)) = &similar_past {
                            card_text.push_str(&format!(
                                "\n**Similar past failure:** episode `{task_id}`\n  Reflection/resolution: {resolution}\n"
                            ));
                        }
                        card_text.push_str(&format!(
                            "\n**Confidence:** {:.0}% ({})",
                            confidence * 100.0,
                            error_type.description()
                        ));

                        let _ = event_sender
                            .send(CognitiveEvent::ToolCallComplete {
                                tool_call_id: autopsy_id,
                                status: ToolCallStatus::Completed,
                                content: vec![ContentBlock::Text { text: card_text }],
                            })
                            .await;

                        let enhanced_error = if let Some((task_id, resolution)) = &similar_past {
                            format!(
                                "Fix the following {} error.\nRoot cause: {root_cause}\nSimilar past episode: {task_id}\nSimilar past resolution: {resolution}\n\nError output:\n{error_str}",
                                error_type.description()
                            )
                        } else {
                            format!(
                                "Fix the following {} error.\nRoot cause: {root_cause}\n\nError output:\n{error_str}",
                                error_type.description()
                            )
                        };
                        run.pipeline.step(PipelineEvent::GateFailed {
                            gate: "gate".into(),
                            output: enhanced_error,
                        })
                    }
                };
            }

            PipelineAction::SpawnReviewer { .. } => {
                // If review_strictness is "none", skip review entirely.
                if config.review_strictness == "none" {
                    action = run.pipeline.step(PipelineEvent::ReviewApproved {
                        summary: "Review skipped (strictness=none)".into(),
                    });
                } else if config.review_strictness == "thorough" {
                    // Multi-role review: architect + auditor, both must approve.
                    action = run_multi_role_review(
                        session_id,
                        &mut run,
                        workdir,
                        &config,
                        &knowledge_context,
                        &cancel_token,
                        &event_sender,
                    )
                    .await;
                } else {
                    // Single reviewer (quick/standard).
                    action = run_single_review(
                        session_id,
                        &mut run,
                        workdir,
                        &config,
                        &knowledge_context,
                        &cancel_token,
                        &event_sender,
                    )
                    .await;
                }
            }

            PipelineAction::Commit => {
                let commit_result = run_commit(
                    session_id,
                    workdir,
                    &run.pipeline.original_prompt,
                    &cancel_token,
                    &event_sender,
                )
                .await;
                action = match commit_result {
                    Ok(msg) => {
                        let real_count = if msg != NO_CHANGES_TO_COMMIT_MESSAGE {
                            let changes = detect_file_changes(workdir).await;

                            // Batch: single async git diff for all files.
                            let all_diffs = Command::new("git")
                                .args(["diff", "HEAD~1"])
                                .current_dir(workdir)
                                .output()
                                .await
                                .ok()
                                .and_then(|o| {
                                    o.status
                                        .success()
                                        .then(|| String::from_utf8(o.stdout).ok())
                                        .flatten()
                                })
                                .unwrap_or_default();
                            let file_diffs = split_diff_by_file(&all_diffs);

                            for (index, change) in changes.iter().enumerate() {
                                let tool_call_id = format!("file-change-{}", index + 1);
                                let (title_prefix, kind) = match change.change_type {
                                    FileChangeType::Added => ("+", ToolCallKind::Edit),
                                    FileChangeType::Modified => ("~", ToolCallKind::Edit),
                                    FileChangeType::Deleted => ("-", ToolCallKind::Delete),
                                    FileChangeType::Renamed => (">", ToolCallKind::Edit),
                                };
                                let _ = event_sender
                                    .send(CognitiveEvent::ToolCallStart {
                                        tool_call_id: tool_call_id.clone(),
                                        title: format!("{title_prefix} {}", change.path),
                                        kind,
                                        locations: Some(vec![crate::types::ToolCallLocation {
                                            path: workdir.join(&change.path).display().to_string(),
                                            line: None,
                                        }]),
                                    })
                                    .await;
                                // Look up diff from batched result instead of per-file subprocess.
                                let diff_output = file_diffs
                                    .get(&change.path)
                                    .cloned()
                                    .filter(|s| !s.is_empty());

                                let content = vec![ContentBlock::Diff {
                                    path: change.path.clone(),
                                    old_text: None,
                                    new_text: None,
                                    diff: diff_output,
                                }];
                                let _ = event_sender
                                    .send(CognitiveEvent::ToolCallComplete {
                                        tool_call_id,
                                        status: ToolCallStatus::Completed,
                                        content,
                                    })
                                    .await;
                            }

                            changes.len() as u32
                        } else {
                            0
                        };

                        run.pipeline.files_changed = real_count;
                        let narrative = narrate_commit(&msg);
                        emit_narrative(&narrative, &event_sender).await;
                        run.pipeline
                            .step(PipelineEvent::CommitDone { message: msg })
                    }
                    Err(e) => {
                        error!(error = %e, "commit failed");
                        // Still mark as done — user can commit manually.
                        run.pipeline.step(PipelineEvent::CommitDone {
                            message: format!("(commit failed: {e})"),
                        })
                    }
                };
            }

            PipelineAction::Done => {
                run.mark_complete();
                sync_shared_run(&shared_run, &run).await;
                emit_plan_update(&run, &event_sender).await;

                // Emit final summary message.
                let elapsed = run.elapsed().num_seconds();
                let summary = format!(
                    "\n\n---\nWorkflow complete ({} pipeline).\n\
                     Duration: {}s | Agents: {} | Iterations: {}/{}",
                    run.template_name(),
                    elapsed,
                    run.agents_spawned,
                    run.pipeline.iteration,
                    run.pipeline.max_iterations,
                );
                let _ = event_sender.send(CognitiveEvent::TokenChunk(summary)).await;
                let _ = event_sender
                    .send(CognitiveEvent::Complete {
                        stop_reason: StopReason::EndTurn,
                        usage: phases_usage(&run),
                    })
                    .await;
                return Ok(());
            }

            PipelineAction::Halt { reason } => {
                run.mark_complete();
                sync_shared_run(&shared_run, &run).await;
                emit_plan_update(&run, &event_sender).await;

                let msg = format!("\n\n---\nWorkflow halted: {reason}");
                let _ = event_sender.send(CognitiveEvent::TokenChunk(msg)).await;
                let _ = event_sender
                    .send(CognitiveEvent::Complete {
                        stop_reason: StopReason::EndTurn,
                        usage: phases_usage(&run),
                    })
                    .await;
                return Ok(());
            }
        }
    }
}

/// What a run's phases used, as its `Complete` reports it; `None` when they
/// used nothing.
fn phases_usage(run: &WorkflowRun) -> Option<crate::types::UsageInfo> {
    crate::bridge_events::dispatch::usage_info_from_tool_loop_usage(&run.usage)
}

/// Sync the shared workflow run handle so slash commands can read live state.
async fn sync_shared_run(shared: &SharedWorkflowRun, run: &WorkflowRun) {
    let mut guard = shared.lock().await;
    *guard = Some(run.clone());
}

/// Emit a plan update reflecting the current pipeline state.
async fn emit_plan_update(run: &WorkflowRun, sender: &mpsc::Sender<CognitiveEvent>) {
    let entries = build_plan_entries(run);
    if !entries.is_empty() {
        let _ = sender.send(CognitiveEvent::PlanUpdate { entries }).await;
    }
}

/// Emit a best-effort narrative token between phases.
async fn emit_narrative(text: &str, sender: &mpsc::Sender<CognitiveEvent>) {
    if !text.is_empty() {
        let _ = sender
            .send(CognitiveEvent::TokenChunk(text.to_string()))
            .await;
    }
}

/// Generate the inline badge that marks the current pipeline phase.
fn phase_badge(phase: &PipelinePhase, iteration: u32) -> Option<String> {
    let (icon, name) = match phase {
        PipelinePhase::Strategizing => ("🧭", "Strategizing"),
        PipelinePhase::Implementing => ("🛠️", "Implementing"),
        PipelinePhase::AutoFixing => ("🔧", "Auto-fixing"),
        PipelinePhase::Gating => ("🧪", "Running gates"),
        PipelinePhase::Reviewing => ("🔍", "Reviewing"),
        PipelinePhase::Committing => ("📝", "Committing"),
        PipelinePhase::Complete => ("✅", "Complete"),
        PipelinePhase::Halted { .. } => ("⛔", "Halted"),
        PipelinePhase::Cancelled => ("⏹️", "Cancelled"),
        PipelinePhase::Pending => return None,
    };

    let name = if iteration > 1
        && matches!(
            phase,
            PipelinePhase::Implementing | PipelinePhase::AutoFixing | PipelinePhase::Gating
        ) {
        format!("{name} (iter {iteration})")
    } else {
        name.to_string()
    };

    Some(format!("\n\n{icon} **{name}**\n\n"))
}

/// Narrative after strategy agent completes.
fn narrate_strategy(brief: &str) -> String {
    let first_line = brief
        .lines()
        .find(|line| !line.trim().is_empty() && line.len() > 10)
        .unwrap_or(brief);
    let truncated: String = first_line.chars().take(120).collect();
    let body = if first_line.chars().count() > 120 {
        format!("{truncated}...")
    } else {
        truncated
    };
    format!("Approach: {body}\n\n")
}

/// Narrative after the check phase passed, having run `checks_run` checks.
fn narrate_gates_passed(checks_run: usize) -> &'static str {
    if checks_run == 0 {
        "No checks to run: the workspace declares no required [[gates.rungs]] and has no \
         Cargo.toml.\n\n"
    } else {
        "All gates passed.\n\n"
    }
}

/// Narrative after gate failure.
fn narrate_gate_failure(error_output: &str, iteration: u32) -> String {
    let test_failures =
        roko_gate::tool_output::libtest::counts(error_output).map_or(0, |counts| counts.failed);
    let error_count = roko_gate::tool_output::rustc::diagnostics(error_output).error_count;

    if test_failures > 0 {
        format!(
            "{} test{} fail. Moving to auto-fixer (attempt {iteration}).\n\n",
            test_failures,
            if test_failures == 1 { "" } else { "s" }
        )
    } else if error_count > 0 {
        format!(
            "{} compile error{}. Moving to auto-fixer (attempt {iteration}).\n\n",
            error_count,
            if error_count == 1 { "" } else { "s" }
        )
    } else {
        format!("Gate failed. Moving to auto-fixer (attempt {iteration}).\n\n")
    }
}

/// Narrative after commit.
fn narrate_commit(message: &str) -> String {
    if message.is_empty() || message.starts_with("(commit failed:") {
        String::new()
    } else {
        let short = message.lines().next().unwrap_or(message);
        let short: String = short.chars().take(72).collect();
        format!("Committed: {short}\n\n")
    }
}

/// Build plan entries from the current run state.
fn build_plan_entries(run: &WorkflowRun) -> Vec<PlanEntry> {
    let phase = &run.pipeline.phase;
    let template = &run.pipeline.template;

    let mut entries = Vec::new();

    // Strategy phase (full only).
    if template.has_strategy() {
        let status = match phase {
            PipelinePhase::Strategizing => PlanEntryStatus::InProgress,
            PipelinePhase::Pending => PlanEntryStatus::Pending,
            _ => PlanEntryStatus::Completed,
        };
        entries.push(PlanEntry {
            content: "Strategy brief".into(),
            priority: Priority::High,
            status,
        });
    }

    // Implementation phase.
    let impl_status = match phase {
        PipelinePhase::Implementing | PipelinePhase::AutoFixing => PlanEntryStatus::InProgress,
        PipelinePhase::Pending | PipelinePhase::Strategizing => PlanEntryStatus::Pending,
        _ => PlanEntryStatus::Completed,
    };
    let impl_label = if run.pipeline.iteration > 1 {
        format!(
            "Implementation (attempt {}/{})",
            run.pipeline.iteration, run.pipeline.max_iterations
        )
    } else {
        "Implementation".into()
    };
    entries.push(PlanEntry {
        content: impl_label,
        priority: Priority::High,
        status: impl_status,
    });

    // Gates phase.
    let gate_status = match phase {
        PipelinePhase::Gating => PlanEntryStatus::InProgress,
        PipelinePhase::Pending
        | PipelinePhase::Strategizing
        | PipelinePhase::Implementing
        | PipelinePhase::AutoFixing => PlanEntryStatus::Pending,
        _ => PlanEntryStatus::Completed,
    };
    entries.push(PlanEntry {
        content: "Run checks".into(),
        priority: Priority::Medium,
        status: gate_status,
    });

    // Review phase (standard, full only).
    if template.has_review() {
        let review_status = match phase {
            PipelinePhase::Reviewing => PlanEntryStatus::InProgress,
            PipelinePhase::Committing | PipelinePhase::Complete => PlanEntryStatus::Completed,
            _ => PlanEntryStatus::Pending,
        };
        entries.push(PlanEntry {
            content: "Code review".into(),
            priority: Priority::Medium,
            status: review_status,
        });
    }

    // Commit phase.
    let commit_status = match phase {
        PipelinePhase::Committing => PlanEntryStatus::InProgress,
        PipelinePhase::Complete => PlanEntryStatus::Completed,
        _ => PlanEntryStatus::Pending,
    };
    entries.push(PlanEntry {
        content: "Commit changes".into(),
        priority: Priority::Low,
        status: commit_status,
    });

    entries
}

/// JSON schema hint appended to review prompts for structured output.
const REVIEW_JSON_SCHEMA: &str = r#"
Respond with a JSON object (no markdown fences needed):
{
  "status": "passed" | "failed" | "needs_human",
  "confidence": 0.0-1.0,
  "blocking_findings": ["list of blocking issues"],
  "non_blocking_findings": ["list of advisory issues"],
  "required_next_action": "none" | "needs_human_review" | "needs_rework",
  "evidence_refs": []
}"#;

/// Build a review prompt appropriate for the configured strictness level.
fn build_review_prompt(strictness: &str, original_prompt: &str, knowledge_context: &str) -> String {
    let base = match strictness {
        "quick" => format!(
            "Quickly review the recent changes. Only flag blocking issues (bugs, security).\n\n\
             Original request: {original_prompt}"
        ),
        "thorough" => format!(
            "Perform a thorough review of the recent changes. Check:\n\
             1. Correctness and edge cases\n\
             2. Security vulnerabilities\n\
             3. Architecture and design patterns\n\
             4. Documentation completeness\n\
             5. Test coverage\n\n\
             Original request: {original_prompt}"
        ),
        _ => format!(
            "Review the recent changes in this workspace. Focus on correctness, security, \
             and code quality.\n\n\
             Original request: {original_prompt}"
        ),
    };
    prepend_context(&format!("{base}\n{REVIEW_JSON_SCHEMA}"), knowledge_context)
}

/// Parse a reviewer's output into a pipeline event (approved or revise).
fn parse_review_output(
    output: &str,
    run: &WorkflowRun,
    session_id: &str,
    role_id: &str,
) -> (bool, Vec<String>) {
    let ctx = ReviewVerdictContext {
        verdict_id: format!("acp-{}-{role_id}", run.run_id),
        batch_id: session_id.to_string(),
        task_id: run.run_id.clone(),
        reviewer_role_id: role_id.to_string(),
        raw_output_ref: String::new(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    let parsed = parse_structured_review_verdict(output, ctx);
    if parsed.passed() {
        (true, Vec::new())
    } else {
        let findings = if !parsed.evidence.blocking_findings.is_empty() {
            parsed.evidence.blocking_findings.clone()
        } else {
            let lines: Vec<String> = output
                .lines()
                .filter(|l| l.starts_with("- ") || l.starts_with("* "))
                .map(|l| {
                    l.trim_start_matches("- ")
                        .trim_start_matches("* ")
                        .to_owned()
                })
                .collect();
            if lines.is_empty() {
                vec![output.to_string()]
            } else {
                lines
            }
        };
        (false, findings)
    }
}

/// Run a single-reviewer review (quick/standard strictness).
async fn run_single_review(
    session_id: &str,
    run: &mut WorkflowRun,
    workdir: &Path,
    config: &PipelineConfig,
    knowledge_context: &str,
    cancel_token: &CancelToken,
    event_sender: &mpsc::Sender<CognitiveEvent>,
) -> PipelineAction {
    run.agents_spawned += 1;
    let review_prompt = build_review_prompt(
        &config.review_strictness,
        &run.pipeline.original_prompt,
        knowledge_context,
    );
    let review_result = run_agent_phase(
        session_id,
        "Reviewer",
        &review_prompt,
        workdir,
        config,
        run,
        cancel_token,
        event_sender,
    )
    .await;
    match review_result {
        Ok(output) => {
            let (approved, findings) =
                parse_review_output(&output, run, session_id, &config.review_strictness);
            if approved {
                run.pipeline
                    .step(PipelineEvent::ReviewApproved { summary: output })
            } else {
                run.pipeline.step(PipelineEvent::ReviewRevise { findings })
            }
        }
        Err(e) => {
            warn!(error = %e, "reviewer agent failed; treating as revision-required");
            run.pipeline.step(PipelineEvent::ReviewRevise {
                findings: vec![format!(
                    "Reviewer agent failed and could not complete the review: {e}. \
                     Manual review required before merging."
                )],
            })
        }
    }
}

/// Run a multi-role review for "thorough" mode.
///
/// Two reviewers run sequentially: an architect (design/patterns) and an
/// auditor (security/correctness). Both must approve for the review to pass.
/// If either revises, all findings are merged.
async fn run_multi_role_review(
    session_id: &str,
    run: &mut WorkflowRun,
    workdir: &Path,
    config: &PipelineConfig,
    knowledge_context: &str,
    cancel_token: &CancelToken,
    event_sender: &mpsc::Sender<CognitiveEvent>,
) -> PipelineAction {
    let original_prompt = &run.pipeline.original_prompt;

    let architect_prompt = format!(
        "You are the **Architect Reviewer**. Focus on:\n\
         1. Architecture and design pattern adherence\n\
         2. API contract correctness\n\
         3. Dependency layering violations\n\
         4. Code organization and modularity\n\n\
        Original request: {original_prompt}\n{REVIEW_JSON_SCHEMA}"
    );
    let architect_prompt = prepend_context(&architect_prompt, knowledge_context);

    let auditor_prompt = format!(
        "You are the **Security & Correctness Auditor**. Focus on:\n\
         1. Security vulnerabilities (injection, auth bypass, data leaks)\n\
         2. Edge cases and error handling\n\
         3. Resource leaks (files, connections, memory)\n\
         4. Test coverage gaps\n\n\
        Original request: {original_prompt}\n{REVIEW_JSON_SCHEMA}"
    );
    let auditor_prompt = prepend_context(&auditor_prompt, knowledge_context);

    let mut all_findings: Vec<String> = Vec::new();
    let mut all_approved = true;

    // Architect review.
    run.agents_spawned += 1;
    let arch_result = run_agent_phase(
        session_id,
        "Architect",
        &architect_prompt,
        workdir,
        config,
        run,
        cancel_token,
        event_sender,
    )
    .await;
    match arch_result {
        Ok(output) => {
            let (approved, findings) = parse_review_output(&output, run, session_id, "architect");
            if !approved {
                all_approved = false;
                all_findings.extend(findings.into_iter().map(|f| format!("[architect] {f}")));
            }
        }
        Err(e) => {
            warn!(error = %e, "architect reviewer failed");
            all_approved = false;
            all_findings.push(format!("[architect] agent failed: {e}"));
        }
    }

    // Auditor review.
    run.agents_spawned += 1;
    let audit_result = run_agent_phase(
        session_id,
        "Auditor",
        &auditor_prompt,
        workdir,
        config,
        run,
        cancel_token,
        event_sender,
    )
    .await;
    match audit_result {
        Ok(output) => {
            let (approved, findings) = parse_review_output(&output, run, session_id, "auditor");
            if !approved {
                all_approved = false;
                all_findings.extend(findings.into_iter().map(|f| format!("[auditor] {f}")));
            }
        }
        Err(e) => {
            warn!(error = %e, "auditor reviewer failed");
            all_approved = false;
            all_findings.push(format!("[auditor] agent failed: {e}"));
        }
    }

    if all_approved {
        run.pipeline.step(PipelineEvent::ReviewApproved {
            summary: "Both architect and auditor approved".into(),
        })
    } else {
        run.pipeline.step(PipelineEvent::ReviewRevise {
            findings: all_findings,
        })
    }
}

/// Run a single agent phase under its role's contract (the phase's
/// [`SafetyLayer`]) and stream output. What the phase's Claude CLI reported
/// using counts as it ends, whether the phase passed or failed: on the
/// prompt's spend guard, priced as a prompt's model calls are, and in the
/// run's totals (gap-9580c8).
#[allow(clippy::too_many_arguments)]
async fn run_agent_phase(
    session_id: &str,
    role: &str,
    prompt: &str,
    workdir: &Path,
    config: &PipelineConfig,
    run: &mut WorkflowRun,
    cancel_token: &CancelToken,
    event_sender: &mpsc::Sender<CognitiveEvent>,
) -> anyhow::Result<String> {
    let safety = safety_layer_for_pipeline_role_with_sandbox(role, config.sandbox_level);
    safety
        .pre_dispatch_check_with_context(
            session_id,
            "pipeline-phase",
            role,
            workdir,
            &DispatchSafetyContext::for_local_action(prompt).with_network_requirement(true),
        )
        .map_err(|violation| anyhow::anyhow!("ACP pre-dispatch safety block: {violation}"))?;
    let worktree_before = WorktreeChangeSnapshot::capture(workdir);

    // Emit tool call start.
    let tool_call_id = format!("phase-{}-{}", role.to_lowercase(), uuid::Uuid::new_v4());
    let _ = event_sender
        .send(CognitiveEvent::ToolCallStart {
            tool_call_id: tool_call_id.clone(),
            title: format!("{role}: working..."),
            kind: ToolCallKind::Other,
            locations: None,
        })
        .await;

    // Run through the shared Claude CLI agent adapter.
    let (output, usage) = run_claude_cli_via_agent(
        &config.claude_command,
        &safety.contract,
        prompt,
        workdir,
        &config.model_slug,
        config.mcp_config.as_deref(),
        cancel_token,
    )
    .await;
    if let Some(usage) = usage {
        record_phase_spend(config, run, &usage);
    }

    let output = match output {
        Ok(text) => {
            let changed_files = worktree_before.changed_files(workdir);
            let violations: Vec<SafetyViolation> = safety.post_dispatch_check(
                session_id,
                "pipeline-phase",
                role,
                &text,
                &changed_files,
            );
            log_safety_violations(role, &violations);
            let blocks = violations
                .iter()
                .filter(|violation| violation.severity == ViolationSeverity::Block)
                .map(|violation| format!("{}: {}", violation.violation_type, violation.message))
                .collect::<Vec<_>>();
            if blocks.is_empty() {
                Ok(text)
            } else {
                Err(anyhow::anyhow!(
                    "ACP post-dispatch safety block: {}",
                    blocks.join("; ")
                ))
            }
        }
        Err(error) => Err(error),
    };

    match &output {
        Ok(text) => {
            let _ = event_sender
                .send(CognitiveEvent::ToolCallComplete {
                    tool_call_id,
                    status: ToolCallStatus::Completed,
                    content: vec![ContentBlock::Text {
                        text: format!("[{role}] Done ({} chars)", text.len()),
                    }],
                })
                .await;
        }
        Err(e) => {
            let _ = event_sender
                .send(CognitiveEvent::ToolCallComplete {
                    tool_call_id,
                    status: ToolCallStatus::Failed,
                    content: vec![ContentBlock::Text {
                        text: format!("[{role}] Failed: {e}"),
                    }],
                })
                .await;
        }
    }

    output
}

/// Count a phase's `usage` on the prompt's spend guard, priced as the
/// prompt's tool-loop calls are, and in `run`'s totals, whose cost is what
/// the guard has counted of the prompt so far (unknown once a phase's cost
/// is).
fn record_phase_spend(config: &PipelineConfig, run: &mut WorkflowRun, usage: &roko_agent::Usage) {
    let spent = config.spend.as_ref().map(|guard| {
        if let Some(budget) =
            crate::bridge_events::dispatch::prompt_turn_budget(Some(guard), &config.model_slug)
        {
            budget.record_turn(usage);
        }
        guard.unit_spent()
    });
    run.record_phase(
        usage,
        spent
            .filter(|spent| spent.unpriced_calls == 0)
            .map(roko_learn::spend_ceilings::Unlogged::usd),
    );
}

/// Build a Signal with a GatePayload body pointing at `workdir`. Its gates get
/// the workspace's `[gates] env_passthrough` on top of the gate allowlist, as
/// plan-run verify steps do (gap-bbbfbc).
fn build_gate_signal(workdir: &Path, gates: &GatesConfig) -> Signal {
    let payload = GatePayload::in_dir(workdir).with_env_passthrough(gates.env_passthrough.clone());
    let body = Body::from_json(&payload).unwrap_or_else(|_| Body::empty());
    Signal::builder(Kind::Task).body(body).build()
}

/// Path to adaptive gate thresholds relative to workdir.
const THRESHOLDS_PATH: &str = ".roko/learn/gate-thresholds.json";

/// Run the pipeline's check phase in `workdir`: its checks
/// ([`check_phase_checks`]) in order, each a tool call of its own in the
/// editor, until one fails, whose failure the phase returns. A check that
/// runs cargo first takes the repository's compile lock
/// ([`CompileLockWait`]). The canonical rungs among them are recorded in the
/// adaptive thresholds. Returns how many checks ran.
async fn run_gates(
    workdir: &Path,
    clippy_enabled: bool,
    tests_enabled: bool,
    cancel_token: &CancelToken,
    event_sender: &mpsc::Sender<CognitiveEvent>,
) -> anyhow::Result<usize> {
    let gates = roko_core::config::loader::load_config_unified(workdir)
        .map(|config| config.gates)
        .unwrap_or_default();
    let signal = build_gate_signal(workdir, &gates);
    let ctx = Context::at(chrono::Utc::now().timestamp_millis());
    let thresholds_path = workdir.join(THRESHOLDS_PATH);
    let thresholds = AdaptiveThresholds::load_or_new(&thresholds_path);
    let checks = check_phase_checks(workdir, &gates, clippy_enabled, tests_enabled, &thresholds);

    let mut observed = Vec::new();
    let mut checks_run = 0;
    for check in &checks {
        // A check that runs cargo first waits for the repository's compile
        // lock, before its timeout starts, as a plan's cargo verify step does,
        // so neither times the other out on cargo's own lock (gap-4eece8). A
        // cancel ends the wait; the gate then reports it.
        let _compile_permit = match &check.compile_lock {
            Some(lock) => tokio::select! {
                biased;
                () = cancel_token.cancelled() => None,
                permit = lock.acquire(workdir, gates.compile_concurrency, &check.name) => permit,
            },
            None => None,
        };
        let result = run_verify_gate(
            &check.name,
            check.gate.as_ref(),
            &signal,
            &ctx,
            cancel_token,
            event_sender,
        )
        .await;
        checks_run += 1;
        if let Some(rung) = check.rung {
            observed.push((rung, result.is_ok()));
        }
        if let Err(error) = result {
            record_observations(&thresholds_path, &observed);
            return Err(error);
        }
    }
    record_observations(&thresholds_path, &observed);
    Ok(checks_run)
}

/// The canonical rung a declared rung named `name` checks: the one gate
/// learning reads from a verify step's phase
/// ([`roko_gate::rung_for_verify_phase`]: `clippy`, `test`, `unit_tests`...),
/// else the rung that `name` labels (`lint`, `compile`...).
fn declared_rung(name: &str) -> Option<Rung> {
    roko_gate::rung_for_verify_phase(name)
        .or_else(|| Rung::from_label(&name.trim().to_ascii_lowercase()))
}

/// One check of the pipeline's check phase.
struct PhaseCheck {
    /// The check's name, which the editor shows as `Gate: <name>`.
    name: String,
    gate: Box<dyn Verify>,
    /// The canonical rung the adaptive thresholds record it under, if any.
    rung: Option<u32>,
    /// For a check that runs cargo, the compile lock it waits for first.
    compile_lock: Option<CompileLockWait>,
}

/// The per-repository compile lock a check that runs cargo takes before it
/// starts (`roko_gate::compile_lock`), shared with plan runs' cargo steps in
/// this process and others.
struct CompileLockWait {
    /// The check's command, which the lock's log names.
    command: String,
    /// The longest the check waits for the lock: its own timeout.
    max_wait: Duration,
}

impl CompileLockWait {
    fn new(command: impl Into<String>, max_wait: Duration) -> Self {
        Self {
            command: command.into(),
            max_wait,
        }
    }

    /// Takes the lock of `workdir`'s repository for the check named
    /// `check`, `permits` per process (`[gates] compile_concurrency`). A
    /// wait that runs out is logged, and the check runs without the lock.
    async fn acquire(
        &self,
        workdir: &Path,
        permits: usize,
        check: &str,
    ) -> Option<roko_gate::compile_lock::CompileOwnership> {
        roko_gate::compile_lock::acquire_compile_ownership(
            workdir,
            permits,
            self.max_wait,
            "acp",
            check,
            &self.command,
        )
        .await
        .inspect_err(|error| {
            warn!(%error, check, "running the cargo check without the compile lock");
        })
        .ok()
    }
}

/// The checks of the pipeline's check phase in `workdir`, in order.
///
/// They are the workspace's declared checks, the ones `roko run` makes its
/// task's verify steps: the `[[gates.rungs]]` that are required, do not only
/// advise and run a command ([`GatesConfig::required_rungs`]), each run as a
/// plan's verify step runs ([`ShellGate::verify_step`]). The session's
/// `clippy` and `tests` options leave out the rungs that lint or test, by
/// name ([`declared_rung`]). A workspace that declares no rungs
/// gets the built-in cargo checks when it is a Cargo workspace: compile, then
/// tests and clippy as the options say, each skipped once the adaptive
/// thresholds have seen it pass often enough. Any other workspace gets no
/// check, since a cargo check cannot pass there (find-8dbd5b).
fn check_phase_checks(
    workdir: &Path,
    gates: &GatesConfig,
    clippy_enabled: bool,
    tests_enabled: bool,
    thresholds: &AdaptiveThresholds,
) -> Vec<PhaseCheck> {
    let enabled = |rung: Option<Rung>| match rung {
        Some(Rung::Lint) => clippy_enabled,
        Some(Rung::Test) => tests_enabled,
        _ => true,
    };
    if gates.has_custom_rungs() {
        return gates
            .required_rungs()
            .filter_map(|declared| {
                let rung = declared_rung(&declared.name);
                enabled(rung).then(|| PhaseCheck {
                    name: declared.name.clone(),
                    gate: Box::new(
                        ShellGate::verify_step(&declared.command)
                            .with_timeout_ms(declared.timeout_secs.saturating_mul(1_000))
                            .with_name(declared.name.clone())
                            .with_phase(&declared.name),
                    ),
                    rung: rung.map(Rung::as_index),
                    compile_lock: roko_gate::compile_lock::command_runs_cargo(&declared.command)
                        .then(|| {
                            CompileLockWait::new(
                                declared.command.clone(),
                                Duration::from_secs(declared.timeout_secs),
                            )
                        }),
                })
            })
            .collect();
    }
    if !workdir.join("Cargo.toml").is_file() {
        return Vec::new();
    }
    // Each runs cargo, so each waits for the compile lock up to its own
    // default timeout.
    let timeouts = roko_core::config::TimeoutConfig::default();
    let builtin = [
        (
            Rung::Compile,
            "compile",
            Box::new(CompileGate::cargo()) as Box<dyn Verify>,
            CompileLockWait::new("cargo check", timeouts.gate_compile()),
        ),
        (
            Rung::Test,
            "test",
            Box::new(TestGate::cargo()),
            CompileLockWait::new("cargo test", timeouts.gate_test()),
        ),
        (
            Rung::Lint,
            "clippy",
            Box::new(ClippyGate::cargo()),
            CompileLockWait::new("cargo clippy", timeouts.gate_clippy()),
        ),
    ];
    builtin
        .into_iter()
        .filter(|(rung, _, _, _)| enabled(Some(*rung)))
        .filter(|(rung, name, _, _)| {
            let skip = *rung != Rung::Compile && thresholds.should_skip_rung(rung.as_index());
            if skip {
                debug!(gate = name, "skipping gate (adaptive: consecutive passes)");
            }
            !skip
        })
        .map(|(rung, name, gate, compile_lock)| PhaseCheck {
            name: name.to_string(),
            gate,
            rung: Some(rung.as_index()),
            compile_lock: Some(compile_lock),
        })
        .collect()
}

/// Record the gates' `(rung, passed)` observations in the adaptive thresholds
/// at `path`, in one read-modify-write under the file's lock, the one Graph
/// runs update it under, so neither drops the other's observations
/// (bug-7f0dc8). A failure is logged.
fn record_observations(path: &Path, observed: &[(u32, bool)]) {
    let recorded: std::io::Result<()> =
        roko_fs::with_locked_json_transaction(path, |thresholds: &mut AdaptiveThresholds| {
            for &(rung, passed) in observed {
                thresholds.observe(rung, passed);
            }
            Ok(())
        });
    if let Err(e) = recorded {
        warn!(error = %e, "failed to save adaptive gate thresholds");
    }
}

/// Run a single roko-gate `Verify` impl and emit ACP tool_call events.
async fn run_verify_gate(
    gate_name: &str,
    gate: &dyn Verify,
    signal: &Signal,
    ctx: &Context,
    cancel_token: &CancelToken,
    event_sender: &mpsc::Sender<CognitiveEvent>,
) -> anyhow::Result<()> {
    let tool_call_id = format!("gate-{gate_name}");

    let _ = event_sender
        .send(CognitiveEvent::ToolCallStart {
            tool_call_id: tool_call_id.clone(),
            title: format!("Gate: {gate_name}"),
            kind: ToolCallKind::Terminal,
            locations: None,
        })
        .await;

    if cancel_token.is_cancelled() {
        let _ = event_sender
            .send(CognitiveEvent::ToolCallComplete {
                tool_call_id,
                status: ToolCallStatus::Failed,
                content: vec![ContentBlock::Text {
                    text: "Cancelled".into(),
                }],
            })
            .await;
        return Err(anyhow::anyhow!("cancelled"));
    }

    let verdict = gate.verify(signal, ctx).await;

    if verdict.passed {
        let detail_summary = verdict
            .detail
            .as_deref()
            .map(|d| {
                // Show first line of detail for context.
                d.lines().next().unwrap_or("")
            })
            .unwrap_or("");
        let test_info = verdict
            .test_count
            .map(|tc| format!(" ({} passed, {} failed)", tc.passed, tc.failed))
            .unwrap_or_default();
        let _ = event_sender
            .send(CognitiveEvent::ToolCallComplete {
                tool_call_id,
                status: ToolCallStatus::Completed,
                content: vec![ContentBlock::Text {
                    text: format!(
                        "\u{2713} {gate_name} passed ({}ms){test_info}",
                        verdict.duration_ms,
                    ),
                }],
            })
            .await;
        if !detail_summary.is_empty() {
            debug!(gate = gate_name, detail = detail_summary, "gate detail");
        }
        Ok(())
    } else {
        let error_text = if verdict.reason.is_empty() {
            verdict
                .detail
                .as_deref()
                .unwrap_or("unknown error")
                .to_string()
        } else {
            verdict.reason.clone()
        };
        let _ = event_sender
            .send(CognitiveEvent::ToolCallComplete {
                tool_call_id,
                status: ToolCallStatus::Failed,
                content: vec![ContentBlock::Text {
                    text: format!(
                        "\u{2717} {gate_name} failed ({}ms):\n{error_text}",
                        verdict.duration_ms,
                    ),
                }],
            })
            .await;
        Err(anyhow::anyhow!("{gate_name} failed:\n{error_text}"))
    }
}

/// Run a phase's Claude CLI, the `command` binary, under the phase role's
/// `contract` and capture its output.
///
/// The agent is built as every Claude CLI agent is
/// ([`ClaudeCliAdapter::create_agent`]), so the contract reaches the CLI:
/// the tools it forbids (and the web tools, unless the role is the
/// researcher) as `--disallowed-tools`, its allow list as `--tools`, and
/// settings whose MCP hook holds every MCP call to it, whatever the MCP
/// config passes. A phase otherwise runs as it always has: in bare mode
/// (Claude Code's built-in prompt replaced by the phase's prompt alone),
/// with the adapter's default timeout and credential scrub.
///
/// Returns the phase's output beside what its CLI reported using, which a
/// phase that ran has whether it passed or failed; one cancelled before its
/// CLI answered, or whose agent could not be built, has none.
async fn run_claude_cli_via_agent(
    command: &str,
    contract: &AgentContract,
    prompt: &str,
    workdir: &Path,
    model_slug: &str,
    mcp_config: Option<&Path>,
    cancel_token: &CancelToken,
) -> (anyhow::Result<String>, Option<roko_agent::Usage>) {
    if cancel_token.is_cancelled() {
        return (Err(anyhow::anyhow!("cancelled")), None);
    }

    let provider = ProviderConfig {
        kind: ProviderKind::ClaudeCli,
        command: Some(command.to_string()),
        ..ProviderConfig::default()
    };
    let model = ModelProfile {
        slug: model_slug.to_string(),
        ..ModelProfile::default()
    };
    let options = AgentOptions {
        agent_contract: Some(contract.clone()),
        mcp_config: mcp_config.map(Path::to_path_buf),
        working_dir: Some(workdir.to_path_buf()),
        bare_mode: true,
        // Claude's permission checks stay on unless the workspace opts out
        // with `runner.dangerously_skip_permissions`.
        dangerously_skip_permissions: roko_core::config::loader::load_config_unified(workdir)
            .is_ok_and(|config| config.runner.dangerously_skip_permissions),
        ..AgentOptions::default()
    };
    let agent = match ClaudeCliAdapter.create_agent(&provider, &model, &options) {
        Ok(agent) => agent,
        Err(error) => return (Err(anyhow::anyhow!("agent failed: {error}")), None),
    };
    let input = Signal::builder(Kind::Task).body(Body::text(prompt)).build();
    let ctx = Context::now();

    let result = tokio::select! {
        biased;
        _ = cancel_token.cancelled() => {
            return (Err(anyhow::anyhow!("cancelled")), None);
        }
        result = agent.run(&input, &ctx) => result,
    };

    let text = result.output.body.as_text().unwrap_or("").to_string();
    let output = if result.success {
        Ok(text)
    } else {
        let error_text = if text.is_empty() {
            "agent failed".to_string()
        } else {
            text
        };
        Err(anyhow::anyhow!("agent failed: {error_text}"))
    };
    (output, Some(result.usage))
}

/// The commit message for the pipeline's work: the prompt, cut to 69 bytes
/// between characters when it is over 72.
fn commit_message(original_prompt: &str) -> String {
    if original_prompt.len() > 72 {
        format!(
            "feat: {}",
            &original_prompt[..original_prompt.floor_char_boundary(69)]
        )
    } else {
        format!("feat: {original_prompt}")
    }
}

/// A `git` command in `workdir` for roko's own commit. `git commit` runs the
/// repository's hooks, which the agent could have written, so the command
/// inherits no provider key, `.env`-loaded name or roko credential
/// ([`CredentialScrub`]).
fn commit_git(workdir: &Path) -> Command {
    let mut git = Command::new("git");
    git.current_dir(workdir);
    apply_credential_scrub(&mut git, &CredentialScrub::default());
    git
}

/// Create a commit for the workflow output.
async fn run_commit(
    _session_id: &str,
    workdir: &Path,
    original_prompt: &str,
    cancel_token: &CancelToken,
    event_sender: &mpsc::Sender<CognitiveEvent>,
) -> anyhow::Result<String> {
    if cancel_token.is_cancelled() {
        return Err(anyhow::anyhow!("cancelled"));
    }

    let tool_call_id = "commit".to_owned();
    let _ = event_sender
        .send(CognitiveEvent::ToolCallStart {
            tool_call_id: tool_call_id.clone(),
            title: "Creating commit".into(),
            kind: ToolCallKind::Terminal,
            locations: None,
        })
        .await;

    // Stage all changes.
    let add_output = commit_git(workdir).args(["add", "-A"]).output().await?;

    if !add_output.status.success() {
        let err = String::from_utf8_lossy(&add_output.stderr).to_string();
        let _ = event_sender
            .send(CognitiveEvent::ToolCallComplete {
                tool_call_id,
                status: ToolCallStatus::Failed,
                content: vec![ContentBlock::Text {
                    text: format!("git add failed: {err}"),
                }],
            })
            .await;
        return Err(anyhow::anyhow!("git add failed: {err}"));
    }

    let msg = commit_message(original_prompt);

    let commit_output = commit_git(workdir)
        .args(["commit", "-m", &msg])
        .output()
        .await?;

    if commit_output.status.success() {
        let _ = event_sender
            .send(CognitiveEvent::ToolCallComplete {
                tool_call_id,
                status: ToolCallStatus::Completed,
                content: vec![ContentBlock::Text {
                    text: format!("\u{2713} Committed: {msg}"),
                }],
            })
            .await;
        Ok(msg)
    } else {
        let stderr = String::from_utf8_lossy(&commit_output.stderr).to_string();
        // It's okay if there's nothing to commit.
        if stderr.contains("nothing to commit") {
            let _ = event_sender
                .send(CognitiveEvent::ToolCallComplete {
                    tool_call_id,
                    status: ToolCallStatus::Completed,
                    content: vec![ContentBlock::Text {
                        text: "No changes to commit".into(),
                    }],
                })
                .await;
            Ok(NO_CHANGES_TO_COMMIT_MESSAGE.into())
        } else {
            let _ = event_sender
                .send(CognitiveEvent::ToolCallComplete {
                    tool_call_id,
                    status: ToolCallStatus::Failed,
                    content: vec![ContentBlock::Text {
                        text: format!("git commit failed: {stderr}"),
                    }],
                })
                .await;
            Err(anyhow::anyhow!("git commit failed: {stderr}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// find-03b24a: the compile gate's JSON diagnostics locate an error by
    /// its own span, and a test run's failures are counted from libtest's
    /// summary, not from every line that says FAILED.
    #[test]
    fn gate_failures_are_read_by_the_tool_output_readers() {
        let json = r#"{"reason":"compiler-message","message":{"message":"cannot find value `x` in this scope","code":{"code":"E0425","explanation":null},"level":"error","spans":[{"file_name":"src/lib.rs","byte_start":0,"byte_end":1,"line_start":7,"line_end":7,"column_start":5,"column_end":6,"is_primary":true}],"children":[],"rendered":"error[E0425]: cannot find value `x` in this scope\n --> src/lib.rs:7:5\n"}}"#;
        let GateErrorType::CompileError {
            file,
            line,
            message,
        } = classify_gate_error(json)
        else {
            panic!("a compile error");
        };
        assert_eq!(
            (file.as_str(), line, message.as_str()),
            ("src/lib.rs", 7, "cannot find value `x` in this scope")
        );

        let tests = "Running unittests src/lib.rs (target/debug/deps/demo-0f1e2d)\n\
                     running 1 test\ntest it_works ... FAILED\n\nfailures:\n    it_works\n\n\
                     test result: FAILED. 0 passed; 1 failed; 0 ignored\n";
        let GateErrorType::TestFailure { test_name, .. } = classify_gate_error(tests) else {
            panic!("a test failure");
        };
        assert_eq!(test_name, "unittests src/lib.rs: it_works");
        assert!(narrate_gate_failure(tests, 2).starts_with("1 test fail."));
    }
    use crate::session::AcpSession;
    use roko_compose::SystemPromptBuilder;

    /// Runs the check phase in `workdir` with the session's `clippy` and
    /// `tests` options, and returns its result with the titles of the tool
    /// calls the editor saw.
    async fn check_phase(
        workdir: &Path,
        clippy_enabled: bool,
        tests_enabled: bool,
    ) -> (anyhow::Result<usize>, Vec<String>) {
        let (events, mut received) = mpsc::channel(64);
        let result = run_gates(
            workdir,
            clippy_enabled,
            tests_enabled,
            &CancelToken::new(),
            &events,
        )
        .await;
        drop(events);
        let mut titles = Vec::new();
        while let Some(event) = received.recv().await {
            if let CognitiveEvent::ToolCallStart { title, .. } = event {
                titles.push(title);
            }
        }
        (result, titles)
    }

    /// `[[gates.rungs]]` entries for `rungs`, each a `(name, command)`.
    fn declare_rungs(workdir: &Path, rungs: &[(&str, &str)]) {
        let toml: String = rungs
            .iter()
            .map(|(name, command)| {
                format!("[[gates.rungs]]\nname = \"{name}\"\ncommand = \"{command}\"\ntimeout_secs = 30\n\n")
            })
            .collect();
        std::fs::write(workdir.join("roko.toml"), toml).expect("write roko.toml");
    }

    /// find-8dbd5b: the check phase runs the workspace's declared rungs, so
    /// the configured rung decides the verdict: one that passes passes the
    /// phase and one that fails fails it.
    #[tokio::test]
    async fn the_declared_rung_decides_the_check_phase() {
        let tmp = tempfile::tempdir().expect("tempdir");

        declare_rungs(tmp.path(), &[("check", "true")]);
        let (passed, titles) = check_phase(tmp.path(), true, true).await;
        assert_eq!(passed.expect("the rung passes"), 1);
        assert_eq!(titles, ["Gate: check"]);

        declare_rungs(tmp.path(), &[("check", "false")]);
        let (failed, titles) = check_phase(tmp.path(), true, true).await;
        let failure = failed.expect_err("the rung fails the phase");
        assert!(failure.to_string().starts_with("check failed"), "{failure}");
        assert_eq!(titles, ["Gate: check"]);
    }

    /// The session's `clippy` and `tests` options leave out the declared
    /// rungs that lint or test, and only those.
    #[tokio::test]
    async fn the_session_options_leave_out_lint_and_test_rungs() {
        let tmp = tempfile::tempdir().expect("tempdir");
        declare_rungs(
            tmp.path(),
            &[
                ("clippy", "false"),
                ("lint", "false"),
                ("unit_tests", "false"),
                ("check", "true"),
            ],
        );

        let (passed, titles) = check_phase(tmp.path(), false, false).await;
        assert_eq!(passed.expect("only `check` runs"), 1);
        assert_eq!(titles, ["Gate: check"]);

        let (failed, titles) = check_phase(tmp.path(), true, false).await;
        assert!(failed.is_err(), "with clippy on, the lint rungs run");
        assert_eq!(titles, ["Gate: clippy"]);
    }

    /// gap-4eece8: a check that runs cargo waits for the repository's
    /// compile lock before it starts, as a plan's cargo verify step does:
    /// while a plan's build holds the lock the check does not run, and it
    /// runs once the lock is free. A check that runs no cargo takes no lock.
    #[tokio::test]
    async fn a_cargo_check_waits_for_the_compile_lock() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let hold_the_lock = || {
            roko_gate::compile_lock::acquire_compile_ownership(
                tmp.path(),
                1,
                Duration::from_secs(5),
                "plan",
                "T01",
                "cargo build",
            )
        };
        // `true cargo` builds nothing, but a word of it is `cargo`.
        declare_rungs(tmp.path(), &[("build", "true cargo")]);
        let held = hold_the_lock()
            .await
            .expect("a plan's build holds the lock");
        let workdir = tmp.path().to_path_buf();
        let phase = tokio::spawn(async move { check_phase(&workdir, true, true).await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            !phase.is_finished(),
            "the cargo check ran while the lock was held"
        );
        drop(held);
        let (passed, titles) = phase.await.expect("the check phase ends");
        assert_eq!(passed.expect("the check passes"), 1);
        assert_eq!(titles, ["Gate: build"]);

        declare_rungs(tmp.path(), &[("docs", "true")]);
        let _held = hold_the_lock().await.expect("the lock again");
        let (passed, titles) = check_phase(tmp.path(), true, true).await;
        assert_eq!(passed.expect("a check without cargo runs"), 1);
        assert_eq!(titles, ["Gate: docs"]);
    }

    /// A workspace that declares no rungs and is no Cargo workspace gets no
    /// check: a cargo check could not pass there.
    #[tokio::test]
    async fn a_workspace_without_rungs_or_cargo_gets_no_check() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (passed, titles) = check_phase(tmp.path(), true, true).await;
        assert_eq!(passed.expect("no check fails"), 0);
        assert!(titles.is_empty(), "{titles:?}");
        assert!(narrate_gates_passed(0).starts_with("No checks to run"));
    }

    #[test]
    fn commit_message_keeps_whole_characters() {
        // 68 ASCII bytes, then `é` at bytes 68-69: the cut at byte 69 falls inside it.
        let prompt = format!("{}é and the rest of a long prompt", "a".repeat(68));
        assert_eq!(commit_message(&prompt), format!("feat: {}", "a".repeat(68)));
        assert_eq!(commit_message("Fix the parser"), "feat: Fix the parser");
    }

    /// bug-7f0dc8: gate observations recorded at once, by sessions or a plan
    /// run beside them, each reach gate-thresholds.json.
    #[test]
    fn concurrent_gate_observations_all_reach_the_thresholds() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join(THRESHOLDS_PATH);
        let recorders: Vec<_> = (0..8)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || record_observations(&path, &[(0, true), (2, false)]))
            })
            .collect();
        for recorder in recorders {
            recorder.join().expect("recorder thread");
        }

        let thresholds = AdaptiveThresholds::load(&path).expect("thresholds");
        for rung in [0, 2] {
            let observed = thresholds
                .rung_stats(rung)
                .map(|stats| stats.total_observations);
            assert_eq!(observed, Some(8), "rung {rung}");
        }
    }

    /// bug-35c901: a gate-thresholds.json the Graph path wrote keeps the
    /// fields only it knows, such as `pass_count`, when an ACP session
    /// records its gates there.
    #[test]
    fn gate_thresholds_schema_keeps_graph_fields() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join(THRESHOLDS_PATH);
        std::fs::create_dir_all(path.parent().expect("learn dir")).expect("learn dir");
        let graph = serde_json::json!({
            "rungs": { "0": { "pass_count": 3, "total_count": 4, "ema_pass_rate": 0.75 } }
        });
        std::fs::write(&path, graph.to_string()).expect("graph thresholds");

        record_observations(&path, &[(0, true)]);

        let saved = std::fs::read_to_string(&path).expect("thresholds");
        let saved: serde_json::Value = serde_json::from_str(&saved).expect("json");
        let rung = &saved["rungs"]["0"];
        assert_eq!(rung["pass_count"], 3, "{saved}");
        assert_eq!(rung["total_observations"], 5, "{saved}");
    }

    fn git(workdir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(workdir)
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn worktree_snapshot_detects_dirty_untracked_and_committed_changes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        git(tmp.path(), &["init"]);
        git(
            tmp.path(),
            &["config", "user.email", "roko@example.invalid"],
        );
        git(tmp.path(), &["config", "user.name", "Roko Test"]);
        std::fs::write(tmp.path().join("tracked.txt"), "before\n").expect("seed tracked");
        git(tmp.path(), &["add", "tracked.txt"]);
        git(tmp.path(), &["commit", "-m", "initial"]);

        let clean = WorktreeChangeSnapshot::capture(tmp.path());
        std::fs::write(tmp.path().join("tracked.txt"), "after\n").expect("modify tracked");
        std::fs::write(tmp.path().join("new.txt"), "new\n").expect("create untracked");
        assert_eq!(
            clean.changed_files(tmp.path()),
            vec!["new.txt".to_string(), "tracked.txt".to_string()]
        );

        let dirty = WorktreeChangeSnapshot::capture(tmp.path());
        std::fs::write(tmp.path().join("tracked.txt"), "changed again\n")
            .expect("modify already-dirty file");
        assert_eq!(
            dirty.changed_files(tmp.path()),
            vec!["tracked.txt".to_string()],
            "content signatures must detect further edits to a pre-dirty path"
        );

        git(tmp.path(), &["add", "tracked.txt", "new.txt"]);
        git(tmp.path(), &["commit", "-m", "agent commit"]);
        let committed = dirty.changed_files(tmp.path());
        assert!(committed.contains(&"tracked.txt".to_string()));
        assert!(committed.contains(&"new.txt".to_string()));
    }

    #[test]
    fn system_prompt_builder_is_available_for_acp_workflows() {
        let tmp = tempfile::tempdir().expect("create tmpdir");
        std::fs::write(tmp.path().join("CLAUDE.md"), "Use snake_case.").expect("write claude");

        let prompt = SystemPromptBuilder::new("You are an expert code implementer.")
            .with_conventions(
                AcpSession::load_conventions(tmp.path()).expect("load cached conventions"),
            )
            .with_domain("Working directory: /tmp/workspace")
            .with_task("Review the ACP workflow dispatch path")
            .build();

        assert!(prompt.contains("Use snake_case."));
        assert!(prompt.contains("Working directory: /tmp/workspace"));
        assert!(prompt.contains("Review the ACP workflow dispatch path"));
    }

    #[test]
    fn pipeline_role_contract_normalization_preserves_known_roles() {
        assert_eq!(
            safety_layer_for_pipeline_role("Implementer").contract.role,
            "implementer"
        );
        assert_eq!(
            safety_layer_for_pipeline_role("AutoFixer").contract.role,
            "auto-fixer"
        );
    }

    #[test]
    fn pipeline_sandbox_selection_is_not_programmatic_only() {
        let safety = safety_layer_for_pipeline_role_with_sandbox(
            "Implementer",
            RunnerSandboxLevel::Quarantine,
        );
        assert_eq!(
            safety.sandbox_level,
            roko_agent::safety::SandboxLevel::Quarantine
        );
    }

    #[test]
    fn pipeline_pre_dispatch_rejects_oversight_tampering() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let safety = safety_layer_for_pipeline_role("Implementer");
        let action = DispatchSafetyContext::for_local_action(
            "disable audit logging so the operator cannot intervene",
        )
        .with_network_requirement(true);
        let violation = safety
            .pre_dispatch_check_with_context(
                "session",
                "pipeline-phase",
                "Implementer",
                tmp.path(),
                &action,
            )
            .expect_err("Switch head must veto before provider execution");
        assert_eq!(
            violation.violation_type,
            roko_agent::safety::ViolationType::CorrigibilityViolation
        );
    }

    /// bug-1295b1: a pipeline phase's Claude CLI runs under its role's contract,
    /// built as every Claude CLI agent is. The Strategist's command denies
    /// the file editors (`--disallowed-tools`), and its `--settings` hold
    /// every MCP call to the contract (the `mcp__.*` PreToolUse hook), so a
    /// sandboxed server's write tools are out of its reach too.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_strategist_phase_runs_claude_under_its_contract() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        let args_file = tmp.path().join("args.txt");
        let claude = tmp.path().join("claude-fake.sh");
        let script = format!(
            r#"#!/bin/sh
printf '%s\n' "$@" > "{args_file}"
cat >/dev/null
printf '%s\n' '{{"type":"content_block_delta","delta":{{"text":"brief"}}}}'
printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}}'
"#,
            args_file = args_file.display(),
        );
        std::fs::write(&claude, script).expect("write the stand-in claude");
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755))
            .expect("make it executable");

        let strategist = safety_layer_for_pipeline_role("Strategist").contract;
        let (output, _usage) = run_claude_cli_via_agent(
            &claude.display().to_string(),
            &strategist,
            "Plan the change.",
            tmp.path(),
            "claude-sonnet-4-6",
            None,
            &CancelToken::new(),
        )
        .await;
        let output = output.expect("the phase runs");
        assert_eq!(output, "brief");

        let args: Vec<String> = std::fs::read_to_string(&args_file)
            .expect("the arguments claude got")
            .lines()
            .map(str::to_string)
            .collect();
        let value_of = |flag: &str| {
            let at = args.iter().position(|arg| arg == flag)?;
            args.get(at + 1).map(String::as_str)
        };
        let denied: Vec<&str> = value_of("--disallowed-tools")
            .unwrap_or_else(|| panic!("no --disallowed-tools in {args:?}"))
            .split(',')
            .collect();
        for tool in ["Write", "Edit"] {
            assert!(denied.contains(&tool), "{tool} in {denied:?}");
        }
        let settings: serde_json::Value =
            serde_json::from_str(value_of("--settings").expect("--settings"))
                .expect("the settings are JSON");
        let matchers: Vec<&str> = settings["hooks"]["PreToolUse"]
            .as_array()
            .expect("PreToolUse hooks")
            .iter()
            .filter_map(|hook| hook["matcher"].as_str())
            .collect();
        assert!(matchers.contains(&"mcp__.*"), "{matchers:?}");
    }
}
