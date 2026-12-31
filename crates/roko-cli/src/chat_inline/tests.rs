//! Tests for the inline chat module.

use super::*;

use std::time::{Duration, Instant};

use crate::chat_session::ChatAgentSession;
use crate::inline::primitives::{CostMeter, StreamingState};
use roko_learn::cost_table::CostTable;

#[test]
fn input_state_basic() {
    let mut input = InputState::new();
    input.insert('h');
    input.insert('i');
    assert_eq!(input.buffer, "hi");
    assert_eq!(input.cursor, 2);
}

#[test]
fn input_state_backspace() {
    let mut input = InputState::new();
    input.insert('a');
    input.insert('b');
    input.backspace();
    assert_eq!(input.buffer, "a");
    assert_eq!(input.cursor, 1);
}

#[test]
fn input_state_history() {
    let mut input = InputState::new();
    input.buffer = "first".into();
    input.submit();
    input.buffer = "second".into();
    input.submit();
    assert!(input.is_empty());

    input.history_up();
    assert_eq!(input.buffer, "second");
    input.history_up();
    assert_eq!(input.buffer, "first");
    input.history_down();
    assert_eq!(input.buffer, "second");
    input.history_down();
    assert!(input.is_empty());
}

#[test]
fn input_state_submit() {
    let mut input = InputState::new();
    input.insert('t');
    input.insert('e');
    input.insert('s');
    input.insert('t');
    let text = input.submit();
    assert_eq!(text, "test");
    assert!(input.is_empty());
    assert_eq!(input.history.len(), 1);
}

#[test]
fn turn_result_to_dispatch_result_keeps_model_and_tool_preview() {
    let turn = crate::chat_session::TurnResult {
        text: "hello".to_string(),
        model: "claude-sonnet-4-6".to_string(),
        input_tokens: 12,
        output_tokens: 34,
        tool_calls: vec![crate::chat_session::ToolCallSummary {
            name: "Read".to_string(),
            input_abbrev: "file contents here".to_string(),
            success: true,
        }],
        session_id: Some("sess-123".to_string()),
        duration: Duration::from_millis(42),
        cancelled: false,
    };

    let result = turn_result_to_dispatch_result(turn);
    assert_eq!(result.model, "claude-sonnet-4-6");
    assert_eq!(result.session_id.as_deref(), Some("sess-123"));
    assert_eq!(result.tool_outputs.len(), 1);
    assert_eq!(result.tool_outputs[0].tool_name.as_deref(), Some("Read"));
    assert_eq!(result.tool_outputs[0].content, "file contents here");
}

#[test]
fn chat_session_init_error_blocks_dispatch_direct_fallback() {
    let err = ChatInlineDispatchError::ChatSessionInit {
        source: anyhow::anyhow!("synthetic init failure"),
    };
    let message = err.to_string();

    assert!(message.contains("ChatAgentSession initialization failed"));
    assert!(message.contains("refusing to fall back"));
    assert!(message.contains("dispatch_direct"));
    assert!(message.contains("synthetic init failure"));
}

#[test]
fn input_state_navigation() {
    let mut input = InputState::new();
    for ch in "hello".chars() {
        input.insert(ch);
    }
    assert_eq!(input.cursor, 5);
    input.home();
    assert_eq!(input.cursor, 0);
    input.end();
    assert_eq!(input.cursor, 5);
    input.move_left();
    assert_eq!(input.cursor, 4);
    input.move_right();
    assert_eq!(input.cursor, 5);
}

// -----------------------------------------------------------------------
// fuzzy_match tests
// -----------------------------------------------------------------------

#[test]
fn fuzzy_match_exact() {
    let (score, indices) = fuzzy_match("model", "model").unwrap();
    assert!(score > 0);
    assert_eq!(indices, vec![0, 1, 2, 3, 4]);
}

#[test]
fn fuzzy_match_prefix() {
    let (score, indices) = fuzzy_match("mo", "model").unwrap();
    assert!(score > 0);
    assert_eq!(indices, vec![0, 1]);
}

#[test]
fn fuzzy_match_subsequence() {
    let result = fuzzy_match("mdl", "model");
    assert!(result.is_some());
    let (_, indices) = result.unwrap();
    assert_eq!(indices.len(), 3);
    assert_eq!(indices[0], 0); // m
}

#[test]
fn fuzzy_match_no_match() {
    assert!(fuzzy_match("xyz", "model").is_none());
}

#[test]
fn fuzzy_match_empty_query() {
    let (score, indices) = fuzzy_match("", "model").unwrap();
    assert_eq!(score, 0);
    assert!(indices.is_empty());
}

#[test]
fn fuzzy_match_case_insensitive() {
    let result = fuzzy_match("MO", "model");
    assert!(result.is_some());
    let (_, indices) = result.unwrap();
    assert_eq!(indices, vec![0, 1]);
}

#[test]
fn fuzzy_match_word_boundary_bonus() {
    let (boundary_score, _) = fuzzy_match("h", "/help").unwrap();
    let (mid_score, _) = fuzzy_match("e", "/help").unwrap();
    assert!(boundary_score > mid_score);
}

// -----------------------------------------------------------------------
// CompletionState tests
// -----------------------------------------------------------------------

#[test]
fn completion_state_slash_trigger() {
    let mut cs = CompletionState::new();
    cs.update("/");
    assert!(cs.visible);
    assert_eq!(cs.matches.len(), SLASH_COMMANDS.len());
}

#[test]
fn completion_state_filtering() {
    let mut cs = CompletionState::new();
    cs.update("/he");
    assert!(cs.visible);
    assert!(cs.matches.iter().any(|m| m.command == "/help"));
}

#[test]
fn completion_state_no_match() {
    let mut cs = CompletionState::new();
    cs.update("/zzzzz");
    assert!(!cs.visible);
    assert!(cs.matches.is_empty());
}

#[test]
fn completion_state_navigation_wrap() {
    let mut cs = CompletionState::new();
    cs.update("/");
    let count = cs.matches.len();
    assert!(count > 1);

    for _ in 0..count {
        cs.select_next();
    }
    assert_eq!(cs.selected, 0);

    cs.select_prev();
    assert_eq!(cs.selected, count - 1);
}

#[test]
fn completion_state_accept() {
    let mut cs = CompletionState::new();
    cs.update("/he");
    assert!(cs.visible);
    let accepted = cs.accept();
    assert!(accepted.is_some());
    assert!(accepted.unwrap().starts_with('/'));
    assert!(!cs.visible);
}

