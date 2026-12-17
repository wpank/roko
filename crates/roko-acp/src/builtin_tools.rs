//! The built-in tools of an ACP session.
//!
//! An editor session offers eight of roko-std's tools, run by roko-std's own
//! handlers, so a model sees the same tools, with the same arguments, results
//! and safety, in an editor as in a plan run (find-b0ab90): `read_file`,
//! `write_file`, `edit_file`, `glob`, `grep`, `bash`, `ls` and `web_fetch`.
//! Their safety is roko's one. The file tools resolve every path with
//! roko-std's resolver and refuse key files such as `.roko/.env`; `bash`
//! applies roko's one shell policy (`check_shell_command`) and runs with the
//! gate policy's environment, marked as the session agent's; and the
//! dispatcher's `EffectiveToolPolicy` holds every call to the session role's
//! contract and the session's capabilities, and a fetch's URL to the network
//! policy, before a handler runs.
//!
//! What an editor session adds is here and in `bridge_events::tools`
//! (`AcpBuiltinToolHandler`): `retrieve`, ACP's own tool, which searches the
//! knowledge store and the episode log; the editor's approval before a tool
//! that writes or runs a command ([`tool_permission_request`]); how the editor
//! shows a tool call ([`tool_call_kind`], [`format_tool_title`]); and the tool
//! ceilings of slash commands. The tools' names are editor contract: the
//! permission actions an editor's "always allow" grants follow from them.

use std::path::Path;

use roko_core::tool::{ToolCategory, ToolConcurrency, ToolDef, ToolPermission, ToolSchema};
use roko_std::tool::builtin::{bash, edit_file, glob, grep, ls, read_file, web_fetch, write_file};
use tracing::warn;

use crate::types::{PermissionAction, ToolCallKind};

/// The name of `retrieve`, ACP's own tool.
pub const RETRIEVE: &str = "retrieve";

/// The tools an ACP session offers: roko-std's definitions of the eight it
/// runs with roko-std's handlers, then `retrieve`.
#[must_use]
pub fn acp_builtin_tools() -> Vec<ToolDef> {
    vec![
        read_file::tool_def(),
        write_file::tool_def(),
        edit_file::tool_def(),
        glob::tool_def(),
        grep::tool_def(),
        bash::tool_def(),
        ls::tool_def(),
        web_fetch::tool_def(),
        retrieve(),
    ]
}

/// Compute the minimal session-level capability ceiling from a set of tools.
///
/// Returns a [`ToolPermission`] whose flags are the union (logical OR) of every
/// tool's required permissions. This ensures the session context allows exactly
/// what the registered tools need — nothing more.
///
/// For an empty tool set, returns all-false (fail-closed).
#[must_use]
pub fn compute_session_capabilities(tools: &[ToolDef]) -> ToolPermission {
    let mut caps = ToolPermission {
        read: false,
        write: false,
        exec: false,
        git: false,
        network: false,
    };
    for tool in tools {
        caps.read |= tool.permission.read;
        caps.write |= tool.permission.write;
        caps.exec |= tool.permission.exec;
        caps.git |= tool.permission.git;
        caps.network |= tool.permission.network;
    }
    caps
}

/// RAG-16: `retrieve` — search the workspace knowledge store, code index, and episode history.
fn retrieve() -> ToolDef {
    ToolDef::new(
        RETRIEVE,
        "Search the workspace knowledge store, code index, and episode history for relevant context.",
        ToolCategory::Read,
        ToolPermission::read_only(),
    )
    .with_parameters(ToolSchema::from_value(serde_json::json!({
        "type": "object",
        "properties": {
            "query": {
                "type": "string",
                "description": "The search query string."
            },
            "limit": {
                "type": "integer",
                "description": "Maximum number of results to return (default 10)."
            },
            "source": {
                "type": "string",
                "enum": ["knowledge", "episodes", "all"],
                "description": "Which source to search: 'knowledge' (durable store), 'episodes' (agent turns), or 'all' (default)."
            }
        },
        "required": ["query"],
        "additionalProperties": false
    })))
    .with_concurrency(ToolConcurrency::Parallel)
    .with_idempotent(true)
    .with_timeout_ms(30_000)
}

