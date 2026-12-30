//! Sending a turn to the chat's backend.
//!
//! Every turn runs on a copy of the [`ChatBackend`] in a background task, so
//! the inline view keeps drawing while it runs: in process, through the agent
//! session, whose live events stream into the view and whose resume id and
//! API history come back with the result for the next turn; or over HTTP,
//! through [`crate::serve_client::HttpChatBackend`].

use roko_agent::AgentRuntimeEvent;
use tokio::sync::mpsc;

use super::decompose::{SubTask, decompose_message, merge_results};
use super::session::turn_result_to_dispatch_result;
use super::types::{ChatBackend, ChatSession, DispatchResult};
use crate::serve_client::ChatReply;

use roko_learn::cost_table::CostTable;

/// The error a turn ends with when the person cancelled it.
pub(crate) const CANCELLED: &str = "__cancelled__";

// ---------------------------------------------------------------------------
// Prompt dispatch
// ---------------------------------------------------------------------------

/// Spawn async dispatch for a prompt, setting up the response channel.
pub(crate) fn dispatch_prompt(session: &mut ChatSession, prompt: &str) {
    use crate::inline::primitives::StreamingState;
    session.streaming = StreamingState::new(answering_model(session));
    let (tx, rx) = mpsc::channel(1);
    session.response_rx = Some(rx);
    // An in-process turn streams its text deltas and tool events into the
    // view as they come.
    let (event_tx, event_rx) = mpsc::channel::<AgentRuntimeEvent>(256);
    if matches!(session.backend, ChatBackend::Session(_)) {
        session.streaming_event_rx = Some(event_rx);
    }
    let backend = session.backend.clone();
    let text = prompt.to_string();
    tokio::spawn(async move {
        let _ = tx.send(send_turn(backend, &text, event_tx).await).await;
    });
}

/// Send one turn on `backend`, a copy of the chat's. An in-process turn
/// forwards its live events into `events` and carries its resume id and API
/// history back in the result.
///
/// # Errors
///
/// The turn's error as the chat shows it; [`CANCELLED`] when the person
/// cancelled it.
pub(crate) async fn send_turn(
    backend: ChatBackend,
    text: &str,
    events: mpsc::Sender<AgentRuntimeEvent>,
) -> Result<DispatchResult, String> {
    match backend {
        ChatBackend::Http(http) => match http.send(text).await {
            Ok(reply) => Ok(reply_to_dispatch_result(http.agent_id(), reply)),
            Err(error) => Err(format!("{error:#}")),
        },
        ChatBackend::Session(mut agent_session) => {
            match agent_session.send_turn_streaming(text, events).await {
                Ok(turn) if turn.cancelled => Err(CANCELLED.to_string()),
                Ok(turn) => {
                    let mut result = turn_result_to_dispatch_result(turn);
                    result.api_history = Some(agent_session.api_history);
                    Ok(result)
                }
                Err(error) => Err(error.to_string()),
            }
        }
    }
}

/// The model a turn on the chat's backend answers with, as the turn's result
/// will name it, for the live reply's status line and its price: in process
/// the agent session's backend slug (what a Claude CLI turn's result names,
/// and an API turn's unless its provider names another); over HTTP the
/// agent, whose model is set where it runs ([`reply_to_dispatch_result`]).
pub(crate) fn answering_model(session: &ChatSession) -> String {
    match &session.backend {
        ChatBackend::Session(agent_session) => agent_session.model_selection.backend_slug.clone(),
        ChatBackend::Http(http) => http.agent_id().to_string(),
    }
}

/// An HTTP reply as a turn's result. The agent's model is set where it runs,
/// so a reply that names none is labelled with the agent.
fn reply_to_dispatch_result(agent_id: &str, reply: ChatReply) -> DispatchResult {
    DispatchResult {
        text: reply.text,
        model: reply.model.unwrap_or_else(|| agent_id.to_string()),
        input_tokens: reply.input_tokens,
        output_tokens: reply.output_tokens,
        tool_outputs: Vec::new(),
        session_id: None,
        api_history: None,
        reasoning: reply.reasoning,
    }
}

// ---------------------------------------------------------------------------
// Decomposed dispatch
// ---------------------------------------------------------------------------

/// Wrapper around `dispatch_prompt` that transparently handles multi-task
/// messages.
///
/// When `msg` decomposes into two or more sub-tasks the function dispatches
/// each one sequentially in a background task, merges the results, and sends
/// the merged `DispatchResult` through the session's `response_rx` channel —
/// identical to a single-task turn from the event loop's perspective.
///
/// When the message is a single task (no decomposition), this delegates
/// directly to `dispatch_prompt` so there is zero overhead on the common path.
pub(crate) fn dispatch_prompt_decomposed(session: &mut ChatSession, msg: &str) {
    match decompose_message(msg) {
        None => dispatch_prompt(session, msg),
        Some(tasks) => {
            use crate::inline::primitives::StreamingState;
            session.streaming = StreamingState::new(answering_model(session));
            let (tx, rx) = mpsc::channel(1);
            session.response_rx = Some(rx);
            let backend = session.backend.clone();
            tokio::spawn(async move {
                let _ = tx.send(run_decomposed(tasks, backend).await).await;
            });
        }
    }
}

/// Execute each sub-task sequentially and return the merged result. Each
/// sub-task's result is collected before the merged reply shows, so they
/// stream no live events.
async fn run_decomposed(
    tasks: Vec<SubTask>,
    backend: ChatBackend,
) -> Result<DispatchResult, String> {
    let mut collected: Vec<(SubTask, DispatchResult)> = Vec::with_capacity(tasks.len());
    for task in tasks {
        let (events, _) = mpsc::channel::<AgentRuntimeEvent>(256);
        let result = send_turn(backend.clone(), &task.text, events).await?;
        collected.push((task, result));
    }
    Ok(merge_results(collected))
}

// ---------------------------------------------------------------------------
// Cost helpers
// ---------------------------------------------------------------------------

/// Compute naive Opus-rate baseline cost for savings comparison.
pub(crate) fn naive_opus_cost(input_tokens: u64, output_tokens: u64) -> f64 {
    (input_tokens as f64 * 15.0 / 1_000_000.0) + (output_tokens as f64 * 75.0 / 1_000_000.0)
}

/// Calculate cost from a dispatch result using the cost table. Usage the
/// backend did not report costs nothing here: the chat shows it as unknown.
pub(crate) fn cost_from_result(table: &CostTable, result: &DispatchResult) -> f64 {
    usage_cost(
        table,
        &result.model,
        result.input_tokens.unwrap_or(0),
        result.output_tokens.unwrap_or(0),
    )
}

/// What `input_tokens` in and `output_tokens` out cost on `model` by the
/// chat's cost table: a finished turn's price ([`cost_from_result`]), and a
/// streaming one's so far, so the live line and the turn's usage line agree.
pub(crate) fn usage_cost(
    table: &CostTable,
    model: &str,
    input_tokens: u64,
    output_tokens: u64,
) -> f64 {
    table.calculate(
        model,
        &roko_agent::Usage {
            input_tokens: input_tokens.try_into().unwrap_or(u32::MAX),
            output_tokens: output_tokens.try_into().unwrap_or(u32::MAX),
            ..Default::default()
        },
    )
}
