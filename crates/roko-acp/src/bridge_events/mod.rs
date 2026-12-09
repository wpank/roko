//! Cognitive event to session/update streaming.
//!
//! Bridges Roko's provider system (via `roko-agent`) to ACP
//! `session/update` notifications.
//! A session with a workflow template runs its prompts through
//! [`crate::runner::run_workflow_pipeline`]; other prompts dispatch to one agent.

pub mod context;
pub mod cost;
pub mod dispatch;
pub mod experiments;
mod failover;
mod helpers;
pub mod permissions;
pub mod protocol;
pub mod provenance;
pub mod slash_commands;
pub mod tools;

#[cfg(test)]
mod tests;

// ── Re-exports (preserve public API) ────────────────────────────────

pub(crate) use context::resolve_context_items;
pub(crate) use context::{
    embedded_resource_context, extract_prompt_text, extract_resource_uris, inject_image_parts,
    model_input_blocks_from_prompt, model_input_messages_from_wire, read_file_context,
};
pub use cost::calculate_cost_for_model_slug;
pub(crate) use cost::{
    acp_contract_role_for_mode, acp_dispatch_succeeded, acp_efficiency_event, acp_learning_success,
    acp_routing_context, append_acp_episode, derive_acp_tool_capabilities,
    emit_acp_efficiency_event, truncate_assistant_history, truncate_to_title,
};
pub(crate) use dispatch::{run_anthropic_cognitive_task, run_openai_compat_cognitive_task};
pub(crate) use experiments::{
    AcpCascadeRequest, OpenExperimentReceipt, applicable_acp_experiment, assign_acp_experiment,
    cascade_router_model_slugs, cascade_select_model, mark_acp_experiment_dispatched,
    record_acp_experiment_outcome, record_cascade_observation, render_experiment_context,
    replace_experiment_section, resolve_acp_dispatch_model, settle_acp_experiment,
};
pub(crate) use helpers::{
    append_assistant_text, dispatch_failure_update, emit_dispatch_failure, map_event_to_update,
    roko_meta_update, send_cognitive_event, send_session_update,
};
pub use permissions::request_permission;
pub(crate) use permissions::request_permission_for_event;
pub use protocol::{
    BridgeEventsError, CognitiveEvent, PermissionReplyChannel, PermissionRequestPayload, Result,
    StreamResult,
};
pub(crate) use provenance::{
    build_provenance, emit_knowledge_card, emit_provenance_card, render_provenance_card,
};
pub(crate) use slash_commands::run_slash_command;
pub(crate) use tools::write_session_mcp_config;

// ── Imports for this module ─────────────────────────────────────────

use std::{path::Path, sync::Arc, time::Instant};

use roko_agent::safety::{DispatchSafetyContext, SafetyLayer, ViolationSeverity};
use roko_core::agent::{ProviderKind, resolve_model};
use roko_core::config::schema::{ModelProfile, RokoConfig};
use roko_core::foundation::{MessageRole, ModelInputMessage, validate_model_input_messages};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::mpsc,
};
use tracing::{debug, error, info, warn};

use crate::event_forward::AcpEventForwarder;
use crate::knowledge::{DispatchKnowledge, append_context, query_dispatch_knowledge};
use crate::{
    session::{AcpSession, CancelToken},
    transport::{StdioTransport, TransportResult},
    types::{
        ContentBlock, CostInfo, JsonRpcMessage, SessionCancelParams, SessionPromptParams,
        SessionPromptResult, SessionUpdate, StopReason, advertised_prompt_capabilities_for_model,
        unsupported_prompt_content,
    },
};

/// Knowledge-card + context helper module alias (used by slash_commands).
pub(crate) mod knowledge_helpers {
    pub(crate) use super::provenance::emit_knowledge_card;
    pub(crate) use crate::knowledge::query_dispatch_knowledge;
}

// ── Core entry points ───────────────────────────────────────────────

/// The safety layer for a prompt's pre- and post-dispatch checks: the configured
/// policies plus the contract of the session mode's role. Missing contracts fall
/// closed.
fn session_safety_layer(roko_config: &RokoConfig, mode: &str) -> SafetyLayer {
    SafetyLayer::from_config(roko_config).with_role(acp_contract_role_for_mode(mode))
}

