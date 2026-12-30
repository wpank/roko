//! The chat's entry points, its two views and the per-key input handler.
//!
//! One chat, two ways in: bare `roko` ([`run_unified_inline`]) chats in
//! process with the workspace's model; `roko agent chat`
//! ([`run_agent_chat`]) chats with one agent, over HTTP through its sidecar or
//! roko serve, or in process with `--provider`. Both run the same
//! [`ChatSession`] over a [`ChatBackend`], with the same slash commands, in
//! one of two views: the inline view on a terminal, or the line view
//! (`roko agent chat` piped or with `--text`), which reads one message per
//! line and prints each reply.

use std::io::{BufRead as _, Write as _};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    style::Style,
    text::{Line, Span},
};

use super::commands::handle_slash_command;
use super::dispatch::{
    CANCELLED, cost_from_result, dispatch_prompt_decomposed, naive_opus_cost, send_turn, usage_cost,
};
use super::input::InputState;
use super::output::{
    push_agent_response, push_error_with_suggestions, push_tool_outputs, push_usage_line,
};
use super::render::render_viewport;
use super::scrollback::PlainScrollback;
use super::session::{
    build_agent_session, format_time, load_history, load_last_session_summary, save_history_entry,
    save_session, session_banner_label,
};
use super::types::{ChatBackend, ChatSession, ConversationMessage, DispatchResult, Phase};

use crate::inline::primitives::{CostMeter, StreamingState};
use crate::inline::styled;
use crate::inline::symbols;
use crate::inline::terminal::InlineTerminal;
use crate::serve_client::{ChatEndpoint, HttpChatBackend};
use crate::tui::Theme;

use roko_learn::cost_table::CostTable;

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

/// How `roko agent chat` shows the chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatView {
    /// The inline view: a live viewport under the terminal's scrollback.
    Inline,
    /// One message per input line, each reply printed: for pipes and
    /// `--text`.
    Lines,
}

/// Run bare `roko`'s chat: in process, with the workspace's model, in the
/// inline view.
///
/// Session setup failures are returned, never downgraded to another
/// dispatch path.
pub async fn run_unified_inline() -> Result<()> {
    if !crate::inline::should_use_inline() {
        eprintln!("hint: stdin is not a TTY — use `roko \"prompt\"` for one-shot mode");
        return Ok(());
    }

    // --- All fallible setup BEFORE entering raw mode ---
    let workdir = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let (agent_session, cost_table) =
        build_agent_session(workdir.clone(), None, None).map_err(|error| {
            tracing::warn!("{error:#}");
            error
        })?;

    // --- NOW create the terminal (enters raw mode) ---
    let mut term = InlineTerminal::new().context("init inline terminal")?;
    let theme = *term.theme();

    let version = env!("CARGO_PKG_VERSION");
    let workspace = workdir.display().to_string();
    let init_status = if roko_fs::RokoLayout::for_project(&workdir).root().exists() {
        ".roko/ initialized"
    } else {
        ".roko/ not found"
    };
    term.push_lines(&[
        styled::section_start(
            &theme,
            "roko",
            &format!(
                "v{version}  {}  {}",
                symbols::SEP,
                session_banner_label(&agent_session.model_selection)
            ),
            None,
        ),
        styled::continuation(&theme, "workspace", &workspace, Some(init_status)),
        type_a_message(&theme),
    ])?;
    push_last_session(&mut term, &theme)?;

    let system_message = Some(agent_session.system_prompt.clone());
    let mut session = new_chat(
        "roko",
        ChatBackend::Session(Box::new(agent_session)),
        cost_table,
    );
    session.system_message = system_message;
    run_main_loop(&mut session, &mut term, &theme).await
}

