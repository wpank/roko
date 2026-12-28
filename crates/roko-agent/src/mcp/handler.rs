//! MCP-backed tool handlers for the dispatcher.
//!
//! MCP-discovered tools are registered under `{server}.{tool}` names via
//! [`super::mcp_to_tool_def`]. [`McpHandlerResolver`] uses that prefix to route
//! dynamic tool calls to the correct live MCP client while still deferring to a
//! static resolver for built-in tools first.
//!
//! It also holds each call to its server's trust tier, the `tier` of the
//! server in the MCP config: a tool that needs a capability the tier does not
//! permit ([`check_tool_tier`]) resolves to a [`DeniedToolHandler`]. What a
//! tool needs is what its server's annotations say (`readOnlyHint`,
//! `destructiveHint`, `openWorldHint`), read once into its definition's
//! permission bits ([`EffectiveHints::permission`]), never words in its
//! name: `merge_pr` reads as a read by name, and is a destructive write by
//! its annotations (gap-dc69ae). The check fails closed twice over: a server
//! whose tier the resolver was not given is `Sandboxed`, the config's default
//! (gap-20e58c), and a tool whose definition it was not given, or whose
//! server sends no annotations, may write and reaches the network, as the
//! MCP spec's defaults say.
//!
//! [`EffectiveHints::permission`]: super::client::EffectiveHints::permission

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use roko_core::plugin::PluginTier;
use roko_core::tool::{
    ToolCall, ToolContext, ToolDef, ToolError, ToolHandler, ToolPermission, ToolResult,
};

use super::client::{McpContent, McpError, McpToolAnnotations, McpToolResult};
use super::error_accumulator::McpErrorAccumulator;
use super::{McpClient, Transport};
use crate::dispatcher::HandlerResolver;
use crate::safety::capabilities::{Capability, check_plugin_tier};

use super::MCP_TOOL_SEPARATOR;

/// Dispatcher resolver that falls back from built-in handlers to live MCP
/// clients for namespaced MCP tools.
pub struct McpHandlerResolver<T: Transport> {
    static_resolver: Arc<dyn HandlerResolver>,
    mcp_clients: HashMap<String, Arc<McpClient<T>>>,
    error_accumulator: Option<McpErrorAccumulator>,
    /// Each server's trust tier, which `resolve` checks every MCP tool
    /// against. A server missing here is `Sandboxed`.
    server_tiers: HashMap<String, PluginTier>,
    /// What a call of each tool needs, by its `{server}.{tool}` name: its
    /// definition's permission bits. A tool missing here needs what an
    /// unannotated one does.
    tool_needs: HashMap<String, ToolPermission>,
}

impl<T: Transport> McpHandlerResolver<T> {
    /// Create a resolver that checks `static_resolver` first, then resolves MCP
    /// tools using the `{server}.{tool}` naming convention. Every server is
    /// `Sandboxed` until [`with_server_tiers`](Self::with_server_tiers) says
    /// otherwise.
    #[must_use]
    pub fn new(
        static_resolver: Arc<dyn HandlerResolver>,
        mcp_clients: HashMap<String, Arc<McpClient<T>>>,
    ) -> Self {
        Self {
            static_resolver,
            mcp_clients,
            error_accumulator: None,
            server_tiers: HashMap::new(),
            tool_needs: HashMap::new(),
        }
    }

    /// Attach an error accumulator that records MCP failures for later query.
    ///
    /// When set, any MCP tool call that fails (transport or server error) will
    /// be non-blockingly recorded in the accumulator. The session continues
    /// regardless — errors are informational.
    #[must_use]
    pub fn with_error_accumulator(mut self, accumulator: McpErrorAccumulator) -> Self {
        self.error_accumulator = Some(accumulator);
        self
    }

    /// Give the servers their trust tiers, the `tier` each has in the MCP
    /// config.
    ///
    /// `resolve` verifies that a server's tier permits what a call of the
    /// tool needs ([`check_tool_tier`]); a server missing from `tiers` is
    /// [`PluginTier::Sandboxed`]. If the tier check fails, a
    /// [`DeniedToolHandler`] is returned instead of the live MCP handler.
    #[must_use]
    pub fn with_server_tiers(mut self, tiers: HashMap<String, PluginTier>) -> Self {
        self.server_tiers = tiers;
        self
    }

