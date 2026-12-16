//! One `session/prompt`, phase by phase.
//!
//! [`run_prompt_phases`] answers a prompt in five phases, each a function of
//! its own:
//!
//! 1. Two checks refuse the prompt before anything is drawn for it: the
//!    session's budget and its provider runtime.
//! 2. [`route_prompt`] draws its experiment arm and picks how it runs: a slash
//!    command, a workflow template's pipeline or one agent dispatch, and the
//!    model.
//! 3. [`admit_prompt_content`] refuses content that path cannot take.
//! 4. [`run_prompt`] builds the prompt's messages ([`build_prompt_messages`]),
//!    launches its dispatch ([`super::launch::launch_dispatch`]), streams the
//!    dispatch's events to the editor ([`super::stream_events_to_editor`]) and
//!    waits for it.
//! 5. [`settle_prompt`] records what came of it.
//!
//! From the draw on, every path ends in [`settle_prompt`], the one place a
//! prompt's outcome is recorded: its learning records, its experiment
//! receipt (which no exit may leave `Prepared` or `Dispatched`, bug-897879),
//! and the session's title and history. The learning records land before the
//! prompt returns (bug-0e081d).

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use roko_agent::rate_limit::ProviderRateLimiter;
use roko_agent::safety::{DispatchSafetyContext, SafetyViolation, ViolationSeverity};
use roko_core::agent::{ResolvedModel, resolve_model};
use roko_core::config::schema::{ModelProfile, RokoConfig};
use roko_core::foundation::{MessageRole, ModelInputMessage, validate_model_input_messages};
use roko_learn::provider_health::ProviderHealthRegistry;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::mpsc,
};
use tracing::{debug, error, info, warn};

use super::experiments::{AcpCascadeSelection, AcpExperimentAssignment};
use super::launch::{LaunchedDispatch, launch_dispatch};
use super::{
    AcpCascadeRequest, BridgeEventsError, CognitiveEvent, OpenExperimentReceipt, Result,
    StreamResult, acp_dispatch_succeeded, acp_efficiency_event, acp_learning_success,
    append_acp_episode, applicable_acp_experiment, assign_acp_experiment, build_provenance,
    calculate_cost_for_model_slug, cascade_select_model, embedded_resource_context,
    emit_acp_efficiency_event, emit_knowledge_card, emit_provenance_card, extract_prompt_text,
    extract_resource_uris, inject_image_parts, model_input_blocks_from_prompt,
    model_input_messages_from_wire, read_file_context, record_acp_experiment_outcome,
    render_experiment_context, render_provenance_card, replace_experiment_section,
    resolve_acp_dispatch_model, resolve_context_items, roko_meta_update, send_session_update,
    session_safety_layer, settle_acp_experiment, stream_events_to_editor,
    truncate_assistant_history, truncate_to_title,
};
use crate::knowledge::{DispatchKnowledge, append_context, query_dispatch_knowledge};
use crate::pipeline::WorkflowTemplate;
use crate::runner::WorktreeChangeSnapshot;
use crate::{
    session::AcpSession,
    transport::StdioTransport,
    types::{
        ContentBlock, CostInfo, SessionPromptParams, SessionPromptResult, SessionUpdate, UsageInfo,
        advertised_prompt_capabilities_for_model, unsupported_prompt_content,
    },
};

/// Answers one prompt of a session that has begun it, in the phases the
/// module doc lists.
pub(super) async fn run_prompt_phases<R, W>(
    transport: &mut StdioTransport<R, W>,
    session: &mut AcpSession,
    params: SessionPromptParams,
    workdir: &Path,
    roko_config: &RokoConfig,
) -> Result<SessionPromptResult>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let input = PromptInput::read(&params.prompt);
    if !input.is_slash_command && session.cost_budget_exceeded() {
        return Err(BridgeEventsError::BudgetExceeded {
            cost_budget_usd: session.cost_budget_usd.unwrap_or_default(),
            accumulated_cost_usd: session.accumulated_cost_usd,
        });
    }
    let runtime = ProviderRuntime::of(session)?;

    let route = route_prompt(session, &input, workdir, roko_config, &runtime).await;
    let outcome = match admit_prompt_content(&params.prompt, &input, &route) {
        Ok(()) => {
            run_prompt(
                transport,
                session,
                &params,
                &input,
                &route,
                &runtime,
                workdir,
                roko_config,
            )
            .await
        }
        Err(refusal) => PromptOutcome::Refused(refusal),
    };
    settle_prompt(
        transport,
        session,
        &input,
        route,
        outcome,
        workdir,
        roko_config,
    )
    .await
}