/// Map tool name to the ACP [`ToolCallKind`] for UI display.
pub(crate) fn tool_call_kind(name: &str) -> ToolCallKind {
    match name {
        "read_file" => ToolCallKind::Read,
        "write_file" | "edit_file" => ToolCallKind::Edit,
        "glob" | "grep" => ToolCallKind::Search,
        "bash" => ToolCallKind::Terminal,
        "ls" => ToolCallKind::Read,
        "web_fetch" => ToolCallKind::Fetch,
        RETRIEVE => ToolCallKind::Search,
        _ => ToolCallKind::Other,
    }
}

/// Extract an optional string field.
fn opt_str(args: &serde_json::Value, key: &str) -> Option<String> {
    args.get(key).and_then(|v| v.as_str()).map(String::from)
}

/// Build the permission request metadata for an ACP builtin mutation tool.
///
/// Returning `None` means the tool is read-only and does not require an
/// interactive editor decision. Unknown tools also return `None`; they are
/// rejected by normal tool lookup and capability checks before execution.
#[must_use]
pub fn tool_permission_request(
    name: &str,
    args: &serde_json::Value,
) -> Option<(PermissionAction, String, String)> {
    let (action, detail) = match name {
        "write_file" => (
            PermissionAction::FileCreate,
            "Allow this ACP turn to write the requested file?",
        ),
        "edit_file" => (
            PermissionAction::FileEdit,
            "Allow this ACP turn to edit the requested file?",
        ),
        "bash" => (
            PermissionAction::TerminalCommand,
            "Allow this ACP turn to run the requested terminal command?",
        ),
        _ => return None,
    };
    Some((action, format_tool_title(name, args), detail.to_owned()))
}

/// Returns the set of tool names allowed for a given slash command.
///
/// Returns `None` for commands that should have all tools (run, express, full).
/// Returns `Some(vec)` for commands with restricted tools.
///
/// Read-only commands (research, search, knowledge queries) get only safe read tools.
/// Plan editing commands get read + write tools but no bash.
/// Implementation commands (run, express, full, agent-chat) get all tools (None).
/// Unknown commands default to all tools (None) for a safe fallback.
#[must_use]
pub fn slash_command_allowed_tools(command: &str) -> Option<Vec<String>> {
    let read_only = || {
        vec![
            "read_file".into(),
            "glob".into(),
            "grep".into(),
            "ls".into(),
            "web_fetch".into(),
        ]
    };
    let read_write = || {
        let mut v = read_only();
        v.extend(["write_file".into(), "edit_file".into()]);
        v
    };
    match command {
        // Read-only: research commands don't need file writes or bash
        "research" | "search" | "knowledge" | "explain" | "replay" | "status" | "doctor"
        | "config" | "models" | "learn" | "plan-list" | "plan-show" | "agents" | "learn-router"
        | "learn-episodes" | "knowledge-stats" | "index" | "analyze" | "affect"
        | "dream-status" => Some(read_only()),
        // Read + write: plan editing but no bash
        "enhance-plan" | "plan-generate" | "plan-regenerate" => Some(read_write()),
        // Full access: implementation commands need bash for verification
        "run" | "express" | "full" | "agent-chat" => None,
        // Default: all tools (safe fallback for unknown commands)
        _ => None,
    }
}

/// Return a [`ToolPermission`] ceiling for a known slash command.
///
/// When `Some`, the ceiling restricts which builtin tools the model may use
/// during a session triggered by the given command. Tools whose required
/// permissions exceed the ceiling are excluded from the tool set.
///
/// Returns `None` for implementation commands (run, express, full, agent-chat)
/// and unknown commands, which should have the full tool set.
#[must_use]
pub fn command_tool_ceiling(command: &str) -> Option<ToolPermission> {
    match command {
        // Read-only + network: research and search commands.
        "research" | "search" => Some(ToolPermission {
            read: true,
            write: false,
            exec: false,
            git: false,
            network: true,
        }),
        // Read-only: status/diagnostic/inspection commands.
        "status" | "doctor" | "config" | "models" | "learn" | "knowledge" | "explain"
        | "replay" | "plan-list" | "plan-show" | "agents" | "learn-router" | "learn-episodes"
        | "knowledge-stats" | "index" | "analyze" | "affect" | "dream-status" => {
            Some(ToolPermission {
                read: true,
                write: false,
                exec: false,
                git: false,
                network: false,
            })
        }
        // Read + write: plan editing commands.
        "enhance-plan" | "plan-generate" | "plan-regenerate" => Some(ToolPermission {
            read: true,
            write: true,
            exec: false,
            git: false,
            network: false,
        }),
        // Full access: implementation commands and unknown commands.
        _ => None,
    }
}

