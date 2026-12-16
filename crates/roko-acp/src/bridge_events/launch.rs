//! A prompt's dispatch task.
//!
//! [`launch_dispatch`] moves what a prompt needs into one task, which runs
//! the prompt one of three ways ([`DispatchPath`]) and sends its events to
//! the editor's stream: a slash command (most run a `roko` subprocess), a
//! workflow template's pipeline ([`crate::runner::run_workflow_pipeline`];
//! gap-38a529: the graph controller it once fell back to was never driven),
//! or one agent dispatch with provider failover (gap-28ceb9). A prompt the
//! pre-dispatch safety check blocked runs none of them: the task reports the
//! block.
//!
//! The arm's receipt is marked dispatched only once the prompt is launched,
//! past the safety check and, for an agent dispatch, past the choice of a
//! usable provider, so that a prompt that never reaches a model is abandoned,
//! not counted as a failed trial (bug-897879).

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use roko_agent::rate_limit::ProviderRateLimiter;
use roko_agent::safety::SafetyViolation;
use roko_core::agent::{ProviderKind, ResolvedModel, resolve_model};
use roko_core::config::schema::RokoConfig;
use roko_core::tool::ToolPermission;
use roko_learn::provider_health::ProviderHealthRegistry;
use tokio::{sync::mpsc, task::JoinHandle};
use tracing::info;

use super::experiments::AcpExperimentAssignment;
use super::failover;
use super::prompt::{PromptInput, PromptMessages, ProviderRuntime, RoutedPrompt};
use super::{
    CognitiveEvent, Result, derive_acp_tool_capabilities, emit_dispatch_failure,
    mark_acp_experiment_dispatched, run_anthropic_cognitive_task, run_openai_compat_cognitive_task,
    run_slash_command, send_cognitive_event, write_session_mcp_config,
};
use crate::pipeline::PipelinePhase;
use crate::runner::PipelineConfig;
use crate::session::{AcpSession, CancelToken, SharedWorkflowRun};
use crate::types::{McpServerConfig, StopReason};

/// The model a failover ran a prompt on instead of the planned one, with its
/// config key; `None` when the planned model ran it.
pub(super) type RanInstead = Arc<Mutex<Option<(String, ResolvedModel)>>>;

/// A launched prompt's dispatch.
pub(super) struct LaunchedDispatch {
    /// The task running the prompt; it ends when the prompt has run.
    pub(super) task: JoinHandle<Result<()>>,
    /// Where an agent dispatch's failover records the model that ran.
    pub(super) ran_instead: RanInstead,
}