// ── Phase 1: the prompt and the session's runtime ───────────────────

/// What the prompt's content blocks say before any routing.
pub(super) struct PromptInput {
    /// The prompt's text blocks, joined.
    pub(super) text: String,
    /// Whether it carries an image block.
    pub(super) has_images: bool,
    /// Whether it is a slash command, which runs no model of the session's.
    pub(super) is_slash_command: bool,
}

impl PromptInput {
    fn read(prompt: &[ContentBlock]) -> Self {
        let text = extract_prompt_text(prompt);
        let is_slash_command = text.trim_start().starts_with('/');
        Self {
            has_images: prompt
                .iter()
                .any(|block| matches!(block, ContentBlock::Image { .. })),
            is_slash_command,
            text,
        }
    }
}

/// The provider health and rate limits a session shares with the server's
/// other sessions.
pub(super) struct ProviderRuntime {
    pub(super) health: Arc<ProviderHealthRegistry>,
    pub(super) rate_limiter: Arc<ProviderRateLimiter>,
}

impl ProviderRuntime {
    fn of(session: &AcpSession) -> Result<Self> {
        let health = session.provider_health_registry.clone().ok_or_else(|| {
            BridgeEventsError::Pipeline(anyhow::anyhow!(
                "provider health registry not initialized before prompt"
            ))
        })?;
        let rate_limiter = session.provider_rate_limiter.clone().ok_or_else(|| {
            BridgeEventsError::Pipeline(anyhow::anyhow!(
                "provider rate limiter not initialized before prompt"
            ))
        })?;
        Ok(Self {
            health,
            rate_limiter,
        })
    }
}

// ── Phase 2: route ──────────────────────────────────────────────────

/// How a prompt runs: the experiment arm it serves, the path that runs it and
/// its model.
pub(super) struct RoutedPrompt {
    /// The experiment store, `.roko/learn/experiments.json`.
    pub(super) experiment_path: PathBuf,
    /// The arm the prompt serves, when an experiment applies.
    pub(super) experiment: Option<AcpExperimentAssignment>,
    /// The arm's model, which pins the prompt to it.
    pub(super) experiment_model_key: Option<String>,
    /// The arm's receipt, open until [`settle_prompt`] settles it.
    receipt: OpenExperimentReceipt,
    /// The session's `workflow` option.
    pub(super) workflow_config: String,
    /// The workflow template whose pipeline runs the prompt; `None` for a
    /// slash command or one agent dispatch.
    pub(super) pipeline_template: Option<WorkflowTemplate>,
    /// The model the prompt is planned to run on, and its config key.
    pub(super) resolved: ResolvedModel,
    pub(super) model_key: String,
    /// The cascade router's pick, when the router picked the model.
    pub(super) cascade_selection: Option<AcpCascadeSelection>,
}

