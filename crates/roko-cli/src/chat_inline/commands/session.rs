//! The chat's own commands: the conversation, its cost and display, and the
//! agent session's settings.
//!
//! `/system`, `/model`, `/effort`, `/tools`, `/mcp`, `/context` and `/reset`
//! show and change the in-process agent session, in its words ("config ...").
//! A chat over HTTP has no agent session: the agent's settings live where it
//! runs, and these commands show what the chat itself holds instead.

use ratatui::text::Line;
use serde_json::json;

use super::{config_line, end_line, error_line, shell_output, unknown_command};
use crate::chat_inline::scrollback::Scrollback;
use crate::chat_inline::session::{
    active_model_name, apply_model_switch, current_model_name, preview_text, session_banner_label,
};
use crate::chat_inline::types::{ChatBackend, ChatSession, Phase};
use crate::inline::primitives::CostMeter;
use crate::inline::styled;
use crate::serve_client::ChatEndpoint;
use crate::tui::Theme;

/// `/system [text]`: show or set the system prompt.
pub(super) fn system(
    arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if let ChatBackend::Session(agent) = &mut session.backend {
        let message = if arg.is_empty() {
            format!(
                "Current system prompt ({} chars): {}",
                agent.system_prompt.chars().count(),
                preview_text(&agent.system_prompt, 200)
            )
        } else {
            agent.system_prompt = arg.to_string();
            format!("System prompt set ({} chars)", arg.chars().count())
        };
        session.system_message = Some(agent.system_prompt.clone());
        return config_line(term, theme, &message);
    }
    if !arg.is_empty() {
        session.system_message = Some(arg.to_string());
        return term.push_lines(&[styled::continuation(theme, "system", "set", Some(arg))]);
    }
    match &session.system_message {
        Some(message) => term.push_lines(&[styled::continuation(theme, "system", message, None)]),
        None => term.push_lines(&[styled::continuation(
            theme,
            "system",
            "no system message set",
            Some("/system <text>"),
        )]),
    }
}

/// `/model [name]`: show the model, or switch to another
/// ([`apply_model_switch`], which an HTTP chat refuses).
pub(super) fn model(
    arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if arg.is_empty() {
        return match &session.backend {
            ChatBackend::Session(_) => config_line(
                term,
                theme,
                &format!("Current model: {}", active_model_name(session)),
            ),
            ChatBackend::Http(_) => term.push_lines(&[styled::continuation(
                theme,
                "model",
                "HTTP backend (model set server-side)",
                None,
            )]),
        };
    }
    match apply_model_switch(session, arg) {
        Ok(model) => config_line(term, theme, &format!("Model set to: {model}")),
        Err(error) => {
            term.push_lines(&[styled::continuation(theme, "model", &error.message, None)])
        }
    }
}

/// `/effort [level]`: show or set the reasoning effort.
pub(super) fn effort(
    arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if let Some(agent) = session.backend.agent_session_mut() {
        return match arg {
            "" => config_line(term, theme, &format!("Current effort: {}", agent.effort)),
            "low" | "medium" | "high" | "max" => {
                agent.effort = arg.to_string();
                config_line(term, theme, &format!("Effort set to: {arg}"))
            }
            other => error_line(
                term,
                theme,
                &format!("Invalid effort level: {other} (use low/medium/high/max)"),
            ),
        };
    }
    let line = match arg {
        "" => styled::continuation(
            theme,
            "effort",
            "current: medium",
            Some("use: low, medium, high, max"),
        ),
        "low" | "medium" | "med" | "high" | "max" => {
            styled::continuation(theme, "effort", &format!("set to {arg}"), None)
        }
        _ => styled::continuation(
            theme,
            "effort",
            &format!("unknown level: {arg}"),
            Some("use: low, medium, high, max"),
        ),
    };
    term.push_lines(&[line])
}