/// Starts the task that runs the prompt, sending its events on `events`.
#[allow(clippy::too_many_arguments)]
pub(super) fn launch_dispatch(
    session: &AcpSession,
    input: &PromptInput,
    route: &RoutedPrompt,
    messages: PromptMessages,
    provenance_card: Option<String>,
    runtime: &ProviderRuntime,
    safety_block: Option<SafetyViolation>,
    workdir: &Path,
    roko_config: &RokoConfig,
    events: mpsc::Sender<CognitiveEvent>,
) -> LaunchedDispatch {
    let ran_instead = RanInstead::default();
    let PromptMessages {
        messages,
        dispatch_text,
        knowledge,
        experiment_prompt_hash,
    } = messages;
    let state = &session.config_state;
    let path = if input.is_slash_command {
        DispatchPath::Slash
    } else if let Some(template) = route.pipeline_template.clone() {
        DispatchPath::Pipeline(Box::new(PipelineDispatch {
            config: PipelineConfig {
                template,
                max_iterations: state.max_iterations,
                clippy_enabled: state.clippy_enabled,
                tests_enabled: state.tests_enabled,
                review_strictness: state.review_strictness.clone(),
                model_slug: route.resolved.slug.clone(),
                mcp_config: write_session_mcp_config(&session.mcp_servers, workdir),
                sandbox_level: roko_config.runner.sandbox_level,
            },
            knowledge_context: knowledge.context_text(),
            provenance_card,
        }))
    } else {
        DispatchPath::Agent(Box::new(AgentDispatch {
            messages,
            requested_model_key: state.model.clone(),
            // An explicit model selection or an experiment's model pins the
            // prompt to its model, which never fails over (gap-28ceb9).
            pinned: state.model_selection_explicit || route.experiment_model_key.is_some(),
            tools_enabled: session.tools_enabled,
            tool_capabilities: derive_acp_tool_capabilities(
                state.agent_mode,
                &session.client_capabilities,
                !session.mcp_servers.is_empty(),
                &session.always_allowed,
            ),
            contract_role: state.agent_mode.contract_role().to_string(),
            // The effort the editor's dropdown picked; see
            // `config_with_session_effort` for how a provider sees it.
            effort: state.effort.clone(),
            mcp_servers: session.mcp_servers.clone(),
            mcp_config_path: session.mcp_config_path.clone(),
            health: Arc::clone(&runtime.health),
            rate_limiter: Arc::clone(&runtime.rate_limiter),
            ran_instead: Arc::clone(&ran_instead),
        }))
    };
    let dispatch = Dispatch {
        session_id: session.session_id.clone(),
        text: dispatch_text,
        model_key: route.model_key.clone(),
        workdir: workdir.to_path_buf(),
        roko_config: roko_config.clone(),
        cancel_token: session.cancel_token.clone(),
        shared_run: session.shared_run.clone(),
        launch: ExperimentLaunch {
            path: route.experiment_path.clone(),
            arm: route.experiment.clone().zip(experiment_prompt_hash),
        },
        safety_block,
        path,
        events,
    };
    LaunchedDispatch {
        task: tokio::spawn(run_dispatch(dispatch)),
        ran_instead,
    }
}

/// What a dispatch task owns.
struct Dispatch {
    session_id: String,
    /// The prompt's text with its arm's context.
    text: String,
    /// The planned model's config key.
    model_key: String,
    workdir: PathBuf,
    roko_config: RokoConfig,
    cancel_token: CancelToken,
    shared_run: SharedWorkflowRun,
    launch: ExperimentLaunch,
    /// The pre-dispatch safety check's block, reported in place of the run.
    safety_block: Option<SafetyViolation>,
    path: DispatchPath,
    events: mpsc::Sender<CognitiveEvent>,
}

/// The arm a prompt serves, with the hash of the final prompt, and the store
/// that holds the arm's receipt.
struct ExperimentLaunch {
    path: PathBuf,
    arm: Option<(AcpExperimentAssignment, String)>,
}

impl ExperimentLaunch {
    /// The prompt is launched: the arm's receipt is dispatched.
    fn mark(&self) {
        if let Some((assignment, prompt_hash)) = &self.arm {
            mark_acp_experiment_dispatched(&self.path, assignment, prompt_hash);
        }
    }
}

/// The way a prompt runs.
enum DispatchPath {
    /// A slash command, which runs no model of the session's.
    Slash,
    /// A workflow template's pipeline.
    Pipeline(Box<PipelineDispatch>),
    /// One agent dispatch, with failover.
    Agent(Box<AgentDispatch>),
}

/// What a workflow pipeline runs with.
struct PipelineDispatch {
    config: PipelineConfig,
    knowledge_context: String,
    provenance_card: Option<String>,
}

/// What an agent dispatch runs with.
struct AgentDispatch {
    messages: Vec<serde_json::Value>,
    /// The session's model, for the log.
    requested_model_key: String,
    pinned: bool,
    tools_enabled: bool,
    tool_capabilities: ToolPermission,
    /// The role whose contract gates the dispatch's tools.
    contract_role: String,
    effort: String,
    mcp_servers: Vec<McpServerConfig>,
    mcp_config_path: Option<PathBuf>,
    health: Arc<ProviderHealthRegistry>,
    rate_limiter: Arc<ProviderRateLimiter>,
    ran_instead: RanInstead,
}

