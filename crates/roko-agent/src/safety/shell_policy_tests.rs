//! Every path an agent's shell command takes gives each command in
//! `shell_policy_cases.txt` the same verdict (gap-90a7b3): roko's shell
//! policy is written once, in roko-std (`check_shell_command`), and these
//! tests show each path applies it.
//!
//! The paths tested here are the in-process tool loop (`SafetyLayer` in
//! front of `bash`, and roko-std's `bash` tool behind it), the Claude CLI's
//! PreToolUse hook (`roko hook pre-tool-use`, in process), the Codex broker
//! and a CLI agent's launch. roko-acp's tests run its `bash` tool on the same
//! table, and roko-cli's `claude_hook` tests run the hook the way Claude Code
//! runs it, through the built `roko` binary. roko-agent-server's `/message`
//! runs the agent its model builds: on an API model, roko's tool loop with
//! no shell at all, so each `bash` call is an unknown tool, as roko-cli's
//! `the_message_agent_runs_no_command_the_shell_policy_denies`
//! (`tests/agent_serve.rs`) checks for every deny row through the built
//! binary; on a CLI model, that CLI, as on every path.
//!
//! Four agents run their tools themselves, out of this policy's reach, so
//! they have no row (TQ-10). What holds each is how roko starts it, and a
//! test of that stands in for the row; a Graph run gives each of them only
//! a per-task worktree (decision 1214, roko-cli's
//! `unguarded_cli_agents_never_run_in_the_shared_checkout`):
//!
//! - The Gemini CLI: its launch line is judged as the launch row's is, and
//!   the run's own system settings give it only the built-in tools its
//!   contract permits, and no MCP server or discovered tool
//!   (`provider::gemini_cli`'s `gemini_cli_contract_allowlist_is_enforced_or_refused`,
//!   `a_gemini_cli_researcher_gets_only_its_roles_tools`,
//!   `a_gemini_cli_run_reaches_the_web_only_as_a_researcher`,
//!   `a_gemini_cli_argument_that_widens_a_restricted_run_is_refused`). Under
//!   a contract that permits `bash`, its shell runs every command unchecked
//!   (gap-831b17).
//! - The Cursor CLI: `--force` approves its every command (gap-e44df9). It
//!   starts in the attempt's checkout with roko's flags alone
//!   (`provider::cursor_cli`'s `a_cursor_cli_run_starts_in_its_attempts_checkout`),
//!   and a contract that restricts it is refused.
//! - Hermes: its one-shot CLI starts in the attempt's directory with roko's
//!   flags alone and none of the user's Hermes configuration
//!   (`provider::hermes`'s `a_hermes_cli_run_starts_with_roko_s_flags_alone`),
//!   an ACP session's permission requests are rejected
//!   (`hermes::acp_agent`'s `acp_permission_request_is_answered_by_hermes`),
//!   and a contract that restricts it is refused.
//! - OpenClaw: an `infer` run is one model call, with no tool
//!   (`openclaw::config`'s `build_argv_basic`); an ACP session runs the
//!   gateway's tools and approves what they ask unless the provider sets
//!   `require_confirmation` (`openclaw::acp_agent`'s `default_config`), and a
//!   contract that restricts it is refused.

use std::path::Path;

use roko_core::tool::{ToolCall, ToolContext, ToolError, ToolHandler as _, ToolResult};

use super::SafetyLayer;
use super::contract::AgentContract;

/// The table: `(deny, command)` pairs, from `shell_policy_cases.txt`.
pub(crate) fn shell_policy_cases() -> Vec<(bool, String)> {
    include_str!("shell_policy_cases.txt")
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (verdict, command) = line.split_once(' ').unwrap_or((line, ""));
            assert!(
                matches!(verdict, "deny" | "allow"),
                "a line of shell_policy_cases.txt starts with deny or allow: {line}"
            );
            let command = command.replace("\\n", "\n").replace("\\t", "\t");
            (verdict == "deny", command)
        })
        .collect()
}

/// A layer with every default but the rate limiter (the table is long) and
/// with a contract that adds no rule of its own, so that the shell policy
/// alone decides: a role's contract may refuse more, as the implementer's
/// refuses `git commit` before a gate ran.
fn layer() -> SafetyLayer {
    let mut layer = SafetyLayer::with_defaults().with_contract(AgentContract::permissive("test"));
    layer.rate_limiter = None;
    layer
}

/// The in-process tool loop's verdict: `SafetyLayer` in front of `bash`.
fn safety_layer_denies(command: &str, cwd: &Path) -> bool {
    let call = ToolCall::new("c", "bash", serde_json::json!({ "command": command }));
    layer()
        .check_pre_execution(&call, &ToolContext::testing(cwd))
        .is_err()
}

/// The Claude CLI's verdict: its PreToolUse hook on the Bash call.
fn claude_hook_denies(command: &str, cwd: &Path) -> bool {
    let input = serde_json::json!({
        "cwd": cwd,
        "tool_name": "Bash",
        "tool_input": { "command": command },
    });
    crate::claude_cli_agent::hook::verdict("bash", input.to_string().as_bytes()).is_err()
}

/// The Codex broker's verdict on a command Codex starts.
fn codex_broker_denies(command: &str, cwd: &Path) -> bool {
    crate::exec::guarded_command_violation(command, cwd).is_some()
}

/// The verdict on a CLI agent launched as `bash -c <command>`.
fn exec_launch_denies(command: &str, cwd: &Path) -> bool {
    let args = ["-c".to_string(), command.to_string()];
    layer().check_exec_command("bash", &args, cwd).is_err()
}

/// gap-90a7b3: one table of commands, one verdict each, on every path.
#[test]
fn shell_policy_cases_agree() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cwd = dir.path().canonicalize().expect("canonical tempdir");
    let mut wrong = Vec::new();
    for (deny, command) in shell_policy_cases() {
        for (path, denies) in [
            ("SafetyLayer", safety_layer_denies(&command, &cwd)),
            ("the Claude CLI hook", claude_hook_denies(&command, &cwd)),
            ("the Codex broker", codex_broker_denies(&command, &cwd)),
            ("an agent launch", exec_launch_denies(&command, &cwd)),
        ] {
            if denies != deny {
                let want = if deny { "deny" } else { "allow" };
                wrong.push(format!("{path} does not {want} {command:?}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} disagreements:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// roko-std's `bash` tool refuses on its own, before it runs anything, so
/// the policy holds for a dispatcher without `SafetyLayer`. (The commands
/// here would do no harm in a scratch directory if they did run; the table
/// is not run through the tool, since its allowed commands would run.)
#[tokio::test]
async fn the_bash_tool_applies_the_shell_policy_itself() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cwd = dir.path().canonicalize().expect("canonical tempdir");
    std::fs::create_dir(cwd.join("src")).expect("mkdir src");
    let handler = roko_std::tool::builtin::bash::Handler;
    let ctx = ToolContext::testing(&cwd);
    for command in [
        "rm -rf src",
        "find . -delete",
        "xargs rm < /dev/null",
        "git stash",
        "git checkout -b topic",
        "roko safety release a --reason b",
    ] {
        let call = ToolCall::new("c", "bash", serde_json::json!({ "command": command }));
        let result = handler.execute(call, &ctx).await;
        assert!(
            matches!(result, ToolResult::Err(ToolError::CommandNotAllowed(_))),
            "`{command}`: {result:?}"
        );
    }
    assert!(cwd.join("src").is_dir(), "a refused command ran");
}