/// Filter a tool list to those whose permissions fit within a ceiling.
///
/// A tool is kept if every permission its definition declares is also granted
/// by the ceiling. This means a read-only tool (requiring only `read`) passes a
/// read-only ceiling, but a write tool (requiring `write`) is excluded unless
/// the ceiling allows writes.
#[must_use]
pub fn filter_tools_by_ceiling(tools: Vec<ToolDef>, ceiling: &ToolPermission) -> Vec<ToolDef> {
    tools
        .into_iter()
        .filter(|tool| {
            let perm = tool.permission;
            (!perm.write || ceiling.write)
                && (!perm.exec || ceiling.exec)
                && (!perm.network || ceiling.network)
                && (!perm.git || ceiling.git)
        })
        .collect()
}

/// Build a short human-readable title for the tool call.
pub(crate) fn format_tool_title(name: &str, args: &serde_json::Value) -> String {
    match name {
        "read_file" => {
            let path = opt_str(args, "path").unwrap_or_default();
            format!("Read {path}")
        }
        "write_file" => {
            let path = opt_str(args, "path").unwrap_or_default();
            format!("Write {path}")
        }
        "edit_file" => {
            let path = opt_str(args, "path").unwrap_or_default();
            format!("Edit {path}")
        }
        "glob" => {
            let pattern = opt_str(args, "pattern").unwrap_or_default();
            format!("Glob {pattern}")
        }
        "grep" => {
            let pattern = opt_str(args, "pattern").unwrap_or_default();
            format!("Grep {pattern}")
        }
        "bash" => {
            let cmd = opt_str(args, "command").unwrap_or_default();
            format!("$ {}", &cmd[..cmd.floor_char_boundary(60)])
        }
        "ls" => {
            let path = opt_str(args, "path").unwrap_or_else(|| ".".into());
            format!("List {path}")
        }
        "web_fetch" => {
            let url = opt_str(args, "url").unwrap_or_default();
            format!("Fetch {url}")
        }
        _ => name.to_string(),
    }
}

// ─── RAG-16: retrieve tool executor ─────────────────────────────────────────