/// `/tools [names]`: show or set the tools the agent session allows. Over
/// HTTP, `/tools` lists roko's builtin tools.
pub(super) fn tools(
    arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if let Some(agent) = session.backend.agent_session_mut() {
        if arg.is_empty() {
            return config_line(
                term,
                theme,
                &format!("Current tools: {}", agent.allowed_tools_csv),
            );
        }
        agent.allowed_tools_csv = arg.to_string();
        return config_line(term, theme, &format!("Tools set to: {arg}"));
    }
    if !arg.is_empty() {
        return unknown_command(term, theme, &format!("/tools {arg}"));
    }
    use roko_std::tool::builtin::BUILTIN_TOOL_NAMES;

    let names = BUILTIN_TOOL_NAMES.as_slice();
    let mut lines = vec![styled::section_start(
        theme,
        "tools",
        &format!("{} builtin tools", names.len()),
        None,
    )];
    for chunk in names.chunks(4) {
        lines.push(styled::continuation(theme, "tool", &chunk.join("  "), None));
    }
    lines.push(styled::section_end(
        theme,
        "tip",
        "resolved from roko-std builtins",
    ));
    term.push_lines(&lines)
}

/// `/mcp [path]`: show or set the agent session's MCP config. Over HTTP,
/// `/mcp` (or `/mcp reload`) lists the servers of the workspace's MCP config.
pub(super) fn mcp(
    arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if let Some(agent) = session.backend.agent_session_mut() {
        if arg.is_empty() {
            let status = match &agent.mcp_config {
                Some(path) => format!("MCP config: {}", path.display()),
                None => "No MCP config".to_string(),
            };
            return config_line(term, theme, &status);
        }
        let path = std::path::PathBuf::from(arg);
        if !path.exists() {
            return error_line(
                term,
                theme,
                &format!("MCP config not found: {}", path.display()),
            );
        }
        agent.mcp_config = Some(path.clone());
        return config_line(
            term,
            theme,
            &format!("MCP config set to: {}", path.display()),
        );
    }
    if !arg.is_empty() && arg != "reload" {
        return unknown_command(term, theme, &format!("/mcp {arg}"));
    }
    let reload = arg == "reload";
    let candidates = [".roko/mcp.json", ".roko/mcp.toml", "mcp.json"];
    let Some(path) = candidates
        .iter()
        .copied()
        .find(|path| std::path::Path::new(path).exists())
    else {
        return term.push_lines(&[
            styled::section_start(theme, "mcp", "not configured", None),
            styled::continuation(theme, "hint", "set agent.mcp_config in roko.toml", None),
            styled::section_end(theme, "docs", "see: roko config show"),
        ]);
    };
    let mut lines = vec![
        styled::section_start(
            theme,
            "mcp",
            if reload { "reloaded" } else { "configured" },
            None,
        ),
        styled::continuation(theme, "config", path, None),
    ];
    if path.ends_with(".json")
        && let Ok(raw) = std::fs::read_to_string(path)
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(servers) = value.get("mcpServers").and_then(|s| s.as_object())
    {
        for name in servers.keys() {
            lines.push(styled::continuation(
                theme,
                "server",
                name,
                Some("configured"),
            ));
        }
    }
    lines.push(styled::section_end(
        theme,
        "tip",
        "use --mcp-config in roko.toml to override",
    ));
    term.push_lines(&lines)
}