/// Run `roko agent chat` with `agent_id`: in process on `provider`'s models
/// (`model` when it is one of them) when `provider` is given, else over HTTP
/// through the agent's sidecar (found in `workdir`'s registry) or the roko
/// serve at `serve_url`.
///
/// # Errors
///
/// The agent session or the HTTP client cannot be set up, or the view
/// fails.
pub async fn run_agent_chat(
    agent_id: &str,
    serve_url: &str,
    provider: Option<&str>,
    model: Option<&str>,
    view: ChatView,
    workdir: &std::path::Path,
) -> Result<()> {
    let (backend, cost_table) = match provider {
        Some(provider) => {
            let (agent_session, cost_table) =
                build_agent_session(workdir.to_path_buf(), Some(provider), model)?;
            (ChatBackend::Session(Box::new(agent_session)), cost_table)
        }
        None => (
            ChatBackend::Http(HttpChatBackend::connect(agent_id, serve_url, workdir).await?),
            CostTable {
                models: std::collections::HashMap::new(),
            }
            .with_defaults(),
        ),
    };
    let mut session = new_chat(agent_id, backend, cost_table);
    if view == ChatView::Lines || !crate::inline::should_use_inline() {
        return run_line_loop(&mut session).await;
    }

    let mut term = InlineTerminal::new().context("init inline terminal")?;
    let theme = *term.theme();
    let version = env!("CARGO_PKG_VERSION");
    term.push_lines(&[
        styled::section_start(
            &theme,
            "roko chat",
            &format!("v{version}  {}  {agent_id}", symbols::SEP),
            Some(&backend_label(&session.backend)),
        ),
        type_a_message(&theme),
    ])?;
    push_last_session(&mut term, &theme)?;
    run_main_loop(&mut session, &mut term, &theme).await
}

/// A chat with `agent_id` over `backend`, before its first message.
fn new_chat(agent_id: &str, backend: ChatBackend, cost_table: CostTable) -> ChatSession {
    let mut input = InputState::new();
    input.history = load_history();
    ChatSession {
        phase: Phase::Input,
        input,
        streaming: StreamingState::new(""),
        cost: CostMeter::new(),
        cost_table,
        agent_id: agent_id.to_string(),
        tick: 0,
        started_at: Instant::now(),
        backend,
        response_rx: None,
        streaming_event_rx: None,
        turn_count: 0,
        thinking_started: None,
        conversation: Vec::new(),
        last_prompt: None,
        system_message: None,
        compact: false,
        quiet: false,
        last_ctrl_c: None,
    }
}

/// Where the chat's messages go, as its banner says it.
fn backend_label(backend: &ChatBackend) -> String {
    match backend {
        ChatBackend::Session(agent_session) => session_banner_label(&agent_session.model_selection),
        ChatBackend::Http(http) => match http.endpoint() {
            ChatEndpoint::Sidecar(url) => format!("sidecar @ {url}"),
            ChatEndpoint::Serve(url) => url.clone(),
        },
    }
}

/// The banner's last line.
fn type_a_message(theme: &Theme) -> Line<'static> {
    Line::from(vec![
        Span::styled(symbols::END.to_string(), theme.muted()),
        Span::raw(" "),
        Span::styled(
            "Type a message. Ctrl-D to exit. /help for commands.".to_string(),
            Style::default().fg(Theme::TEXT_DIM),
        ),
    ])
}

/// The last chat's date, turns, cost and first message, under the banner,
/// then a blank line.
fn push_last_session(term: &mut InlineTerminal, theme: &Theme) -> Result<()> {
    if let Some((saved_at, turns, cost, topic)) = load_last_session_summary() {
        term.push_lines(&[
            Line::from(vec![
                Span::styled(format!("{} ", symbols::BAR), theme.muted()),
                Span::styled(
                    format!(
                        "Last: {saved_at}  {}  {turns} turns  {}  ${cost:.4}",
                        symbols::SEP,
                        symbols::SEP
                    ),
                    Style::default().fg(Theme::TEXT_GHOST),
                ),
            ]),
            Line::from(vec![
                Span::styled(format!("{} ", symbols::BAR), theme.muted()),
                Span::styled(
                    format!("\"{topic}\""),
                    Style::default().fg(Theme::TEXT_GHOST),
                ),
            ]),
        ])?;
    }
    term.push_lines(&[Line::raw("")])?;
    Ok(())
}

// ---------------------------------------------------------------------------
// A finished turn
// ---------------------------------------------------------------------------