/// Runs a launched prompt the way its path says, or reports its safety
/// block.
async fn run_dispatch(dispatch: Dispatch) -> Result<()> {
    let Dispatch {
        session_id,
        text,
        model_key,
        workdir,
        roko_config,
        cancel_token,
        shared_run,
        launch,
        safety_block,
        path,
        events,
    } = dispatch;
    if let Some(violation) = safety_block {
        return report_safety_block(violation, &events).await;
    }
    match path {
        DispatchPath::Slash => {
            run_slash_command(
                &session_id,
                text.trim(),
                &workdir,
                model_key,
                cancel_token,
                events,
                shared_run,
            )
            .await
        }
        DispatchPath::Pipeline(pipeline) => {
            launch.mark();
            run_pipeline(
                &session_id,
                &text,
                &workdir,
                *pipeline,
                cancel_token,
                events,
                shared_run,
            )
            .await
        }
        DispatchPath::Agent(agent) => {
            let agent = *agent;
            run_agent(
                &session_id,
                &agent,
                &model_key,
                &workdir,
                &roko_config,
                &launch,
                cancel_token,
                events,
            )
            .await
        }
    }
}

/// Tells the editor the safety check blocked the prompt, and ends the turn.
async fn report_safety_block(
    violation: SafetyViolation,
    events: &mpsc::Sender<CognitiveEvent>,
) -> Result<()> {
    let message = violation.message;
    let _ = events
        .send(CognitiveEvent::TokenChunk(format!(
            "Safety check blocked this action: {message}"
        )))
        .await;
    let _ = events
        .send(CognitiveEvent::Complete {
            stop_reason: StopReason::EndTurn,
            usage: None,
        })
        .await;
    Err(anyhow::anyhow!("ACP pre-dispatch safety violation: {message}").into())
}

/// Runs the prompt through a workflow template's pipeline. The pipeline's
/// last phase says how it ended: anything but `Complete` fails the dispatch.
async fn run_pipeline(
    session_id: &str,
    text: &str,
    workdir: &Path,
    pipeline: PipelineDispatch,
    cancel_token: CancelToken,
    events: mpsc::Sender<CognitiveEvent>,
    shared_run: SharedWorkflowRun,
) -> Result<()> {
    let PipelineDispatch {
        config,
        knowledge_context,
        provenance_card,
    } = pipeline;
    crate::runner::run_workflow_pipeline(
        session_id,
        text,
        knowledge_context,
        provenance_card,
        workdir,
        config,
        cancel_token,
        events,
        shared_run.clone(),
    )
    .await?;

    let final_phase = shared_run
        .lock()
        .await
        .as_ref()
        .map(|run| run.pipeline.phase.clone());
    match final_phase {
        Some(PipelinePhase::Complete) => Ok(()),
        Some(PipelinePhase::Halted { reason }) => {
            Err(anyhow::anyhow!("workflow pipeline halted: {reason}").into())
        }
        Some(PipelinePhase::Cancelled) => {
            Err(anyhow::anyhow!("workflow pipeline cancelled").into())
        }
        Some(phase) => {
            Err(anyhow::anyhow!("workflow pipeline ended in unexpected phase: {phase:?}").into())
        }
        None => Err(anyhow::anyhow!("workflow pipeline completed without shared run state").into()),
    }
}