#[test]
fn completion_state_dismiss() {
    let mut cs = CompletionState::new();
    cs.update("/");
    assert!(cs.visible);
    cs.dismiss();
    assert!(!cs.visible);
    assert!(cs.matches.is_empty());
}

#[test]
fn completion_state_non_slash_dismissed() {
    let mut cs = CompletionState::new();
    cs.update("hello");
    assert!(!cs.visible);
}

// -----------------------------------------------------------------------
// ghost_suggestion tests
// -----------------------------------------------------------------------

#[test]
fn ghost_suggestion_from_history() {
    let mut input = InputState::new();
    input.buffer = "hello world".into();
    input.submit();
    input.buffer = "hel".into();
    input.cursor = 3;
    let ghost = input.ghost_suggestion();
    assert_eq!(ghost, Some("lo world"));
}

#[test]
fn ghost_suggestion_none_when_empty() {
    let input = InputState::new();
    assert!(input.ghost_suggestion().is_none());
}

#[test]
fn ghost_suggestion_none_for_slash() {
    let mut input = InputState::new();
    input.buffer = "/mo".into();
    input.cursor = 3;
    assert!(input.ghost_suggestion().is_none());
}

#[test]
fn ghost_suggestion_prefers_recent() {
    let mut input = InputState::new();
    input.buffer = "test alpha".into();
    input.submit();
    input.buffer = "test beta".into();
    input.submit();
    input.buffer = "test".into();
    input.cursor = 4;
    assert_eq!(input.ghost_suggestion(), Some(" beta"));
}

#[test]
fn ghost_suggestion_none_cursor_not_at_end() {
    let mut input = InputState::new();
    input.buffer = "hello world".into();
    input.submit();
    input.buffer = "hello".into();
    input.cursor = 3;
    assert!(input.ghost_suggestion().is_none());
}

#[test]
fn ghost_suggestion_accept() {
    let mut input = InputState::new();
    input.buffer = "hello world".into();
    input.submit();
    input.buffer = "hel".into();
    input.cursor = 3;
    assert!(input.accept_ghost());
    assert_eq!(input.buffer, "hello world");
    assert_eq!(input.cursor, 11);
}

// -----------------------------------------------------------------------
// thinking_label tests
// -----------------------------------------------------------------------

#[test]
fn thinking_label_phases() {
    assert_eq!(thinking_label(0.5), "Connecting...");
    assert_eq!(thinking_label(1.9), "Connecting...");
    assert_eq!(thinking_label(2.0), "Thinking...");
    assert_eq!(thinking_label(5.0), "Thinking...");
    assert_eq!(thinking_label(8.0), "Still thinking...");
    assert_eq!(thinking_label(12.0), "Still thinking...");
    assert_eq!(thinking_label(15.0), "Deep in thought...");
    assert_eq!(thinking_label(30.0), "Deep in thought...");
}

// -----------------------------------------------------------------------
// history persistence tests
// -----------------------------------------------------------------------

#[test]
fn history_loaded_into_input() {
    let mut input = InputState::new();
    input.history = vec!["first".to_string(), "second".to_string()];
    input.history_up();
    assert_eq!(input.buffer, "second");
    input.history_up();
    assert_eq!(input.buffer, "first");
}

#[test]
fn ghost_works_with_loaded_history() {
    let mut input = InputState::new();
    input.history = vec![
        "cargo test --workspace".to_string(),
        "cargo build --release".to_string(),
    ];
    input.buffer = "cargo".into();
    input.cursor = 5;
    assert_eq!(input.ghost_suggestion(), Some(" build --release"));
}

// -----------------------------------------------------------------------
// multi-line input tests
// -----------------------------------------------------------------------

#[test]
fn insert_newline_basic() {
    let mut input = InputState::new();
    input.insert('a');
    input.insert_newline();
    input.insert('b');
    assert_eq!(input.buffer, "a\nb");
    assert_eq!(input.cursor, 3);
    assert_eq!(input.line_count(), 2);
}

#[test]
fn line_count_single() {
    let mut input = InputState::new();
    input.buffer = "hello world".into();
    assert_eq!(input.line_count(), 1);
}

#[test]
fn line_count_multiple() {
    let mut input = InputState::new();
    input.buffer = "line1\nline2\nline3".into();
    assert_eq!(input.line_count(), 3);
}

#[test]
fn cursor_line_col_first_line() {
    let mut input = InputState::new();
    input.buffer = "hello\nworld".into();
    input.cursor = 3;
    assert_eq!(input.cursor_line_col(), (0, 3));
}

#[test]
fn cursor_line_col_second_line() {
    let mut input = InputState::new();
    input.buffer = "hello\nworld".into();
    input.cursor = 8;
    assert_eq!(input.cursor_line_col(), (1, 2));
}

#[test]
fn cursor_line_col_at_newline() {
    let mut input = InputState::new();
    input.buffer = "hello\nworld".into();
    input.cursor = 6;
    assert_eq!(input.cursor_line_col(), (1, 0));
}

// -----------------------------------------------------------------------
// completion with /export
// -----------------------------------------------------------------------

#[test]
fn completion_includes_export() {
    let mut cs = CompletionState::new();
    cs.update("/exp");
    assert!(cs.visible);
    assert!(cs.matches.iter().any(|m| m.command == "/export"));
}

// -----------------------------------------------------------------------
// reading_time tests
// -----------------------------------------------------------------------

#[test]
fn reading_time_short() {
    assert!(reading_time("hello world").is_none());
}

#[test]
fn reading_time_medium() {
    let text = "word ".repeat(150);
    let rt = reading_time(&text);
    assert!(rt.is_some());
    assert!(rt.unwrap().contains("words"));
}

#[test]
fn reading_time_long() {
    let text = "word ".repeat(500);
    let rt = reading_time(&text);
    assert!(rt.is_some());
    assert!(rt.unwrap().contains("min read"));
}

// -----------------------------------------------------------------------
// error_suggestions tests
// -----------------------------------------------------------------------

#[test]
fn error_suggestions_connection() {
    let s = error_suggestions("connection refused");
    assert!(!s.is_empty());
    assert!(s.iter().any(|(_, cmd)| cmd.contains("serve")));
}

#[test]
fn error_suggestions_auth() {
    let s = error_suggestions("401 unauthorized");
    assert!(!s.is_empty());
    assert!(s.iter().any(|(label, _)| label.contains("key")));
}