/// Draws the prompt's experiment arm and picks its path and model.
///
/// The model is the arm's model, which pins the prompt, or the session's.
/// Only a single-agent prompt without images, on a model nobody chose, may
/// have it replaced by the cascade router's pick ([`cascade_select_model`]);
/// slash commands and workflow pipelines keep the configured model.
async fn route_prompt(
    session: &AcpSession,
    input: &PromptInput,
    workdir: &Path,
    roko_config: &RokoConfig,
    runtime: &ProviderRuntime,
) -> RoutedPrompt {
    let session_model_key = &session.config_state.model;
    let explicit = session.config_state.model_selection_explicit;
    let experiment_path = workdir.join(".roko").join("learn").join("experiments.json");
    let drawn = if input.is_slash_command {
        None
    } else {
        draw_experiment(&experiment_path, session).await
    };
    let (experiment, experiment_model_key) = applicable_acp_experiment(
        roko_config,
        &experiment_path,
        session_model_key,
        explicit,
        drawn,
    );
    let receipt = OpenExperimentReceipt::new(&experiment_path, experiment.as_ref());
    let routing_model_key = experiment_model_key
        .clone()
        .unwrap_or_else(|| session_model_key.clone());
    let requested = resolve_model(roko_config, &routing_model_key);

    let workflow_config = session.config_state.workflow.clone();
    let pipeline_template = if workflow_config == "auto" {
        Some(WorkflowTemplate::auto_select(&input.text))
    } else {
        WorkflowTemplate::from_config(&workflow_config)
    };
    let cascade_candidate = if !input.is_slash_command
        && pipeline_template.is_none()
        && !input.has_images
        && !explicit
        && experiment_model_key.is_none()
    {
        cascade_select_model(AcpCascadeRequest {
            workdir,
            roko_config,
            mode: session.config_state.agent_mode,
            prompt: &input.text,
            effort: &session.config_state.effort,
            resolved_slug: &requested.slug,
            model_selection_explicit: explicit,
            provider_health: &runtime.health,
            rate_limiter: &runtime.rate_limiter,
        })
    } else {
        None
    };
    let (resolved, model_key, cascade_selection) =
        resolve_acp_dispatch_model(roko_config, &routing_model_key, cascade_candidate);

    if let Some(assignment) = experiment.as_ref() {
        info!(
            experiment_id = %assignment.experiment_id,
            variant_id = %assignment.variant_id,
            section = %assignment.section_name,
            model_override = ?experiment_model_key,
            "assigned ACP experiment variant"
        );
    }
    if let Some(selection) = cascade_selection.as_ref() {
        if model_key == requested.model_key {
            debug!(
                requested_model = %session_model_key,
                selected_model = %model_key,
                stage = %selection.stage,
                "cascade router retained requested model for ACP dispatch"
            );
        } else {
            info!(
                requested_model = %session_model_key,
                selected_model = %model_key,
                stage = %selection.stage,
                reason = "adaptive cascade selection",
                "cascade router overriding model for ACP dispatch"
            );
        }
    }

    RoutedPrompt {
        experiment_path,
        experiment,
        experiment_model_key,
        receipt,
        workflow_config,
        pipeline_template,
        resolved,
        model_key,
        cascade_selection,
    }
}

/// The experiment arm drawn for the session's next prompt. The draw takes a
/// std mutex and reads the store from disk, so it runs on a blocking thread,
/// off the async workers; a draw that fails leaves the prompt without one.
async fn draw_experiment(path: &Path, session: &AcpSession) -> Option<AcpExperimentAssignment> {
    let path = path.to_path_buf();
    let mode = session.config_state.agent_mode;
    let session_id = session.session_id.clone();
    tokio::task::spawn_blocking(move || assign_acp_experiment(&path, mode, &session_id))
        .await
        .unwrap_or_else(|error| {
            warn!(
                error = %error,
                "ACP experiment assignment task failed; continuing without one"
            );
            None
        })
}

// ── Phase 3: admit the content ──────────────────────────────────────

/// A prompt refused before it was launched.
pub(super) struct Refusal {
    /// What the editor is answered.
    pub(super) error: BridgeEventsError,
    /// Whether the refusal counts as a failed trial of the prompt's arm;
    /// otherwise its receipt is abandoned.
    failed_trial: bool,
}

impl Refusal {
    /// An image that is no image (`detail` says why): refused, and the arm's
    /// receipt abandoned.
    fn invalid_image(detail: impl std::fmt::Display) -> Self {
        Self {
            error: BridgeEventsError::UnsupportedPromptContent(format!(
                "invalid image input: {detail}"
            )),
            failed_trial: false,
        }
    }
}