/// Runs the prompt as one agent dispatch with failover (gap-28ceb9). The
/// planned model is a preference: a provider that cannot take the prompt is
/// passed over, and one out of usage hands it to the next usable model in the
/// same turn. A pinned prompt runs on its model or not at all.
#[allow(clippy::too_many_arguments)]
async fn run_agent(
    session_id: &str,
    agent: &AgentDispatch,
    model_key: &str,
    workdir: &Path,
    roko_config: &RokoConfig,
    launch: &ExperimentLaunch,
    cancel_token: CancelToken,
    events: mpsc::Sender<CognitiveEvent>,
) -> Result<()> {
    let mut model_failover = roko_learn::provider_failover::Failover::new(
        Arc::new(failover::failover_config(roko_config)),
        agent.pinned,
        agent.tools_enabled,
    );
    let mut candidate = match model_failover.start(&agent.health, model_key) {
        Ok(candidate) => candidate,
        Err(why) => {
            let why = failover::no_usable_provider_reason(&why, &model_failover);
            emit_dispatch_failure(&events, format!("Error: {why}")).await;
            return Err(anyhow::anyhow!("no usable provider for the prompt: {why}").into());
        }
    };
    launch.mark();
    loop {
        let config = candidate.config.as_deref().unwrap_or(roko_config);
        let resolved = resolve_model(config, &candidate.model_key);
        info!(
            requested_model = %agent.requested_model_key,
            model_key = %candidate.model_key,
            slug = %resolved.slug,
            provider_kind = ?resolved.provider_kind,
            "resolved model for ACP prompt"
        );
        let (attempt_sender, attempt_events) = mpsc::channel(256);
        let attempt = run_attempt(
            session_id,
            agent,
            &candidate.model_key,
            &resolved,
            config,
            workdir,
            cancel_token.clone(),
            attempt_sender,
        );
        let (result, withheld) = tokio::join!(
            attempt,
            failover::forward_attempt_events(attempt_events, &events)
        );
        let Some(failure) = withheld else {
            if !model_failover.refusals().is_empty()
                && let Ok(mut ran) = agent.ran_instead.lock()
            {
                *ran = Some((candidate.model_key.clone(), resolved.clone()));
            }
            return result;
        };
        match model_failover.after_refusal(&agent.health, &candidate, &failure) {
            Ok(Some(next)) => candidate = next,
            Ok(None) => {
                send_cognitive_event(&events, CognitiveEvent::Failure { message: failure }).await;
                return result;
            }
            Err(why) => {
                send_cognitive_event(
                    &events,
                    CognitiveEvent::Failure {
                        message: format!("{failure}\n\n{why}"),
                    },
                )
                .await;
                return result;
            }
        }
    }
}

/// One attempt of an agent dispatch, on `model_key`. An AnthropicApi model
/// runs on the dedicated Anthropic path, whose provider must be in the
/// explicit config: ACP does not synthesize providers from
/// `ANTHROPIC_API_KEY`. Every other provider (ClaudeCli, OpenAiCompat and
/// the rest) goes through the model call service, which handles each kind.
#[allow(clippy::too_many_arguments)]
async fn run_attempt(
    session_id: &str,
    agent: &AgentDispatch,
    model_key: &str,
    resolved: &ResolvedModel,
    config: &RokoConfig,
    workdir: &Path,
    cancel_token: CancelToken,
    events: mpsc::Sender<CognitiveEvent>,
) -> Result<()> {
    match resolved.provider_kind {
        ProviderKind::AnthropicApi => {
            run_anthropic_cognitive_task(
                session_id,
                &agent.messages,
                model_key,
                &resolved.slug,
                config,
                Arc::clone(&agent.health),
                Arc::clone(&agent.rate_limiter),
                workdir,
                &agent.mcp_servers,
                &agent.effort,
                agent.tools_enabled,
                agent.tool_capabilities,
                &agent.contract_role,
                cancel_token,
                events,
            )
            .await
        }
        _ => {
            run_openai_compat_cognitive_task(
                session_id,
                &agent.messages,
                model_key,
                config,
                Arc::clone(&agent.health),
                Arc::clone(&agent.rate_limiter),
                workdir,
                &agent.mcp_servers,
                agent.mcp_config_path.as_deref(),
                &agent.effort,
                agent.tools_enabled,
                agent.tool_capabilities,
                &agent.contract_role,
                cancel_token,
                events,
            )
            .await
        }
    }
}