#[test]
fn error_suggestions_rate_limit() {
    let s = error_suggestions("429 too many requests");
    assert!(!s.is_empty());
}

#[test]
fn error_suggestions_unknown() {
    let s = error_suggestions("something weird happened");
    assert!(s.is_empty());
}

// -----------------------------------------------------------------------
// history search (Ctrl+R) tests
// -----------------------------------------------------------------------

#[test]
fn history_search_basic() {
    let history = vec![
        "cargo build".to_string(),
        "cargo test --workspace".to_string(),
        "fix the login bug".to_string(),
    ];
    let mut search = HistorySearch::new();
    search.active = true;
    search.query = "cargo".to_string();
    search.update(&history);
    assert_eq!(search.matches.len(), 2);
    assert_eq!(
        search.current_match(&history),
        Some("cargo test --workspace")
    );
}

#[test]
fn history_search_cycle() {
    let history = vec![
        "alpha one".to_string(),
        "alpha two".to_string(),
        "alpha three".to_string(),
    ];
    let mut search = HistorySearch::new();
    search.query = "alpha".to_string();
    search.update(&history);
    assert_eq!(search.matches.len(), 3);
    assert_eq!(search.current_match(&history), Some("alpha three"));
    search.next_match();
    assert_eq!(search.current_match(&history), Some("alpha two"));
    search.next_match();
    assert_eq!(search.current_match(&history), Some("alpha one"));
    search.next_match();
    assert_eq!(search.current_match(&history), Some("alpha three"));
}

#[test]
fn history_search_no_match() {
    let history = vec!["hello".to_string()];
    let mut search = HistorySearch::new();
    search.query = "xyz".to_string();
    search.update(&history);
    assert!(search.matches.is_empty());
    assert!(search.current_match(&history).is_none());
}

#[test]
fn history_search_accept() {
    let history = vec!["cargo build".to_string(), "cargo test".to_string()];
    let mut search = HistorySearch::new();
    search.active = true;
    search.query = "test".to_string();
    search.update(&history);
    let idx = search.accept();
    assert_eq!(idx, Some(1));
    assert!(!search.active);
}

#[test]
fn history_search_case_insensitive() {
    let history = vec!["Fix THE bug".to_string()];
    let mut search = HistorySearch::new();
    search.query = "fix the".to_string();
    search.update(&history);
    assert_eq!(search.matches.len(), 1);
}

// -----------------------------------------------------------------------
// Command palette tests
// -----------------------------------------------------------------------

#[test]
fn palette_open_shows_all() {
    let mut p = CommandPalette::new();
    p.open();
    assert!(p.active);
    assert_eq!(p.matches.len(), SLASH_COMMANDS.len());
}

#[test]
fn palette_filter() {
    let mut p = CommandPalette::new();
    p.open();
    p.type_char('h');
    p.type_char('e');
    p.type_char('l');
    assert!(p.matches.iter().any(|m| m.command == "/help"));
    assert!(p.matches.len() < SLASH_COMMANDS.len());
}

#[test]
fn palette_navigation() {
    let mut p = CommandPalette::new();
    p.open();
    assert_eq!(p.selected, 0);
    p.select_next();
    assert_eq!(p.selected, 1);
    p.select_prev();
    assert_eq!(p.selected, 0);
    p.select_prev();
    assert_eq!(p.selected, p.matches.len() - 1);
}

#[test]
fn palette_accept() {
    let mut p = CommandPalette::new();
    p.open();
    let cmd = p.accept();
    assert!(cmd.is_some());
    assert!(cmd.unwrap().starts_with('/'));
    assert!(!p.active);
}

#[test]
fn palette_dismiss() {
    let mut p = CommandPalette::new();
    p.open();
    p.type_char('x');
    p.dismiss();
    assert!(!p.active);
    assert!(p.query.is_empty());
}

#[test]
fn palette_backspace() {
    let mut p = CommandPalette::new();
    p.open();
    p.type_char('h');
    p.type_char('e');
    let after_he = p.matches.len();
    p.backspace();
    assert!(p.matches.len() >= after_he);
}

#[test]
fn palette_searches_description() {
    let mut p = CommandPalette::new();
    p.open();
    p.type_char('v');
    p.type_char('e');
    p.type_char('r');
    assert!(p.matches.iter().any(|m| m.command == "/version"));
}

// -----------------------------------------------------------------------
// truncate_str tests
// -----------------------------------------------------------------------

#[test]
fn truncate_short() {
    assert_eq!(truncate_str("hello", 10), "hello");
}

#[test]
fn truncate_long() {
    assert_eq!(truncate_str("hello world", 8), "hello...");
}

/// bug-57ed7f: truncate_str cut by bytes, and panicked when the cut fell
/// inside a multi-byte character.
#[test]
fn truncate_str_cuts_at_a_char_boundary() {
    // 'é' takes bytes 3 and 4, so the old cut at byte 7 - 3 = 4 split it.
    let error = "café café café";
    assert!(!error.is_char_boundary(4));
    assert_eq!(truncate_str(error, 7), "café...");
    assert_eq!(truncate_str("ééééé", 3), "ééé");
    assert_eq!(truncate_str("ééééé", 0), "");
    assert_eq!(truncate_str("éé", 2), "éé");
}

/// bug-57ed7f: the error line gave truncate_str the area's width minus 6,
/// which underflowed on an area narrower than that.
#[test]
fn render_handles_a_narrow_area() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut session = http_chat();
    session.phase = Phase::Error {
        prompt: "hi".to_string(),
        error: "provider error: café closed".to_string(),
    };
    let theme = crate::tui::Theme::default();
    for width in [1, 4, 5, 6, 7, 40] {
        let mut terminal = Terminal::new(TestBackend::new(width, 2)).expect("terminal");
        terminal
            .draw(|frame| super::render::render_viewport(frame, &session, &theme))
            .expect("draw");
    }
}