/// `/context`: what the chat runs with.
pub(super) fn context(
    _arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let model = current_model_name(session);
    match &session.backend {
        ChatBackend::Session(agent) => {
            let mcp = agent
                .mcp_config
                .as_ref()
                .map_or_else(|| "none".to_string(), |path| path.display().to_string());
            let tools = agent
                .allowed_tools_csv
                .split(',')
                .filter(|tool| !tool.is_empty())
                .count();
            term.push_lines(&[
                styled::section_start(theme, "context", "session", None),
                styled::continuation(theme, "workdir", &agent.workdir.display().to_string(), None),
                styled::continuation(theme, "model", &model, None),
                styled::continuation(
                    theme,
                    "provider",
                    &agent.model_selection.provider_kind,
                    None,
                ),
                styled::continuation(theme, "effort", &agent.effort, None),
                styled::continuation(theme, "tools", &format!("{tools} configured"), None),
                styled::continuation(theme, "mcp", &mcp, None),
                styled::continuation(
                    theme,
                    "api turns",
                    &agent.api_history.len().to_string(),
                    None,
                ),
                styled::continuation(theme, "system", &system_preview(&agent.system_prompt), None),
            ])
        }
        ChatBackend::Http(http) => {
            let provider = match http.endpoint() {
                ChatEndpoint::Sidecar(_) => "agent-sidecar",
                ChatEndpoint::Serve(_) => "roko-serve",
            };
            let workdir = std::env::current_dir()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|_| ".".to_string());
            let mcp = [".roko/mcp.json", ".roko/mcp.toml"]
                .into_iter()
                .find(|path| std::path::Path::new(path).exists())
                .unwrap_or("none");
            let system = session
                .system_message
                .as_deref()
                .filter(|message| !message.is_empty())
                .map_or_else(|| "(none)".to_string(), system_preview);
            let total_tokens = session.cost.input_tokens + session.cost.output_tokens;
            let tool_count = roko_std::tool::builtin::BUILTIN_TOOL_NAMES.len();
            term.push_lines(&[
                styled::section_start(theme, "context", "session", None),
                styled::continuation(theme, "workdir", &workdir, None),
                styled::continuation(theme, "model", &model, None),
                styled::continuation(theme, "provider", provider, None),
                styled::continuation(theme, "agent", &session.agent_id, None),
                styled::continuation(theme, "turns", &session.turn_count.to_string(), None),
                styled::continuation(
                    theme,
                    "history",
                    &format!("{} entries", session.input.history.len()),
                    None,
                ),
                styled::continuation(theme, "tools", &format!("{tool_count} available"), None),
                styled::continuation(theme, "mcp", mcp, None),
                styled::continuation(theme, "tokens", &total_tokens.to_string(), None),
                styled::continuation(theme, "system", &system, None),
                styled::section_end(
                    theme,
                    "cost",
                    &format!("${:.4}", session.cost.total_cost.max(0.0)),
                ),
            ])
        }
    }
}

/// A system prompt's first 200 characters, with its length when it is
/// longer; `(none)` for an empty one.
fn system_preview(prompt: &str) -> String {
    let chars = prompt.chars().count();
    match chars {
        0 => "(none)".to_string(),
        1..=200 => prompt.replace(['\n', '\r'], " "),
        _ => {
            let head: String = prompt.chars().take(200).collect();
            format!("{}... [{chars} chars]", head.replace(['\n', '\r'], " "))
        }
    }
}

/// `/reset`: forget the conversation, its cost and, in process, the agent
/// session's resume id and API history.
pub(super) fn reset(
    _arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    session.conversation.clear();
    session.turn_count = 0;
    session.cost = CostMeter::new();
    session.last_prompt = None;
    match &mut session.backend {
        ChatBackend::Session(agent) => {
            agent.session_id = None;
            agent.api_history.clear();
            session.system_message = Some(agent.system_prompt.clone());
            config_line(term, theme, "Session reset: cleared session_id and history")
        }
        ChatBackend::Http(_) => {
            session.system_message = None;
            term.push_lines(&[styled::continuation(
                theme,
                "reset",
                "conversation cleared",
                None,
            )])
        }
    }
}

/// `/history`: the conversation's last 20 messages.
pub(super) fn history(
    _arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if session.conversation.is_empty() {
        return term.push_lines(&[
            styled::section_start(theme, "history", "no turns yet", None),
            styled::section_end(theme, "tip", "send a message to start"),
        ]);
    }
    let mut lines = vec![styled::section_start(
        theme,
        "history",
        &format!("{} turns", session.turn_count),
        None,
    )];
    let start = session.conversation.len().saturating_sub(20);
    for (i, message) in session.conversation[start..].iter().enumerate() {
        let badge = format!("{} chars", message.text.chars().count());
        lines.push(styled::continuation(
            theme,
            &format!("#{} {}", start + i + 1, message.role),
            &preview_text(&message.text, 50),
            Some(badge.as_str()),
        ));
    }
    lines.push(end_line(theme));
    term.push_lines(&lines)
}

/// `/quit`: end the chat.
pub(super) fn quit(
    _arg: &str,
    session: &mut ChatSession,
    _term: &mut dyn Scrollback,
    _theme: &Theme,
) -> std::io::Result<()> {
    session.phase = Phase::Done;
    Ok(())
}

/// `/version`: roko's version, the rustc on `PATH` and the platform.
pub(super) fn version(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let version = env!("CARGO_PKG_VERSION");
    let rustc = shell_output("rustc", &["--version"]);
    term.push_lines(&[
        styled::section_start(theme, "version", "", None),
        styled::continuation(theme, "roko", &format!("v{version}"), None),
        styled::continuation(theme, "rustc", rustc.trim(), None),
        styled::continuation(theme, "platform", std::env::consts::OS, None),
        styled::section_end(theme, "arch", std::env::consts::ARCH),
    ])
}

