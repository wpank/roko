//! Adapter for the Cursor CLI, `agent acp`, which roko speaks ACP to over
//! stdio ([`CursorCliAgent`]).
//!
//! # A contract
//!
//! The CLI runs its own tools, its shell, file edits and web tools, under
//! `--force`, which approves every command, and the MCP servers of the
//! user's own Cursor configuration under `--approve-mcps`. roko gives it
//! nothing that holds those tools to a run's contract: ACP's `session/new`
//! takes no tool list, and the CLI's own permission rules and sandbox
//! (`.cursor/cli.json`, `--sandbox`) are not mapped. So a contract that
//! restricts the agent at all is refused before the CLI starts
//! ([`crate::provider::contract_support`]), and failover moves the task to a
//! provider that can enforce it. Only the plugin tools roko serves it
//! (`local_tool_mcp_servers`) are held to the contract, by roko's own
//! bridge.

use crate::Agent;
use crate::cursor_cli_agent::CursorCliAgent;
use crate::provider::contract_support::refuse_unenforced_contract;
use crate::provider::{
    AgentCreationError, AgentOptions, ProviderAdapter, TurnCapEnforcement,
    configured_resource_limits, provider_credential_scrub,
};
use roko_core::agent::ProviderKind;
use roko_core::config::schema::{ModelProfile, ProviderConfig};
use std::path::PathBuf;

/// Adapter for the Cursor ACP subprocess protocol (`agent --force acp`).
pub struct CursorCliAdapter;

impl ProviderAdapter for CursorCliAdapter {
    fn kind(&self) -> ProviderKind {
        ProviderKind::CursorCli
    }

    fn create_agent(
        &self,
        provider: &ProviderConfig,
        model: &ModelProfile,
        options: &AgentOptions,
    ) -> Result<Box<dyn Agent>, AgentCreationError> {
        if provider.kind != self.kind() {
            return Err(AgentCreationError::InvalidKind(provider.kind));
        }
        // The CLI is held to no contract restriction (see the module doc).
        refuse_unenforced_contract(self, provider, model, options)?;

        let command = provider
            .command
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .unwrap_or("agent");

        let working_dir = options
            .working_dir
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

        let timeout_ms = options.effective_timeout_ms(provider.timeout_ms);

        let mut agent = CursorCliAgent::new(command, working_dir)
            .with_timeout_ms(timeout_ms)
            .with_credential_scrub(provider_credential_scrub(provider, options));

        if let Some(limits) = configured_resource_limits(provider)? {
            agent = agent.with_resource_limits(limits);
        }

        if !model.slug.is_empty() {
            agent = agent.with_model(model.slug.clone());
        }
        if !options.name.is_empty() {
            agent = agent.with_name(options.name.clone());
        }
        if let Some(servers) = &options.local_tool_mcp_servers {
            agent =
                agent.with_mcp_servers(servers.iter().map(|server| server.to_acp_json()).collect());
        }
        if let Some(prompt) = &options.system_prompt {
            agent = agent.with_system_prompt(prompt.clone());
        }
        for (key, value) in &options.env {
            agent = agent.with_env_var(key.clone(), value.clone());
        }
        if let Some(max_turns) = options.max_turns {
            agent = agent.with_max_turns(max_turns);
        }

        Ok(Box::new(agent))
    }

    fn supports_per_call_local_mcp(&self, _provider: &ProviderConfig) -> bool {
        true
    }