/// The bottom line of `chat`'s viewport, 100 columns wide.
fn status_line(chat: &ChatSession) -> String {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let theme = crate::tui::Theme::default();
    let mut terminal = Terminal::new(TestBackend::new(100, 4)).expect("terminal");
    terminal
        .draw(|frame| super::render::render_viewport(frame, chat, &theme))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let last = buffer.area.height - 1;
    (0..buffer.area.width)
        .map(|x| buffer[(x, last)].symbol())
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// bug-2f8bf5: while an in-process reply streams, its status line names the
/// model the turn answers with and shows the usage the stream has reported,
/// priced as the turn's usage line will price it; before any usage arrives
/// it shows no spend and no token counts rather than `$0.0000` and `0 in / 0
/// out`.
#[test]
fn a_streamed_reply_shows_the_usage_it_has_reported() {
    use roko_agent::AgentRuntimeEvent;

    let dir = tempfile::tempdir().expect("tempdir");
    let mut chat = session_chat(dir.path());
    if let ChatBackend::Session(agent_session) = &mut chat.backend {
        agent_session.model_selection.backend_slug = "claude-sonnet-4-6".to_string();
    }
    assert_eq!(super::dispatch::answering_model(&chat), "claude-sonnet-4-6");
    chat.streaming = StreamingState::new(super::dispatch::answering_model(&chat));
    chat.phase = Phase::Thinking;

    super::event_loop::take_stream_event(
        &mut chat,
        &AgentRuntimeEvent::MessageDelta {
            text: "Hello".to_string(),
        },
    );
    assert_eq!(chat.phase, Phase::Streaming);
    let before = status_line(&chat);
    assert!(before.ends_with("·  claude-sonnet-4-6"), "{before}");
    assert!(
        !before.contains('$') && !before.contains(" in / "),
        "{before}"
    );

    super::event_loop::take_stream_event(
        &mut chat,
        &AgentRuntimeEvent::TokenUsage {
            input_tokens: 1_200,
            output_tokens: 300,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
        },
    );
    let after = status_line(&chat);
    // 1200 in at $3 and 300 out at $15 a million tokens.
    assert!(
        after.ends_with("$0.0081  ·  1200 in / 300 out  ·  claude-sonnet-4-6"),
        "{after}"
    );
}

// -----------------------------------------------------------------------
// /model atomic switch tests
// -----------------------------------------------------------------------

fn make_session(backend: ChatBackend) -> ChatSession {
    ChatSession {
        phase: Phase::Input,
        input: InputState::new(),
        streaming: StreamingState::new(""),
        cost: CostMeter::new(),
        cost_table: CostTable::from_config(&indexmap::IndexMap::new()).with_defaults(),
        agent_id: "test".to_string(),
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

fn make_agent_session(workdir: std::path::PathBuf) -> ChatAgentSession {
    use crate::model_selection::{EffectiveModelSelection, SelectionSource};
    ChatAgentSession {
        workdir,
        model: "model-original".to_string(),
        model_selection: EffectiveModelSelection {
            requested_model: Some("model-original".to_string()),
            effective_model_key: "model-original".to_string(),
            provider_key: "provider-original".to_string(),
            provider_kind: "anthropic_api".to_string(),
            backend_slug: "backend-original".to_string(),
            source: SelectionSource::ProjectDefault,
            reason: "test fixture".to_string(),
        },
        effort: "medium".to_string(),
        system_prompt: String::new(),
        allowed_tools_csv: String::new(),
        mcp_config: None,
        session_id: None,
        api_history: Vec::new(),
        settings_json: None,
        timeout: None,
        provider_base_url: None,
        provider_api_key_env: None,
        claude_command: None,
        env_passthrough: Vec::new(),
        dangerously_skip_permissions: false,
        spend: crate::chat_session::ChatSpend::off(),
    }
}

#[test]
fn apply_model_switch_rejects_empty_arg() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut session = session_chat(dir.path());
    let err = apply_model_switch(&mut session, "   ").unwrap_err();
    assert!(err.message.contains("empty"));
    assert_eq!(active_model_name(&session), "model-original");
}

#[test]
fn apply_model_switch_session_failure_leaves_selection_untouched() {
    let dir = tempfile::tempdir().expect("tempdir");
    let agent_session = make_agent_session(dir.path().to_path_buf());
    let original_backend = agent_session.model_selection.backend_slug.clone();
    let original_effective = agent_session.model_selection.effective_model_key.clone();
    let original_provider = agent_session.model_selection.provider_key.clone();
    let original_model = agent_session.model.clone();

    let mut session = make_session(ChatBackend::Session(Box::new(agent_session)));

    let err = apply_model_switch(&mut session, "no-such-bogus-model").unwrap_err();
    assert!(!err.message.is_empty(), "error must surface a message");

    let restored = session
        .backend
        .agent_session()
        .expect("agent_session preserved");
    assert_eq!(
        restored.model_selection.backend_slug, original_backend,
        "backend_slug must be unchanged on failure"
    );
    assert_eq!(
        restored.model_selection.effective_model_key, original_effective,
        "effective_model_key must be unchanged on failure"
    );
    assert_eq!(
        restored.model_selection.provider_key, original_provider,
        "provider_key must be unchanged on failure"
    );
    assert_eq!(
        restored.model, original_model,
        "agent_session.model must be unchanged on failure"
    );
}

#[test]
fn session_banner_label_formats_model_and_provider_kind() {
    use crate::model_selection::{EffectiveModelSelection, SelectionSource};
    let selection = EffectiveModelSelection {
        requested_model: None,
        effective_model_key: "claude-sonnet-4-6".to_string(),
        provider_key: "anthropic_prod".to_string(),
        provider_kind: "anthropic-api".to_string(),
        backend_slug: "claude-sonnet-4-6".to_string(),
        source: SelectionSource::ProjectDefault,
        reason: "test".to_string(),
    };
    let label = session_banner_label(&selection);
    assert_eq!(label, "claude-sonnet-4-6 (anthropic-api)");
}

#[test]
fn session_banner_label_with_claude_cli_provider() {
    use crate::model_selection::{EffectiveModelSelection, SelectionSource};
    let selection = EffectiveModelSelection {
        requested_model: Some("claude-opus-4-6".to_string()),
        effective_model_key: "claude-opus-4-6".to_string(),
        provider_key: "claude_cli".to_string(),
        provider_kind: "claude_cli".to_string(),
        backend_slug: "claude-opus-4-6".to_string(),
        source: SelectionSource::CliOverride,
        reason: "cli override".to_string(),
    };
    let label = session_banner_label(&selection);
    assert_eq!(label, "claude-opus-4-6 (claude_cli)");
}

#[test]
fn session_banner_label_with_openai_compat_provider() {
    use crate::model_selection::{EffectiveModelSelection, SelectionSource};
    let selection = EffectiveModelSelection {
        requested_model: Some("gpt-5.4-mini".to_string()),
        effective_model_key: "gpt-5.4-mini".to_string(),
        provider_key: "openai_prod".to_string(),
        provider_kind: "openai_compat".to_string(),
        backend_slug: "gpt-5.4-mini".to_string(),
        source: SelectionSource::ProjectDefault,
        reason: "project default".to_string(),
    };
    let label = session_banner_label(&selection);
    assert_eq!(label, "gpt-5.4-mini (openai_compat)");
}

#[test]
fn session_banner_label_uses_effective_model_key_not_requested() {
    use crate::model_selection::{EffectiveModelSelection, SelectionSource};
    let selection = EffectiveModelSelection {
        requested_model: Some("sonnet".to_string()),
        effective_model_key: "claude-sonnet-4-6".to_string(),
        provider_key: "anthropic_api".to_string(),
        provider_kind: "anthropic_api".to_string(),
        backend_slug: "claude-sonnet-4-6-20250514".to_string(),
        source: SelectionSource::CliOverride,
        reason: "cli override".to_string(),
    };
    let label = session_banner_label(&selection);
    assert_eq!(label, "claude-sonnet-4-6 (anthropic_api)");
    assert!(!label.contains("sonnet ("), "should not use the raw alias");
}

#[test]
fn session_banner_label_with_ollama_provider() {
    use crate::model_selection::{EffectiveModelSelection, SelectionSource};
    let selection = EffectiveModelSelection {
        requested_model: Some("llama3:70b".to_string()),
        effective_model_key: "llama3:70b".to_string(),
        provider_key: "local_ollama".to_string(),
        provider_kind: "ollama".to_string(),
        backend_slug: "llama3:70b".to_string(),
        source: SelectionSource::BuiltInDefault,
        reason: "built-in default".to_string(),
    };
    let label = session_banner_label(&selection);
    assert_eq!(label, "llama3:70b (ollama)");
}

#[test]
fn session_banner_label_with_empty_strings_does_not_panic() {
    use crate::model_selection::{EffectiveModelSelection, SelectionSource};
    let selection = EffectiveModelSelection {
        requested_model: None,
        effective_model_key: String::new(),
        provider_key: String::new(),
        provider_kind: String::new(),
        backend_slug: String::new(),
        source: SelectionSource::BuiltInDefault,
        reason: String::new(),
    };
    let label = session_banner_label(&selection);
    assert_eq!(label, " ()");
}

#[test]
fn session_banner_label_source_does_not_affect_output() {
    use crate::model_selection::{EffectiveModelSelection, SelectionSource};
    let sources = [
        SelectionSource::CliOverride,
        SelectionSource::ProviderOverride,
        SelectionSource::TaskModel,
        SelectionSource::RoleConfig,
        SelectionSource::ProjectDefault,
        SelectionSource::BuiltInDefault,
    ];
    for source in sources {
        let selection = EffectiveModelSelection {
            requested_model: None,
            effective_model_key: "test-model".to_string(),
            provider_key: "test_provider".to_string(),
            provider_kind: "test_kind".to_string(),
            backend_slug: "test-slug".to_string(),
            source,
            reason: "test".to_string(),
        };
        let label = session_banner_label(&selection);
        assert_eq!(
            label, "test-model (test_kind)",
            "label should be independent of source {:?}",
            source
        );
    }
}

#[test]
fn active_model_name_returns_agent_session_model_for_session_dispatch() {
    let workdir = std::path::PathBuf::from("/tmp/test");
    let agent_session = make_agent_session(workdir);
    let session = make_session(ChatBackend::Session(Box::new(agent_session)));
    let name = active_model_name(&session);
    assert_eq!(name, "model-original");
}

#[test]
fn active_model_name_over_http_is_the_backend() {
    assert_eq!(active_model_name(&http_chat()), "HTTP backend");
}

// -----------------------------------------------------------------------
// Slash commands, as a person sees them
// -----------------------------------------------------------------------

/// A chat with the in-process agent session, which bare `roko` runs.
fn session_chat(workdir: &std::path::Path) -> ChatSession {
    let mut agent_session = make_agent_session(workdir.to_path_buf());
    agent_session.system_prompt = "You are roko.".to_string();
    make_session(ChatBackend::Session(Box::new(agent_session)))
}

/// A chat over HTTP, which `roko agent chat` runs against roko serve.
fn http_chat() -> ChatSession {
    make_session(ChatBackend::Http(
        crate::serve_client::HttpChatBackend::new(
            reqwest::Client::new(),
            "test",
            crate::serve_client::ChatEndpoint::Serve("http://127.0.0.1:9".to_string()),
            false,
        ),
    ))
}

/// Run one slash command: the lines it showed, and whether it ends the chat.
fn slash(chat: &mut ChatSession, command: &str) -> (Vec<String>, bool) {
    let theme = crate::tui::Theme::default();
    let mut out: Vec<String> = Vec::new();
    let exit = super::commands::handle_slash_command(command, chat, &mut out, &theme)
        .expect("slash command");
    (out, exit)
}

/// Whether some line shows `text`.
fn shows(out: &[String], text: &str) -> bool {
    out.iter().any(|line| line.contains(text))
}

#[test]
fn slash_commands_on_the_session_change_and_show_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut chat = session_chat(dir.path());

    let (out, exit) = slash(&mut chat, "/model");
    assert!(!exit);
    assert!(
        shows(&out, "config    Current model: model-original"),
        "{out:?}"
    );

    let (out, _) = slash(&mut chat, "/system");
    assert!(
        shows(&out, "Current system prompt (13 chars): You are roko."),
        "{out:?}"
    );
    let (out, _) = slash(&mut chat, "/system be terse");
    assert!(
        shows(&out, "config    System prompt set (8 chars)"),
        "{out:?}"
    );
    let agent = chat.backend.agent_session().expect("agent session");
    assert_eq!(agent.system_prompt, "be terse");
    assert_eq!(chat.system_message.as_deref(), Some("be terse"));

    let (out, _) = slash(&mut chat, "/effort");
    assert!(shows(&out, "config    Current effort: medium"), "{out:?}");
    let (out, _) = slash(&mut chat, "/effort high");
    assert!(shows(&out, "config    Effort set to: high"), "{out:?}");
    let (out, _) = slash(&mut chat, "/effort med");
    assert!(
        shows(
            &out,
            "error     Invalid effort level: med (use low/medium/high/max)"
        ),
        "{out:?}"
    );
    assert_eq!(chat.backend.agent_session().expect("agent").effort, "high");

    let (out, _) = slash(&mut chat, "/tools");
    assert!(shows(&out, "config    Current tools: "), "{out:?}");
    let (out, _) = slash(&mut chat, "/tools Read,Bash");
    assert!(shows(&out, "config    Tools set to: Read,Bash"), "{out:?}");
    assert_eq!(
        chat.backend
            .agent_session()
            .expect("agent")
            .allowed_tools_csv,
        "Read,Bash"
    );

    let (out, _) = slash(&mut chat, "/mcp");
    assert!(shows(&out, "config    No MCP config"), "{out:?}");
    let (out, _) = slash(&mut chat, "/mcp /no/such/mcp.json");
    assert!(
        shows(&out, "error     MCP config not found: /no/such/mcp.json"),
        "{out:?}"
    );

    let (out, _) = slash(&mut chat, "/context");
    assert!(shows(&out, "◆ context  session"), "{out:?}");
    assert!(shows(&out, "model     model-original"), "{out:?}");
    assert!(shows(&out, "provider  anthropic_api"), "{out:?}");
    assert!(shows(&out, "effort    high"), "{out:?}");
    assert!(shows(&out, "tools     2 configured"), "{out:?}");

    let (out, _) = slash(&mut chat, "/provider");
    assert!(
        shows(&out, "provider  model-original (anthropic_api)"),
        "{out:?}"
    );
}

#[test]
fn slash_reset_on_the_session_forgets_the_conversation_and_its_resume() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut chat = session_chat(dir.path());
    chat.backend.agent_session_mut().expect("agent").session_id = Some("sess-1".to_string());
    chat.conversation.push(super::types::ConversationMessage {
        role: "user".to_string(),
        text: "hello".to_string(),
        timestamp: String::new(),
    });
    chat.turn_count = 1;
    chat.last_prompt = Some("hello".to_string());

    let (out, exit) = slash(&mut chat, "/reset");
    assert!(!exit);
    assert!(
        shows(
            &out,
            "config    Session reset: cleared session_id and history"
        ),
        "{out:?}"
    );
    assert!(
        chat.backend
            .agent_session()
            .expect("agent")
            .session_id
            .is_none()
    );
    assert!(chat.conversation.is_empty());
    assert_eq!(chat.turn_count, 0);
    assert!(chat.last_prompt.is_none());
}