/// Maps cognitive events to ACP `session/update` notifications and streams them to the editor.
/// Returns both the prompt result and the accumulated assistant response text.
pub async fn stream_events_to_editor<R, W>(
    transport: &mut StdioTransport<R, W>,
    session_id: &str,
    session: &mut AcpSession,
    workdir: &Path,
    mut events: mpsc::Receiver<CognitiveEvent>,
    cancel_token: &CancelToken,
) -> Result<StreamResult>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut assistant_text = String::new();
    let event_forwarder = AcpEventForwarder::from_env(session_id);

    loop {
        enum StreamAction {
            Cancelled,
            Event(Option<CognitiveEvent>),
            Inbound(TransportResult<Option<JsonRpcMessage>>),
        }

        // Under the server's request loop, that loop reads stdin and routes the
        // client's cancels and responses here; reading it too would race it.
        let read_inbound = !session.inbound_routed;
        let action = tokio::select! {
            biased;
            _ = cancel_token.cancelled() => StreamAction::Cancelled,
            maybe_event = events.recv() => StreamAction::Event(maybe_event),
            inbound = transport.read_message(), if read_inbound => StreamAction::Inbound(inbound),
        };

        match action {
            StreamAction::Cancelled => {
                debug!(session_id, "ACP prompt cancelled while streaming events");
                return Ok(StreamResult {
                    prompt_result: SessionPromptResult {
                        stop_reason: StopReason::Cancelled,
                    },
                    assistant_text,
                    usage: None,
                });
            }
            StreamAction::Event(maybe_event) => {
                let Some(event) = maybe_event else {
                    warn!(
                        session_id,
                        "ACP event stream closed without an explicit completion event"
                    );
                    let stop_reason = if cancel_token.is_cancelled() {
                        StopReason::Cancelled
                    } else {
                        StopReason::EndTurn
                    };
                    return Ok(StreamResult {
                        prompt_result: SessionPromptResult { stop_reason },
                        assistant_text,
                        usage: None,
                    });
                };

                if let Some(forwarder) = event_forwarder.as_ref() {
                    forwarder.forward(&event);
                }

                match event {
                    CognitiveEvent::Complete { stop_reason, usage } => {
                        return Ok(StreamResult {
                            prompt_result: SessionPromptResult { stop_reason },
                            assistant_text,
                            usage,
                        });
                    }
                    CognitiveEvent::Failure { message } => {
                        let update = dispatch_failure_update(message);
                        send_session_update(transport, session_id, update).await?;
                        return Ok(StreamResult {
                            prompt_result: SessionPromptResult {
                                stop_reason: StopReason::EndTurn,
                            },
                            assistant_text,
                            usage: None,
                        });
                    }
                    CognitiveEvent::MaxTokens => {
                        return Ok(StreamResult {
                            prompt_result: SessionPromptResult {
                                stop_reason: StopReason::MaxTokens,
                            },
                            assistant_text,
                            usage: None,
                        });
                    }
                    CognitiveEvent::PermissionRequest { payload, reply } => {
                        // Delivers the decision on `reply` itself.
                        request_permission_for_event(
                            transport,
                            session,
                            workdir,
                            &payload,
                            &reply,
                            cancel_token,
                        )
                        .await;
                    }
                    CognitiveEvent::TokenChunk(ref text) => {
                        if append_assistant_text(&mut assistant_text, text) {
                            warn!(
                                session_id,
                                "assistant text reached its cap; the rest is only streamed"
                            );
                        }
                        if let Some(update) = map_event_to_update(event) {
                            send_session_update(transport, session_id, update).await?;
                        }
                    }
                    other => {
                        if let Some(update) = map_event_to_update(other) {
                            send_session_update(transport, session_id, update).await?;
                        }
                    }
                }
            }
            StreamAction::Inbound(inbound) => match inbound? {
                Some(JsonRpcMessage::Notification(notification))
                    if notification.method == "session/cancel" =>
                {
                    match serde_json::from_value::<SessionCancelParams>(
                        notification.params.unwrap_or(serde_json::Value::Null),
                    ) {
                        Ok(params) if params.session_id == session_id => {
                            cancel_token.cancel();
                        }
                        Ok(_) => {}
                        Err(error) => {
                            warn!(
                                session_id,
                                error = %error,
                                "received malformed session/cancel while prompt was active"
                            );
                        }
                    }
                }
                Some(JsonRpcMessage::Notification(notification)) => {
                    warn!(
                        session_id,
                        method = %notification.method,
                        "ignoring unsupported notification while prompt was active"
                    );
                }
                Some(JsonRpcMessage::Response(response)) => {
                    transport.handle_incoming_response(response);
                }
                Some(JsonRpcMessage::Request(request)) => {
                    // The server answers it after the prompt, in arrival order.
                    debug!(
                        session_id,
                        method = %request.method,
                        "deferring inbound request until the prompt finishes"
                    );
                    session.deferred_requests.push(request);
                }
                None => {
                    warn!(
                        session_id,
                        "ACP client disconnected while prompt was active"
                    );
                    return Ok(StreamResult {
                        prompt_result: SessionPromptResult {
                            stop_reason: StopReason::Cancelled,
                        },
                        assistant_text,
                        usage: None,
                    });
                }
            },
        }
    }
}