/// `/stats`: the session's time, turns, cost and tokens.
pub(super) fn stats(
    _arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let elapsed = session.started_at.elapsed();
    let mins = elapsed.as_secs() / 60;
    let secs = elapsed.as_secs() % 60;
    let avg_cost = if session.turn_count > 0 {
        session.cost.total_cost / f64::from(session.turn_count)
    } else {
        0.0
    };
    let avg_tokens = if session.turn_count > 0 {
        (session.cost.input_tokens + session.cost.output_tokens) / u64::from(session.turn_count)
    } else {
        0
    };
    term.push_lines(&[
        styled::section_start(theme, "stats", "session details", None),
        styled::continuation(theme, "elapsed", &format!("{mins}m {secs}s"), None),
        styled::continuation(theme, "turns", &session.turn_count.to_string(), None),
        styled::continuation(
            theme,
            "total cost",
            &format!("${:.4}", session.cost.total_cost.max(0.0)),
            None,
        ),
        styled::continuation(
            theme,
            "avg/turn",
            &format!("${:.4} cost, {avg_tokens} tokens", avg_cost.max(0.0)),
            None,
        ),
        styled::continuation(
            theme,
            "tokens in",
            &session.cost.input_tokens.to_string(),
            None,
        ),
        styled::continuation(
            theme,
            "tokens out",
            &session.cost.output_tokens.to_string(),
            None,
        ),
        styled::continuation(
            theme,
            "messages",
            &session.conversation.len().to_string(),
            None,
        ),
        styled::section_end(
            theme,
            "savings",
            &format!("{:.1}x vs baseline", session.cost.savings_ratio()),
        ),
    ])
}

/// `/input-history`: the last 20 inputs typed.
pub(super) fn input_history(
    _arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let history = &session.input.history;
    if history.is_empty() {
        return term.push_lines(&[styled::continuation(
            theme,
            "input-history",
            "no input history",
            None,
        )]);
    }
    let start = history.len().saturating_sub(20);
    let mut lines = vec![styled::section_start(
        theme,
        "input-history",
        &format!(
            "{} entries (showing last {})",
            history.len(),
            history.len() - start
        ),
        None,
    )];
    for (i, entry) in history[start..].iter().enumerate() {
        let display = preview_text(entry, 60);
        lines.push(styled::continuation(
            theme,
            &format!("{}", start + i + 1),
            &display,
            None,
        ));
    }
    lines.push(end_line(theme));
    term.push_lines(&lines)
}

/// `/copy`: put the last reply on the clipboard (`pbcopy`).
pub(super) fn copy(
    _arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let Some(last) = session
        .conversation
        .iter()
        .rev()
        .find(|m| m.role == "assistant")
    else {
        return term.push_lines(&[styled::continuation(
            theme,
            "copy",
            "no response to copy",
            None,
        )]);
    };
    let result = std::process::Command::new("pbcopy")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            if let Some(ref mut stdin) = child.stdin {
                use std::io::Write;
                stdin.write_all(last.text.as_bytes())?;
            }
            child.wait()
        });
    match result {
        Ok(status) if status.success() => {
            let preview = if last.text.len() > 50 {
                format!("{}...", &last.text[..47])
            } else {
                last.text.clone()
            };
            term.push_lines(&[styled::continuation(
                theme,
                "copy",
                "copied to clipboard",
                Some(&preview),
            )])
        }
        _ => term.push_lines(&[styled::continuation(
            theme,
            "copy",
            "clipboard not available",
            Some("pbcopy/xclip not found"),
        )]),
    }
}

/// `/compact`: toggle compact output.
pub(super) fn compact(
    _arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    session.compact = !session.compact;
    let state = if session.compact { "on" } else { "off" };
    term.push_lines(&[styled::continuation(theme, "compact", state, None)])
}

/// `/quiet`: toggle the per-turn usage line.
pub(super) fn quiet(
    _arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    session.quiet = !session.quiet;
    let state = if session.quiet { "on" } else { "off" };
    term.push_lines(&[styled::continuation(
        theme,
        "quiet",
        &format!("usage line {state}"),
        None,
    )])
}

