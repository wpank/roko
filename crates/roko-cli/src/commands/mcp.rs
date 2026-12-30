//! `roko config mcp`: list, test and add the MCP servers of the workspace's MCP config.

use anyhow::{Context as _, Result, anyhow};
use clap::Subcommand;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Subcommand)]
pub(crate) enum ConfigMcpCmd {
    /// List configured MCP servers.
    List,
    /// Test an MCP server by performing a real initialize + tools/list handshake.
    Test {
        /// MCP server name from the config.
        name: String,
        /// Per-stage timeout in seconds (applies to initialize, tools/list, and shutdown).
        #[arg(long, default_value_t = roko_core::defaults::DEFAULT_MCP_DISCOVERY_TIMEOUT_SECS, value_parser = clap::value_parser!(u64).range(1..=60))]
        timeout_secs: u64,
    },
    /// Add an MCP server entry to `.roko/mcp-config.json`.
    Add {
        /// Server name (e.g. "roko").
        name: String,
        /// Launch command (e.g. "/usr/local/bin/roko-mcp").
        command: String,
        /// Optional arguments.
        #[arg(last = true)]
        args: Vec<String>,
    },
}

/// Dispatch `roko config mcp` subcommands.
pub(crate) async fn dispatch_mcp_cmd(cmd: &ConfigMcpCmd, workdir: &Path) -> Result<()> {
    match cmd {
        ConfigMcpCmd::List => {
            let wd = workdir;
            let resolved = resolve_mcp_config_path(None, wd);
            let path = resolved.ok_or_else(|| {
                anyhow!("no MCP config found; set agent.mcp_config in roko.toml or create .roko/mcp.json")
            })?;
            let cfg = roko_agent::mcp::McpConfig::load(&path)
                .map_err(|e| anyhow!("load MCP config from {}: {}", path.display(), e))?;
            println!("MCP config: {}", path.display());
            if cfg.servers.is_empty() {
                println!("  (no servers configured)");
            } else {
                println!("{} server(s):", cfg.servers.len());
                for server in &cfg.servers {
                    println!("  [{:?}] {} ({})", server.tier, server.name, server.command);
                }
            }
            Ok(())
        }
        ConfigMcpCmd::Test { name, timeout_secs } => {
            let wd = workdir;
            let resolved = resolve_mcp_config_path(None, wd);
            let path = resolved.ok_or_else(|| {
                anyhow!("no MCP config found; set agent.mcp_config in roko.toml or create .roko/mcp.json")
            })?;
            if !path.is_file() {
                return Err(anyhow!("MCP config file not found: {}", path.display()));
            }
            let cfg = roko_agent::mcp::McpConfig::load(&path)
                .map_err(|e| anyhow!("parse MCP config at {}: {}", path.display(), e))?;
            // A server the config does not name is the answer (exit 1); a
            // config that is not there is a config error (exit 2).
            let server = cfg
                .servers
                .iter()
                .find(|s| s.name == *name)
                .ok_or_else(|| {
                    roko_cli::cli_output::CommandFailure::not_found(format!(
                        "server '{}' not found in {}",
                        name,
                        path.display()
                    ))
                    .with_hint("run `roko config mcp list` to see the servers")
                })?;
            let custom_timeout = Some(Duration::from_secs(*timeout_secs));
            let report =
                roko_agent::mcp::test_mcp_server(server, path.clone(), custom_timeout).await;
            println!("MCP test: {} ({})", server.name, path.display());
            println!("  status: {:?}", report.status);
            println!(
                "  protocol: {}",
                report.protocol_version.as_deref().unwrap_or("n/a")
            );
            println!("  tools: {}", report.tool_count);
            if report.status == roko_agent::mcp::McpTestStatus::Failed {
                return Err(anyhow!("MCP test failed for server '{}'", name));
            }
            Ok(())
        }
        ConfigMcpCmd::Add {
            name,
            command,
            args,
        } => {
            let wd = workdir;
            let path = {
                let roko_dir = roko_fs::RokoLayout::for_project(&wd).root().to_path_buf();
                roko_core::roko_dir::create_dir_all(&roko_dir)
                    .with_context(|| format!("create {}", roko_dir.display()))?;
                roko_dir.join("mcp.json")
            };
            let mut cfg = if path.is_file() {
                roko_agent::mcp::McpConfig::load(&path).map_err(|e| {
                    anyhow!("load existing MCP config from {}: {}", path.display(), e)
                })?
            } else {
                roko_agent::mcp::McpConfig {
                    servers: Vec::new(),
                }
            };
            if cfg.servers.iter().any(|s| s.name == *name) {
                return Err(anyhow!(
                    "server '{}' already exists in {}",
                    name,
                    path.display()
                ));
            }
            cfg.servers.push(roko_agent::mcp::McpServerConfig {
                name: name.clone(),
                transport: roko_agent::mcp::McpTransportConfig::Stdio,
                command: command.clone(),
                args: args.clone(),
                env: Default::default(),
                endpoint: None,
                auth_token: None,
                tier: Default::default(),
            });
            // Loading the config would refuse the name (SR2-06).
            cfg.check_server_names().map_err(|server| {
                anyhow!(
                    "server name '{server}' has `__` in it, which the Claude CLI uses to separate \
                     a server's name from its tool's (`mcp__<server>__<tool>`): choose another"
                )
            })?;
            let json = serde_json::to_string_pretty(&cfg).context("serialize MCP config")?;
            std::fs::write(&path, json).with_context(|| format!("write {}", path.display()))?;
            println!("added server '{}' to {}", name, path.display());
            Ok(())
        }
    }
}

/// Resolve the MCP config path using the following chain:
/// 1. Explicit path (if provided)
/// 2. `.roko/mcp.json` relative to workdir
/// 3. `~/.claude/mcp-config.json`
/// 4. Walk-up `.mcp.json` discovery from workdir
pub(crate) fn resolve_mcp_config_path(explicit: Option<&Path>, workdir: &Path) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return Some(p.to_path_buf());
    }
    let roko_local = roko_fs::RokoLayout::for_project(&workdir).mcp_config_path();
    if roko_local.is_file() {
        return Some(roko_local);
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let claude_default = home.join(".claude").join("mcp-config.json");
        if claude_default.is_file() {
            return Some(claude_default);
        }
    }
    roko_agent::mcp::find_mcp_config(workdir)
        .and_then(|r| r.ok())
        .map(|(p, _)| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SR2-06: `roko config mcp add` refuses a server name that loading the
    /// config would refuse, one with `__`, and writes nothing; a name with
    /// one `_` is added.
    #[tokio::test]
    async fn adding_a_server_refuses_a_name_with_a_double_underscore() {
        let dir = tempfile::tempdir().expect("tempdir");
        let add = |name: &str| ConfigMcpCmd::Add {
            name: name.to_string(),
            command: "roko-mcp-code".to_string(),
            args: Vec::new(),
        };
        let refused = dispatch_mcp_cmd(&add("roko__code"), dir.path())
            .await
            .expect_err("a name with `__`");
        assert!(refused.to_string().contains("roko__code"), "{refused}");
        let path = roko_fs::RokoLayout::for_project(dir.path())
            .root()
            .join("mcp.json");
        assert!(!path.exists(), "a refused server was written");
        dispatch_mcp_cmd(&add("roko_code"), dir.path())
            .await
            .expect("a name with one `_`");
        assert!(roko_agent::mcp::McpConfig::load(&path).is_ok());
    }
}