// ── Session prompt entry point ───────────────────────────────────────

/// Handles a `session/prompt` request by running the cognitive task and streaming updates.
///
/// The prompt's learning records (its episode, experiment receipt, efficiency
/// row and router observation) are written before this returns, so a caller
/// may drop the workspace at once (bug-0e081d). Only the model-backed work the
/// prompt starts stays detached: the episode's distillation and, when
/// `learning.dreams.trigger_on_acp_episodes` is on, a dream.
pub async fn handle_session_prompt<R, W>(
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
    session.ensure_provider_runtime(workdir, roko_config);
    if !session.try_begin_prompt() {
        return Err(BridgeEventsError::SessionBusy(session.session_id.clone()));
    }
    run_begun_prompt(transport, session, params, workdir, roko_config).await
}

/// Runs a prompt for a session that has already begun it
/// ([`AcpSession::try_begin_prompt`]), then marks the session idle.
pub(crate) async fn run_begun_prompt<R, W>(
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
    let outcome =
        handle_session_prompt_inner(transport, session, params, workdir, roko_config).await;
    session.finish_prompt();
    outcome
}

async fn handle_session_prompt_inner<R, W>(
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
    let prompt_text = extract_prompt_text(&params.prompt);
    let prompt_has_images = params
        .prompt
        .iter()
        .any(|block| matches!(block, ContentBlock::Image { .. }));
    let model_key = session.config_state.model.clone();
    let is_slash_command = prompt_text.trim_start().starts_with('/');
    if !is_slash_command && session.cost_budget_exceeded() {
        return Err(BridgeEventsError::BudgetExceeded {
            cost_budget_usd: session.cost_budget_usd.unwrap_or_default(),
            accumulated_cost_usd: session.accumulated_cost_usd,
        });
    }
    let provider_health = session.provider_health_registry.as_ref().ok_or_else(|| {
        BridgeEventsError::Pipeline(anyhow::anyhow!(
            "provider health registry not initialized before prompt"
        ))
    })?;
    let provider_health = Arc::clone(provider_health);
    let provider_rate_limiter = session.provider_rate_limiter.as_ref().ok_or_else(|| {
        BridgeEventsError::Pipeline(anyhow::anyhow!(
            "provider rate limiter not initialized before prompt"
        ))
    })?;
    let provider_rate_limiter = Arc::clone(provider_rate_limiter);
    let experiment_path = workdir.join(".roko").join("learn").join("experiments.json");
    let experiment_assignment = if is_slash_command {
        None
    } else {
        // assign_acp_experiment acquires a std::sync::Mutex and reads from disk,
        // so run it on a blocking thread to avoid stalling the tokio runtime.
        let path = experiment_path.clone();
        let mode = session.config_state.agent_mode.clone();
        let sid = session.session_id.clone();
        tokio::task::spawn_blocking(move || assign_acp_experiment(&path, &mode, &sid))
            .await
            .unwrap_or_else(|error| {
                warn!(
                    error = %error,
                    "ACP experiment assignment task failed; continuing without one"
                );
                None
            })
    };
    let (experiment_assignment, experiment_model_key) = applicable_acp_experiment(
        roko_config,
        &experiment_path,
        &model_key,
        session.config_state.model_selection_explicit,
        experiment_assignment,
    );
    // Until the prompt's outcome is recorded, any return abandons the
    // assignment's receipt (bug-897879).
    let experiment_receipt =
        OpenExperimentReceipt::new(&experiment_path, experiment_assignment.as_ref());
    let routing_model_key = experiment_model_key
        .clone()
        .unwrap_or_else(|| model_key.clone());
    let requested_resolved = resolve_model(roko_config, &routing_model_key);

    // Capture workflow config before model selection: cascade routing owns only
    // direct single-agent prompts. Slash commands and workflow pipelines retain
    // their explicitly selected/configured model behavior.
    let workflow_config = session.config_state.workflow.clone();
    let pipeline_template = if workflow_config == "auto" {
        Some(crate::pipeline::WorkflowTemplate::auto_select(&prompt_text))
    } else {
        crate::pipeline::WorkflowTemplate::from_config(&workflow_config)
    };

    let cascade_candidate = if !is_slash_command
        && pipeline_template.is_none()
        && !prompt_has_images
        && !session.config_state.model_selection_explicit
        && experiment_model_key.is_none()
    {
        cascade_select_model(AcpCascadeRequest {
            workdir,
            roko_config,
            mode: &session.config_state.agent_mode,
            prompt: &prompt_text,
            effort: &session.config_state.effort,
            resolved_slug: &requested_resolved.slug,
            model_selection_explicit: session.config_state.model_selection_explicit,
            provider_health: &provider_health,
            rate_limiter: &provider_rate_limiter,
        })
    } else {
        None
    };
    let (resolved, model_key_for_dispatch, cascade_selection) =
        resolve_acp_dispatch_model(roko_config, &routing_model_key, cascade_candidate);

    if let Some(assignment) = experiment_assignment.as_ref() {
        info!(
            experiment_id = %assignment.experiment_id,
            variant_id = %assignment.variant_id,
            section = %assignment.section_name,
            model_override = ?experiment_model_key,
            "assigned ACP experiment variant"
        );
    }

    // The workflow pipeline takes text only.
    let pipeline_accepts_images = pipeline_template.is_none();
    let prompt_capabilities = advertised_prompt_capabilities_for_model(
        resolved.provider_kind,
        !is_slash_command
            && pipeline_accepts_images
            && resolved
                .profile
                .as_ref()
                .is_some_and(|profile| profile.supports_vision),
    );
    if let Some(message) = unsupported_prompt_content(&params.prompt, &prompt_capabilities) {
        if let Some(assignment) = experiment_assignment.as_ref()
            && let Err(error) = record_acp_experiment_outcome(&experiment_path, assignment, false)
        {
            warn!(
                experiment_id = %assignment.experiment_id,
                variant_id = %assignment.variant_id,
                error = %error,
                "failed to persist rejected ACP experiment outcome"
            );
        }
        experiment_receipt.settled();
        return Err(BridgeEventsError::UnsupportedPromptContent(
            message.to_string(),
        ));
    }

    if prompt_has_images {
        let probe = vec![ModelInputMessage::new(
            MessageRole::User,
            model_input_blocks_from_prompt(&params.prompt),
        )];
        validate_model_input_messages(&probe).map_err(|error| {
            BridgeEventsError::UnsupportedPromptContent(format!("invalid image input: {error}"))
        })?;
    }

    if let Some(selection) = cascade_selection.as_ref() {
        if model_key_for_dispatch == requested_resolved.model_key {
            debug!(
                requested_model = %model_key,
                selected_model = %model_key_for_dispatch,
                stage = %selection.stage,
                "cascade router retained requested model for ACP dispatch"
            );
        } else {
            info!(
                requested_model = %model_key,
                selected_model = %model_key_for_dispatch,
                stage = %selection.stage,
                reason = "adaptive cascade selection",
                "cascade router overriding model for ACP dispatch"
            );
        }
    }

    let resolved_for_logging = resolved.clone();

    debug!(
        session_id = %session.session_id,
        prompt_blocks = params.prompt.len(),
        prompt_chars = prompt_text.chars().count(),
        include_context = params.include_context,
        model_key = %model_key,
        workdir = %workdir.display(),
        "handling ACP session prompt"
    );

    if !is_slash_command {
        session.push_user_turn(prompt_text.clone());
    }

    // Permission is requested per-tool-call by the agent, not preemptively.

    let should_resolve_context = !is_slash_command && pipeline_template.is_none();

    let knowledge = if is_slash_command {
        DispatchKnowledge::default()
    } else {
        query_dispatch_knowledge(workdir, &prompt_text).await
    };
    let knowledge_context = knowledge.context_text();

    // Resolve context only for the single-agent path.
    // Resource blocks always resolve; @-mentions are only resolved when
    // prompt-time context is enabled.
    let file_context = if should_resolve_context {
        if params.include_context {
            resolve_context_items(&params.prompt, workdir).await
        } else {
            let uris = extract_resource_uris(&params.prompt);
            let mut context = embedded_resource_context(&params.prompt);
            if !uris.is_empty() {
                context.push_str(&read_file_context(&uris, workdir));
            }
            context
        }
    } else {
        String::new()
    };

    // Get system prompt and history context for the single-agent path.
    let system_prompt = if should_resolve_context {
        session.build_system_prompt(workdir, &[], session.cached_conventions.as_deref())
    } else {
        String::new()
    };
    let _history_context = if should_resolve_context {
        session.build_history_context_for_cli()
    } else {
        String::new()
    };
    // The hash of the final prompt, which the assignment's receipt records
    // when the prompt is launched (bug-897879).
    let mut experiment_prompt_hash = None;
    let messages = if should_resolve_context {
        // Build combined system prompt with resolved context.
        let mut full_system = system_prompt.clone();
        full_system = append_context(&full_system, &file_context);
        full_system = append_context(&full_system, &knowledge_context);
        if let Some(assignment) = experiment_assignment.as_ref() {
            full_system = replace_experiment_section(&full_system, assignment);
            experiment_prompt_hash =
                Some(roko_core::ContentHash::of(full_system.as_bytes()).to_hex());
        }
        let mut msgs = session.build_messages_array(&full_system, &prompt_text);
        // If the prompt contains Image blocks, replace the last user message's
        // content with a multi-part content array in the appropriate format.
        inject_image_parts(&mut msgs, &params.prompt, resolved.provider_kind);
        msgs
    } else {
        // Pipeline path: build a minimal user-message array so that image blocks
        // are preserved for any downstream consumer that inspects `messages`.
        let dispatch_prompt = experiment_assignment.as_ref().map_or_else(
            || prompt_text.clone(),
            |assignment| append_context(&prompt_text, &render_experiment_context(assignment)),
        );
        let mut msgs = vec![serde_json::json!({"role": "user", "content": dispatch_prompt})];
        inject_image_parts(&mut msgs, &params.prompt, resolved.provider_kind);
        msgs
    };
    if prompt_has_images {
        model_input_messages_from_wire(&messages).map_err(|error| {
            BridgeEventsError::UnsupportedPromptContent(format!("invalid image input: {error}"))
        })?;
    }

    let (event_sender, event_receiver) = mpsc::channel(256);
    if !is_slash_command {
        emit_knowledge_card(&knowledge, &event_sender).await;
    }
    let provenance = if is_slash_command {
        None
    } else {
        build_provenance(&knowledge.hits, &knowledge.playbooks, &prompt_text, workdir).await
    };
    let provenance_card = provenance.as_ref().map(render_provenance_card);
    if !is_slash_command
        && pipeline_template.is_none()
        && let Some(chain) = provenance.as_ref()
    {
        emit_provenance_card(chain, &event_sender).await;
    }
    let stream_cancel_token = session.cancel_token.clone();
    let cancel_token = stream_cancel_token.clone();
    let stream_session_id = session.session_id.clone();
    let session_id = stream_session_id.clone();
    let worktree_before = crate::runner::WorktreeChangeSnapshot::capture(workdir);
    let workdir = workdir.to_path_buf();
    let workdir_for_logging = workdir.clone();
    let roko_config = roko_config.clone();
    let roko_config_for_logging = roko_config.clone();
    let prompt_text_for_logging = prompt_text.clone();
    let prompt_text_for_dispatch = experiment_assignment.as_ref().map_or_else(
        || prompt_text.clone(),
        |assignment| append_context(&prompt_text, &render_experiment_context(assignment)),
    );
    // P1-ACP-2: For the pipeline/workflow path, the receipt records the hash
    // of the combined prompt text. The single-agent path takes it inside the
    // `should_resolve_context` branch above (where it also has the full
    // system prompt available for section replacement). The pipeline path
    // only has the user prompt, so the hash covers what it actually sends to
    // the engine.
    if pipeline_template.is_some() && experiment_assignment.is_some() {
        experiment_prompt_hash =
            Some(roko_core::ContentHash::of(prompt_text_for_dispatch.as_bytes()).to_hex());
    }
    // The Prepared -> Dispatched transition waits for the launch itself, past
    // the safety check and the provider failover, so that a prompt that never
    // reaches a model is abandoned, not counted as a failed trial
    // (bug-897879).
    let experiment_launch = experiment_assignment.clone().zip(experiment_prompt_hash);
    let receipt_path = experiment_path.clone();
    // The actual dispatched config key must drive provider construction,
    // episode/cost attribution, and the router observation arm.
    let model_key_for_logging = model_key_for_dispatch.clone();
    let cascade_selection_for_logging = cascade_selection.clone();
    let dispatch_started = Instant::now();
    let is_pipeline_dispatch = pipeline_template.is_some();

    let clippy_enabled = session.config_state.clippy_enabled;
    let tests_enabled = session.config_state.tests_enabled;
    let max_iterations = session.config_state.max_iterations;
    let review_strictness = session.config_state.review_strictness.clone();
    let session_mcp_servers = session.mcp_servers.clone();
    let session_mcp_config_path = session.mcp_config_path.clone();
    let session_tools_enabled = session.tools_enabled;
    let session_agent_role = acp_contract_role_for_mode(&session.config_state.agent_mode);
    let session_tool_capabilities = derive_acp_tool_capabilities(
        &session.config_state.agent_mode,
        &session.client_capabilities,
        !session_mcp_servers.is_empty(),
        &session.always_allowed,
    );
    // Effort level from the IDE dropdown (low/medium/high/max). Passed to
    // config_with_session_effort() at dispatch time so the provider backend
    // sees it as `agent.default_effort`. See that function's doc comment for
    // the full effort dispatch flow.
    let session_effort = session.config_state.effort.clone();

    let shared_run = session.shared_run.clone();
    // SP-1: build a restrictive layer per dispatch; missing contracts fall closed.
    let pre_dispatch_violation = {
        let safety = session_safety_layer(&roko_config, &session.config_state.agent_mode);
        match safety.pre_dispatch_check_with_context(
            &session.session_id,
            "session-prompt",
            &session_agent_role,
            &workdir,
            &DispatchSafetyContext::for_local_action(&prompt_text).with_network_requirement(true),
        ) {
            Ok(()) => None,
            Err(violation) => match violation.severity {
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
            },
        }
    };

    let prompt_text_for_title = prompt_text.clone();
    // An explicit model selection or an experiment's model pins the prompt to
    // its model, which never fails over (gap-28ceb9).
    let dispatch_pinned =
        session.config_state.model_selection_explicit || experiment_model_key.is_some();
    // The model a failover ran the prompt on instead of the planned one.
    let failover_model: Arc<std::sync::Mutex<Option<(String, roko_core::agent::ResolvedModel)>>> =
        Arc::default();
    let failover_model_for_task = Arc::clone(&failover_model);

    let cognitive_task = tokio::spawn(async move {
        // The prompt is launched: the assignment's receipt is dispatched.
        let mark_launched = || {
            if let Some((assignment, prompt_hash)) = &experiment_launch {
                mark_acp_experiment_dispatched(&receipt_path, assignment, prompt_hash);
            }
        };
        if let Some(violation) = pre_dispatch_violation {
            let message = violation.message;
            let _ = event_sender
                .send(CognitiveEvent::TokenChunk(format!(
                    "Safety check blocked this action: {}",
                    message
                )))
                .await;
            let _ = event_sender
                .send(CognitiveEvent::Complete {
                    stop_reason: StopReason::EndTurn,
                    usage: None,
                })
                .await;
            return Err(anyhow::anyhow!("ACP pre-dispatch safety violation: {}", message).into());
        }

        if is_slash_command {
            return run_slash_command(
                &session_id,
                prompt_text_for_dispatch.trim(),
                &workdir,
                model_key_for_dispatch.clone(),
                cancel_token,
                event_sender,
                shared_run,
            )
            .await;
        }

        // A workflow template runs the ACP pipeline (gap-38a529: the graph
        // controller it once fell back to was never driven).
        if let Some(template) = pipeline_template {
            let pipeline_run = shared_run.clone();
            mark_launched();
            let result = crate::runner::run_workflow_pipeline(
                &session_id,
                &prompt_text_for_dispatch,
                knowledge_context.clone(),
                provenance_card.clone(),
                &workdir,
                crate::runner::PipelineConfig {
                    template,
                    max_iterations,
                    clippy_enabled,
                    tests_enabled,
                    review_strictness,
                    model_slug: resolved.slug.clone(),
                    mcp_config: write_session_mcp_config(&session_mcp_servers, &workdir),
                    sandbox_level: roko_config.runner.sandbox_level,
                },
                cancel_token,
                event_sender,
                pipeline_run.clone(),
            )
            .await;

            result?;

            let final_phase = pipeline_run
                .lock()
                .await
                .as_ref()
                .map(|run| run.pipeline.phase.clone());

            return match final_phase {
                Some(crate::pipeline::PipelinePhase::Complete) => Ok(()),
                Some(crate::pipeline::PipelinePhase::Halted { reason }) => {
                    Err(anyhow::anyhow!("workflow pipeline halted: {reason}").into())
                }
                Some(crate::pipeline::PipelinePhase::Cancelled) => {
                    Err(anyhow::anyhow!("workflow pipeline cancelled").into())
                }
                Some(phase) => Err(anyhow::anyhow!(
                    "workflow pipeline ended in unexpected phase: {phase:?}"
                )
                .into()),
                None => Err(anyhow::anyhow!(
                    "workflow pipeline completed without shared run state"
                )
                .into()),
            };
        }

        // Default: single-agent dispatch (workflow = "none"). The planned
        // model is a preference (gap-28ceb9): a provider that cannot take the
        // prompt is passed over, and one out of usage hands it to the next
        // usable model in the same turn.
        let mut model_failover = roko_learn::provider_failover::Failover::new(
            Arc::new(failover::failover_config(&roko_config)),
            dispatch_pinned,
            session_tools_enabled,
        );
        let mut candidate = match model_failover.start(&provider_health, &model_key_for_dispatch) {
            Ok(candidate) => candidate,
            Err(why) => {
                let why = failover::no_usable_provider_reason(&why, &model_failover);
                emit_dispatch_failure(&event_sender, format!("Error: {why}")).await;
                return Err(anyhow::anyhow!("no usable provider for the prompt: {why}").into());
            }
        };
        mark_launched();
        loop {
            let config = candidate.config.as_deref().unwrap_or(&roko_config);
            let resolved = resolve_model(config, &candidate.model_key);
            info!(
                requested_model = %model_key,
                model_key = %candidate.model_key,
                slug = %resolved.slug,
                provider_kind = ?resolved.provider_kind,
                "resolved model for ACP prompt"
            );
            let (attempt_sender, attempt_events) = mpsc::channel(256);
            let attempt = async {
                match resolved.provider_kind {
                    // AnthropicApi uses the dedicated Anthropic model caller
                    // path. The provider must be present in explicit
                    // RokoConfig; ACP does not synthesize providers from
                    // ANTHROPIC_API_KEY.
                    ProviderKind::AnthropicApi => {
                        run_anthropic_cognitive_task(
                            &session_id,
                            &messages,
                            &candidate.model_key,
                            &resolved.slug,
                            config,
                            Arc::clone(&provider_health),
                            Arc::clone(&provider_rate_limiter),
                            &workdir,
                            &session_mcp_servers,
                            &session_effort,
                            session_tools_enabled,
                            session_tool_capabilities,
                            &session_agent_role,
                            cancel_token.clone(),
                            attempt_sender,
                        )
                        .await
                    }
                    // All other providers (ClaudeCli, OpenAiCompat, etc.) go
                    // through ModelCallService which handles each provider
                    // kind natively.
                    _ => {
                        run_openai_compat_cognitive_task(
                            &session_id,
                            &messages,
                            &candidate.model_key,
                            config,
                            Arc::clone(&provider_health),
                            Arc::clone(&provider_rate_limiter),
                            &workdir,
                            &session_mcp_servers,
                            session_mcp_config_path.as_deref(),
                            &session_effort,
                            session_tools_enabled,
                            session_tool_capabilities,
                            &session_agent_role,
                            cancel_token.clone(),
                            attempt_sender,
                        )
                        .await
                    }
                }
            };
            let (result, withheld) = tokio::join!(
                attempt,
                failover::forward_attempt_events(attempt_events, &event_sender)
            );
            let Some(failure) = withheld else {
                if !model_failover.refusals().is_empty()
                    && let Ok(mut ran) = failover_model_for_task.lock()
                {
                    *ran = Some((candidate.model_key.clone(), resolved.clone()));
                }
                return result;
            };
            match model_failover.after_refusal(&provider_health, &candidate, &failure) {
                Ok(Some(next)) => candidate = next,
                Ok(None) => {
                    send_cognitive_event(
                        &event_sender,
                        CognitiveEvent::Failure { message: failure },
                    )
                    .await;
                    return result;
                }
                Err(why) => {
                    send_cognitive_event(
                        &event_sender,
                        CognitiveEvent::Failure {
                            message: format!("{failure}\n\n{why}"),
                        },
                    )
                    .await;
                    return result;
                }
            }
        }
    });

    let mut stream_result = stream_events_to_editor(
        transport,
        &stream_session_id,
        session,
        &workdir_for_logging,
        event_receiver,
        &stream_cancel_token,
    )
    .await;

    if !is_slash_command
        && let Ok(ref sr) = stream_result
        && let Some(usage) = sr.usage.as_ref()
    {
        let size = resolved_for_logging
            .profile
            .as_ref()
            .map(|profile| profile.context_window)
            .unwrap_or_else(|| ModelProfile::default().context_window);
        let update = SessionUpdate::UsageUpdate {
            used: usage.total_tokens,
            size,
            cost: calculate_cost_for_model_slug(
                &resolved_for_logging.slug,
                usage.input_tokens,
                usage.output_tokens,
                usage.cached_read_tokens.unwrap_or(0),
            )
            .map(|amount| CostInfo {
                amount,
                currency: "USD".to_string(),
            }),
        };
        if let Err(error) = send_session_update(transport, &session.session_id, update).await {
            warn!(
                session_id = %session.session_id,
                error = %error,
                "failed to send ACP usage update"
            );
        }
    }

    let task_result = cognitive_task.await;
    // A failover ran the prompt on another model (gap-28ceb9): the episode,
    // the efficiency event and the router observation name the one that ran.
    let ran_instead = failover_model.lock().ok().and_then(|mut ran| ran.take());
    let (model_key_for_logging, resolved_for_logging) = match ran_instead {
        Some((model_key, resolved)) => (model_key, resolved),
        None => (model_key_for_logging, resolved_for_logging),
    };
    let (task_error, task_join_error) = match task_result {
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
    let stream_error = stream_result.as_ref().err().map(|err| err.to_string());

    let post_dispatch_block = if let Ok(ref sr) = stream_result
        && !sr.assistant_text.is_empty()
    {
        let changed_files = worktree_before.changed_files(&workdir_for_logging);
        let mode = &session.config_state.agent_mode;
        let safety = session_safety_layer(&roko_config_for_logging, mode);
        let violations = safety.post_dispatch_check(
            &session.session_id,
            "session-prompt",
            &acp_contract_role_for_mode(mode),
            &sr.assistant_text,
            &changed_files,
        );
        for v in &violations {
            match v.severity {
                ViolationSeverity::Warn | ViolationSeverity::Block => {
                    warn!(
                        session_id = %session.session_id,
                        violation = ?v.violation_type,
                        message = %v.message,
                        "ACP post-dispatch safety violation"
                    );
                }
            }
        }
        let block_messages = violations
            .iter()
            .filter(|violation| violation.severity == ViolationSeverity::Block)
            .map(|violation| format!("{}: {}", violation.violation_type, violation.message))
            .collect::<Vec<_>>();
        (!block_messages.is_empty()).then(|| block_messages.join("; "))
    } else {
        None
    };
    if let Some(block_message) = post_dispatch_block {
        stream_result = Err(BridgeEventsError::Pipeline(anyhow::anyhow!(
            "ACP post-dispatch safety block: {block_message}"
        )));
    }

    if !is_slash_command {
        // No dispatch path reports a measured cost here, so the episode uses the
        // pricing-table estimate.
        let cost_override: Option<f64> = None;
        append_acp_episode(
            &roko_config_for_logging,
            &workdir_for_logging,
            session,
            &model_key_for_logging,
            &prompt_text_for_logging,
            &workflow_config,
            is_pipeline_dispatch,
            dispatch_started,
            stream_result.as_ref().ok(),
            task_error.as_deref(),
            stream_error.as_deref(),
            cost_override,
            cascade_selection_for_logging.as_ref(),
        )
        .await;

        let stream_result_ref = stream_result.as_ref().ok();
        let dispatch_succeeded = acp_dispatch_succeeded(
            stream_result_ref,
            task_error.as_deref(),
            stream_error.as_deref(),
        );
        let efficiency_event = acp_efficiency_event(
            &session.session_id,
            &resolved_for_logging,
            dispatch_started,
            stream_result_ref,
            dispatch_succeeded,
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
        emit_acp_efficiency_event(&workdir_for_logging, efficiency_event).await;

        // A launched prompt's receipt settles with what its outcome says about
        // the prompt: a provider failure says nothing, and abandons it, as in
        // Graph dispatch (bug-7e8dae). One that never reached a model is still
        // `Prepared`, and settles as abandoned either way.
        let learning = acp_learning_success(
            stream_result_ref,
            task_error.as_deref(),
            stream_error.as_deref(),
        );
        if let Some(assignment) = experiment_assignment.as_ref()
            && let Err(error) = settle_acp_experiment(&experiment_path, assignment, learning)
        {
            warn!(
                experiment_id = %assignment.experiment_id,
                variant_id = %assignment.variant_id,
                error = %error,
                "failed to persist ACP experiment outcome"
            );
        }
        experiment_receipt.settled();

        if !is_pipeline_dispatch {
            let model_slugs =
                cascade_router_model_slugs(&roko_config_for_logging, &resolved_for_logging.slug);
            let routing_ctx = acp_routing_context(
                &session.config_state.agent_mode,
                &prompt_text_for_logging,
                &session.config_state.effort,
                &workdir_for_logging,
            );
            let output_tokens =
                stream_result_ref.and_then(|sr| sr.usage.as_ref().map(|usage| usage.output_tokens));
            // Observe only direct prompts here. Workflow services own their own
            // provider feedback and recording them again would train the wrong arm.
            let observed = record_cascade_observation(
                workdir_for_logging
                    .join(".roko")
                    .join("learn")
                    .join("cascade-router.json"),
                model_key_for_logging.clone(),
                routing_ctx,
                dispatch_succeeded,
                dispatch_started.elapsed().as_millis() as u64,
                output_tokens,
                model_slugs,
            )
            .await;
            if let Err(error) = observed {
                warn!(error = %error, "cascade router observation failed");
            }
        }
    }

    if let Some(join_error) = task_join_error {
        return Err(join_error);
    }

    // Auto-set session title from first user message.
    if session.session_name.is_none() && !is_slash_command {
        let title = truncate_to_title(&prompt_text_for_title, 60);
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

    // Push assistant turn after streaming completes (skip slash commands).
    // If dispatch failed (empty assistant text), pop the user turn we pushed earlier
    // to prevent a dangling user message with no response in the history.
    match &stream_result {
        Ok(sr) if !is_slash_command && !sr.assistant_text.is_empty() => {
            session.push_assistant_turn(truncate_assistant_history(&sr.assistant_text));
        }
        _ if !is_slash_command => {
            session.conversation_history.pop();
        }
        _ => {}
    }

    stream_result.map(|sr| sr.prompt_result)
}
