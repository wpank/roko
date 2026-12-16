//! Cognitive event to session/update streaming.
//!
//! Bridges Roko's provider system (via `roko-agent`) to ACP
//! `session/update` notifications. [`handle_session_prompt`] answers a
//! `session/prompt` in phases, one function each (`prompt.rs`); the prompt's
//! dispatch runs as a task of its own (`launch.rs`), and
//! [`stream_events_to_editor`] turns the task's events into the editor's
//! updates. A session with a workflow template runs its prompts through
//! [`crate::runner::run_workflow_pipeline`]; other prompts dispatch to one agent.

pub mod context;
pub mod cost;
pub mod dispatch;
pub mod experiments;
mod failover;
mod helpers;
mod launch;
pub mod permissions;
mod prompt;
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
    acp_dispatch_succeeded, acp_efficiency_event, acp_learning_success, append_acp_episode,
    derive_acp_tool_capabilities, emit_acp_efficiency_event, truncate_assistant_history,
    truncate_to_title,
};
pub(crate) use dispatch::{run_anthropic_cognitive_task, run_openai_compat_cognitive_task};
pub(crate) use experiments::{
    AcpCascadeRequest, OpenExperimentReceipt, applicable_acp_experiment, assign_acp_experiment,
    cascade_select_model, mark_acp_experiment_dispatched, record_acp_experiment_outcome,
    render_experiment_context, replace_experiment_section, resolve_acp_dispatch_model,
    settle_acp_experiment,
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

use std::path::Path;

use roko_agent::safety::SafetyLayer;
use roko_core::config::schema::RokoConfig;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::mpsc,
};
use tracing::{debug, warn};

use crate::event_forward::AcpEventForwarder;
use crate::mode::AcpMode;
use crate::{
    session::{AcpSession, CancelToken},
    transport::StdioTransport,
    types::{
        JsonRpcMessage, SessionCancelParams, SessionPromptParams, SessionPromptResult, StopReason,
        UsageInfo,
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
fn session_safety_layer(roko_config: &RokoConfig, mode: AcpMode) -> SafetyLayer {
    SafetyLayer::from_config(roko_config).with_role(mode.contract_role())
}

/// Maps cognitive events to ACP `session/update` notifications and streams them to the editor.
/// Returns both the prompt result and the accumulated assistant response text.
///
/// The stream ends with the dispatch's completion, failure or token cap, when
/// the prompt is cancelled, or when the events or the client go away. While a
/// prompt runs on its own, outside the server's request loop, this also reads
/// stdin for the client's cancels and responses.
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
                return Ok(stream_result(StopReason::Cancelled, assistant_text, None));
            }
            StreamAction::Event(None) => {
                warn!(
                    session_id,
                    "ACP event stream closed without an explicit completion event"
                );
                let stop_reason = if cancel_token.is_cancelled() {
                    StopReason::Cancelled
                } else {
                    StopReason::EndTurn
                };
                return Ok(stream_result(stop_reason, assistant_text, None));
            }
            StreamAction::Event(Some(event)) => {
                if let Some(forwarder) = event_forwarder.as_ref() {
                    forwarder.forward(&event);
                }
                let ended = forward_event(
                    transport,
                    session_id,
                    session,
                    workdir,
                    cancel_token,
                    event,
                    &mut assistant_text,
                )
                .await?;
                if let Some((stop_reason, usage)) = ended {
                    return Ok(stream_result(stop_reason, assistant_text, usage));
                }
            }
            StreamAction::Inbound(inbound) => match inbound? {
                Some(message) => {
                    take_inbound_message(transport, session_id, session, cancel_token, message);
                }
                None => {
                    warn!(
                        session_id,
                        "ACP client disconnected while prompt was active"
                    );
                    return Ok(stream_result(StopReason::Cancelled, assistant_text, None));
                }
            },
        }
    }
}

/// What woke [`stream_events_to_editor`].
enum StreamAction {
    Cancelled,
    Event(Option<CognitiveEvent>),
    Inbound(crate::transport::TransportResult<Option<JsonRpcMessage>>),
}

fn stream_result(
    stop_reason: StopReason,
    assistant_text: String,
    usage: Option<UsageInfo>,
) -> StreamResult {
    StreamResult {
        prompt_result: SessionPromptResult { stop_reason },
        assistant_text,
        usage,
    }
}

/// Forwards one dispatch event to the editor, keeping the assistant's text.
/// Returns how the turn ended, with the usage the provider reported, when the
/// event ends it.
async fn forward_event<R, W>(
    transport: &mut StdioTransport<R, W>,
    session_id: &str,
    session: &mut AcpSession,
    workdir: &Path,
    cancel_token: &CancelToken,
    event: CognitiveEvent,
    assistant_text: &mut String,
) -> Result<Option<(StopReason, Option<UsageInfo>)>>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    match event {
        CognitiveEvent::Complete { stop_reason, usage } => return Ok(Some((stop_reason, usage))),
        CognitiveEvent::Failure { message } => {
            let update = dispatch_failure_update(message);
            send_session_update(transport, session_id, update).await?;
            return Ok(Some((StopReason::EndTurn, None)));
        }
        CognitiveEvent::MaxTokens => return Ok(Some((StopReason::MaxTokens, None))),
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
            if append_assistant_text(assistant_text, text) {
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
    Ok(None)
}

/// Takes a message the client sent while the prompt streamed: a cancel of
/// this session's prompt cancels it, a response goes to its request, and a
/// request waits in the session for the server to answer after the prompt,
/// in arrival order.
fn take_inbound_message<R, W>(
    transport: &mut StdioTransport<R, W>,
    session_id: &str,
    session: &mut AcpSession,
    cancel_token: &CancelToken,
    message: JsonRpcMessage,
) where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    match message {
        JsonRpcMessage::Notification(notification) if notification.method == "session/cancel" => {
            match serde_json::from_value::<SessionCancelParams>(
                notification.params.unwrap_or(serde_json::Value::Null),
            ) {
                Ok(params) if params.session_id == session_id => cancel_token.cancel(),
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
        JsonRpcMessage::Notification(notification) => {
            warn!(
                session_id,
                method = %notification.method,
                "ignoring unsupported notification while prompt was active"
            );
        }
        JsonRpcMessage::Response(response) => transport.handle_incoming_response(response),
        JsonRpcMessage::Request(request) => {
            debug!(
                session_id,
                method = %request.method,
                "deferring inbound request until the prompt finishes"
            );
            session.deferred_requests.push(request);
        }
    }
}

// ── Session prompt entry point ───────────────────────────────────────

/// Handles a `session/prompt` request by running the cognitive task and streaming updates.
///
/// The prompt's learning records (its episode, experiment receipt and
/// efficiency row) are written before this returns, so a caller may drop
/// the workspace at once (bug-0e081d). The model-backed work the prompt
/// starts, the episode's distillation and, when
/// `learning.dreams.trigger_on_acp_episodes` is on, a dream, goes into the
/// session's background work ([`AcpSession::background_work`]), which the
/// server waits for at shutdown (gap-5f3c21). A prompt trains no cascade
/// router: it is a capture, and the router learns from settled verdicts on
/// Graph runs (find-e6f156). The phases a prompt goes through are listed in
/// `bridge_events/prompt.rs`.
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
    let outcome = prompt::run_prompt_phases(transport, session, params, workdir, roko_config).await;
    session.finish_prompt();
    outcome
}
