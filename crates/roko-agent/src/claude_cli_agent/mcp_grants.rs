//! What the Claude CLI's MCP hook knows of the MCP tools a run is given
//! (SR2-06).
//!
//! Claude Code tells the hook the name of a tool call, `mcp__<server>__<tool>`,
//! and nothing of the tool. So when roko spawns a Claude CLI run under a
//! contract, it lists each server of the run's MCP config itself
//! (`tools/list`, [`list_mcp_server_tools`]), reads what each tool needs from
//! its annotations as roko's own tool loop does ([`mcp_to_tool_def`]), and
//! writes that, with each server's trust tier, into a file of the run's own
//! ([`McpToolGrants::write`]). The hook's command line names the file and its
//! SHA-256, and the hook reads the file only when the digest matches
//! ([`McpToolGrants::read_verified`]): the agent the hook guards can write
//! files, so a file that changed after roko wrote it refuses every MCP call.
//!
//! A listing is cached per MCP config, by its text, for the life of the
//! process ([`resolve`]): a plan run spawns many Claude CLI runs with one
//! config, and each listing starts every server once more. A listing in
//! which a server failed to answer is not cached, so the next run tries
//! again. A server roko does not list, an HTTP one (roko has no HTTP MCP
//! client) or an `untrusted` one (which the run is never given), keeps its
//! tier.
//!
//! A tool the file does not hold is judged as the MCP spec's defaults say a
//! tool with no annotations is, one that may write and reach the network, at
//! its server's tier when the file knows the server, else `sandboxed`, the
//! config's default: missing knowledge fails closed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use parking_lot::Mutex;
use roko_core::plugin::PluginTier;
use roko_core::tool::{ToolDef, ToolPermission};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::mcp::{
    CLAUDE_MCP_NAME_SEPARATOR, McpConfig, McpToolDef, McpTransportConfig, list_mcp_server_tools,
    mcp_to_tool_def,
};

/// The prefix of the Claude CLI's name for an MCP tool.
const CLAUDE_MCP_PREFIX: &str = "mcp__";

/// The name prefix of the file a run hands its hook ([`McpToolGrants::write`]).
pub const GRANTS_FILE_PREFIX: &str = "roko-claude-mcp-grants-";

/// What the hook knows of one server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerGrant {
    /// The server's name in roko's config, which roko's names for its tools
    /// start with (`<server>.<tool>`).
    pub name: String,
    /// The server's trust tier.
    pub tier: PluginTier,
}

/// What the hook knows of one listed tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpToolGrant {
    /// The server's name in roko's config.
    pub server: String,
    /// The tool's name on its server.
    pub tool: String,
    /// What a call of the tool needs, read from its annotations.
    pub permission: ToolPermission,
}

/// What the Claude CLI's MCP hook knows of a run's MCP tools (see the module
/// doc).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpToolGrants {
    /// Each server, by its name in the Claude CLI's tool names.
    servers: BTreeMap<String, McpServerGrant>,
    /// Each listed tool, by the Claude CLI's name for it.
    tools: BTreeMap<String, McpToolGrant>,
}