    /// Give the resolver the definitions of the servers' tools, whose
    /// permission bits ([`mcp_to_tool_def`](super::mcp_to_tool_def) reads
    /// them from each tool's annotations) say what a call of it needs. A
    /// tool not among `tools` needs what an unannotated tool does: to write
    /// and to reach the network.
    #[must_use]
    pub fn with_tools(mut self, tools: &[ToolDef]) -> Self {
        self.tool_needs = tools
            .iter()
            .map(|tool| (tool.name.clone(), tool.permission))
            .collect();
        self
    }

    /// Borrow the attached error accumulator, if any.
    #[must_use]
    pub fn error_accumulator(&self) -> Option<&McpErrorAccumulator> {
        self.error_accumulator.as_ref()
    }
}

impl<T: Transport + 'static> HandlerResolver for McpHandlerResolver<T> {
    fn resolve(&self, name: &str) -> Option<Arc<dyn ToolHandler>> {
        if let Some(handler) = self.static_resolver.resolve(name) {
            return Some(handler);
        }

        let (server_name, remote_name) = split_prefixed_tool_name(name)?;
        let client = self.mcp_clients.get(server_name)?;

        // The server's trust tier must permit what a call of the tool needs.
        let tier = self
            .server_tiers
            .get(server_name)
            .copied()
            .unwrap_or(PluginTier::Sandboxed);
        let needs = self
            .tool_needs
            .get(name)
            .copied()
            .unwrap_or_else(|| McpToolAnnotations::effective(None).permission());
        if let Err(reason) = check_tool_tier(tier, needs) {
            tracing::warn!(
                server = server_name,
                tool = name,
                %reason,
                "MCP tier check denied tool"
            );
            let reason = tier_refusal(&reason, name, server_name, tier);
            return Some(Arc::new(DeniedToolHandler::new(name, reason)));
        }

        Some(Arc::new(
            McpToolHandler::new(
                Arc::clone(client),
                name.to_string(),
                remote_name.to_string(),
            )
            .with_error_accumulator_opt(self.error_accumulator.clone()),
        ))
    }
}

// ─── Tier-check helpers ─────────────────────────────────────────────

/// Whether an MCP server of trust tier `tier` may serve a call that needs
/// `needs`, a tool definition's permission bits: each capability they name
/// (reading, writing, running commands, the network) must pass
/// [`check_plugin_tier`]. The error is the first capability the tier
/// refuses.
///
/// # Errors
///
/// The reason [`check_plugin_tier`] gives for the first capability `tier`
/// does not permit.
pub fn check_tool_tier(tier: PluginTier, needs: ToolPermission) -> Result<(), String> {
    let root = || std::path::PathBuf::from("/");
    let wanted = [
        (needs.read, Capability::ReadPath(root())),
        (needs.write, Capability::WritePath(root())),
        (needs.exec || needs.git, Capability::Exec("*".into())),
        (
            needs.network,
            Capability::Network {
                host: "*".into(),
                port: 0,
            },
        ),
    ];
    for (needed, capability) in wanted {
        if needed {
            check_plugin_tier(tier, &capability)?;
        }
    }
    Ok(())
}

/// Why a call of `tool`, on the MCP server `server` of trust tier `tier`, is
/// refused, for `reason`, what [`check_tool_tier`] said: the one wording of a
/// tier refusal, in roko's own tool loop and in the Claude CLI's MCP hook.
#[must_use]
pub fn tier_refusal(reason: &str, tool: &str, server: &str, tier: PluginTier) -> String {
    format!(
        "{reason}, which `{tool}` needs by its MCP annotations (a tool with none may write and \
         reach the network): MCP server `{server}` is tier `{}` (`sandboxed` when its MCP \
         config sets no \"tier\"); a higher \"tier\" for it there allows `{tool}`",
        tier.label()
    )
}

/// A [`ToolHandler`] that always returns [`ToolError::PermissionDenied`].
///
/// Returned by [`McpHandlerResolver`] when a server's [`PluginTier`] does
/// not permit the capability required by the requested tool.
pub struct DeniedToolHandler {
    tool_name: String,
    reason: String,
}

