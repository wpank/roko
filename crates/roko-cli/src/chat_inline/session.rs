//! Session construction, persistence, model helpers, and history.

use std::io::Write as _;
use std::time::Instant;

use super::types::{ChatBackend, ChatInlineDispatchError, ChatSession, SessionSnapshot};
use super::types::{DispatchResult, ToolOutput};
use crate::chat_session::ChatAgentSession;

use roko_learn::cost_table::CostTable;

// ---------------------------------------------------------------------------
// History persistence
// ---------------------------------------------------------------------------

/// Path to the persistent chat history file.
pub(crate) fn history_path() -> std::path::PathBuf {
    roko_fs::RokoLayout::for_project(
        std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
    )
    .chat_history_path()
}

/// Load history entries from disk (one per line, last 500).
pub(crate) fn load_history() -> Vec<String> {
    let path = history_path();
    match std::fs::read_to_string(&path) {
        Ok(content) => content
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| l.replace("\\n", "\n"))
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Append a single history entry to disk.
pub(crate) fn save_history_entry(entry: &str) {
    let path = history_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let escaped = entry.replace('\n', "\\n");
        let _ = writeln!(f, "{escaped}");
    }
    // Trim to 500 entries periodically
    if let Ok(content) = std::fs::read_to_string(&path) {
        let lines: Vec<&str> = content.lines().collect();
        if lines.len() > 600 {
            let trimmed: Vec<&str> = lines[lines.len() - 500..].to_vec();
            let _ = std::fs::write(&path, trimmed.join("\n") + "\n");
        }
    }
}

// ---------------------------------------------------------------------------
// Session auto-save
// ---------------------------------------------------------------------------

/// Directory for session snapshots.
fn sessions_dir() -> std::path::PathBuf {
    roko_fs::RokoLayout::for_project(
        std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
    )
    .chat_sessions_dir()
}

/// Save current session state to disk.
pub(crate) fn save_session(session: &ChatSession) {
    if session.conversation.is_empty() {
        return;
    }
    let dir = sessions_dir();
    let _ = std::fs::create_dir_all(&dir);
    let first_user = session
        .conversation
        .iter()
        .find(|m| m.role == "user")
        .map(|m| {
            let s = m.text.replace('\n', " ");
            if s.len() > 80 {
                format!("{}...", &s[..77])
            } else {
                s
            }
        });
    let snapshot = SessionSnapshot {
        turn_count: session.turn_count,
        total_cost: session.cost.total_cost,
        input_tokens: session.cost.input_tokens,
        output_tokens: session.cost.output_tokens,
        model: active_model_name(session),
        agent_id: session.agent_id.clone(),
        messages: session.conversation.clone(),
        system_message: active_system_prompt(session),
        saved_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        first_user_message: first_user,
    };
    let path = dir.join("last.json");
    let _ = std::fs::write(
        &path,
        serde_json::to_string_pretty(&snapshot).unwrap_or_default(),
    );
}

/// Load the last session summary (not full restore -- just for display).
pub(crate) fn load_last_session_summary() -> Option<(String, u32, f64, String)> {
    let path = sessions_dir().join("last.json");
    let content = std::fs::read_to_string(&path).ok()?;
    let snap: SessionSnapshot = serde_json::from_str(&content).ok()?;
    let saved_at = snap.saved_at;
    let topic = snap.first_user_message.unwrap_or_default();
    Some((saved_at, snap.turn_count, snap.total_cost, topic))
}

// ---------------------------------------------------------------------------
// Model / session helpers
// ---------------------------------------------------------------------------

pub(crate) fn active_model_name(session: &ChatSession) -> String {
    match &session.backend {
        ChatBackend::Session(agent_session) => agent_session.model.clone(),
        ChatBackend::Http(_) => "HTTP backend".to_string(),
    }
}

/// Format the resolved model selection for display in the startup banner.
///
/// Returns a compact label like `"claude-sonnet-4-6 (claude-cli)"` that reflects
/// what dispatch will actually use, not what auth detection reported upstream.
pub(crate) fn session_banner_label(
    selection: &crate::model_selection::EffectiveModelSelection,
) -> String {
    format!(
        "{} ({})",
        selection.effective_model_key, selection.provider_kind
    )
}

pub(crate) fn active_system_prompt(session: &ChatSession) -> Option<String> {
    session
        .backend
        .agent_session()
        .map(|agent_session| agent_session.system_prompt.clone())
        .or_else(|| session.system_message.clone())
}

/// Get the current model name for display.
pub(crate) fn current_model_name(session: &ChatSession) -> String {
    active_model_name(session)
}

// ---------------------------------------------------------------------------
// Model switching
// ---------------------------------------------------------------------------

/// Apply a `/model <arg>` switch atomically.
///
/// The new model is first resolved against the agent session's workdir
/// config, so a successful return guarantees a fresh
/// `EffectiveModelSelection`. Both `agent_session.model` and
/// `agent_session.model_selection` are then committed together. On failure
/// neither field is touched and the caller surfaces a single error to the
/// user. A chat over HTTP has no model of its own to switch: the agent sets
/// it where it runs.
pub(crate) fn apply_model_switch(
    session: &mut ChatSession,
    arg: &str,
) -> Result<String, super::types::ModelSwitchError> {
    use super::types::ModelSwitchError;
    let arg = arg.trim();
    if arg.is_empty() {
        return Err(ModelSwitchError::new("model name cannot be empty"));
    }

    match &mut session.backend {
        ChatBackend::Http(_) => Err(ModelSwitchError::new(
            "model switching not supported in HTTP mode",
        )),
        ChatBackend::Session(agent_session) => {
            let next_selection = resolve_model_selection_for_workdir(&agent_session.workdir, arg)
                .map_err(|err| ModelSwitchError::new(err.to_string()))?;
            agent_session.model = next_selection.effective_model_key.clone();
            agent_session.model_selection = next_selection.clone();
            Ok(next_selection.effective_model_key)
        }
    }
}