/// Refuses content the prompt's path cannot take: an image for a model, or a
/// path, without vision (a failed trial of the arm), or an image that is no
/// image. A workflow pipeline takes text only.
fn admit_prompt_content(
    prompt: &[ContentBlock],
    input: &PromptInput,
    route: &RoutedPrompt,
) -> std::result::Result<(), Refusal> {
    let pipeline_accepts_images = route.pipeline_template.is_none();
    let capabilities = advertised_prompt_capabilities_for_model(
        route.resolved.provider_kind,
        !input.is_slash_command
            && pipeline_accepts_images
            && route
                .resolved
                .profile
                .as_ref()
                .is_some_and(|profile| profile.supports_vision),
    );
    if let Some(message) = unsupported_prompt_content(prompt, &capabilities) {
        return Err(Refusal {
            error: BridgeEventsError::UnsupportedPromptContent(message.to_string()),
            failed_trial: true,
        });
    }
    if input.has_images {
        let probe = vec![ModelInputMessage::new(
            MessageRole::User,
            model_input_blocks_from_prompt(prompt),
        )];
        validate_model_input_messages(&probe).map_err(Refusal::invalid_image)?;
    }
    Ok(())
}

// ── Phase 4: run ────────────────────────────────────────────────────

/// What came of a prompt.
enum PromptOutcome {
    /// Refused before it was launched.
    Refused(Refusal),
    /// Launched, and streamed to the editor.
    Ran(Box<RanPrompt>),
}

/// What came of a launched prompt.
struct RanPrompt {
    /// The stream's result: what the editor got, unless the post-dispatch
    /// safety check blocked the turn.
    stream: Result<StreamResult>,
    /// The dispatch task's error, and the stream's, as the learning records
    /// name them.
    task_error: Option<String>,
    stream_error: Option<String>,
    /// The dispatch task's join error, which the prompt answers with.
    join_error: Option<BridgeEventsError>,
    /// The model the prompt ran on, a failover's when one took the prompt
    /// over (gap-28ceb9), and its config key.
    model_key: String,
    resolved: ResolvedModel,
    /// When the dispatch started, for the learning records' timings.
    dispatch_started: Instant,
}

/// Runs an admitted prompt: builds its messages, shows the editor where its
/// context came from, launches its dispatch, streams the dispatch's events to
/// the editor and waits for the dispatch to end.
#[allow(clippy::too_many_arguments)]
async fn run_prompt<R, W>(
    transport: &mut StdioTransport<R, W>,
    session: &mut AcpSession,
    params: &SessionPromptParams,
    input: &PromptInput,
    route: &RoutedPrompt,
    runtime: &ProviderRuntime,
    workdir: &Path,
    roko_config: &RokoConfig,
) -> PromptOutcome
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    debug!(
        session_id = %session.session_id,
        prompt_blocks = params.prompt.len(),
        prompt_chars = input.text.chars().count(),
        include_context = params.include_context,
        model_key = %session.config_state.model,
        workdir = %workdir.display(),
        "handling ACP session prompt"
    );
    if !input.is_slash_command {
        session.push_user_turn(input.text.clone());
    }
    let messages = match build_prompt_messages(session, params, input, route, workdir).await {
        Ok(messages) => messages,
        Err(refusal) => return PromptOutcome::Refused(refusal),
    };

    let (event_sender, event_receiver) = mpsc::channel(256);
    let provenance_card =
        show_context_sources(input, route, &messages, workdir, &event_sender).await;
    let worktree_before = WorktreeChangeSnapshot::capture(workdir);
    let dispatch_started = Instant::now();
    let safety_block = pre_dispatch_block(session, input, workdir, roko_config);
    let launched = launch_dispatch(
        session,
        input,
        route,
        messages,
        provenance_card,
        runtime,
        safety_block,
        workdir,
        roko_config,
        event_sender,
    );

    let session_id = session.session_id.clone();
    let cancel_token = session.cancel_token.clone();
    let mut stream = stream_events_to_editor(
        transport,
        &session_id,
        session,
        workdir,
        event_receiver,
        &cancel_token,
    )
    .await;
    if !input.is_slash_command
        && let Ok(streamed) = &stream
        && let Some(usage) = streamed.usage.as_ref()
    {
        send_usage_update(transport, &session_id, &route.resolved, usage).await;
    }

    let ended = await_dispatch(launched, route).await;
    let stream_error = stream.as_ref().err().map(|err| err.to_string());

    if let Ok(streamed) = &stream
        && !streamed.assistant_text.is_empty()
        && let Some(block) = post_dispatch_block(
            session,
            roko_config,
            &worktree_before,
            workdir,
            &streamed.assistant_text,
        )
    {
        stream = Err(BridgeEventsError::Pipeline(anyhow::anyhow!(
            "ACP post-dispatch safety block: {block}"
        )));
    }

    PromptOutcome::Ran(Box::new(RanPrompt {
        stream,
        task_error: ended.task_error,
        stream_error,
        join_error: ended.join_error,
        model_key: ended.model_key,
        resolved: ended.resolved,
        dispatch_started,
    }))
}