impl DeniedToolHandler {
    /// Create a handler that will deny with the given reason.
    #[must_use]
    pub fn new(tool_name: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            tool_name: tool_name.into(),
            reason: reason.into(),
        }
    }
}

#[async_trait]
impl ToolHandler for DeniedToolHandler {
    fn name(&self) -> &str {
        &self.tool_name
    }

    async fn execute(&self, _call: ToolCall, _ctx: &ToolContext) -> ToolResult {
        ToolResult::err(ToolError::PermissionDenied(self.reason.clone()))
    }
}

/// Concrete [`ToolHandler`] that executes a routed MCP tool via
/// `tools/call`.
///
/// When an [`McpErrorAccumulator`] is attached, failures are recorded
/// non-blockingly so the IDE/ACP session can later report them.
pub struct McpToolHandler<T: Transport> {
    client: Arc<McpClient<T>>,
    exposed_name: String,
    remote_name: String,
    error_accumulator: Option<McpErrorAccumulator>,
}

impl<T: Transport> McpToolHandler<T> {
    /// Construct a handler for one discovered MCP tool.
    #[must_use]
    pub fn new(
        client: Arc<McpClient<T>>,
        exposed_name: impl Into<String>,
        remote_name: impl Into<String>,
    ) -> Self {
        Self {
            client,
            exposed_name: exposed_name.into(),
            remote_name: remote_name.into(),
            error_accumulator: None,
        }
    }

    /// Attach an error accumulator to record failures for later query.
    #[must_use]
    pub fn with_error_accumulator(mut self, accumulator: McpErrorAccumulator) -> Self {
        self.error_accumulator = Some(accumulator);
        self
    }

    /// Conditionally attach an error accumulator (convenience for the resolver).
    #[must_use]
    fn with_error_accumulator_opt(mut self, accumulator: Option<McpErrorAccumulator>) -> Self {
        self.error_accumulator = accumulator;
        self
    }

    /// Extract the server name from the exposed tool name (the prefix before the dot).
    fn server_name(&self) -> &str {
        self.exposed_name
            .split_once(MCP_TOOL_SEPARATOR)
            .map_or(&self.exposed_name, |(server, _)| server)
    }
}

#[async_trait]
impl<T: Transport + 'static> ToolHandler for McpToolHandler<T> {
    fn name(&self) -> &str {
        &self.exposed_name
    }

    async fn execute(&self, call: ToolCall, _ctx: &ToolContext) -> ToolResult {
        match self
            .client
            .call_tool(&self.remote_name, call.arguments)
            .await
        {
            Ok(result) => {
                // Record server-reported tool errors (isError=true) as well.
                if result.is_error
                    && let Some(ref acc) = self.error_accumulator
                {
                    let content = mcp_result_text(&result.content);
                    acc.record(
                        self.server_name(),
                        &self.exposed_name,
                        if content.is_empty() {
                            "tool returned an error".to_string()
                        } else {
                            content.clone()
                        },
                        false,
                    );
                }
                render_mcp_result(&self.exposed_name, result)
            }
            Err(ref err) => {
                if let Some(ref acc) = self.error_accumulator {
                    let is_transport = matches!(err, McpError::Transport(_) | McpError::Json(_));
                    acc.record(
                        self.server_name(),
                        &self.exposed_name,
                        err.to_string(),
                        is_transport,
                    );
                }
                ToolResult::err(ToolError::Other(format!(
                    "mcp tool `{}` failed: {err}",
                    self.exposed_name
                )))
            }
        }
    }
}

fn split_prefixed_tool_name(name: &str) -> Option<(&str, &str)> {
    let (server_name, remote_name) = name.split_once(MCP_TOOL_SEPARATOR)?;
    if server_name.is_empty() || remote_name.is_empty() {
        return None;
    }
    Some((server_name, remote_name))
}

fn render_mcp_result(tool_name: &str, result: McpToolResult) -> ToolResult {
    let content = mcp_result_text(&result.content);
    if result.is_error {
        let message = if content.is_empty() {
            format!("mcp tool `{tool_name}` returned an error")
        } else {
            format!("mcp tool `{tool_name}` returned an error: {content}")
        };
        ToolResult::err(ToolError::Other(message))
    } else {
        ToolResult::text(content)
    }
}