/// Book a finished turn: the reply into the conversation, its cost into the
/// meter, and, in process, the agent session's resume id and API history for
/// the next turn. Returns the turn's cost.
pub(super) fn record_turn(
    session: &mut ChatSession,
    result: &mut DispatchResult,
    timestamp: String,
) -> f64 {
    session.conversation.push(ConversationMessage {
        role: "assistant".into(),
        text: result.text.clone(),
        timestamp,
    });
    let cost = cost_from_result(&session.cost_table, result);
    let (input, output) = (
        result.input_tokens.unwrap_or(0),
        result.output_tokens.unwrap_or(0),
    );
    session.cost.record_run(
        cost,
        input,
        output,
        &result.model,
        naive_opus_cost(input, output),
    );
    if let Some(agent_session) = session.backend.agent_session_mut() {
        if let Some(session_id) = result.session_id.clone() {
            agent_session.session_id = Some(session_id);
        }
        if let Some(api_history) = result.api_history.take() {
            agent_session.api_history = api_history;
        }
    }
    session.turn_count += 1;
    cost
}

/// Record the chat in `.roko/sessions/` for `roko history`, when it had a
/// turn.
fn save_chat_summary(session: &ChatSession) {
    if session.turn_count == 0 {
        return;
    }
    let workdir = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let started_at = chrono::Utc::now()
        - chrono::Duration::from_std(session.started_at.elapsed()).unwrap_or_default();
    let mut user_messages = session
        .conversation
        .iter()
        .filter(|message| message.role == "user")
        .map(|message| message.text.chars().take(120).collect::<String>());
    let first_message = user_messages.next().unwrap_or_default();
    let last_message = user_messages
        .last()
        .unwrap_or_else(|| first_message.clone());
    let provider = match &session.backend {
        ChatBackend::Session(agent_session) => agent_session.model_selection.provider_key.clone(),
        ChatBackend::Http(_) => "http".to_string(),
    };
    let summary = crate::chat_history::SessionSummary {
        session_id: format!(
            "{}-{}",
            started_at.format("%Y-%m-%dT%H-%M-%S"),
            session.agent_id
        ),
        agent_id: session.agent_id.clone(),
        provider,
        model_key: super::session::active_model_name(session),
        started_at: started_at.to_rfc3339(),
        ended_at: chrono::Utc::now().to_rfc3339(),
        turn_count: session.turn_count,
        first_message,
        last_message,
        total_tokens: session.cost.total_tokens(),
        total_cost_usd: session.cost.total_cost,
    };
    if let Err(error) = crate::chat_history::write_summary(&workdir, &summary) {
        tracing::warn!(error = %error, "failed to persist chat session summary");
    }
}

// ---------------------------------------------------------------------------
// The line view
// ---------------------------------------------------------------------------

/// Read one message per line from stdin until it ends; slash commands run as
/// in the inline view, and each reply is printed after the agent's name.
async fn run_line_loop(session: &mut ChatSession) -> Result<()> {
    let theme = Theme::default();
    println!("roko chat \u{2014} talking to agent '{}'", session.agent_id);
    println!("Type a message. Press Ctrl-D to exit.\n");
    match &session.backend {
        ChatBackend::Session(agent_session) => eprintln!(
            "Chatting in process with {}",
            session_banner_label(&agent_session.model_selection)
        ),
        ChatBackend::Http(http) => match http.endpoint() {
            ChatEndpoint::Sidecar(url) => eprintln!("Connected directly to agent sidecar at {url}"),
            ChatEndpoint::Serve(url) if http.reachable() => {
                eprintln!("Connected to roko-serve at {url}");
            }
            ChatEndpoint::Serve(url) => {
                eprintln!("Will attempt roko-serve at {url} on each message.");
            }
        },
    }
    eprintln!();

    let stdin = std::io::stdin();
    let mut lines = stdin.lock();
    loop {
        print!("\x1b[36myou>\x1b[0m ");
        std::io::stdout().flush().context("flush prompt")?;
        let mut line = String::new();
        if lines.read_line(&mut line).context("read chat input")? == 0 {
            break;
        }
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if text.starts_with('/') {
            if handle_slash_command(text, session, &mut PlainScrollback, &theme)? {
                break;
            }
            println!();
            continue;
        }

        session.conversation.push(ConversationMessage {
            role: "user".into(),
            text: text.to_string(),
            timestamp: format_time(Instant::now()),
        });
        session.last_prompt = Some(text.to_string());
        let (events, _) = tokio::sync::mpsc::channel(256);
        match send_turn(session.backend.clone(), text, events).await {
            Ok(mut result) => {
                print!("\x1b[33m{}>\x1b[0m ", session.agent_id);
                if result.text.trim().is_empty() {
                    println!("[completed]");
                } else {
                    println!("{}", result.text);
                }
                if let Some(reasoning) = &result.reasoning {
                    println!("\n[reasoning]\n{reasoning}");
                }
                record_turn(session, &mut result, format_time(Instant::now()));
            }
            Err(error) if error == CANCELLED => eprintln!("[cancelled]"),
            Err(error) => eprintln!("error: {error}"),
        }
        println!();
    }

    println!("\nbye.");
    save_chat_summary(session);
    Ok(())
}