#[test]
fn slash_commands_over_http_say_what_the_agent_owns() {
    let mut chat = http_chat();

    let (out, _) = slash(&mut chat, "/model");
    assert!(
        shows(&out, "model     HTTP backend (model set server-side)"),
        "{out:?}"
    );
    let (out, _) = slash(&mut chat, "/model other");
    assert!(
        shows(&out, "model     model switching not supported in HTTP mode"),
        "{out:?}"
    );

    let (out, _) = slash(&mut chat, "/effort");
    assert!(
        shows(
            &out,
            "effort    current: medium  ·  use: low, medium, high, max"
        ),
        "{out:?}"
    );

    let (out, _) = slash(&mut chat, "/provider");
    assert!(
        shows(&out, "provider  HTTP http://127.0.0.1:9 (serve)"),
        "{out:?}"
    );

    let (out, _) = slash(&mut chat, "/context");
    assert!(shows(&out, "provider  roko-serve"), "{out:?}");
    assert!(shows(&out, "agent     test"), "{out:?}");

    let (out, _) = slash(&mut chat, "/history");
    assert!(shows(&out, "◆ history  no turns yet"), "{out:?}");

    let (out, _) = slash(&mut chat, "/reset");
    assert!(shows(&out, "reset     conversation cleared"), "{out:?}");
}