/// How a dispatch task ended.
struct DispatchEnd {
    task_error: Option<String>,
    join_error: Option<BridgeEventsError>,
    /// The model that ran the prompt, and its config key.
    model_key: String,
    resolved: ResolvedModel,
}

/// Waits for the prompt's dispatch task to end, and reads how it ended.
async fn await_dispatch(launched: LaunchedDispatch, route: &RoutedPrompt) -> DispatchEnd {
    let LaunchedDispatch { task, ran_instead } = launched;
    let task_result = task.await;
    // A failover ran the prompt on another model (gap-28ceb9): the episode and
    // the efficiency row name the one that ran.
    let (model_key, resolved) = ran_instead
        .lock()
        .ok()
        .and_then(|mut ran| ran.take())
        .unwrap_or_else(|| (route.model_key.clone(), route.resolved.clone()));
    let (task_error, join_error) = match task_result {
        Ok(Ok(())) => (None, None),
        Ok(Err(e)) => {
            let error_text = e.to_string();
            if error_text.starts_with("ACP pre-dispatch safety violation:") {
                warn!(error = %error_text, "cognitive task blocked before dispatch");
            } else {
                error!(error = %error_text, "cognitive task failed");
            }
            (Some(error_text), None)
        }
        Err(join_error) => {
            let error_text = join_error.to_string();
            error!(error = %error_text, "cognitive task failed to join");
            (
                Some(error_text),
                Some(BridgeEventsError::TaskJoin(join_error)),
            )
        }
    };
    DispatchEnd {
        task_error,
        join_error,
        model_key,
        resolved,
    }
}

/// What a prompt sends, and the context it carries.
pub(super) struct PromptMessages {
    /// The messages of one agent dispatch: the system prompt, the session's
    /// history and the prompt. A slash command or a pipeline gets only the
    /// prompt's text.
    pub(super) messages: Vec<serde_json::Value>,
    /// The prompt's text with its arm's context appended, as a slash command
    /// or a workflow pipeline runs it.
    pub(super) dispatch_text: String,
    /// What the knowledge store and the playbooks hold for the prompt.
    pub(super) knowledge: DispatchKnowledge,
    /// The hash of the final prompt, which the arm's receipt records once the
    /// prompt is launched (bug-897879).
    pub(super) experiment_prompt_hash: Option<String>,
}