// ---------------------------------------------------------------------------
// The inline view's event loop
// ---------------------------------------------------------------------------

async fn run_main_loop(
    session: &mut ChatSession,
    term: &mut InlineTerminal,
    theme: &Theme,
) -> Result<()> {
    loop {
        // Draw the viewport
        term.draw(|frame| {
            render_viewport(frame, session, theme);
        })?;

        // Poll for events (30fps = ~33ms)
        if event::poll(Duration::from_millis(33)).context("poll events")? {
            if let Event::Key(key) = event::read().context("read event")? {
                match session.phase {
                    Phase::Input => {
                        if handle_input_key(key, session, term, theme).await? {
                            break;
                        }
                    }
                    Phase::Thinking | Phase::Streaming => {
                        // Ctrl+C interrupts generation; double-tap exits
                        if key.code == KeyCode::Char('c')
                            && key.modifiers.contains(KeyModifiers::CONTROL)
                        {
                            let now = Instant::now();
                            let double_tap = session.last_ctrl_c.map_or(false, |prev| {
                                now.duration_since(prev) < Duration::from_millis(500)
                            });
                            session.last_ctrl_c = Some(now);

                            // Push partial output to scrollback
                            if !session.streaming.is_empty() {
                                let text = session.streaming.take_buffer();
                                push_agent_response(term, theme, &text, &session.agent_id)?;
                            }
                            if double_tap {
                                term.push_lines(&[styled::continuation(
                                    theme,
                                    "",
                                    "[exiting]",
                                    None,
                                )])?;
                                session.phase = Phase::Done;
                                break;
                            }
                            term.push_lines(&[styled::continuation(
                                theme,
                                "",
                                "[interrupted — Ctrl-C again to exit]",
                                None,
                            )])?;
                            session.phase = Phase::Input;
                        }
                    }
                    Phase::Error { ref prompt, .. } => match key.code {
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            session.phase = Phase::Done;
                            break;
                        }
                        KeyCode::Char('r') => {
                            let retry_prompt = prompt.clone();
                            session.phase = Phase::Thinking;
                            session.thinking_started = Some(Instant::now());
                            // Retry goes through the same decomposed path so
                            // multi-task retries behave identically to the
                            // original dispatch.
                            dispatch_prompt_decomposed(session, &retry_prompt);
                        }
                        KeyCode::Char('q') | KeyCode::Esc => {
                            term.push_blank()?;
                            session.phase = Phase::Input;
                        }
                        _ => {}
                    },
                    Phase::Done => break,
                }
            }
        }

        // Take in the live events of an in-process turn that have come.
        while let Some(event) = session
            .streaming_event_rx
            .as_mut()
            .and_then(|event_rx| event_rx.try_recv().ok())
        {
            take_stream_event(session, &event);
        }

        // Check for async response from background dispatch
        if let Some(ref mut rx) = session.response_rx {
            match rx.try_recv() {
                Ok(Ok(mut result)) => {
                    let latency = session
                        .thinking_started
                        .map(|t| t.elapsed().as_secs_f64())
                        .unwrap_or(0.0);
                    push_tool_outputs(term, theme, &result.tool_outputs)?;
                    push_agent_response(term, theme, &result.text, &session.agent_id)?;
                    let ts = format_time(Instant::now());
                    term.push_lines(&[Line::from(vec![Span::styled(
                        format!("  {ts} ({latency:.1}s)"),
                        Style::default().fg(Theme::TEXT_GHOST),
                    )])])?;
                    let cost = record_turn(session, &mut result, format!("{ts} ({latency:.1}s)"));
                    session.thinking_started = None;
                    if !session.quiet {
                        push_usage_line(
                            term,
                            theme,
                            &result.model,
                            result.input_tokens,
                            result.output_tokens,
                            cost,
                            latency,
                        )?;
                    }
                    if latency > 10.0 {
                        print!("\x07");
                    }
                    // Auto-save every 5 turns
                    if session.turn_count % 5 == 0 {
                        save_session(session);
                    }
                    session.phase = Phase::Input;
                    session.response_rx = None;
                    session.streaming_event_rx = None;
                    term.push_blank()?;
                }
                Ok(Err(err)) => {
                    if err == CANCELLED {
                        session.thinking_started = None;
                        session.phase = Phase::Input;
                        session.response_rx = None;
                        session.streaming_event_rx = None;
                    } else {
                        push_error_with_suggestions(term, theme, &err)?;
                        let prompt = session.last_prompt.clone().unwrap_or_default();
                        session.thinking_started = None;
                        session.phase = Phase::Error { prompt, error: err };
                        session.response_rx = None;
                        session.streaming_event_rx = None;
                    }
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                    // Still waiting -- spinner continues
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    term.push_lines(&[styled::continuation(
                        theme,
                        "error",
                        "response channel closed",
                        None,
                    )])?;
                    session.thinking_started = None;
                    session.phase = Phase::Input;
                    session.response_rx = None;
                    session.streaming_event_rx = None;
                }
            }
        }

        session.tick += 1;
        session.streaming.tick();
    }

    // Push session summary before exit
    if session.cost.run_count > 0 {
        term.push_blank()?;
        let ratio = session.cost.savings_ratio();
        let summary_line = if ratio > 1.5 {
            format!(
                "{} turns  {}  ${:.4} total  {}  {:.1}x savings vs baseline",
                session.cost.run_count,
                symbols::SEP,
                session.cost.total_cost,
                symbols::SEP,
                ratio,
            )
        } else {
            format!(
                "{} turns  {}  ${:.4} total",
                session.cost.run_count,
                symbols::SEP,
                session.cost.total_cost,
            )
        };
        term.push_lines(&[styled::section_start(theme, "session", &summary_line, None)])?;
    }

    term.push_blank()?;
    save_session(session);
    save_chat_summary(session);
    Ok(())
}