/// Every command of the table is in `/help`, with its use and what it
/// does, and completion and the palette offer it (find-36bfdd).
#[test]
fn every_slash_command_is_in_help_and_completion() {
    let (help, _) = slash(&mut http_chat(), "/help");
    let mut completion = CompletionState::new();
    completion.update("/");
    let mut palette = CommandPalette::new();
    palette.open();

    for command in SLASH_COMMANDS {
        assert!(
            help.iter()
                .any(|line| line.contains(command.usage) && line.contains(command.help)),
            "{} is not in /help: {help:?}",
            command.name
        );
        for (offered, matches) in [
            ("completion", &completion.matches),
            ("palette", &palette.matches),
        ] {
            assert!(
                matches
                    .iter()
                    .any(|m| m.command == command.name && m.description == command.help),
                "{offered} does not offer {}",
                command.name
            );
        }
    }
}

/// Edges a table of commands changed: a word that only starts a command's
/// (`/logout`) is no command, a command given words it does not take runs
/// as itself, and one that needs an argument says how to use it.
#[test]
fn slash_commands_are_found_by_their_word() {
    let mut chat = http_chat();
    let (out, _) = slash(&mut chat, "/logout");
    assert!(shows(&out, "command: /logout"), "{out:?}");
    let (out, _) = slash(&mut chat, "/file");
    assert!(shows(&out, "usage     /file <path>"), "{out:?}");
    let (out, _) = slash(&mut chat, "/config set");
    assert!(shows(&out, "usage: /config set <key> <value>"), "{out:?}");
    let (out, _) = slash(&mut chat, "/agent list");
    assert!(shows(&out, "current   test"), "{out:?}");
    let (out, exit) = slash(&mut chat, "/q");
    assert!(exit && out.is_empty(), "{out:?}");
}

#[test]
fn slash_commands_shared_by_every_chat() {
    let dir = tempfile::tempdir().expect("tempdir");
    for mut chat in [session_chat(dir.path()), http_chat()] {
        let (out, _) = slash(&mut chat, "/compact");
        assert!(shows(&out, "compact   on"), "{out:?}");
        let (out, _) = slash(&mut chat, "/quiet");
        assert!(shows(&out, "quiet     usage line on"), "{out:?}");
        let (out, _) = slash(&mut chat, "/retry");
        assert!(
            shows(&out, "retry     no previous message to retry"),
            "{out:?}"
        );
        let (out, _) = slash(&mut chat, "/cost");
        assert!(shows(&out, "◆ cost  session summary"), "{out:?}");
        let (out, _) = slash(&mut chat, "/export");
        assert!(shows(&out, "export    no messages to export"), "{out:?}");
        let (out, _) = slash(&mut chat, "/agent");
        assert!(shows(&out, "current   test"), "{out:?}");
        let (out, _) = slash(&mut chat, "/nope");
        assert!(
            shows(&out, "command   command: /nope  ·  try /help"),
            "{out:?}"
        );
        let (out, _) = slash(&mut chat, "/help");
        assert!(shows(&out, "◆ help  session & display"), "{out:?}");
        assert!(shows(&out, "/changes"), "{out:?}");
        let (out, _) = slash(&mut chat, "/clear");
        assert_eq!(out, vec![String::new(); 3]);
        let (_, exit) = slash(&mut chat, "/quit");
        assert!(exit);
        assert_eq!(chat.phase, Phase::Done);
    }
}

