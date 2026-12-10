//! The Claude CLI's PreToolUse hook: what `roko hook pre-tool-use <check>`
//! runs before Claude Code runs a tool call.
//!
//! roko's `--settings` payload ([`super::build_settings_json`]) gives Claude
//! Code two PreToolUse hooks, each of which runs the roko binary that spawned
//! the agent with the hook input as JSON on stdin. The verdicts are roko's
//! own rules, so a Claude CLI agent is held to the policy every other agent
//! is held to (roko-agent's `safety` module explains it):
//!
//! - `bash` (Claude Code's Bash tool): the command, in the call's working
//!   directory, by roko's shell policy ([`check_shell_command`]).
//! - `file` (Read, Edit, MultiEdit, Write, NotebookEdit, Grep and Glob): a
//!   `file_path`, `notebook_path` or `path` argument that is a provider key
//!   file, a roko config file that holds a secret or in the audit vault, or,
//!   for `path`, the root of a search, a `.roko` directory
//!   ([`refuse_tool_path`]); and a Grep that would read a roko config file
//!   holding a secret ([`refuse_hidden_rg_search`]). Claude Code runs Grep
//!   as `rg --hidden`; the Read deny rules in the settings keep the key files
//!   out of it.
//!
//! Claude Code lets a call run on exit 0 and blocks it on exit 2, showing the
//! model stderr; it treats any other exit code as a non-blocking error and
//! runs the call anyway. So the hook command in the settings lets a call run
//! only when this hook exits 0 with [`ALLOW`] on stdout, and turns anything
//! else into exit 2: a refusal, input the hook cannot read, a crash, a
//! missing binary, or a program that is not this hook at all. The hook runs
//! before roko loads any workspace (`main` hands it over first): it reads no
//! `.env` file and writes nothing.

use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use roko_core::tool::ToolError;
use roko_std::tool::builtin::sandbox::{
    check_shell_command, refuse_hidden_rg_search, refuse_tool_path,
};
use serde_json::{Map, Value};

/// What the hook prints on stdout when it lets a call run.
pub const ALLOW: &str = "roko-hook: allow";

/// The verdict on one tool call, whose hook input is `input`, for `check`
/// (`bash` or `file`): `Ok` lets it run, `Err` holds why it may not.
///
/// # Errors
///
/// The reason the call may not run, for the model: a refusal, or input the
/// hook cannot read.
pub fn verdict(check: &str, input: &[u8]) -> Result<(), String> {
    let data: Value =
        serde_json::from_slice(input).map_err(|_| "the hook input is not JSON".to_string())?;
    let Some(data) = data.as_object() else {
        return Err("the hook input is not a JSON object".to_string());
    };
    let empty = Value::Object(Map::new());
    let tool_input = data
        .get("tool_input")
        .or_else(|| data.get("toolInput"))
        .filter(|value| !value.is_null())
        .unwrap_or(&empty);
    let Some(tool_input) = tool_input.as_object() else {
        return Err("the hook input has no tool_input object".to_string());
    };
    let cwd = data
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    match check {
        "bash" => check_bash(tool_input, data, &cwd),
        "file" => check_file(tool_input, data, &cwd),
        other => Err(format!("unknown hook check {other:?}")),
    }
}

/// A Bash call: its command by roko's shell policy.
fn check_bash(
    tool_input: &Map<String, Value>,
    data: &Map<String, Value>,
    cwd: &Path,
) -> Result<(), String> {
    let command = tool_input.get("command").or_else(|| data.get("command"));
    let Some(command) = command.and_then(Value::as_str) else {
        return Err("the Bash command is not a string".to_string());
    };
    check_shell_command(command, cwd).map_err(|error| refusal(&error))
}

/// A file tool's call: its path arguments, and a Grep's reads.
fn check_file(
    tool_input: &Map<String, Value>,
    data: &Map<String, Value>,
    cwd: &Path,
) -> Result<(), String> {
    // Read, Edit and Write take file_path, NotebookEdit notebook_path, and
    // Grep and Glob path, the directory they search.
    for field in ["file_path", "notebook_path", "path"] {
        let Some(value) = tool_input.get(field).filter(|value| !value.is_null()) else {
            continue;
        };
        let Some(value) = value.as_str() else {
            return Err(format!("the {field} argument is not a string"));
        };
        refuse_tool_path(value, cwd, field == "path").map_err(|error| refusal(&error))?;
    }
    if data.get("tool_name").and_then(Value::as_str) == Some("Grep") {
        let root = tool_input
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let globs = tool_input
            .get("glob")
            .and_then(Value::as_str)
            .map(grep_globs)
            .unwrap_or_default();
        let file_type = tool_input.get("type").and_then(Value::as_str);
        refuse_hidden_rg_search(root, &globs, file_type, cwd).map_err(|error| refusal(&error))?;
    }
    Ok(())
}

/// The globs Claude Code's Grep passes rg for its `glob` argument: the words
/// of `text`, each split at its commas unless it holds a brace.
fn grep_globs(text: &str) -> Vec<String> {
    text.split_whitespace()
        .flat_map(|word| {
            if word.contains('{') && word.contains('}') {
                vec![word.to_string()]
            } else {
                word.split(',')
                    .filter(|part| !part.is_empty())
                    .map(str::to_string)
                    .collect()
            }
        })
        .collect()
}

/// The refusal the model reads: the policy's reason, and for a secret, what
/// the agent may do instead.
fn refusal(error: &ToolError) -> String {
    match error {
        ToolError::KeyFileBlocked(_) => format!(
            "{error}: provider key files (.env, secrets.toml, credentials.json and \
             config.toml in any .roko directory, ~/.roko included) and roko config files that \
             hold a secret are off limits to agents; leave .roko out of a search (grep \
             --exclude-dir=.roko, rg -g '!.roko') or name a narrower tree"
        ),
        other => other.to_string(),
    }
}

/// Run the hook when `args` (this process's, the program first) are
/// `hook pre-tool-use <check>`: read the call from stdin, print [`ALLOW`] on
/// stdout or `BLOCKED: <why>` on stderr, and return the exit code, 0 or 2.
/// `None` when `args` ask for anything else.
pub fn run_from_args(args: impl IntoIterator<Item = OsString>) -> Option<i32> {
    let mut args = args.into_iter().skip(1);
    if args.next()? != "hook" || args.next()? != "pre-tool-use" {
        return None;
    }
    let check = args.next().unwrap_or_default();
    let mut input = Vec::new();
    let verdict = match std::io::stdin().read_to_end(&mut input) {
        Ok(_) => verdict(&check.to_string_lossy(), &input),
        Err(error) => Err(format!("the hook input cannot be read: {error}")),
    };
    Some(match verdict {
        Ok(()) => {
            let mut stdout = std::io::stdout();
            if writeln!(stdout, "{ALLOW}")
                .and_then(|()| stdout.flush())
                .is_ok()
            {
                0
            } else {
                2
            }
        }
        Err(reason) => {
            eprintln!("BLOCKED: {reason}");
            2
        }
    })
}
