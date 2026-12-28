//! The Claude CLI's PreToolUse hook: what `roko hook pre-tool-use <check>`
//! runs before Claude Code runs a tool call.
//!
//! roko's `--settings` payload ([`super::build_settings_json`]) gives Claude
//! Code two PreToolUse hooks, and a third for a run under a contract
//! ([`super::build_settings_json_under`]), each of which runs the roko binary
//! that spawned the agent with the hook input as JSON on stdin. The verdicts
//! are roko's own rules, so a Claude CLI agent is held to the policy every
//! other agent is held to (roko-agent's `safety` module explains it):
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
//! - `mcp` (every `mcp__<server>__<tool>`), with the run's contract as JSON
//!   on the command line, and the file of the run's MCP tool grants with its
//!   SHA-256 when roko gave the run an MCP config: the call by roko's tool
//!   policy ([`EffectiveToolPolicy`]) and its server's trust tier
//!   ([`check_tool_tier`]), exactly as roko's own tool loop judges a call of
//!   that server's tool, `<server>.<tool>` ([`mcp_verdict`]). Claude Code
//!   tells the hook nothing of a tool, so roko lists the run's servers'
//!   tools when it spawns the run and writes what each needs, read from its
//!   annotations, and each server's tier into the grants file
//!   ([`super::mcp_grants`]); a file that changed after roko wrote it
//!   refuses every MCP call. A tool the grants do not hold is held to the
//!   MCP spec's defaults, as roko's loop holds a tool that declares none (it
//!   may write and reach the open world), on a `sandboxed` server unless the
//!   grants know the server. A tool the contract's own `allowed_tools` does
//!   not name exactly needs the capabilities the role's tool profile
//!   grants, so a researcher may not write through an MCP server
//!   (gap-6cbbe6) while an implementer may call a read-only, closed-world
//!   one. The run's contract holds its task's list too, marked as the task's
//!   ([`AgentContract::allowed_tools_from_task`]): that list, like a glob,
//!   only narrows (SR2-05). The tier holds whatever the contract names.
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

use roko_core::tool::{ToolError, ToolSource};
use roko_std::tool::builtin::sandbox::{
    check_shell_command, refuse_hidden_rg_search, refuse_tool_path,
};
use serde_json::{Map, Value};

use super::mcp_grants::McpToolGrants;
use crate::mcp::handler::{check_tool_tier, tier_refusal};
use crate::safety::EffectiveToolPolicy;
use crate::safety::contract::AgentContract;
use crate::safety::tool_policy::tool_loop_grant;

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

/// The verdict on an MCP tool call whose hook input is `input`, for a run
/// under the contract whose JSON is `contract`, with what roko listed of the
/// run's MCP tools when it has `grants` (the `mcp` check of the module doc):
/// the call by the role's tool policy, then by its server's tier.
///
/// # Errors
///
/// The reason the call may not run: the policy's or the tier's refusal, or
/// a contract or input the hook cannot read.
pub fn mcp_verdict(
    contract: &str,
    grants: Option<&McpToolGrants>,
    input: &[u8],
) -> Result<(), String> {
    let contract: AgentContract = serde_json::from_str(contract)
        .map_err(|_| "the run's contract is not readable".to_string())?;
    let data: Value =
        serde_json::from_slice(input).map_err(|_| "the hook input is not JSON".to_string())?;
    let tool = data
        .get("tool_name")
        .and_then(Value::as_str)
        .ok_or_else(|| "the hook input names no tool".to_string())?;
    let (definition, tier) = grants.map_or_else(
        || McpToolGrants::default().judge(tool),
        |grants| grants.judge(tool),
    )?;
    EffectiveToolPolicy::of_contract(&contract, tool_loop_grant(Some(&contract)))
        .check(&definition)
        .map_err(|error| error.to_string())?;
    check_tool_tier(tier, definition.permission).map_err(|reason| {
        let server = match &definition.source {
            ToolSource::Mcp { server } => server.as_str(),
            _ => "",
        };
        tier_refusal(&reason, &definition.name, server, tier)
    })
}