/// Builds what the prompt sends. A single-agent prompt gets the session's
/// system prompt with the files the prompt brings in and the knowledge for
/// it, its arm's section in place of the prompt's own, then the history and
/// the prompt. The history reaches the model as messages
/// ([`AcpSession::build_messages_array`]).
async fn build_prompt_messages(
    session: &AcpSession,
    params: &SessionPromptParams,
    input: &PromptInput,
    route: &RoutedPrompt,
    workdir: &Path,
) -> std::result::Result<PromptMessages, Refusal> {
    let knowledge = if input.is_slash_command {
        DispatchKnowledge::default()
    } else {
        query_dispatch_knowledge(workdir, &input.text).await
    };
    let dispatch_text = route.experiment.as_ref().map_or_else(
        || input.text.clone(),
        |assignment| append_context(&input.text, &render_experiment_context(assignment)),
    );
    let provider_kind = route.resolved.provider_kind;
    let (mut messages, experiment_prompt_hash) =
        if !input.is_slash_command && route.pipeline_template.is_none() {
            let file_context =
                prompt_file_context(&params.prompt, params.include_context, workdir).await;
            let mut system =
                session.build_system_prompt(workdir, session.cached_conventions.as_deref());
            system = append_context(&system, &file_context);
            system = append_context(&system, &knowledge.context_text());
            let mut prompt_hash = None;
            if let Some(assignment) = route.experiment.as_ref() {
                system = replace_experiment_section(&system, assignment);
                prompt_hash = Some(roko_core::ContentHash::of(system.as_bytes()).to_hex());
            }
            (
                session.build_messages_array(&system, &input.text),
                prompt_hash,
            )
        } else {
            // A pipeline sends only the prompt, so its arm's receipt records
            // the hash of that text (P1-ACP-2). The one user message keeps
            // the image blocks for anything downstream that reads `messages`.
            let prompt_hash = (route.pipeline_template.is_some() && route.experiment.is_some())
                .then(|| roko_core::ContentHash::of(dispatch_text.as_bytes()).to_hex());
            let message = serde_json::json!({"role": "user", "content": dispatch_text});
            (vec![message], prompt_hash)
        };
    inject_image_parts(&mut messages, &params.prompt, provider_kind);
    if input.has_images {
        model_input_messages_from_wire(&messages).map_err(Refusal::invalid_image)?;
    }
    Ok(PromptMessages {
        messages,
        dispatch_text,
        knowledge,
        experiment_prompt_hash,
    })
}

/// The files a single-agent prompt brings in: its resource blocks always,
/// and its @-mentions only when prompt-time context is on
/// (`include_context`).
async fn prompt_file_context(
    prompt: &[ContentBlock],
    include_context: bool,
    workdir: &Path,
) -> String {
    if include_context {
        return resolve_context_items(prompt, workdir).await;
    }
    let uris = extract_resource_uris(prompt);
    let mut context = embedded_resource_context(prompt);
    if !uris.is_empty() {
        context.push_str(&read_file_context(&uris, workdir));
    }
    context
}

/// Shows the editor where the prompt's context comes from, before its
/// dispatch starts: the knowledge card, and for a single-agent prompt the
/// decision-provenance card. Returns the provenance card's text, which a
/// workflow pipeline shows itself. A slash command shows neither.
async fn show_context_sources(
    input: &PromptInput,
    route: &RoutedPrompt,
    messages: &PromptMessages,
    workdir: &Path,
    event_sender: &mpsc::Sender<CognitiveEvent>,
) -> Option<String> {
    if input.is_slash_command {
        return None;
    }
    let knowledge = &messages.knowledge;
    emit_knowledge_card(knowledge, event_sender).await;
    let provenance =
        build_provenance(&knowledge.hits, &knowledge.playbooks, &input.text, workdir).await;
    if route.pipeline_template.is_none()
        && let Some(chain) = provenance.as_ref()
    {
        emit_provenance_card(chain, event_sender).await;
    }
    provenance.as_ref().map(render_provenance_card)
}

/// The pre-dispatch safety check of the prompt, against the contract of the
/// session mode's role; a missing contract fails closed. Returns the
/// violation that blocks the prompt, which its dispatch then reports in place
/// of running it. A warning is only logged.
fn pre_dispatch_block(
    session: &AcpSession,
    input: &PromptInput,
    workdir: &Path,
    roko_config: &RokoConfig,
) -> Option<SafetyViolation> {
    let mode = session.config_state.agent_mode;
    let safety = session_safety_layer(roko_config, mode);
    let violation = safety
        .pre_dispatch_check_with_context(
            &session.session_id,
            "session-prompt",
            mode.contract_role(),
            workdir,
            &DispatchSafetyContext::for_local_action(&input.text).with_network_requirement(true),
        )
        .err()?;
    match violation.severity {
        ViolationSeverity::Block => {
            error!(
                session_id = %session.session_id,
                violation = ?violation.violation_type,
                message = %violation.message,
                "ACP pre-dispatch safety check BLOCKED dispatch"
            );
            Some(violation)
        }
        ViolationSeverity::Warn => {
            warn!(
                session_id = %session.session_id,
                violation = ?violation.violation_type,
                message = %violation.message,
                "ACP pre-dispatch safety warning"
            );
            None
        }
    }
}