/// Take in one live event of an in-process turn: its text into the reply
/// as it streams, a tool call into the phase label, and the usage the turn
/// has reported so far into the reply's status line, priced as the turn's
/// usage line will price it (bug-2f8bf5).
pub(super) fn take_stream_event(session: &mut ChatSession, event: &roko_agent::AgentRuntimeEvent) {
    use roko_agent::AgentRuntimeEvent;
    match event {
        AgentRuntimeEvent::MessageDelta { text } => {
            if session.phase == Phase::Thinking {
                session.phase = Phase::Streaming;
            }
            session.streaming.append(text);
        }
        AgentRuntimeEvent::ToolCall { name, .. } => {
            session.streaming.set_phase(format!("tool:{name}"));
        }
        AgentRuntimeEvent::ToolOutput { .. } => session.streaming.set_phase("Streaming"),
        AgentRuntimeEvent::TokenUsage {
            input_tokens,
            output_tokens,
            ..
        } => {
            let cost = usage_cost(
                &session.cost_table,
                session.streaming.model(),
                *input_tokens,
                *output_tokens,
            );
            session
                .streaming
                .update_usage(*input_tokens, *output_tokens, cost);
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Per-key input handler
// ---------------------------------------------------------------------------

/// Returns true if the session should exit.
async fn handle_input_key(
    key: KeyEvent,
    session: &mut ChatSession,
    term: &mut InlineTerminal,
    theme: &Theme,
) -> Result<bool> {
    // --- Reverse history search mode (Ctrl+R) ---
    if session.input.search.active {
        match key.code {
            KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                session.input.search.next_match();
                if let Some(entry) = session.input.search.current_match(&session.input.history) {
                    session.input.buffer = entry.to_string();
                    session.input.cursor = session.input.buffer.len();
                }
            }
            KeyCode::Enter => {
                if let Some(idx) = session.input.search.accept() {
                    if let Some(entry) = session.input.history.get(idx) {
                        session.input.buffer = entry.clone();
                        session.input.cursor = session.input.buffer.len();
                    }
                } else {
                    session.input.search.deactivate();
                }
            }
            KeyCode::Esc | KeyCode::Char('c')
                if key.code == KeyCode::Esc || key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                session.input.search.deactivate();
                session.input.buffer.clear();
                session.input.cursor = 0;
            }
            KeyCode::Backspace => {
                session.input.search.query.pop();
                session.input.search.match_idx = 0;
                session.input.search.update(&session.input.history);
                if let Some(entry) = session.input.search.current_match(&session.input.history) {
                    session.input.buffer = entry.to_string();
                    session.input.cursor = session.input.buffer.len();
                }
            }
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                session.input.search.query.push(ch);
                session.input.search.match_idx = 0;
                session.input.search.update(&session.input.history);
                if let Some(entry) = session.input.search.current_match(&session.input.history) {
                    session.input.buffer = entry.to_string();
                    session.input.cursor = session.input.buffer.len();
                }
            }
            _ => {
                if let Some(idx) = session.input.search.accept() {
                    if let Some(entry) = session.input.history.get(idx) {
                        session.input.buffer = entry.clone();
                        session.input.cursor = session.input.buffer.len();
                    }
                } else {
                    session.input.search.deactivate();
                }
            }
        }
        return Ok(false);
    }

    // --- Command palette mode (Ctrl+K) ---
    if session.input.palette.active {
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                session.input.palette.dismiss();
                let now = Instant::now();
                let double_tap = session.last_ctrl_c.map_or(false, |prev| {
                    now.duration_since(prev) < Duration::from_millis(500)
                });
                session.last_ctrl_c = Some(now);
                if session.input.is_empty() || double_tap {
                    session.phase = Phase::Done;
                    return Ok(true);
                }
                session.input.clear();
                session.input.completion.dismiss();
                return Ok(false);
            }
            KeyCode::Esc => {
                session.input.palette.dismiss();
            }
            KeyCode::Enter => {
                if let Some(cmd) = session.input.palette.accept() {
                    return handle_slash_command(&cmd, session, term, theme);
                }
            }
            KeyCode::Up => session.input.palette.select_prev(),
            KeyCode::Down => session.input.palette.select_next(),
            KeyCode::Backspace => {
                if session.input.palette.query.is_empty() {
                    session.input.palette.dismiss();
                } else {
                    session.input.palette.backspace();
                }
            }
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                session.input.palette.type_char(ch);
            }
            _ => {}
        }
        return Ok(false);
    }

    let dropdown_visible = session.input.completion.visible;

    match key.code {
        // --- Shift+Enter: insert newline ---
        KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => {
            session.input.insert_newline();
            session.input.completion.dismiss();
        }

        // --- Enter ---
        KeyCode::Enter => {
            if dropdown_visible {
                if let Some(cmd) = session.input.completion.accept() {
                    session.input.buffer = cmd;
                    session.input.cursor = session.input.buffer.len();
                }
                return Ok(false);
            }
            if session.input.is_empty() {
                return Ok(false);
            }
            session.input.completion.dismiss();
            let text = session.input.submit();

            // Persist to history file
            save_history_entry(&text);

            if text.starts_with('/') {
                return handle_slash_command(&text, session, term, theme);
            }

            // Push user message to scrollback with timestamp
            let timestamp = format_time(Instant::now());
            if text.contains('\n') {
                let msg_lines: Vec<&str> = text.split('\n').collect();
                let mut scroll_lines = vec![Line::from(vec![
                    Span::styled(
                        format!("{} ", symbols::PROMPT),
                        Style::default().fg(Theme::ROSE),
                    ),
                    Span::styled(msg_lines[0].to_string(), Style::default().fg(Theme::BONE)),
                    Span::styled(
                        format!("  {timestamp}"),
                        Style::default().fg(Theme::TEXT_GHOST),
                    ),
                ])];
                for line in &msg_lines[1..] {
                    scroll_lines.push(Line::from(vec![
                        Span::styled(
                            format!("{} ", symbols::BAR),
                            Style::default().fg(Theme::TEXT_DIM),
                        ),
                        Span::styled(line.to_string(), Style::default().fg(Theme::BONE)),
                    ]));
                }
                term.push_lines(&scroll_lines)?;
            } else {
                term.push_lines(&[Line::from(vec![
                    Span::styled(
                        format!("{} ", symbols::PROMPT),
                        Style::default().fg(Theme::ROSE),
                    ),
                    Span::styled(text.clone(), Style::default().fg(Theme::BONE)),
                    Span::styled(
                        format!("  {timestamp}"),
                        Style::default().fg(Theme::TEXT_GHOST),
                    ),
                ])])?;
            }

            session.conversation.push(ConversationMessage {
                role: "user".into(),
                text: text.clone(),
                timestamp: timestamp.clone(),
            });

            session.last_prompt = Some(text.clone());

            session.phase = Phase::Thinking;
            session.thinking_started = Some(Instant::now());
            // Use decomposed dispatch — if the message contains multiple
            // sub-tasks they are dispatched sequentially and merged; otherwise
            // this falls back to the standard single-prompt path.
            dispatch_prompt_decomposed(session, &text);
        }

        // --- Escape: dismiss dropdown ---
        KeyCode::Esc => {
            session.input.completion.dismiss();
        }

        // --- Exit ---
        KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            session.phase = Phase::Done;
            return Ok(true);
        }
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            let now = Instant::now();
            let double_tap = session.last_ctrl_c.map_or(false, |prev| {
                now.duration_since(prev) < Duration::from_millis(500)
            });
            session.last_ctrl_c = Some(now);

            if session.input.is_empty() || double_tap {
                session.phase = Phase::Done;
                return Ok(true);
            }
            session.input.clear();
            session.input.completion.dismiss();
        }

        // --- Editing ---
        KeyCode::Backspace => {
            session.input.backspace();
            session.input.completion.update(&session.input.buffer);
        }
        KeyCode::Delete => session.input.delete(),
        KeyCode::Left => {
            session.input.move_left();
            session.input.completion.dismiss();
        }
        KeyCode::Right => {
            if !dropdown_visible
                && session.input.cursor == session.input.buffer.len()
                && session.input.accept_ghost()
            {
                // Accepted ghost suggestion
            } else {
                session.input.move_right();
                session.input.completion.dismiss();
            }
        }
        KeyCode::Home | KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            session.input.home();
            session.input.completion.dismiss();
        }
        KeyCode::End | KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            if !dropdown_visible
                && session.input.cursor == session.input.buffer.len()
                && session.input.accept_ghost()
            {
                // Accepted ghost suggestion
            } else {
                session.input.end();
                session.input.completion.dismiss();
            }
        }

        // --- Tab / Shift+Tab: completion navigation ---
        KeyCode::Tab => {
            if dropdown_visible {
                session.input.completion.select_next();
            } else {
                session.input.completion.update(&session.input.buffer);
            }
        }
        KeyCode::BackTab => {
            if dropdown_visible {
                session.input.completion.select_prev();
            }
        }

        // --- Up / Down: dropdown nav or history ---
        KeyCode::Up => {
            if dropdown_visible {
                session.input.completion.select_prev();
            } else {
                session.input.history_up();
            }
        }
        KeyCode::Down => {
            if dropdown_visible {
                session.input.completion.select_next();
            } else {
                session.input.history_down();
            }
        }

        // --- Clear line ---
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            session.input.clear();
            session.input.completion.dismiss();
        }

        // --- Clear screen ---
        KeyCode::Char('l') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            for _ in 0..term.viewport_height() {
                term.push_blank()?;
            }
        }

        // --- Command palette ---
        KeyCode::Char('k') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            session.input.completion.dismiss();
            session.input.palette.open();
        }

        // --- Reverse history search ---
        KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            session.input.search.active = true;
            session.input.search.query.clear();
            session.input.search.match_idx = 0;
            session.input.search.matches.clear();
            session.input.completion.dismiss();
        }

        // --- Regular character input ---
        KeyCode::Char(ch) => {
            session.input.insert(ch);
            if session.input.buffer.trim_start().starts_with('/') {
                session.input.completion.update(&session.input.buffer);
            } else {
                session.input.completion.dismiss();
            }
        }

        _ => {}
    }

    Ok(false)
}