/// `/cost`: the session's turns, cost and tokens.
pub(super) fn cost(
    _arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let ratio = session.cost.savings_ratio();
    term.push_lines(&[
        styled::section_start(theme, "cost", "session summary", None),
        styled::continuation(theme, "turns", &session.cost.run_count.to_string(), None),
        styled::continuation(
            theme,
            "total",
            &format!("${:.4}", session.cost.total_cost.max(0.0)),
            None,
        ),
        styled::continuation(
            theme,
            "tokens",
            &format!(
                "{} in / {} out",
                session.cost.input_tokens, session.cost.output_tokens
            ),
            None,
        ),
        styled::section_end(theme, "savings", &format!("{ratio:.1}x vs baseline")),
    ])
}

/// `/provider`: where the chat's turns go.
pub(super) fn provider(
    _arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let info = match &session.backend {
        ChatBackend::Http(http) => match http.endpoint() {
            ChatEndpoint::Sidecar(url) => format!("HTTP {url} (sidecar)"),
            ChatEndpoint::Serve(url) => format!("HTTP {url} (serve)"),
        },
        ChatBackend::Session(agent_session) => session_banner_label(&agent_session.model_selection),
    };
    term.push_lines(&[styled::continuation(theme, "provider", &info, None)])
}

/// `/export [md|json]`: write the conversation to `.roko/exports/`.
pub(super) fn export(
    arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let format = if arg.is_empty() { "markdown" } else { arg };
    if session.conversation.is_empty() {
        return term.push_lines(&[styled::continuation(
            theme,
            "export",
            "no messages to export",
            None,
        )]);
    }
    let exports_dir = roko_fs::RokoLayout::for_project(
        std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
    )
    .chat_exports_dir();
    let _ = std::fs::create_dir_all(&exports_dir);
    let ts = chrono::Local::now().format("%Y-%m-%d-%H%M");
    let (path, contents) = match format {
        "markdown" | "md" => {
            let model_name = current_model_name(session);
            let mut md = format!(
                "# Roko Chat — {}\n\n**Model**: {} | **Turns**: {} | **Cost**: ${:.4}\n\n---\n\n",
                chrono::Local::now().format("%Y-%m-%d %H:%M"),
                model_name,
                session.turn_count,
                session.cost.total_cost,
            );
            for msg in &session.conversation {
                let role = if msg.role == "user" { "User" } else { "Roko" };
                md.push_str(&format!("## {role}\n\n{}\n\n---\n\n", msg.text));
            }
            (exports_dir.join(format!("chat-{ts}.md")), md)
        }
        "json" => {
            let messages: Vec<serde_json::Value> = session
                .conversation
                .iter()
                .map(|m| json!({ "role": m.role, "text": m.text, "timestamp": m.timestamp }))
                .collect();
            let export = json!({
                "turns": session.turn_count, "cost": session.cost.total_cost,
                "tokens_in": session.cost.input_tokens, "tokens_out": session.cost.output_tokens,
                "messages": messages,
            });
            (
                exports_dir.join(format!("chat-{ts}.json")),
                serde_json::to_string_pretty(&export).unwrap_or_default(),
            )
        }
        _ => {
            return term.push_lines(&[styled::continuation(
                theme,
                "export",
                &format!("unknown format: {format}"),
                Some("use: markdown, json"),
            )]);
        }
    };
    let line = match std::fs::write(&path, &contents) {
        Ok(()) => styled::continuation(
            theme,
            "export",
            &format!("saved to {}", path.display()),
            None,
        ),
        Err(e) => styled::continuation(theme, "error", &format!("export failed: {e}"), None),
    };
    term.push_lines(&[line])
}

/// `/retry`: put the last message back in the input.
pub(super) fn retry(
    _arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let line: Line<'static> = if let Some(ref prompt) = session.last_prompt {
        session.input.buffer = prompt.clone();
        session.input.cursor = session.input.buffer.len();
        styled::continuation(
            theme,
            "retry",
            "loaded last message — press Enter to send",
            None,
        )
    } else {
        styled::continuation(theme, "retry", "no previous message to retry", None)
    };
    term.push_lines(&[line])
}

/// `/clear`: push the scrollback out of view.
pub(super) fn clear(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    _theme: &Theme,
) -> std::io::Result<()> {
    for _ in 0..term.clear_height() {
        term.push_blank()?;
    }
    Ok(())
}