// -----------------------------------------------------------------------
// One engine for every chat
// -----------------------------------------------------------------------

/// A turn runs on a copy of the agent session: what it learned, the
/// Claude CLI's resume id and an API provider's conversation, comes back
/// into the chat's session, so the next turn remembers it. Before, only the
/// resume id did, and an API-provider chat forgot every turn.
#[test]
fn a_turn_carries_its_conversation_into_the_next() {
    use roko_core::foundation::{ChatMessage, MessageRole};

    let dir = tempfile::tempdir().expect("tempdir");
    let mut chat = session_chat(dir.path());
    let mut result = turn_result_to_dispatch_result(crate::chat_session::TurnResult {
        text: "hi there".to_string(),
        model: "model-original".to_string(),
        input_tokens: 3,
        output_tokens: 2,
        tool_calls: Vec::new(),
        session_id: Some("sess-2".to_string()),
        duration: Duration::from_millis(5),
        cancelled: false,
    });
    result.api_history = Some(vec![
        ChatMessage {
            role: MessageRole::User,
            content: "hello".to_string(),
        },
        ChatMessage {
            role: MessageRole::Assistant,
            content: "hi there".to_string(),
        },
    ]);

    super::event_loop::record_turn(&mut chat, &mut result, String::new());

    let agent = chat.backend.agent_session().expect("agent session");
    assert_eq!(agent.session_id.as_deref(), Some("sess-2"));
    assert_eq!(agent.api_history.len(), 2);
    assert_eq!(chat.turn_count, 1);
    assert_eq!(chat.conversation.last().expect("reply").text, "hi there");
    assert_eq!((chat.cost.input_tokens, chat.cost.output_tokens), (3, 2));
}

/// The two commands whose session answer was wrong: `/model <name>` set
/// only the label, so the next turn still ran the old model, and `/history`
/// read the API history, empty for a Claude CLI session however many turns
/// it had. Now `/model` switches the model turns run on, and `/history`
/// shows the chat's own conversation whatever the backend.
#[test]
fn slash_model_switches_the_turns_model_and_history_shows_every_turn() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("roko.toml"),
        r#"
[providers.alpha]
kind = "openai_compat"
base_url = "http://127.0.0.1:9/v1"
api_key_env = "ALPHA_KEY"

[models.alpha-small]
provider = "alpha"
slug = "alpha-small-v2"
"#,
    )
    .expect("write roko.toml");
    let mut chat = session_chat(dir.path());

    let (out, _) = slash(&mut chat, "/model alpha-small");
    assert!(
        shows(&out, "config    Model set to: alpha-small"),
        "{out:?}"
    );
    let agent = chat.backend.agent_session().expect("agent");
    assert_eq!(agent.model_selection.effective_model_key, "alpha-small");
    assert_eq!(agent.model_selection.backend_slug, "alpha-small-v2");

    chat.conversation.push(super::types::ConversationMessage {
        role: "user".to_string(),
        text: "hello".to_string(),
        timestamp: String::new(),
    });
    chat.turn_count = 1;
    let (out, _) = slash(&mut chat, "/history");
    assert!(shows(&out, "◆ history  1 turns"), "{out:?}");
    assert!(shows(&out, "#1 user"), "{out:?}");
}

/// `roko agent chat --provider <p>` chats in process on one of the
/// provider's models: `--model` when it is one, else `[agent]
/// default_model` when it is one, else the provider's first; a provider
/// with no model is refused with how to add one.
#[test]
fn an_agent_chat_on_a_provider_runs_one_of_its_models() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("roko.toml"),
        r#"
[agent]
default_model = "beta-big"

[providers.alpha]
kind = "openai_compat"
base_url = "http://127.0.0.1:9/v1"
api_key_env = "ALPHA_KEY"

[providers.beta]
kind = "openai_compat"
base_url = "http://127.0.0.1:9/v1"
api_key_env = "BETA_KEY"

[models.alpha-small]
provider = "alpha"
slug = "alpha-small"

[models.alpha-large]
provider = "alpha"
slug = "alpha-large"

[models.beta-big]
provider = "beta"
slug = "beta-big"
"#,
    )
    .expect("write roko.toml");
    let workdir = dir.path().to_path_buf();
    let model_of = |provider: &str, model: Option<&str>| {
        let (agent_session, _) =
            super::session::build_agent_session(workdir.clone(), Some(provider), model)
                .expect("agent session");
        agent_session.model_selection.effective_model_key
    };

    assert_eq!(model_of("beta", None), "beta-big");
    assert_eq!(model_of("alpha", None), "alpha-large");
    assert_eq!(model_of("alpha", Some("alpha-small")), "alpha-small");
    assert_eq!(model_of("alpha", Some("beta-big")), "alpha-large");

    let refused = super::session::build_agent_session(workdir.clone(), Some("gamma"), None)
        .expect_err("no gamma model");
    assert!(
        refused
            .to_string()
            .contains("no model configured for provider 'gamma'"),
        "{refused}"
    );
}