/// The verdict on an MCP call for the `mcp` check's `arguments`: the run's
/// contract, then the grants file and its SHA-256 when roko gave the run an
/// MCP config ([`mcp_verdict`]).
///
/// # Errors
///
/// The verdict's refusal, or arguments the hook does not know, or a grants
/// file it cannot read or that does not match its digest.
fn mcp_verdict_for(arguments: &[OsString], input: &[u8]) -> Result<(), String> {
    let grants = match arguments {
        [_] => None,
        [_, path, sha256] => Some(McpToolGrants::read_verified(
            Path::new(path),
            &sha256.to_string_lossy(),
        )?),
        [] => return Err("the MCP guard was given no contract".to_string()),
        _ => return Err("the MCP guard was given arguments it does not know".to_string()),
    };
    mcp_verdict(&arguments[0].to_string_lossy(), grants.as_ref(), input)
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
/// `hook pre-tool-use <check>` (`hook pre-tool-use mcp <contract>
/// [<grants file> <sha256>]` for an MCP tool): read the call from stdin,
/// print [`ALLOW`] on stdout or `BLOCKED: <why>` on stderr, and return the
/// exit code, 0 or 2. `None` when `args` ask for anything else.
pub fn run_from_args(args: impl IntoIterator<Item = OsString>) -> Option<i32> {
    let mut args = args.into_iter().skip(1);
    if args.next()? != "hook" || args.next()? != "pre-tool-use" {
        return None;
    }
    let check = args.next().unwrap_or_default();
    // The `mcp` check's arguments: the run's contract, and its grants.
    let arguments: Vec<OsString> = args.collect();
    let mut input = Vec::new();
    let verdict = match std::io::stdin().read_to_end(&mut input) {
        Ok(_) if check == "mcp" => mcp_verdict_for(&arguments, &input),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::{McpConfig, McpServerConfig, McpToolAnnotations, McpToolDef};
    use crate::safety::contract::AgentContract;
    use roko_core::plugin::PluginTier;

    /// The hook input of a call of `tool`.
    fn mcp_call(tool: &str) -> Vec<u8> {
        serde_json::json!({
            "hook_event_name": "PreToolUse",
            "tool_name": tool,
            "tool_input": {"title": "a title"},
            "cwd": "/tmp",
        })
        .to_string()
        .into_bytes()
    }

    /// The grants of a run with one server, `server` at `tier`, that listed
    /// `tools` (`None`: it was not listed).
    fn grants(server: &str, tier: PluginTier, tools: Option<Vec<McpToolDef>>) -> McpToolGrants {
        let config = McpConfig {
            servers: vec![McpServerConfig {
                name: server.to_string(),
                tier,
                ..McpServerConfig::default()
            }],
        };
        McpToolGrants::from_listing(&config, &[tools])
    }

    /// A tool `name` whose annotations say whether it is read-only, and
    /// that it stays in the closed world.
    fn closed_world(name: &str, read_only: bool) -> McpToolDef {
        McpToolDef {
            name: name.to_string(),
            description: None,
            input_schema: None,
            annotations: Some(McpToolAnnotations {
                read_only: Some(read_only),
                read_only_hint: Some(read_only),
                open_world: Some(false),
                open_world_hint: Some(false),
                ..McpToolAnnotations::default()
            }),
        }
    }

    fn contract_json(role: &str) -> String {
        let contract = AgentContract::load_for_role(role).expect("bundled contract");
        serde_json::to_string(&contract).expect("contract JSON")
    }

    /// SR2-06: the hook judges an MCP call by what roko listed of the
    /// server's tool, so an implementer may call roko-mcp-code's `search`,
    /// whose annotations say it only reads, in the closed world, from a
    /// `sandboxed` server. Without the listing the same call is held to the
    /// MCP spec's defaults and refused: the implementer's loop has no
    /// network.
    #[test]
    fn an_implementer_may_call_a_read_only_mcp_tool() {
        let code = grants(
            "roko-code",
            PluginTier::Sandboxed,
            Some(vec![closed_world("search", true)]),
        );
        let implementer = contract_json("implementer");
        let call = mcp_call("mcp__roko-code__search");
        assert_eq!(mcp_verdict(&implementer, Some(&code), &call), Ok(()));
        let unlisted = mcp_verdict(&implementer, None, &call).expect_err("no annotations");
        assert!(unlisted.contains("network"), "{unlisted}");
        // A researcher, whose profile does not let it run commands, may
        // read through it too.
        assert_eq!(
            mcp_verdict(&contract_json("researcher"), Some(&code), &call),
            Ok(())
        );
    }

    /// SR2-06: the hook applies the server's tier to what a tool's
    /// annotations say it needs: a `sandboxed` server's tool that writes,
    /// even in the closed world, is refused by its tier for an implementer,
    /// whose own grant covers writing; at `standard` it runs.
    #[test]
    fn a_sandboxed_servers_annotated_write_tool_is_refused_by_tier() {
        let write = Some(vec![closed_world("write_note", false)]);
        let implementer = contract_json("implementer");
        let call = mcp_call("mcp__notes__write_note");
        let sandboxed = grants("notes", PluginTier::Sandboxed, write.clone());
        let refused =
            mcp_verdict(&implementer, Some(&sandboxed), &call).expect_err("refused by tier");
        assert!(refused.contains("tier `sandboxed`"), "{refused}");
        assert!(refused.contains("filesystem writes"), "{refused}");
        let standard = grants("notes", PluginTier::Standard, write);
        assert_eq!(mcp_verdict(&implementer, Some(&standard), &call), Ok(()));
    }

    /// SR2-06: the `mcp` check reads the grants file its command line names
    /// only while the file matches the SHA-256 beside it; a file the agent
    /// changed refuses every call, and so do arguments the hook does not
    /// know.
    #[test]
    fn the_mcp_check_refuses_every_call_once_its_grants_file_changes() {
        let code = grants(
            "roko-code",
            PluginTier::Sandboxed,
            Some(vec![closed_world("search", true)]),
        );
        let (path, sha256) = code.write().expect("write the grants");
        let arguments = |sha256: &str| {
            [
                contract_json("implementer"),
                path.display().to_string(),
                sha256.to_string(),
            ]
            .map(OsString::from)
        };
        let call = mcp_call("mcp__roko-code__search");
        assert_eq!(mcp_verdict_for(&arguments(&sha256), &call), Ok(()));
        let other = arguments("00").to_vec();
        let refused = mcp_verdict_for(&other, &call).expect_err("a digest that does not match");
        assert!(refused.contains("changed"), "{refused}");
        std::fs::write(&path, b"{}").expect("change the grants");
        assert!(mcp_verdict_for(&arguments(&sha256), &call).is_err());
        assert!(mcp_verdict_for(&[], &call).is_err());
        let two = arguments(&sha256)[..2].to_vec();
        assert!(mcp_verdict_for(&two, &call).is_err());
    }

    /// gap-6cbbe6: a researcher run by the Claude CLI may not call an MCP
    /// server's write tool, as roko's own tool loop refuses it: the settings
    /// give MCP tools a hook, and the hook holds the call to the role's grant.
    #[test]
    fn a_cli_researcher_may_not_call_an_mcp_write_tool() {
        let researcher = AgentContract::load_for_role("researcher").expect("bundled contract");
        let settings: Value = serde_json::from_str(
            &crate::claude_cli_agent::build_settings_json_under(&researcher),
        )
        .expect("settings JSON");
        let hooks = settings
            .pointer("/hooks/PreToolUse")
            .and_then(Value::as_array)
            .expect("PreToolUse hooks");
        let tool = "mcp__github__create_issue";
        let entry = hooks
            .iter()
            .find(|entry| {
                entry["matcher"].as_str().is_some_and(|matcher| {
                    regex::Regex::new(&format!("^(?:{matcher})$"))
                        .expect("matcher regex")
                        .is_match(tool)
                })
            })
            .expect("a hook for MCP tools");
        let command = entry
            .pointer("/hooks/0/command")
            .and_then(Value::as_str)
            .expect("hook command");
        assert!(command.contains("hook pre-tool-use mcp"), "{command}");

        let contract = serde_json::to_string(&researcher).expect("contract JSON");
        let refused = mcp_verdict(&contract, None, &mcp_call(tool))
            .expect_err("a researcher may not write through an MCP tool");
        assert!(refused.contains("write"), "{refused}");
    }

    /// gap-6cbbe6: the hook judges an MCP call as roko's own tool loop
    /// judges that server's tool, `<server>.<tool>`: a role whose loop keeps
    /// it off the network may not call a tool that may reach the open world
    /// (the implementer, and the auto-fixer, whose loop has no network either),
    /// a contract whose own list names the tool exactly lets it run on a
    /// server whose tier serves it, and a name the contract forbids, a tool
    /// that is no MCP tool and a contract the hook cannot read are refused.
    #[test]
    fn an_mcp_call_is_held_to_the_run_s_contract() {
        // A `standard` server may serve a tool that writes and reaches the
        // network, as an unlisted one may.
        let github = grants("github", PluginTier::Standard, None);
        let verdict = |contract: &AgentContract, tool: &str| {
            mcp_verdict(
                &serde_json::to_string(contract).expect("contract JSON"),
                Some(&github),
                &mcp_call(tool),
            )
        };
        let tool = "mcp__github__create_issue";
        let role = |name: &str| AgentContract::load_for_role(name).expect("bundled contract");

        for name in ["implementer", "auto-fixer"] {
            let refused = verdict(&role(name), tool).expect_err("no network in its loop");
            assert!(refused.contains("github.create_issue"), "{name}: {refused}");
        }

        // The contract's own list that names the tool lets it run. The
        // loop's network still needs a web tool the contract permits, as in
        // roko's own loop.
        let named = AgentContract {
            allowed_tools: Some(vec![
                "read_file".to_string(),
                "web_fetch".to_string(),
                "github.create_issue".to_string(),
            ]),
            ..role("researcher")
        };
        assert_eq!(verdict(&named, tool), Ok(()));
        assert!(verdict(&named, "mcp__github__merge_pr").is_err());

        let forbidden = role("auto-fixer")
            .with_tool_restrictions(None, Some(["github.create_issue".to_string()].as_slice()));
        let refused = verdict(&forbidden, tool).expect_err("forbidden by name");
        assert!(refused.contains("forbidden"), "{refused}");

        for not_mcp in ["Bash", "mcp__github", "mcp____tool", "mcp__github__"] {
            assert!(verdict(&role("auto-fixer"), not_mcp).is_err(), "{not_mcp}");
        }
        assert!(mcp_verdict("not a contract", None, &mcp_call(tool)).is_err());
        assert!(mcp_verdict("{}", None, b"not json").is_err());

        // The tier holds whatever the contract names: on a server the run's
        // grants do not know, `sandboxed`, the named tool may not write.
        let refused = mcp_verdict(
            &serde_json::to_string(&named).expect("contract JSON"),
            None,
            &mcp_call(tool),
        )
        .expect_err("refused by tier");
        assert!(refused.contains("tier `sandboxed`"), "{refused}");
    }

    /// SR2-05: the hook lifts the role's grant only for a tool the run's
    /// contract itself names exactly, as roko's own loop does. The task's
    /// list, which the run's contract holds as the task's, and a glob only
    /// narrow: a Claude CLI researcher whose task names
    /// `github.create_issue`, or lists `github.*`, may not write through the
    /// GitHub server.
    #[test]
    fn a_task_list_or_a_glob_does_not_let_a_cli_researcher_write() {
        // A `standard` server, whose tier serves a tool that writes and
        // reaches the network: the contract alone decides.
        let github = grants("github", PluginTier::Standard, None);
        let verdict = |contract: &AgentContract| {
            mcp_verdict(
                &serde_json::to_string(contract).expect("contract JSON"),
                Some(&github),
                &mcp_call("mcp__github__create_issue"),
            )
        };
        let names = |names: [&str; 3]| names.map(str::to_string).to_vec();
        let researcher = AgentContract::load_for_role("researcher").expect("bundled contract");
        for listed in [
            names(["read_file", "web_fetch", "github.create_issue"]),
            names(["read_file", "web_fetch", "github.*"]),
        ] {
            let run = researcher
                .clone()
                .with_tool_restrictions(Some(&listed), None);
            let refused = verdict(&run).expect_err("a task's list only narrows");
            assert!(refused.contains("write"), "{listed:?}: {refused}");
        }
        let globbed = AgentContract {
            allowed_tools: Some(names(["read_file", "web_fetch", "github.*"])),
            ..researcher.clone()
        };
        assert!(verdict(&globbed).is_err(), "a glob only narrows");
        let named = AgentContract {
            allowed_tools: Some(names(["read_file", "web_fetch", "github.create_issue"])),
            ..researcher
        };
        assert_eq!(verdict(&named), Ok(()));
    }
}