fn mcp_result_text(content: &[McpContent]) -> String {
    let text_blocks: Vec<&str> = content
        .iter()
        .filter_map(|block| (block.content_type == "text").then_some(block.text.as_deref()))
        .flatten()
        .collect();

    if !text_blocks.is_empty() {
        return text_blocks.join("\n");
    }

    serde_json::to_string(content).unwrap_or_else(|_| "[]".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatcher::ToolDispatcher;
    use crate::mcp::{McpRequest, McpResponse, McpToolAnnotations, McpToolDef, mcp_to_tool_def};
    use roko_core::tool::{ToolRegistry, VecToolRegistry};
    use serde_json::json;
    use std::sync::Mutex;

    struct MockTransport {
        responses: Mutex<Vec<McpResponse>>,
        requests: Mutex<Vec<McpRequest>>,
    }

    impl MockTransport {
        fn new(responses: Vec<McpResponse>) -> Self {
            Self {
                responses: Mutex::new(responses),
                requests: Mutex::new(Vec::new()),
            }
        }

        fn take_requests(&self) -> Vec<McpRequest> {
            self.requests.lock().unwrap().drain(..).collect()
        }
    }

    #[async_trait]
    impl Transport for MockTransport {
        async fn roundtrip(
            &self,
            request: &McpRequest,
        ) -> Result<McpResponse, super::super::client::McpError> {
            self.requests.lock().unwrap().push(request.clone());
            let mut responses = self.responses.lock().unwrap();
            if responses.is_empty() {
                return Err(super::super::client::McpError::Transport(
                    "no more canned responses".into(),
                ));
            }
            Ok(responses.remove(0))
        }
    }

    struct StaticHandler;

    #[async_trait]
    impl ToolHandler for StaticHandler {
        fn name(&self) -> &str {
            "local.echo"
        }

        async fn execute(&self, _call: ToolCall, _ctx: &ToolContext) -> ToolResult {
            ToolResult::text("static")
        }
    }

    fn ok_response(id: u64, result: serde_json::Value) -> McpResponse {
        McpResponse {
            jsonrpc: "2.0".to_string(),
            result: Some(result),
            error: None,
            id,
        }
    }

    #[tokio::test]
    async fn mcp_handler_resolver_routes_calls_through_dispatcher() {
        let workspace = tempfile::tempdir().unwrap();
        let transport = Arc::new(MockTransport::new(vec![ok_response(
            1,
            json!({
                "content": [{"type": "text", "text": "hello from mcp"}],
                "isError": false
            }),
        )]));
        let client = Arc::new(McpClient::new(Arc::clone(&transport)));
        let echo = mcp_to_tool_def(
            &McpToolDef {
                name: "echo".to_string(),
                description: Some("Echo".to_string()),
                input_schema: Some(json!({
                    "type": "object",
                    "properties": {"text": {"type": "string"}},
                    "required": ["text"]
                })),
                // A local echo: read-only and closed-world, so the test
                // context, which grants no network, and the default
                // `sandboxed` tier both let it run.
                annotations: Some(McpToolAnnotations {
                    read_only_hint: Some(true),
                    open_world_hint: Some(false),
                    ..Default::default()
                }),
            },
            "local",
        );
        let registry =
            Arc::new(VecToolRegistry::from_tools(vec![echo.clone()])) as Arc<dyn ToolRegistry>;

        let resolver: Arc<dyn HandlerResolver> = Arc::new(
            McpHandlerResolver::new(
                Arc::new(|_: &str| None),
                HashMap::from([("local".to_string(), client)]),
            )
            .with_tools(&[echo]),
        );
        let dispatcher = ToolDispatcher::new_unguarded(Arc::clone(&registry), resolver);

        let result = dispatcher
            .dispatch(
                ToolCall::new("call-1", "local.echo", json!({"text": "hello"})),
                &ToolContext::testing(workspace.path()),
            )
            .await;

        assert_eq!(result, ToolResult::text("hello from mcp"));

        let requests = transport.take_requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "tools/call");
        assert_eq!(requests[0].params["name"], "echo");
        assert_eq!(requests[0].params["arguments"], json!({"text": "hello"}));
    }

    #[test]
    fn mcp_handler_resolver_prefers_static_handlers() {
        let transport = Arc::new(MockTransport::new(Vec::new()));
        let client = Arc::new(McpClient::new(transport));
        let resolver = McpHandlerResolver::new(
            Arc::new(|name: &str| {
                (name == "local.echo").then(|| Arc::new(StaticHandler) as Arc<dyn ToolHandler>)
            }),
            HashMap::from([("local".to_string(), client)]),
        );

        let handler = resolver.resolve("local.echo").expect("handler");
        assert_eq!(handler.name(), "local.echo");
    }

    #[test]
    fn mcp_handler_resolver_returns_none_for_unknown_server() {
        let resolver: McpHandlerResolver<Arc<MockTransport>> =
            McpHandlerResolver::new(Arc::new(|_: &str| None), HashMap::new());
        assert!(resolver.resolve("missing.echo").is_none());
        assert!(resolver.resolve("not-prefixed").is_none());
    }

    #[tokio::test]
    async fn mcp_handler_accumulates_transport_errors() {
        // Transport returns no responses → triggers a transport error.
        let transport = Arc::new(MockTransport::new(vec![]));
        let client = Arc::new(McpClient::new(Arc::clone(&transport)));
        let accumulator = McpErrorAccumulator::new();

        // A trusted server, whose tier lets the unannotated tool reach it.
        let resolver = McpHandlerResolver::new(
            Arc::new(|_: &str| None),
            HashMap::from([("git".to_string(), client)]),
        )
        .with_server_tiers(HashMap::from([("git".to_string(), PluginTier::Trusted)]))
        .with_error_accumulator(accumulator.clone());

        let handler = resolver.resolve("git.status").expect("handler");
        let call = ToolCall::new("call-err", "git.status", json!({}));
        let result = handler
            .execute(call, &ToolContext::testing("/tmp/mcp-err-test"))
            .await;

        // The tool result should be an error.
        assert!(matches!(result, ToolResult::Err(_)));

        // The accumulator should have recorded the error.
        let errors = accumulator.snapshot();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].server, "git");
        assert_eq!(errors[0].tool_name, "git.status");
        assert!(errors[0].is_transport_error);
        assert!(!errors[0].error_message.is_empty());
    }

    #[tokio::test]
    async fn mcp_handler_accumulates_server_reported_errors() {
        // Server returns isError=true in the tool result.
        let transport = Arc::new(MockTransport::new(vec![ok_response(
            1,
            json!({
                "content": [{"type": "text", "text": "permission denied"}],
                "isError": true
            }),
        )]));
        let client = Arc::new(McpClient::new(Arc::clone(&transport)));
        let accumulator = McpErrorAccumulator::new();

        // A trusted server, whose tier lets the write reach it.
        let resolver = McpHandlerResolver::new(
            Arc::new(|_: &str| None),
            HashMap::from([("fs".to_string(), client)]),
        )
        .with_server_tiers(HashMap::from([("fs".to_string(), PluginTier::Trusted)]))
        .with_error_accumulator(accumulator.clone());

        let handler = resolver.resolve("fs.write_file").expect("handler");
        let call = ToolCall::new("call-2", "fs.write_file", json!({"path": "/etc/passwd"}));
        let result = handler
            .execute(call, &ToolContext::testing("/tmp/mcp-err-test2"))
            .await;

        // Tool result is an error (rendered from isError=true).
        assert!(matches!(result, ToolResult::Err(_)));

        // Accumulator captures the server-reported error.
        let errors = accumulator.snapshot();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].server, "fs");
        assert_eq!(errors[0].tool_name, "fs.write_file");
        assert!(!errors[0].is_transport_error); // Server error, not transport
        assert!(errors[0].error_message.contains("permission denied"));
    }

    #[tokio::test]
    async fn mcp_handler_does_not_accumulate_on_success() {
        let transport = Arc::new(MockTransport::new(vec![ok_response(
            1,
            json!({
                "content": [{"type": "text", "text": "file contents here"}],
                "isError": false
            }),
        )]));
        let client = Arc::new(McpClient::new(Arc::clone(&transport)));
        let accumulator = McpErrorAccumulator::new();

        let resolver = McpHandlerResolver::new(
            Arc::new(|_: &str| None),
            HashMap::from([("fs".to_string(), client)]),
        )
        .with_tools(&[local_read("fs", "read_file")])
        .with_error_accumulator(accumulator.clone());

        let handler = resolver.resolve("fs.read_file").expect("handler");
        let call = ToolCall::new("call-ok", "fs.read_file", json!({"path": "/tmp/test"}));
        let result = handler
            .execute(call, &ToolContext::testing("/tmp/mcp-ok-test"))
            .await;

        assert_eq!(result, ToolResult::text("file contents here"));
        assert!(accumulator.is_empty());
    }

    // ─── Tier check tests ───────────────────────────────────────────

    #[test]
    fn sandboxed_server_denies_write_tool() {
        let transport = Arc::new(MockTransport::new(Vec::new()));
        let client = Arc::new(McpClient::new(transport));
        let resolver = McpHandlerResolver::new(
            Arc::new(|_: &str| None),
            HashMap::from([("fs".to_string(), client)]),
        )
        .with_server_tiers(HashMap::from([("fs".to_string(), PluginTier::Sandboxed)]));

        let handler = resolver
            .resolve("fs.write_file")
            .expect("should return DeniedToolHandler");
        assert_eq!(handler.name(), "fs.write_file");
    }

    #[tokio::test]
    async fn sandboxed_server_write_tool_returns_permission_denied() {
        let transport = Arc::new(MockTransport::new(Vec::new()));
        let client = Arc::new(McpClient::new(transport));
        let resolver = McpHandlerResolver::new(
            Arc::new(|_: &str| None),
            HashMap::from([("fs".to_string(), client)]),
        )
        .with_server_tiers(HashMap::from([("fs".to_string(), PluginTier::Sandboxed)]));

        let handler = resolver.resolve("fs.write_file").expect("handler");
        let call = ToolCall::new("tier-deny", "fs.write_file", json!({"path": "/tmp/x"}));
        let result = handler
            .execute(call, &ToolContext::testing("/tmp/mcp-tier-test"))
            .await;

        assert!(
            matches!(result, ToolResult::Err(ToolError::PermissionDenied(_))),
            "expected PermissionDenied, got: {result:?}"
        );
    }

    #[test]
    fn untrusted_server_denies_exec_tool() {
        let transport = Arc::new(MockTransport::new(Vec::new()));
        let client = Arc::new(McpClient::new(transport));
        let resolver = McpHandlerResolver::new(
            Arc::new(|_: &str| None),
            HashMap::from([("ci".to_string(), client)]),
        )
        .with_server_tiers(HashMap::from([("ci".to_string(), PluginTier::Untrusted)]));

        let handler = resolver
            .resolve("ci.run_command")
            .expect("should return DeniedToolHandler");
        assert_eq!(handler.name(), "ci.run_command");
    }

    #[test]
    fn trusted_server_allows_write_tool() {
        let transport = Arc::new(MockTransport::new(Vec::new()));
        let client = Arc::new(McpClient::new(transport));
        let resolver = McpHandlerResolver::new(
            Arc::new(|_: &str| None),
            HashMap::from([("fs".to_string(), client)]),
        )
        .with_server_tiers(HashMap::from([("fs".to_string(), PluginTier::Trusted)]));

        // Trusted tier permits writes, so this should return a real McpToolHandler.
        let handler = resolver.resolve("fs.write_file").expect("handler");
        assert_eq!(handler.name(), "fs.write_file");
    }

    #[test]
    fn unknown_server_defaults_to_sandboxed() {
        let transport = Arc::new(MockTransport::new(Vec::new()));
        let client = Arc::new(McpClient::new(transport));
        // Empty tier map but with_server_tiers enabled -- unknown defaults to Sandboxed.
        let resolver = McpHandlerResolver::new(
            Arc::new(|_: &str| None),
            HashMap::from([("rogue".to_string(), client)]),
        )
        .with_server_tiers(HashMap::new());

        // Sandboxed denies writes, so write_file should be denied.
        let handler = resolver
            .resolve("rogue.write_file")
            .expect("should return DeniedToolHandler");
        assert_eq!(handler.name(), "rogue.write_file");
    }

    /// gap-20e58c: a resolver given no tiers fails closed: every server is
    /// `Sandboxed`, so a tool that may write (here one the resolver has no
    /// definition of) is refused, naming the tier, and a read-only,
    /// closed-world tool reaches the server.
    #[tokio::test]
    async fn a_resolver_without_tiers_holds_every_server_to_sandboxed() {
        let transport = Arc::new(MockTransport::new(vec![ok_response(
            1,
            json!({"content": [{"type": "text", "text": "contents"}], "isError": false}),
        )]));
        let client = Arc::new(McpClient::new(Arc::clone(&transport)));
        let resolver = McpHandlerResolver::new(
            Arc::new(|_: &str| None),
            HashMap::from([("fs".to_string(), client)]),
        )
        .with_tools(&[local_read("fs", "read_file")]);
        let ctx = ToolContext::testing("/tmp/mcp-tier-default");

        let write = resolver
            .resolve("fs.write_file")
            .expect("handler")
            .execute(ToolCall::new("w", "fs.write_file", json!({})), &ctx)
            .await;
        match write {
            ToolResult::Err(ToolError::PermissionDenied(reason)) => {
                assert!(reason.contains("`sandboxed`"), "{reason}");
            }
            other => panic!("expected PermissionDenied, got {other:?}"),
        }
        let read = resolver
            .resolve("fs.read_file")
            .expect("handler")
            .execute(ToolCall::new("r", "fs.read_file", json!({})), &ctx)
            .await;
        assert_eq!(read.text_content(), "contents");
        assert_eq!(transport.take_requests().len(), 1, "only the read was sent");
    }

    // ─── check_tool_tier tests ──────────────────────────────────────

    /// A tool of `server` whose annotations say it only reads, locally:
    /// read-only and closed-world.
    fn local_read(server: &str, name: &str) -> ToolDef {
        mcp_to_tool_def(
            &McpToolDef {
                name: name.to_string(),
                description: None,
                input_schema: None,
                annotations: Some(McpToolAnnotations {
                    read_only_hint: Some(true),
                    open_world_hint: Some(false),
                    ..Default::default()
                }),
            },
            server,
        )
    }

    /// gap-dc69ae: what a tool needs comes from its annotations, read into
    /// its definition's permission bits, whatever its name says: a
    /// `sandboxed` tier serves only a read-only, closed-world tool, a tool
    /// with no annotations needs `standard`, and `untrusted` serves nothing.
    #[test]
    fn a_tools_annotations_decide_the_tier_it_needs() {
        let needs = |annotations: Option<McpToolAnnotations>| {
            McpToolAnnotations::effective(annotations.as_ref()).permission()
        };
        let hints = |read_only: bool, destructive: bool, open_world: bool| {
            Some(McpToolAnnotations {
                read_only_hint: Some(read_only),
                destructive_hint: Some(destructive),
                open_world_hint: Some(open_world),
                ..Default::default()
            })
        };
        let local_read = needs(hints(true, false, false));
        let remote_read = needs(hints(true, false, true));
        let local_write = needs(hints(false, false, false));
        let merge = needs(hints(false, true, true));
        // Conflicting claims take the dangerous one: a tool that says it is
        // destructive writes, whatever readOnlyHint says.
        let conflicting = needs(hints(true, true, false));
        let unannotated = needs(None);
        assert!(conflicting.write);
        assert!(unannotated.write && unannotated.network);

        for (needs, sandboxed) in [
            (local_read, true),
            (remote_read, false),
            (local_write, false),
            (merge, false),
            (conflicting, false),
            (unannotated, false),
        ] {
            assert_eq!(
                check_tool_tier(PluginTier::Sandboxed, needs).is_ok(),
                sandboxed,
                "{needs:?}"
            );
            assert!(
                check_tool_tier(PluginTier::Standard, needs).is_ok(),
                "{needs:?}"
            );
            assert!(
                check_tool_tier(PluginTier::Untrusted, needs).is_err(),
                "{needs:?}"
            );
        }
    }
}