/// A workspace whose `roko.toml` sets `budget` lines and a `claude_cli`
/// provider, `mock`, whose command is a fake `claude` that adds a line to
/// `ran` each time it runs and answers "ok" for $0.01. Its costs log holds
/// one call today that cost `spent_today_usd`.
fn spend_capped_workspace(budget: &str, spent_today_usd: f64) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let ran = dir.path().join("ran");
    let script = dir.path().join("claude-fake.sh");
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
cat >/dev/null
echo run >> '{ran}'
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"sess-cap","model":"mock-chat","tools":[]}}'
printf '%s\n' '{{"type":"assistant","subtype":"message","message":{{"content":[{{"type":"text","text":"ok"}}]}}}}'
printf '%s\n' '{{"type":"result","session_id":"sess-cap","is_error":false,"total_cost_usd":0.01,"usage":{{"input_tokens":10,"output_tokens":2}}}}'
"#,
            ran = ran.display()
        ),
    )
    .expect("write the fake claude");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod the fake claude");
    }
    std::fs::write(
        dir.path().join("roko.toml"),
        format!(
            "schema_version = 2\nconfig_version = 2\n\n[budget]\n{budget}\n\n[agent]\n\
             default_model = \"mock-chat\"\n\n[providers.mock]\nkind = \"claude_cli\"\n\
             command = \"{}\"\n\n[models.mock-chat]\nprovider = \"mock\"\nslug = \"mock-chat\"\n\
             max_output = 4096\n",
            script.display()
        ),
    )
    .expect("write roko.toml");
    if spent_today_usd > 0.0 {
        // Today's and tomorrow's: the turn reads the clock's day, which may
        // be tomorrow by then (CONTRIBUTING, "The clock").
        let now = chrono::Utc::now();
        let rows = [now, now + chrono::Duration::days(1)]
            .iter()
            .map(|at| {
                serde_json::json!({
                    "timestamp": at.to_rfc3339(),
                    "model": "claude-sonnet-4-6", "provider": "claude_cli",
                    "role": "implementer", "plan_id": "earlier-plan", "task_id": "T1",
                    "complexity_band": "focused", "input_tokens": 1000, "output_tokens": 200,
                    "cached_tokens": 0, "cost_usd": spent_today_usd, "duration_ms": 1000,
                    "success": true, "session_id": "", "priced": true,
                })
                .to_string()
                    + "\n"
            })
            .collect::<String>();
        let learn = dir.path().join(".roko/learn");
        std::fs::create_dir_all(&learn).expect("learn dir");
        std::fs::write(learn.join("costs.jsonl"), rows).expect("costs log");
    }
    dir
}

/// bug-219ca7: once today's spend reaches `budget.max_daily_usd`, a chat turn is
/// refused before its model is called, on the Claude CLI and on an API
/// provider alike, and the turn leaves the conversation as it was.
#[tokio::test(flavor = "current_thread")]
async fn a_spent_day_refuses_a_chat_turn() {
    let dir = spend_capped_workspace("max_daily_usd = 1.0", 1.0);
    let (mut session, _) =
        super::session::build_agent_session(dir.path().to_path_buf(), Some("mock"), None)
            .expect("agent session");
    let (tx, _rx) = tokio::sync::mpsc::channel(64);
    let refused = session
        .send_turn_streaming("hi", tx)
        .await
        .expect_err("the day is spent");
    assert!(
        refused.to_string().contains("budget.max_daily_usd"),
        "{refused}"
    );
    let refused = session
        .send_turn_api("hi")
        .await
        .expect_err("the day is spent");
    assert!(
        refused.to_string().contains("budget.max_daily_usd"),
        "{refused}"
    );
    assert!(
        !dir.path().join("ran").exists(),
        "the model was never called"
    );
    assert!(session.api_history.is_empty(), "{:?}", session.api_history);
}

/// gap-027d52: `budget.max_session_usd` caps one chat session: the turn that
/// spends it runs, and the next is refused before its model is called. The
/// session's spend survives the copy each turn runs on.
#[tokio::test(flavor = "current_thread")]
async fn a_chat_session_stops_at_its_session_cap() {
    let dir = spend_capped_workspace("max_session_usd = 0.01", 0.0);
    let (session, _) =
        super::session::build_agent_session(dir.path().to_path_buf(), Some("mock"), None)
            .expect("agent session");
    let (tx, _rx) = tokio::sync::mpsc::channel(64);
    let mut first = session.clone();
    first
        .send_turn_streaming("hi", tx.clone())
        .await
        .expect("the first turn runs");
    let mut second = session.clone();
    let refused = second
        .send_turn_streaming("again", tx)
        .await
        .expect_err("the session spent its cap");
    assert!(
        refused.to_string().contains("budget.max_session_usd"),
        "{refused}"
    );
    let runs = std::fs::read_to_string(dir.path().join("ran")).expect("the first turn ran");
    assert_eq!(runs.lines().count(), 1, "{runs}");
}

/// TQ-10: a Claude CLI chat turn's cost reaches `.roko/learn/costs.jsonl`,
/// where the daily ceiling reads it, so a turn that spends the day refuses
/// the next one before its model is called: the next turn of the same
/// session, and the first turn of a new session, which has spent nothing
/// itself. (`two_processes_rows_count_once_toward_the_day`, in roko-learn,
/// has another process's rows count.)
#[tokio::test(flavor = "current_thread")]
async fn a_chat_turns_own_spend_counts_toward_the_day() {
    let dir = spend_capped_workspace("max_daily_usd = 0.01", 0.0);
    let (session, _) =
        super::session::build_agent_session(dir.path().to_path_buf(), Some("mock"), None)
            .expect("agent session");
    let (tx, _rx) = tokio::sync::mpsc::channel(64);
    let mut first = session.clone();
    first
        .send_turn_streaming("hi", tx.clone())
        .await
        .expect("the first turn runs");
    let rows = std::fs::read_to_string(dir.path().join(".roko/learn/costs.jsonl"))
        .expect("the first turn's cost row");
    let rows: Vec<serde_json::Value> = rows
        .lines()
        .map(|line| serde_json::from_str(line).expect("a cost row"))
        .collect();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["role"], "chat", "{rows:?}");
    assert!(
        (rows[0]["cost_usd"].as_f64().unwrap_or_default() - 0.01).abs() < 1e-6,
        "{rows:?}"
    );

    let mut second = session.clone();
    let refused = second
        .send_turn_streaming("again", tx.clone())
        .await
        .expect_err("the first turn spent the day");
    assert!(
        refused.to_string().contains("budget.max_daily_usd"),
        "{refused}"
    );
    let (mut other, _) =
        super::session::build_agent_session(dir.path().to_path_buf(), Some("mock"), None)
            .expect("another session");
    let refused = other
        .send_turn_streaming("hi", tx)
        .await
        .expect_err("the other session's turn spent the day");
    assert!(
        refused.to_string().contains("budget.max_daily_usd"),
        "{refused}"
    );
    let runs = std::fs::read_to_string(dir.path().join("ran")).expect("the first turn ran");
    assert_eq!(runs.lines().count(), 1, "{runs}");
}