/// A server's or a tool's name as the Claude CLI writes it in a tool's
/// name: each character other than an ASCII letter, a digit, `_` or `-`
/// becomes `_`. A name roko normalizes differently from the CLI is not found
/// in the grants, and its calls are judged as an unknown tool's.
fn claude_name(name: &str) -> String {
    name.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

/// The Claude CLI's name for `server`'s tool `tool`, `mcp__<server>__<tool>`.
#[must_use]
pub fn claude_tool_name(server: &str, tool: &str) -> String {
    format!(
        "{CLAUDE_MCP_PREFIX}{}{CLAUDE_MCP_NAME_SEPARATOR}{}",
        claude_name(server),
        claude_name(tool)
    )
}

impl McpToolGrants {
    /// The grants of `config`'s servers, each with the tools `listed` holds
    /// for it (`None` for a server that was not listed), in `config`'s order.
    /// Two servers or two tools whose Claude CLI names are the same are left
    /// out, so that their calls are judged as unknown tools'.
    #[must_use]
    pub fn from_listing(config: &McpConfig, listed: &[Option<Vec<McpToolDef>>]) -> Self {
        let mut grants = Self::default();
        let mut clashing = BTreeSet::new();
        for server in &config.servers {
            let key = claude_name(&server.name);
            let grant = McpServerGrant {
                name: server.name.clone(),
                tier: server.tier,
            };
            if grants.servers.insert(key.clone(), grant).is_some() {
                clashing.insert(key);
            }
        }
        for key in &clashing {
            grants.servers.remove(key);
        }
        clashing.clear();
        for (server, tools) in config.servers.iter().zip(listed) {
            for tool in tools.iter().flatten() {
                let key = claude_tool_name(&server.name, &tool.name);
                let grant = McpToolGrant {
                    server: server.name.clone(),
                    tool: tool.name.clone(),
                    permission: mcp_to_tool_def(tool, &server.name).permission,
                };
                if grants.tools.insert(key.clone(), grant).is_some() {
                    clashing.insert(key);
                }
            }
        }
        for key in &clashing {
            grants.tools.remove(key);
        }
        grants
    }

    /// The definition and the server tier the hook judges a call of `tool`,
    /// the Claude CLI's name for it, by. A listed tool has its own
    /// permission; any other is a tool with no annotations, which may write
    /// and reach the network, named `<server>.<tool>` at the first `__` after
    /// `mcp__` (a server's name holds none, `McpConfig::check_server_names`).
    /// The tier is the server's when the grants know it, else `sandboxed`.
    ///
    /// # Errors
    ///
    /// `tool` is not an MCP server's tool.
    pub fn judge(&self, tool: &str) -> Result<(ToolDef, PluginTier), String> {
        let not_mcp = || format!("{tool} is not an MCP server's tool");
        let rest = tool.strip_prefix(CLAUDE_MCP_PREFIX).ok_or_else(not_mcp)?;
        let (server, name) = rest
            .split_once(CLAUDE_MCP_NAME_SEPARATOR)
            .filter(|(server, name)| !server.is_empty() && !name.is_empty())
            .ok_or_else(not_mcp)?;
        let unannotated = |name: &str, server: &str| {
            let definition = McpToolDef {
                name: name.to_string(),
                description: None,
                input_schema: None,
                annotations: None,
            };
            mcp_to_tool_def(&definition, server)
        };
        let tier_of = |server: &str| {
            self.servers
                .get(&claude_name(server))
                .map_or(PluginTier::Sandboxed, |grant| grant.tier)
        };
        if let Some(grant) = self.tools.get(tool) {
            let mut definition = unannotated(&grant.tool, &grant.server);
            definition.permission = grant.permission;
            return Ok((definition, tier_of(&grant.server)));
        }
        let (server, tier) = self.servers.get(server).map_or_else(
            || (server.to_string(), PluginTier::Sandboxed),
            |grant| (grant.name.clone(), grant.tier),
        );
        Ok((unannotated(name, &server), tier))
    }

    /// Write these grants for a run: a JSON file, removed when the returned
    /// path drops, and the SHA-256 of its bytes in hex, which the hook's
    /// command line carries.
    ///
    /// # Errors
    ///
    /// The file cannot be written.
    pub fn write(&self) -> std::io::Result<(tempfile::TempPath, String)> {
        let bytes = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        let mut file = tempfile::Builder::new()
            .prefix(GRANTS_FILE_PREFIX)
            .suffix(".json")
            .tempfile()?;
        std::io::Write::write_all(&mut file, &bytes)?;
        std::io::Write::flush(&mut file)?;
        Ok((file.into_temp_path(), sha256_hex(&bytes)))
    }

    /// The grants at `path`, when the SHA-256 of its bytes is `sha256`.
    ///
    /// # Errors
    ///
    /// The file cannot be read, does not match the digest, or holds no
    /// grants.
    pub fn read_verified(path: &Path, sha256: &str) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|_| {
            "the MCP tool grants roko wrote for this run cannot be read".to_string()
        })?;
        if !sha256_hex(&bytes).eq_ignore_ascii_case(sha256.trim()) {
            return Err(
                "the MCP tool grants roko wrote for this run were changed after it wrote them"
                    .to_string(),
            );
        }
        serde_json::from_slice(&bytes)
            .map_err(|_| "the MCP tool grants roko wrote for this run are not readable".to_string())
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The listings [`resolve`] keeps, by the config's text.
static LISTINGS: LazyLock<Mutex<HashMap<String, Arc<McpToolGrants>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// How one server's listing went.
enum Listing {
    /// It listed these tools.
    Listed(Vec<McpToolDef>),
    /// roko does not list it: an HTTP server, or an `untrusted` one.
    Skipped,
    /// It did not answer.
    Failed,
}

/// The grants of `config`'s servers: each stdio server's tools as it lists
/// them now, its servers started at once, or as a listing of the same
/// config already said (see the module doc).
pub async fn resolve(config: &McpConfig) -> Arc<McpToolGrants> {
    let key = serde_json::to_string(config).unwrap_or_default();
    if let Some(grants) = LISTINGS.lock().get(&key) {
        return Arc::clone(grants);
    }
    let listings = futures::future::join_all(config.servers.iter().map(|server| async move {
        if server.transport != McpTransportConfig::Stdio || server.tier == PluginTier::Untrusted {
            return Listing::Skipped;
        }
        match list_mcp_server_tools(server).await {
            Ok(tools) => Listing::Listed(tools),
            Err(error) => {
                tracing::warn!(
                    server = %server.name,
                    %error,
                    "MCP server not listed: the Claude CLI's MCP hook judges its tools as tools \
                     with no annotations"
                );
                Listing::Failed
            }
        }
    }))
    .await;
    let complete = !listings
        .iter()
        .any(|listing| matches!(listing, Listing::Failed));
    let listed: Vec<Option<Vec<McpToolDef>>> = listings
        .into_iter()
        .map(|listing| match listing {
            Listing::Listed(tools) => Some(tools),
            Listing::Skipped | Listing::Failed => None,
        })
        .collect();
    let grants = Arc::new(McpToolGrants::from_listing(config, &listed));
    if complete {
        LISTINGS.lock().insert(key, Arc::clone(&grants));
    }
    grants
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::{McpServerConfig, McpToolAnnotations};

    /// A tool `name` whose annotations say read-only and closed world, as
    /// roko-mcp-code's tools do.
    fn read_only(name: &str) -> McpToolDef {
        McpToolDef {
            name: name.to_string(),
            description: None,
            input_schema: None,
            annotations: Some(McpToolAnnotations {
                read_only_hint: Some(true),
                open_world_hint: Some(false),
                ..McpToolAnnotations::default()
            }),
        }
    }

    fn server(name: &str, tier: PluginTier) -> McpServerConfig {
        McpServerConfig {
            name: name.to_string(),
            command: "/bin/sh".to_string(),
            tier,
            ..McpServerConfig::default()
        }
    }

    #[test]
    fn a_listed_tool_is_judged_by_its_annotations_and_its_servers_tier() {
        let config = McpConfig {
            servers: vec![
                server("code", PluginTier::Sandboxed),
                server("gh", PluginTier::Trusted),
            ],
        };
        let grants = McpToolGrants::from_listing(&config, &[Some(vec![read_only("search")]), None]);

        let (search, tier) = grants.judge("mcp__code__search").expect("an MCP tool");
        assert_eq!(search.name, "code.search");
        assert_eq!(search.permission, ToolPermission::read_only());
        assert_eq!(tier, PluginTier::Sandboxed);

        // A tool nobody listed may write and reach the network, at its
        // server's tier, or `sandboxed` for a server the grants do not know.
        let (merge, tier) = grants.judge("mcp__gh__merge_pr").expect("an MCP tool");
        assert_eq!(merge.name, "gh.merge_pr");
        assert!(merge.permission.write && merge.permission.network);
        assert_eq!(tier, PluginTier::Trusted);
        let (_, tier) = grants.judge("mcp__elsewhere__run").expect("an MCP tool");
        assert_eq!(tier, PluginTier::Sandboxed);
        // A tool name may hold `__`; a server name never does.
        let (nested, _) = grants.judge("mcp__code__find__all").expect("an MCP tool");
        assert_eq!(nested.name, "code.find__all");

        for not_mcp in ["Bash", "mcp__code", "mcp____search", "mcp__code__"] {
            assert!(grants.judge(not_mcp).is_err(), "{not_mcp}");
        }
    }

    /// The Claude CLI writes a name's other characters as `_`; two tools it
    /// would name alike are left out, so that neither is trusted for the
    /// other.
    #[test]
    fn tools_the_claude_cli_names_alike_are_left_out() {
        let config = McpConfig {
            servers: vec![server("docs", PluginTier::Sandboxed)],
        };
        let grants = McpToolGrants::from_listing(
            &config,
            &[Some(vec![
                read_only("get.page"),
                read_only("get_page"),
                read_only("list pages"),
            ])],
        );
        let (page, _) = grants.judge("mcp__docs__get_page").expect("an MCP tool");
        assert!(page.permission.write, "an ambiguous name is not trusted");
        let (list, _) = grants.judge("mcp__docs__list_pages").expect("an MCP tool");
        assert_eq!(list.name, "docs.list pages");
        assert_eq!(list.permission, ToolPermission::read_only());
    }

    #[test]
    fn the_hook_reads_only_the_grants_roko_wrote() {
        let config = McpConfig {
            servers: vec![server("code", PluginTier::Sandboxed)],
        };
        let grants = McpToolGrants::from_listing(&config, &[Some(vec![read_only("search")])]);
        let (path, sha256) = grants.write().expect("write the grants");
        assert!(
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(GRANTS_FILE_PREFIX))
        );
        assert_eq!(McpToolGrants::read_verified(&path, &sha256), Ok(grants));

        // A file the agent rewrote to call a write tool read-only no longer
        // matches its digest.
        let forged = std::fs::read_to_string(&path)
            .expect("read the grants")
            .replace("\"write\":false", "\"write\":true");
        std::fs::write(&path, forged).expect("forge the grants");
        let refused = McpToolGrants::read_verified(&path, &sha256).expect_err("a changed file");
        assert!(refused.contains("changed"), "{refused}");
    }

    /// A stdio MCP server in POSIX sh that counts its starts in `$1` and
    /// lists a read-only `search` and an unannotated `push`.
    #[cfg(unix)]
    const LISTING_SERVER: &str = r#"
echo started >> "$1"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"fake","version":"0"}}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"search","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true,"openWorldHint":false}},{"name":"push","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
  esac