/// The post-dispatch safety check of a turn that answered: its text and the
/// files it changed since `before`, against the contract of the session
/// mode's role. Every violation is logged; the blocking ones, joined, are
/// returned.
fn post_dispatch_block(
    session: &AcpSession,
    roko_config: &RokoConfig,
    before: &WorktreeChangeSnapshot,
    workdir: &Path,
    assistant_text: &str,
) -> Option<String> {
    let changed_files = before.changed_files(workdir);
    let mode = session.config_state.agent_mode;
    let violations = session_safety_layer(roko_config, mode).post_dispatch_check(
        &session.session_id,
        "session-prompt",
        mode.contract_role(),
        assistant_text,
        &changed_files,
    );
    for v in &violations {
        warn!(
            session_id = %session.session_id,
            violation = ?v.violation_type,
            message = %v.message,
            "ACP post-dispatch safety violation"
        );
    }
    let block_messages = violations
        .iter()
        .filter(|violation| violation.severity == ViolationSeverity::Block)
        .map(|violation| format!("{}: {}", violation.violation_type, violation.message))
        .collect::<Vec<_>>();
    (!block_messages.is_empty()).then(|| block_messages.join("; "))
}

/// Tells the editor how much of the planned model's context window the turn
/// used and what it cost, from the usage the provider reported.
async fn send_usage_update<R, W>(
    transport: &mut StdioTransport<R, W>,
    session_id: &str,
    resolved: &ResolvedModel,
    usage: &UsageInfo,
) where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let size = resolved
        .profile
        .as_ref()
        .map(|profile| profile.context_window)
        .unwrap_or_else(|| ModelProfile::default().context_window);
    let update = SessionUpdate::UsageUpdate {
        used: usage.total_tokens,
        size,
        cost: calculate_cost_for_model_slug(
            &resolved.slug,
            usage.input_tokens,
            usage.output_tokens,
            usage.cached_read_tokens.unwrap_or(0),
        )
        .map(|amount| CostInfo {
            amount,
            currency: "USD".to_string(),
        }),
    };
    if let Err(error) = send_session_update(transport, session_id, update).await {
        warn!(
            session_id,
            error = %error,
            "failed to send ACP usage update"
        );
    }
}

// ── Phase 5: settle ─────────────────────────────────────────────────

/// Records what came of the prompt and answers it.
///
/// A refused prompt settles its arm's receipt, as a failed trial or
/// abandoned ([`Refusal`]). A prompt that ran, unless it was a slash command,
/// writes its learning records first ([`record_prompt_learning`]). Then the
/// session takes its title from its first prompt, and its history takes the
/// turn's answer, or gives the prompt back when nothing answered, so no user
/// turn is left without one.
async fn settle_prompt<R, W>(
    transport: &mut StdioTransport<R, W>,
    session: &mut AcpSession,
    input: &PromptInput,
    route: RoutedPrompt,
    outcome: PromptOutcome,
    workdir: &Path,
    roko_config: &RokoConfig,
) -> Result<SessionPromptResult>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let ran = match outcome {
        PromptOutcome::Refused(refusal) => {
            settle_refused_receipt(route, refusal.failed_trial);
            return Err(refusal.error);
        }
        PromptOutcome::Ran(ran) => *ran,
    };
    if !input.is_slash_command {
        record_prompt_learning(transport, session, input, route, &ran, workdir, roko_config).await;
    }
    if let Some(join_error) = ran.join_error {
        return Err(join_error);
    }

    if session.session_name.is_none() && !input.is_slash_command {
        let title = truncate_to_title(&input.text, 60);
        session.session_name = Some(title.clone());
        let title_update = SessionUpdate::SessionInfoUpdate {
            title: Some(title),
            _meta: None,
        };
        if let Err(error) = send_session_update(transport, &session.session_id, title_update).await
        {
            warn!(
                session_id = %session.session_id,
                error = %error,
                "failed to send ACP session title update"
            );
        }
    }

    match &ran.stream {
        Ok(streamed) if !input.is_slash_command && !streamed.assistant_text.is_empty() => {
            session.push_assistant_turn(truncate_assistant_history(&streamed.assistant_text));
        }
        _ if !input.is_slash_command => {
            session.conversation_history.pop();
        }
        _ => {}
    }

    ran.stream.map(|streamed| streamed.prompt_result)
}