    /// Cursor has no turn flag, but its ACP stream reports each tool call,
    /// and [`CursorCliAgent::with_max_turns`] stops the run past the cap.
    fn turn_cap_enforcement(&self, _provider: &ProviderConfig) -> TurnCapEnforcement {
        TurnCapEnforcement::ToolCalls
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::config::DEFAULT_TTFT_TIMEOUT_MS;
    use roko_core::{Body, Context, Kind, Signal};
    use std::fs;
    use tempfile::tempdir;

    fn prompt(text: &str) -> Signal {
        Signal::builder(Kind::Prompt).body(Body::text(text)).build()
    }

    fn write_script(path: &std::path::Path, body: &str) {
        fs::write(path, body).expect("write script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(path).expect("script metadata").permissions();
            perms.set_mode(0o755);
            fs::set_permissions(path, perms).expect("chmod script");
        }
    }

    fn cursor_cli_model() -> ModelProfile {
        ModelProfile {
            provider: "cursor_cli".to_string(),
            slug: "composer-2-fast".to_string(),
            context_window: 200_000,
            max_output: Some(8_192),
            supports_tools: true,
            ..Default::default()
        }
    }

    fn mock_script_body() -> String {
        r#"#!/usr/bin/env python3
import sys
import json

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        msg = json.loads(line)
    except json.JSONDecodeError:
        continue
    method = msg.get("method", "")
    msg_id = msg.get("id", 0)

    if method == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": msg_id, "result": {"protocolVersion": 1}}), flush=True)
    elif method == "session/new":
        print(json.dumps({"jsonrpc": "2.0", "id": msg_id, "result": {"sessionId": "adapter-sess"}}), flush=True)
    elif method == "session/prompt":
        print(json.dumps({"jsonrpc": "2.0", "method": "session/update", "params": {"update": {"sessionUpdate": "agent_message_chunk", "content": {"text": "adapter-ok"}}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "id": msg_id, "result": {"stopReason": "end_turn"}}), flush=True)
"#
        .to_string()
    }

    #[tokio::test]
    async fn cursor_cli_adapter_creates_agent_and_runs() {
        let tmp = tempdir().expect("tempdir");
        let script = tmp.path().join("mock-agent.sh");
        write_script(&script, &mock_script_body());

        let provider = ProviderConfig {
            kind: ProviderKind::CursorCli,
            base_url: None,
            api_key_env: None,
            command: Some(script.display().to_string()),
            args: None,
            timeout_ms: Some(10_000),
            ttft_timeout_ms: Some(DEFAULT_TTFT_TIMEOUT_MS),
            connect_timeout_ms: None,
            extra_headers: None,
            max_concurrent: None,
            limits: None,
            require_confirmation: false,
            stream_usage: None,
            billing: None,
        };
        let options = AgentOptions {
            timeout_ms: Some(10_000),
            name: "cursor-cli-adapter".to_string(),
            ..Default::default()
        };
        let model = cursor_cli_model();

        let adapter = CursorCliAdapter;
        assert_eq!(adapter.kind(), ProviderKind::CursorCli);

        let agent = adapter
            .create_agent(&provider, &model, &options)
            .expect("create agent");
        assert_eq!(agent.name(), "cursor-cli-adapter");

        let result = agent.run(&prompt("hello"), &Context::now()).await;
        assert!(
            result.success,
            "{}",
            result.output.body.as_text().unwrap_or("unknown")
        );
        assert_eq!(result.output.body.as_text().unwrap_or(""), "adapter-ok");
    }

    /// TQ-10: the Cursor CLI runs its shell, edits and web tools itself,
    /// outside roko's shell policy (`safety/shell_policy_tests.rs`), and
    /// `--force` approves each of its commands (gap-e44df9 would answer each
    /// permission request with roko's guard instead). So what holds a run is
    /// where roko starts it: its workspace and its working directory are the
    /// attempt's own checkout, which a Graph run gives this provider only as
    /// a per-task worktree (decision 1214). The launch line is roko's flags
    /// and nothing more. A mock ACP server records what it was started with.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_cursor_cli_run_starts_in_its_attempts_checkout() {
        let tmp = tempdir().expect("tempdir");
        let script = tmp.path().join("mock-agent.py");
        let launch = tmp.path().join("launch.json");
        write_script(
            &script,
            &mock_script_body().replacen(
                "import json\n",
                &format!(
                    "import json\nimport os\nwith open({launch:?}, \"w\") as out:\n    \
                     json.dump({{\"argv\": sys.argv[1:], \"cwd\": os.getcwd()}}, out)\n",
                    launch = launch.display().to_string()
                ),
                1,
            ),
        );
        let attempt = tempdir().expect("attempt checkout");
        let attempt_dir = attempt.path().canonicalize().expect("canonical checkout");
        let provider = ProviderConfig {
            kind: ProviderKind::CursorCli,
            command: Some(script.display().to_string()),
            timeout_ms: Some(10_000),
            ttft_timeout_ms: Some(DEFAULT_TTFT_TIMEOUT_MS),
            ..ProviderConfig::default()
        };
        let options = AgentOptions {
            timeout_ms: Some(10_000),
            working_dir: Some(attempt_dir.clone()),
            ..Default::default()
        };
        let agent = CursorCliAdapter
            .create_agent(&provider, &cursor_cli_model(), &options)
            .expect("create agent");

        let result = agent.run(&prompt("hello"), &Context::now()).await;
        assert!(
            result.success,
            "{}",
            result.output.body.as_text().unwrap_or("unknown")
        );
        let launch: serde_json::Value =
            serde_json::from_slice(&fs::read(&launch).expect("the launch record"))
                .expect("launch json");
        let workspace = attempt_dir.display().to_string();
        assert_eq!(
            launch["argv"],
            serde_json::json!([
                "--force",
                "--approve-mcps",
                "--workspace",
                workspace,
                "--output-format",
                "json",
                "--model",
                "composer-2-fast",
                "acp"
            ]),
            "{launch}"
        );
        assert_eq!(launch["cwd"], workspace, "{launch}");
    }

    #[tokio::test]
    async fn cursor_cli_adapter_defaults_command_to_agent() {
        let provider = ProviderConfig {
            kind: ProviderKind::CursorCli,
            base_url: None,
            api_key_env: None,
            command: None, // No command specified.
            args: None,
            timeout_ms: Some(1_000),
            ttft_timeout_ms: Some(DEFAULT_TTFT_TIMEOUT_MS),
            connect_timeout_ms: None,
            extra_headers: None,
            max_concurrent: None,
            limits: None,
            require_confirmation: false,
            stream_usage: None,
            billing: None,
        };
        let options = AgentOptions {
            name: "default-cmd".to_string(),
            ..Default::default()
        };
        let model = cursor_cli_model();

        let adapter = CursorCliAdapter;
        // Should succeed construction even without command (defaults to "agent").
        let agent = adapter.create_agent(&provider, &model, &options);
        assert!(agent.is_ok());
        assert_eq!(agent.unwrap().name(), "default-cmd");
    }

    /// The Cursor CLI runs its own tools under `--force`, and the MCP
    /// servers of the user's Cursor configuration under `--approve-mcps`;
    /// nothing roko passes it holds the agent to a contract. So a contract
    /// that forbids tools, names the only ones a role may call, or keeps its
    /// role off the network is refused, naming what it restricts, before the
    /// CLI starts, and one that restricts nothing runs as before.
    #[test]
    fn cursor_cli_adapter_refuses_a_contract_it_cannot_enforce() {
        use crate::provider::ContractRestriction;
        use crate::safety::contract::{AgentContract, GovernanceRule};

        let tmp = tempdir().expect("tempdir");
        let script = tmp.path().join("mock-agent.sh");
        write_script(&script, &mock_script_body());
        let provider = ProviderConfig {
            kind: ProviderKind::CursorCli,
            command: Some(script.display().to_string()),
            ..ProviderConfig::default()
        };
        let build = |contract: AgentContract| {
            let options = AgentOptions {
                agent_contract: Some(contract),
                ..Default::default()
            };
            CursorCliAdapter.create_agent(&provider, &cursor_cli_model(), &options)
        };
        let researcher = AgentContract {
            role: "researcher".to_string(),
            ..AgentContract::default()
        };
        let forbids_bash = AgentContract {
            governance: vec![GovernanceRule::ForbiddenTools(vec!["bash".to_string()])],
            ..researcher.clone()
        };
        for (contract, wanted) in [
            (
                forbids_bash,
                ContractRestriction::ForbiddenTools(vec!["bash".to_string()]),
            ),
            (
                AgentContract::load_for_role("implementer").expect("bundled contract"),
                ContractRestriction::ForbiddenTools(vec![
                    "web_fetch".to_string(),
                    "web_search".to_string(),
                ]),
            ),
            (
                AgentContract::load_for_role("auto-fixer").expect("bundled contract"),
                ContractRestriction::NoNetwork,
            ),
        ] {
            match build(contract) {
                Err(error @ AgentCreationError::ContractUnenforceable { .. }) => {
                    let AgentCreationError::ContractUnenforceable {
                        provider,
                        restriction,
                        ..
                    } = &error
                    else {
                        unreachable!()
                    };
                    assert_eq!(*provider, ProviderKind::CursorCli);
                    assert_eq!(*restriction, wanted);
                    assert!(error.to_string().contains("CursorCli"), "{error}");
                }
                other => panic!(
                    "a contract Cursor cannot enforce was taken: {:?}",
                    other.err()
                ),
            }
        }
        assert!(
            build(researcher).is_ok(),
            "a contract that restricts nothing runs"
        );
    }
}