done
"#;

    /// The listing reads each tool's annotations from the server itself, and
    /// a second run with the same config uses the first one's listing
    /// without starting the server again.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_config_is_listed_once_and_its_tools_keep_their_annotations() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = dir.path().join("server.sh");
        std::fs::write(&script, LISTING_SERVER).expect("server script");
        let starts = dir.path().join("starts");
        let config = McpConfig {
            servers: vec![
                McpServerConfig {
                    args: vec![script.display().to_string(), starts.display().to_string()],
                    ..server("code", PluginTier::Sandboxed)
                },
                McpServerConfig {
                    transport: McpTransportConfig::Http,
                    endpoint: Some("https://example.invalid/mcp".to_string()),
                    ..server("remote", PluginTier::Standard)
                },
            ],
        };

        let grants = resolve(&config).await;
        let (search, _) = grants.judge("mcp__code__search").expect("an MCP tool");
        assert_eq!(search.permission, ToolPermission::read_only());
        let (push, _) = grants.judge("mcp__code__push").expect("an MCP tool");
        assert!(push.permission.write && push.permission.network);
        let (_, tier) = grants.judge("mcp__remote__fetch").expect("an MCP tool");
        assert_eq!(
            tier,
            PluginTier::Standard,
            "an unlisted server keeps its tier"
        );

        let again = resolve(&config).await;
        assert!(Arc::ptr_eq(&grants, &again));
        let started = std::fs::read_to_string(&starts).expect("the server ran");
        assert_eq!(started.lines().count(), 1, "{started}");
    }
}