/// Settles the receipt of a refused prompt's arm: a failed trial, or
/// abandoned when the refusal says nothing about the arm.
fn settle_refused_receipt(route: RoutedPrompt, failed_trial: bool) {
    let RoutedPrompt {
        experiment_path,
        experiment,
        receipt,
        ..
    } = route;
    if !failed_trial {
        // Dropped open, the receipt settles as abandoned.
        drop(receipt);
        return;
    }
    if let Some(assignment) = experiment.as_ref()
        && let Err(error) = record_acp_experiment_outcome(&experiment_path, assignment, false)
    {
        warn!(
            experiment_id = %assignment.experiment_id,
            variant_id = %assignment.variant_id,
            error = %error,
            "failed to persist rejected ACP experiment outcome"
        );
    }
    receipt.settled();
}

/// Writes a prompt's learning records before the prompt returns
/// (bug-0e081d): its episode, its efficiency row, the session's spend (with
/// a budget update for the editor when the session has a budget), and its
/// arm's receipt.
///
/// A launched prompt's receipt settles with what its outcome says about the
/// prompt: a provider failure says nothing, and abandons it, as in Graph
/// dispatch (bug-7e8dae). One that never reached a model is still `Prepared`,
/// and settles as abandoned either way.
async fn record_prompt_learning<R, W>(
    transport: &mut StdioTransport<R, W>,
    session: &mut AcpSession,
    input: &PromptInput,
    route: RoutedPrompt,
    ran: &RanPrompt,
    workdir: &Path,
    roko_config: &RokoConfig,
) where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let streamed = ran.stream.as_ref().ok();
    let task_error = ran.task_error.as_deref();
    let stream_error = ran.stream_error.as_deref();
    // No dispatch path reports a measured cost here, so the records use the
    // pricing-table estimate.
    let cost_override: Option<f64> = None;
    append_acp_episode(
        roko_config,
        workdir,
        session,
        &ran.model_key,
        &input.text,
        &route.workflow_config,
        route.pipeline_template.is_some(),
        ran.dispatch_started,
        streamed,
        task_error,
        stream_error,
        cost_override,
        route.cascade_selection.as_ref(),
    )
    .await;

    let efficiency_event = acp_efficiency_event(
        &session.session_id,
        &ran.resolved,
        ran.dispatch_started,
        streamed,
        acp_dispatch_succeeded(streamed, task_error, stream_error),
        cost_override,
    );
    session.record_efficiency_cost(efficiency_event.cost_usd);
    let budget_status = session.budget_status();
    if budget_status.cost_budget_usd.is_some()
        && let Err(error) = send_session_update(
            transport,
            &session.session_id,
            roko_meta_update("budget", &budget_status),
        )
        .await
    {
        warn!(
            session_id = %session.session_id,
            error = %error,
            "failed to send ACP budget status update"
        );
    }
    emit_acp_efficiency_event(workdir, efficiency_event).await;

    let learning = acp_learning_success(streamed, task_error, stream_error);
    if let Some(assignment) = route.experiment.as_ref()
        && let Err(error) = settle_acp_experiment(&route.experiment_path, assignment, learning)
    {
        warn!(
            experiment_id = %assignment.experiment_id,
            variant_id = %assignment.variant_id,
            error = %error,
            "failed to persist ACP experiment outcome"
        );
    }
    route.receipt.settled();
}