/// Run the `retrieve` tool in `workdir`.
///
/// Searches the workspace knowledge store (and optionally the episode log)
/// for context relevant to `query`. Returns results formatted as a readable
/// text block suitable for injection into an agent's context window.
pub(crate) fn run_retrieve(args: &serde_json::Value, workdir: &Path) -> Result<String, String> {
    let query = opt_str(args, "query").ok_or("missing required parameter: query")?;
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
    let source = opt_str(args, "source").unwrap_or_else(|| "all".to_string());

    let mut sections: Vec<String> = Vec::new();

    // ── Knowledge store search ──────────────────────────────────────────────
    if source == "all" || source == "knowledge" {
        let store = roko_neuro::knowledge_store::KnowledgeStore::for_workdir(workdir);
        match store.query(&query, limit) {
            Ok(results) if !results.is_empty() => {
                let mut block = format!("## Knowledge Store ({} result(s))\n\n", results.len());
                for (i, entry) in results.iter().enumerate() {
                    block.push_str(&format!(
                        "### [{i}] {kind:?} (tier: {tier:?}, relevance: {rel:.2})\n{content}\n\n",
                        i = i + 1,
                        kind = entry.kind,
                        tier = entry.tier,
                        rel = entry.confidence,
                        content = entry.content.trim(),
                    ));
                }
                sections.push(block);
            }
            Ok(_) => {}
            Err(e) => {
                warn!("retrieve: knowledge store query failed: {e}");
            }
        }
    }

    // ── Episode log search ──────────────────────────────────────────────────
    if source == "all" || source == "episodes" {
        let episodes_path = roko_core::layout::RokoLayout::for_project(workdir).episodes_path();
        if let Ok(text) = std::fs::read_to_string(&episodes_path) {
            let query_lower = query.to_lowercase();
            let matches: Vec<&str> = text
                .lines()
                .filter(|line| line.to_lowercase().contains(&query_lower))
                .take(limit)
                .collect();
            if !matches.is_empty() {
                let mut block = format!("## Episode History ({} match(es))\n\n", matches.len());
                for line in &matches {
                    // Show a trimmed version — full lines may be very long JSON.
                    let trimmed = if line.len() > 400 {
                        format!("{}…", &line[..line.floor_char_boundary(400)])
                    } else {
                        line.to_string()
                    };
                    block.push_str(&format!("{trimmed}\n\n"));
                }
                sections.push(block);
            }
        }
    }

    if sections.is_empty() {
        return Ok(format!(
            "No results found for query: {query:?}\n\n\
             Searched: {source} (limit {limit})"
        ));
    }

    Ok(sections.join("\n---\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `prefix_len` ASCII bytes and then `é` (two bytes), so a cut at
    /// `prefix_len + 1` bytes falls inside the `é`.
    fn ascii_then_e_acute(prefix_len: usize, tail: &str) -> String {
        format!("{}é{tail}", "a".repeat(prefix_len))
    }

    #[test]
    fn bash_title_keeps_whole_characters() {
        let command = ascii_then_e_acute(59, " && echo done");
        let title = format_tool_title("bash", &serde_json::json!({ "command": command }));
        assert_eq!(title, format!("$ {}", "a".repeat(59)));
    }

    #[test]
    fn retrieve_episode_preview_keeps_whole_characters() {
        let workdir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(workdir.path().join(".roko")).expect(".roko");
        let line = ascii_then_e_acute(399, " needle");
        std::fs::write(
            workdir.path().join(".roko/episodes.jsonl"),
            format!("{line}\n"),
        )
        .expect("episodes");
        let args = serde_json::json!({ "query": "needle", "source": "episodes" });
        let text = run_retrieve(&args, workdir.path()).expect("retrieve");
        assert!(text.contains(&format!("{}…", "a".repeat(399))), "{text}");
    }

    /// find-b0ab90: the session's tools keep the names editors and "always
    /// allow" key on, and their kinds and approvals, and the eight that
    /// roko-std runs are roko-std's own definitions.
    #[test]
    fn the_tool_list_keeps_its_names_and_takes_roko_std_definitions() {
        let tools = acp_builtin_tools();
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "read_file",
                "write_file",
                "edit_file",
                "glob",
                "grep",
                "bash",
                "ls",
                "web_fetch",
                "retrieve"
            ]
        );
        for tool in &tools[..8] {
            let std = roko_std::tool::ROKO_BUILTIN_TOOLS
                .iter()
                .find(|std| std.name == tool.name)
                .expect("a roko-std tool");
            assert_eq!(tool.description, std.description, "{}", tool.name);
            assert_eq!(
                serde_json::to_value(&tool.parameters).expect("schema"),
                serde_json::to_value(&std.parameters).expect("schema"),
                "{}",
                tool.name
            );
            assert!(
                roko_std::tool::handler_for(&tool.name).is_some(),
                "{}",
                tool.name
            );
        }

        let permissions: Vec<(&str, ToolPermission)> = tools
            .iter()
            .map(|tool| (tool.name.as_str(), tool.permission))
            .collect();
        let read = ToolPermission::read_only();
        assert_eq!(
            permissions,
            [
                ("read_file", read),
                ("write_file", ToolPermission::writes()),
                ("edit_file", ToolPermission::writes()),
                ("glob", read),
                ("grep", read),
                ("bash", ToolPermission::executes()),
                ("ls", read),
                ("web_fetch", ToolPermission::networked()),
                ("retrieve", read),
            ]
        );
        let kinds: Vec<ToolCallKind> = names.iter().map(|name| tool_call_kind(name)).collect();
        assert_eq!(
            kinds,
            [
                ToolCallKind::Read,
                ToolCallKind::Edit,
                ToolCallKind::Edit,
                ToolCallKind::Search,
                ToolCallKind::Search,
                ToolCallKind::Terminal,
                ToolCallKind::Read,
                ToolCallKind::Fetch,
                ToolCallKind::Search,
            ]
        );
        let approvals: Vec<Option<PermissionAction>> = names
            .iter()
            .map(|name| {
                tool_permission_request(name, &serde_json::json!({})).map(|(action, ..)| action)
            })
            .collect();
        assert_eq!(
            approvals,
            [
                None,
                Some(PermissionAction::FileCreate),
                Some(PermissionAction::FileEdit),
                None,
                None,
                Some(PermissionAction::TerminalCommand),
                None,
                None,
                None,
            ]
        );
    }

    // ── compute_session_capabilities ─────────────────────────────────────

    #[test]
    fn empty_tools_yields_all_false() {
        let caps = compute_session_capabilities(&[]);
        assert!(!caps.read);
        assert!(!caps.write);
        assert!(!caps.exec);
        assert!(!caps.git);
        assert!(!caps.network);
    }

    #[test]
    fn builtin_tools_ceiling_has_no_git() {
        let tools = acp_builtin_tools();
        let caps = compute_session_capabilities(&tools);
        assert!(caps.read);
        assert!(caps.write);
        assert!(caps.exec);
        assert!(!caps.git, "builtin tools should not grant git access");
        assert!(caps.network);
    }

    // ── command_tool_ceiling ──────────────────────────────────────────────

    #[test]
    fn research_ceiling_is_read_network_only() {
        let ceiling = command_tool_ceiling("research").expect("research should have a ceiling");
        assert!(ceiling.read);
        assert!(!ceiling.write);
        assert!(!ceiling.exec);
        assert!(!ceiling.git);
        assert!(ceiling.network);
    }

    #[test]
    fn search_ceiling_is_read_network_only() {
        let ceiling = command_tool_ceiling("search").expect("search should have a ceiling");
        assert!(ceiling.read);
        assert!(!ceiling.write);
        assert!(!ceiling.exec);
        assert!(ceiling.network);
    }

    #[test]
    fn status_ceiling_is_read_only() {
        let ceiling = command_tool_ceiling("status").expect("status should have a ceiling");
        assert!(ceiling.read);
        assert!(!ceiling.write);
        assert!(!ceiling.exec);
        assert!(!ceiling.network);
    }

    #[test]
    fn plan_generate_ceiling_is_read_write() {
        let ceiling =
            command_tool_ceiling("plan-generate").expect("plan-generate should have a ceiling");
        assert!(ceiling.read);
        assert!(ceiling.write);
        assert!(!ceiling.exec);
        assert!(!ceiling.network);
    }

    #[test]
    fn implementation_commands_have_no_ceiling() {
        assert!(command_tool_ceiling("run").is_none());
        assert!(command_tool_ceiling("express").is_none());
        assert!(command_tool_ceiling("full").is_none());
        assert!(command_tool_ceiling("agent-chat").is_none());
    }

    #[test]
    fn unknown_commands_have_no_ceiling() {
        assert!(command_tool_ceiling("unknown-custom").is_none());
    }

    // ── filter_tools_by_ceiling ──────────────────────────────────────────

    #[test]
    fn research_ceiling_excludes_write_exec_tools() {
        let tools = acp_builtin_tools();
        let ceiling = command_tool_ceiling("research").unwrap();
        let filtered = filter_tools_by_ceiling(tools, &ceiling);

        let names: Vec<&str> = filtered.iter().map(|t| t.name.as_str()).collect();
        assert!(
            names.contains(&"read_file"),
            "read_file should pass research ceiling"
        );
        assert!(names.contains(&"glob"), "glob should pass research ceiling");
        assert!(names.contains(&"grep"), "grep should pass research ceiling");
        assert!(names.contains(&"ls"), "ls should pass research ceiling");
        assert!(
            names.contains(&"web_fetch"),
            "web_fetch should pass research ceiling"
        );
        assert!(
            !names.contains(&"write_file"),
            "write_file should be excluded by research ceiling"
        );
        assert!(
            !names.contains(&"edit_file"),
            "edit_file should be excluded by research ceiling"
        );
        assert!(
            !names.contains(&"bash"),
            "bash should be excluded by research ceiling"
        );
    }

    #[test]
    fn status_ceiling_excludes_write_exec_network_tools() {
        let tools = acp_builtin_tools();
        let ceiling = command_tool_ceiling("status").unwrap();
        let filtered = filter_tools_by_ceiling(tools, &ceiling);

        let names: Vec<&str> = filtered.iter().map(|t| t.name.as_str()).collect();
        assert!(names.contains(&"read_file"));
        assert!(names.contains(&"glob"));
        assert!(names.contains(&"grep"));
        assert!(names.contains(&"ls"));
        assert!(!names.contains(&"write_file"));
        assert!(!names.contains(&"edit_file"));
        assert!(!names.contains(&"bash"));
        assert!(
            !names.contains(&"web_fetch"),
            "web_fetch should be excluded by status ceiling (no network)"
        );
    }

    #[test]
    fn no_ceiling_keeps_all_tools() {
        let tools = acp_builtin_tools();
        let original_len = tools.len();
        // Full-access ceiling: all flags true.
        let ceiling = ToolPermission {
            read: true,
            write: true,
            exec: true,
            git: true,
            network: true,
        };
        let filtered = filter_tools_by_ceiling(tools, &ceiling);
        assert_eq!(filtered.len(), original_len);
    }
}