/// Re-resolve the effective model for `workdir` with `requested` as the
/// CLI override. Mirrors the construction-time call site.
fn resolve_model_selection_for_workdir(
    workdir: &std::path::Path,
    requested: &str,
) -> Result<crate::model_selection::EffectiveModelSelection, crate::model_selection::Error> {
    let resolved = match crate::config::load_resolved_config(workdir) {
        Ok(resolved) => resolved.config,
        Err(_) => crate::config::Config::default(),
    };
    let mut model_config = roko_core::config::schema::RokoConfig::default();
    model_config.providers.extend(resolved.providers.clone());
    model_config.models.extend(resolved.models.clone());
    if let Some(model) = resolved.agent.model.clone() {
        model_config.agent.default_model = model;
    }
    let role = {
        let role = resolved.prompt.role.trim();
        (!role.is_empty()).then(|| role.to_string())
    };
    crate::model_selection::resolve_effective_model(
        Some(requested.to_string()),
        None,
        role,
        &model_config,
        None,
    )
}

// ---------------------------------------------------------------------------
// Session construction helpers
// ---------------------------------------------------------------------------

pub(crate) fn turn_result_to_dispatch_result(
    turn: crate::chat_session::TurnResult,
) -> DispatchResult {
    DispatchResult {
        text: turn.text,
        model: turn.model,
        input_tokens: Some(turn.input_tokens),
        output_tokens: Some(turn.output_tokens),
        tool_outputs: turn
            .tool_calls
            .into_iter()
            .map(|tool_call| ToolOutput {
                tool_name: Some(tool_call.name),
                content: if tool_call.input_abbrev.is_empty() {
                    if tool_call.success {
                        "done".to_string()
                    } else {
                        "failed".to_string()
                    }
                } else {
                    tool_call.input_abbrev
                },
            })
            .collect(),
        session_id: turn.session_id,
        api_history: None,
        reasoning: None,
    }
}

// ---------------------------------------------------------------------------
// Utility helpers
// ---------------------------------------------------------------------------

/// Thinking phase label based on elapsed time.
pub(crate) fn thinking_label(elapsed_s: f64) -> &'static str {
    if elapsed_s < 2.0 {
        "Connecting..."
    } else if elapsed_s < 8.0 {
        "Thinking..."
    } else if elapsed_s < 15.0 {
        "Still thinking..."
    } else {
        "Deep in thought..."
    }
}

/// Truncate a string to fit within `max` columns, adding "..." if needed.
/// It counts characters, so a cut never falls inside a multi-byte character.
pub(crate) fn truncate_str(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else if max > 3 {
        let head: String = s.chars().take(max - 3).collect();
        format!("{head}...")
    } else {
        s.chars().take(max).collect()
    }
}

pub(crate) fn preview_text(text: &str, max_chars: usize) -> String {
    let mut chars = text
        .chars()
        .map(|c| if matches!(c, '\n' | '\r') { ' ' } else { c });
    let preview: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{preview}...")
    } else {
        preview
    }
}

pub(crate) fn format_time(instant: Instant) -> String {
    // Use system time offset from session start
    let now = chrono::Local::now();
    let _ = instant; // we use wall clock, not the instant
    now.format("%-I:%M %p").to_string()
}

/// Build the in-process agent session for a chat in `workdir`, with the cost
/// table its turns are priced by. Its model is the workspace's, by the usual
/// precedence; with `provider` (`roko agent chat --provider`), it is one of
/// that provider's models: `model` when it is one, else `[agent]
/// default_model` when it is one, else the provider's first model by key.
pub(crate) fn build_agent_session(
    workdir: std::path::PathBuf,
    provider: Option<&str>,
    model: Option<&str>,
) -> std::result::Result<(ChatAgentSession, CostTable), ChatInlineDispatchError> {
    let resolved = crate::config::load_resolved_config(&workdir)
        .map_err(|source| ChatInlineDispatchError::ConfigLoad { source })?;
    let config = resolved.config;

    let model_config = roko_core::config::loader::load_config_unified(&workdir).unwrap_or_default();

    let cost_table = CostTable::from_config(&model_config.billed_models()).with_defaults();
    let role = {
        let role = config.prompt.role.trim();
        (!role.is_empty()).then(|| role.to_string())
    };
    let requested = match provider {
        None => model.map(str::to_string),
        Some(provider) => {
            let of_provider = |key: &str| {
                model_config
                    .models
                    .get(key)
                    .is_some_and(|profile| profile.provider == provider)
            };
            if !model_config
                .models
                .values()
                .any(|profile| profile.provider == provider)
            {
                return Err(ChatInlineDispatchError::NoModelForProvider {
                    provider: provider.to_string(),
                });
            }
            [model, Some(model_config.agent.default_model.as_str())]
                .into_iter()
                .flatten()
                .find(|key| of_provider(key))
                .map(str::to_string)
        }
    };
    let selection = crate::model_selection::resolve_effective_model(
        requested,
        None,
        role,
        &model_config,
        provider.map(str::to_string),
    )
    .map_err(|source| ChatInlineDispatchError::ModelSelection { source })?;
    let agent_session = ChatAgentSession::new(&config, workdir, selection)
        .map_err(|source| ChatInlineDispatchError::ChatSessionInit { source })?;

    tracing::debug!(
        model = %agent_session.model_selection.effective_model_key,
        provider = %agent_session.model_selection.provider_key,
        source = %agent_session.model_selection.source,
        "resolved effective model for chat session"
    );

    Ok((agent_session, cost_table))
}
