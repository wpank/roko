//! `ToolLoopAgent` — wrap [`ToolLoop`](super::ToolLoop) in the runtime-facing
//! [`Agent`](crate::agent::Agent) trait.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use roko_core::extension::CamelTaintLevel;
use roko_core::tool::{
    AuditSink, CancelToken, CorrelationEnvelope, MetricsSink, NeverCancel, NoopAuditSink,
    NoopMetricsSink, NoopTraceSink, ToolContext, ToolDef, ToolPermission, TraceSink,
};
use roko_core::{Body, Context, Kind, Signal};
use roko_fs::RokoLayout;

use crate::agent::{Agent, AgentResult, derived_output};
use crate::multimodal::{anthropic_messages, gemini_messages, openai_messages};
use crate::task_runner::task_id_from_context;
use crate::tool_loop::StreamEvent;
use roko_core::{ModelInputMessage, validate_model_input_messages};

use super::context_factory::ToolExecutionContextFactory;
use super::max_iter::exhausted_message;
use super::{StopReason, ToolLoop, ToolLoopOutput, ToolLoopTurnTrace};

use tokio::sync::mpsc;

/// Runtime-facing wrapper that lets the orchestrator drive [`ToolLoop`] via
/// the existing [`Agent`] trait.
pub struct ToolLoopAgent {
    tool_loop: ToolLoop,
    system_prompt: Option<String>,
    tools: Vec<ToolDef>,
    name: String,
    worktree_path: PathBuf,
    immune_root_path: Option<PathBuf>,
    input_messages: Vec<ModelInputMessage>,
    input_format: MultimodalInputFormat,
    /// Caller's turn cap: a stop at it reads as a turn-cap hit.
    turn_cap: Option<u32>,
    // Production dispatch policy fields (T026/T027/T032)
    timeout: Duration,
    /// The most a tool call that asks for its own budget may get.
    max_timeout: Duration,
    capabilities: ToolPermission,
    audit_sink: Arc<dyn AuditSink>,
    trace_sink: Arc<dyn TraceSink>,
    metrics_sink: Arc<dyn MetricsSink>,
    cancel_token: Arc<dyn CancelToken>,
    correlation: CorrelationEnvelope,
    /// `[agent] env_passthrough`: variables tool commands may inherit.
    env_passthrough: Vec<String>,
}

/// Provider-facing format used for the initial structured message history.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MultimodalInputFormat {
    /// Anthropic `image/source` blocks (also accepted by Gemini-native conversion).
    #[default]
    Anthropic,
    /// OpenAI `image_url` content parts.
    OpenAi,
    /// Gemini-native `parts` with inline image data.
    Gemini,
}

impl ToolLoopAgent {
    /// Construct a wrapper around an existing tool loop.
    #[must_use]
    pub fn new(tool_loop: ToolLoop) -> Self {
        let worktree_path = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            tool_loop,
            system_prompt: None,
            tools: Vec::new(),
            name: "tool-loop".to_string(),
            immune_root_path: None,
            worktree_path,
            input_messages: Vec::new(),
            input_format: MultimodalInputFormat::default(),
            turn_cap: None,
            // `[timeouts] tool_execution_ms` and `tool_execution_max_ms`'s
            // defaults, which the provider adapters replace with the
            // configured values (bug-c22bd9).
            timeout: Duration::from_millis(roko_core::defaults::DEFAULT_REQUEST_TIMEOUT_MS),
            max_timeout: Duration::from_millis(
                roko_core::config::timeouts::DEFAULT_TOOL_EXECUTION_MAX_MS,
            ),
            capabilities: ToolPermission {
                read: true,
                write: true,
                exec: true,
                git: true,
                network: false,
            },
            audit_sink: Arc::new(NoopAuditSink),
            trace_sink: Arc::new(NoopTraceSink),
            metrics_sink: Arc::new(NoopMetricsSink),
            cancel_token: Arc::new(NeverCancel),
            correlation: CorrelationEnvelope::empty(),
            env_passthrough: Vec::new(),
        }
    }

    /// Attach a system prompt that is prepended on the first turn.
    #[must_use]
    pub fn with_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(prompt.into());
        self
    }

    /// Attach the tool definitions exposed to the model.
    #[must_use]
    pub fn with_tools(mut self, tools: Vec<ToolDef>) -> Self {
        self.tools = tools;
        self
    }

    /// Override the display name used by logs and the orchestrator.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Override the worktree root used for tool execution.
    #[must_use]
    pub fn with_worktree_path(mut self, worktree_path: impl Into<PathBuf>) -> Self {
        self.worktree_path = worktree_path.into();
        self
    }

    /// Override the canonical root for durable immune controls and evidence.
    #[must_use]
    pub fn with_immune_root(mut self, immune_root: impl Into<PathBuf>) -> Self {
        let immune_root = immune_root.into();
        self.immune_root_path = Some(immune_root.canonicalize().unwrap_or(immune_root));
        self
    }

    /// Attach an ordered provider-neutral multimodal message history.
    #[must_use]
    pub fn with_input_messages(mut self, messages: Vec<ModelInputMessage>) -> Self {
        self.input_messages = messages;
        self
    }

    /// Select the provider-facing initial-message format.
    #[must_use]
    pub const fn with_multimodal_input_format(
        mut self,
        input_format: MultimodalInputFormat,
    ) -> Self {
        self.input_format = input_format;
        self
    }

    /// Record the caller's turn cap ([`AgentOptions::max_turns`]), which the
    /// loop's iteration cap enforces. A run that stops at it fails with
    /// [`TurnCapHit`] text instead of the plain iteration message.
    ///
    /// [`AgentOptions::max_turns`]: crate::provider::AgentOptions::max_turns
    /// [`TurnCapHit`]: crate::provider::error_classify::TurnCapHit
    #[must_use]
    pub const fn with_turn_cap(mut self, max_turns: u32) -> Self {
        self.turn_cap = Some(max_turns);
        self
    }

    /// Override the tool-call timeout used for the production `ToolContext`.
    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Let a tool call that asks for its own budget (`timeout_ms`) get up to
    /// `max_timeout` (`[timeouts] tool_execution_max_ms`, bug-c22bd9).
    #[must_use]
    pub const fn with_max_timeout(mut self, max_timeout: Duration) -> Self {
        self.max_timeout = max_timeout;
        self
    }

    /// Override the capability flags granted to tool handlers.
    #[must_use]
    pub const fn with_capabilities(mut self, capabilities: ToolPermission) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// Attach a real audit sink for production dispatch.
    #[must_use]
    pub fn with_audit_sink(mut self, sink: Arc<dyn AuditSink>) -> Self {
        self.audit_sink = sink;
        self
    }

    /// Attach a real trace sink for production dispatch.
    #[must_use]
    pub fn with_trace_sink(mut self, sink: Arc<dyn TraceSink>) -> Self {
        self.trace_sink = sink;
        self
    }

    /// Attach a real metrics sink for production dispatch.
    #[must_use]
    pub fn with_metrics_sink(mut self, sink: Arc<dyn MetricsSink>) -> Self {
        self.metrics_sink = sink;
        self
    }

    /// Wire the active agent cancellation token (T027).
    #[must_use]
    pub fn with_cancel_token(mut self, token: Arc<dyn CancelToken>) -> Self {
        self.cancel_token = token;
        self
    }

    /// Attach correlation metadata for trace/audit joining (T032).
    #[must_use]
    pub fn with_correlation(mut self, correlation: CorrelationEnvelope) -> Self {
        self.correlation = correlation;
        self
    }

    /// Let the commands the agent's tool calls run (`bash`, `run_tests`)
    /// inherit the variables matching `patterns` (`[agent] env_passthrough`)
    /// besides what the gate policy admits.
    #[must_use]
    pub fn with_env_passthrough(mut self, patterns: Vec<String>) -> Self {
        self.env_passthrough = patterns;
        self
    }

    /// Build a [`ToolExecutionContextFactory`] from the agent's configured
    /// sinks, cancel token, capabilities, and correlation data.
    fn context_factory(&self) -> ToolExecutionContextFactory {
        let mut factory = ToolExecutionContextFactory::new(&self.worktree_path)
            .with_timeout(self.timeout)
            .with_max_timeout(self.max_timeout)
            .with_capabilities(self.capabilities)
            .with_audit_sink(Arc::clone(&self.audit_sink))
            .with_trace_sink(Arc::clone(&self.trace_sink))
            .with_metrics_sink(Arc::clone(&self.metrics_sink))
            .with_cancel_token(Arc::clone(&self.cancel_token))
            .with_correlation(self.correlation.clone())
            .with_taint_level(CamelTaintLevel::External)
            .with_env_passthrough(self.env_passthrough.clone());
        if let Some(ref root) = self.immune_root_path {
            factory = factory.with_immune_root(root);
        }
        factory
    }

    /// Build a production [`ToolContext`] using the configured sinks,
    /// cancel token, capabilities, and correlation data.
    fn build_tool_context(&self) -> ToolContext {
        self.context_factory().build()
    }

    fn structured_messages(&self) -> Vec<serde_json::Value> {
        let system = self
            .system_prompt
            .as_deref()
            .map(str::trim)
            .filter(|system| !system.is_empty());
        let mut messages = match self.input_format {
            MultimodalInputFormat::Anthropic => anthropic_messages(&self.input_messages),
            MultimodalInputFormat::OpenAi => {
                return openai_structured_messages(system, &self.input_messages);
            }
            MultimodalInputFormat::Gemini => gemini_messages(&self.input_messages),
        };
        if let Some(system) = system {
            messages.insert(0, serde_json::json!({"role": "system", "content": system}));
        }
        messages
    }

    /// The output signal of a run that stopped with `stop_reason`. `output`
    /// is the finished loop, `None` when the run failed before the loop.
    ///
    /// Tags: `iterations` (tool-call iterations), `num_turns` (model calls
    /// the loop made, which dispatch records as the agent's turns), `model`
    /// (the configured slug), and `models_reported` when the provider named
    /// more than one model across the turns.
    fn output_signal(
        &self,
        input: &Signal,
        text: &str,
        stop_reason: &str,
        output: Option<&ToolLoopOutput>,
    ) -> Signal {
        let (iterations, turns) = output.map_or((0, 0), |output| {
            (output.iterations, output.turn_traces.len())
        });
        let mut builder = derived_output(input, Kind::AgentOutput, Body::text(text))
            .tag("stop_reason", stop_reason)
            .tag("iterations", iterations.to_string())
            .tag("num_turns", turns.to_string());
        let reported = output.map(reported_models).unwrap_or_default();
        if reported.len() > 1 {
            builder = builder.tag("models_reported", reported.join(","));
        }
        match self.model_slug() {
            Some(slug) => builder.tag("model", slug).build(),
            None => builder.build(),
        }
    }

    /// Model slug configured on the tool loop's model profile, if any: the
    /// model dispatch asked for, not necessarily the one that served.
    fn model_slug(&self) -> Option<&str> {
        self.tool_loop
            .model_profile
            .as_ref()
            .map(|profile| profile.slug.as_str())
            .filter(|slug| !slug.is_empty())
    }

    /// The agent result of a finished loop: its outcome, usage and per-turn
    /// trace, with the served model on the usage observation.
    fn loop_result(&self, input: &Signal, output: &ToolLoopOutput) -> AgentResult {
        let signal = |text: &str, stop_reason: &str| {
            self.output_signal(input, text, stop_reason, Some(output))
        };
        let result = match &output.stop_reason {
            StopReason::Stop => AgentResult::ok(signal(&output.final_text, "stop")),
            StopReason::MaxIterations => AgentResult::fail(signal(
                &exhausted_message(output.iterations, self.turn_cap),
                "max_iterations",
            )),
            StopReason::Cancelled => AgentResult::fail(signal("Tool loop cancelled", "cancelled")),
            StopReason::BackendError(err) => AgentResult::fail(signal(err, "backend_error")),
            StopReason::BudgetExhausted(reason) => AgentResult::fail(signal(
                &format!("Budget exhausted: {reason}"),
                "budget_exhausted",
            )),
        }
        .with_usage(output.total_usage);
        let mut result = Self::attach_trace_metadata(result, input, output);
        // The last model a response named. A loop whose responses named none
        // has no reported model: the configured slug is only the request.
        if let Some(usage_obs) = result.usage_obs.as_mut() {
            usage_obs.model = last_reported_model(output);
            usage_obs.source = loop_usage_source(output);
        }
        result
    }

    fn checkpoint_path(&self, ctx: &Context) -> Option<PathBuf> {
        let task_id = task_id_from_context(ctx);
        if task_id.is_empty() {
            return None;
        }

        let safe_task_id = task_id.replace(['/', '\\'], "_");
        Some(
            RokoLayout::for_project(&self.worktree_path)
                .state_dir()
                .join(format!("tool-loop-{safe_task_id}.json")),
        )
    }

    fn attach_trace_metadata(
        mut result: AgentResult,
        input: &Signal,
        output: &ToolLoopOutput,
    ) -> AgentResult {
        result.trace.extend(
            output
                .turn_traces
                .iter()
                .map(|trace| Self::trace_signal(input, trace)),
        );
        result
    }

    fn trace_signal(input: &Signal, trace: &ToolLoopTurnTrace) -> Signal {
        let tool_calls = trace
            .tool_calls
            .iter()
            .enumerate()
            .map(|(idx, call)| {
                let mut summary = serde_json::json!({
                    "name": call.name.as_str(),
                    "result_preview": trace.tool_results.get(idx).cloned().unwrap_or_default(),
                });
                // The file a call named, so feedback on a refused edit can
                // name it (gap-2e455d).
                if let Some(path) = call
                    .arguments
                    .get("path")
                    .or_else(|| call.arguments.get("file_path"))
                    .and_then(serde_json::Value::as_str)
                {
                    summary["path"] = serde_json::Value::from(path);
                }
                summary
            })
            .collect::<Vec<_>>();

        derived_output(
            input,
            Kind::Custom("agent.trace".to_string()),
            Body::Json(serde_json::json!({
                "turn": trace.turn,
                "model": trace.model.clone(),
                "tool_calls": tool_calls,
                "reasoning": trace.reasoning.clone(),
                // Why the turn ended, so a closing reply cut at the output
                // limit can be named in its attempt's feedback (bug-872885).
                "finish_reason": trace.finish_reason.clone(),
                // How long its model call ran (gap-f3f950).
                "duration_ms": trace.duration_ms,
                "usage": {
                    "input_tokens": trace.usage.input_tokens,
                    "output_tokens": trace.usage.output_tokens,
                    "cache_read_tokens": trace.usage.cache_read_tokens,
                    "cache_write_tokens": trace.usage.cache_create_tokens,
                    "total_tokens": trace.usage.total_tokens(),
                    "cost_usd": trace.usage.cost_usd,
                },
            })),
        )
        .build()
    }
}

#[async_trait]
impl Agent for ToolLoopAgent {
    async fn run(&self, input: &Signal, ctx: &Context) -> AgentResult {
        let prompt = input.body.as_text().unwrap_or_default();
        let tool_ctx = self.build_tool_context();
        let tool_loop = match self.checkpoint_path(ctx) {
            Some(path) => self.tool_loop.clone().with_checkpoint_path(path),
            None => self.tool_loop.clone(),
        };
        let output = if self.input_messages.is_empty() {
            tool_loop
                .run(
                    self.system_prompt.as_deref().unwrap_or(""),
                    prompt,
                    &self.tools,
                    &tool_ctx,
                )
                .await
        } else if let Err(error) = validate_model_input_messages(&self.input_messages) {
            return AgentResult::fail(self.output_signal(
                input,
                &format!("invalid image input: {error}"),
                "backend_error",
                None,
            ));
        } else {
            tool_loop
                .run_messages(self.structured_messages(), &self.tools, &tool_ctx)
                .await
        };
        self.loop_result(input, &output)
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn backend_id(&self) -> &'static str {
        self.tool_loop.backend_id()
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    async fn run_streaming(
        &self,
        input: &Signal,
        ctx: &Context,
        event_tx: mpsc::Sender<StreamEvent>,
    ) -> AgentResult {
        let prompt = input.body.as_text().unwrap_or_default();
        let tool_ctx = self.build_tool_context();
        let tool_loop = match self.checkpoint_path(ctx) {
            Some(path) => self.tool_loop.clone().with_checkpoint_path(path),
            None => self.tool_loop.clone(),
        };
        let output = if self.input_messages.is_empty() {
            tool_loop
                .run_streaming(
                    self.system_prompt.as_deref().unwrap_or(""),
                    prompt,
                    &self.tools,
                    &tool_ctx,
                    event_tx,
                )
                .await
        } else if let Err(error) = validate_model_input_messages(&self.input_messages) {
            return AgentResult::fail(self.output_signal(
                input,
                &format!("invalid image input: {error}"),
                "backend_error",
                None,
            ));
        } else {
            tool_loop
                .run_messages_streaming(
                    self.structured_messages(),
                    &self.tools,
                    &tool_ctx,
                    event_tx,
                )
                .await
        };
        self.loop_result(input, &output)
    }
}

/// The OpenAI-wire opening messages of a run with a structured history: the
/// system guidance (`system`, then the text of each system message in
/// `history`) once, as one leading system message, each distinct segment kept
/// once, and the rest of `history` after it. OpenAI-compatible servers take
/// one leading system message; a caller that passes its guidance both as the
/// system prompt and as a system message in the history must not send it
/// twice.
fn openai_structured_messages(
    system: Option<&str>,
    history: &[ModelInputMessage],
) -> Vec<serde_json::Value> {
    let mut segments: Vec<String> = Vec::new();
    let mut keep = |segment: &str| {
        let segment = segment.trim();
        if !segment.is_empty() && !segments.iter().any(|kept| kept == segment) {
            segments.push(segment.to_string());
        }
    };
    if let Some(system) = system {
        keep(system);
    }
    let (guidance, rest): (Vec<_>, Vec<_>) = history
        .iter()
        .cloned()
        .partition(|message| message.role == roko_core::MessageRole::System);
    for message in &guidance {
        let text = message
            .content
            .iter()
            .filter_map(|block| match block {
                roko_core::ModelInputBlock::Text { text } => Some(text.as_str()),
                roko_core::ModelInputBlock::Image { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        keep(&text);
    }
    let mut messages = openai_messages(&rest);
    if !segments.is_empty() {
        messages.insert(
            0,
            serde_json::json!({"role": "system", "content": segments.join("\n\n")}),
        );
    }
    messages
}

/// Every model the provider named across the loop's turns, in order of
/// first appearance.
fn reported_models(output: &ToolLoopOutput) -> Vec<String> {
    let mut models: Vec<String> = Vec::new();
    for model in output
        .turn_traces
        .iter()
        .filter_map(|trace| trace.model.as_ref())
    {
        if !models.contains(model) {
            models.push(model.clone());
        }
    }
    models
}

/// Where the loop's summed usage came from (bug-c65bfe): the provider's
/// report when every turn's response reported usage, an estimate when any
/// turn's usage was estimated or only some turns reported theirs (the sum
/// is then a lower bound), and unknown when none did.
fn loop_usage_source(output: &ToolLoopOutput) -> crate::usage::UsageSource {
    use crate::usage::UsageSource;

    let sources = || output.turn_traces.iter().map(|trace| &trace.usage_source);
    let reported = sources()
        .filter(|source| **source == UsageSource::ProviderReported)
        .count();
    if sources().any(|source| *source == UsageSource::Estimated) {
        UsageSource::Estimated
    } else if reported == 0 {
        UsageSource::Unknown
    } else if reported == output.turn_traces.len() {
        UsageSource::ProviderReported
    } else {
        UsageSource::Estimated
    }
}

/// The model the provider named on the last turn that named one.
fn last_reported_model(output: &ToolLoopOutput) -> Option<String> {
    output
        .turn_traces
        .iter()
        .rev()
        .find_map(|trace| trace.model.clone())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::dispatcher::HandlerResolver;
    use crate::provider::build_tool_dispatcher;
    use crate::tool_loop::{LlmBackend, LlmError, ToolLoop};
    use crate::translate::{
        BackendResponse, RenderedResults, RenderedTools, Translator, TranslatorError,
    };
    use roko_core::tool::{
        ToolCall, ToolCategory, ToolConcurrency, ToolFormat, ToolHandler, ToolPermission,
        ToolResult, VecToolRegistry,
    };

    struct MockTranslator;

    impl Translator for MockTranslator {
        fn format(&self) -> ToolFormat {
            ToolFormat::OpenAiJson
        }

        fn render_tools(&self, _tools: &[ToolDef]) -> RenderedTools {
            RenderedTools::JsonArray(serde_json::json!([]))
        }

        fn parse_calls(
            &self,
            response: &BackendResponse,
        ) -> Result<Vec<ToolCall>, TranslatorError> {
            let BackendResponse::Json(ref value) = *response else {
                return Ok(Vec::new());
            };
            let Some(calls) = value.get("tool_calls").and_then(|value| value.as_array()) else {
                return Ok(Vec::new());
            };

            Ok(calls
                .iter()
                .map(|call| {
                    ToolCall::new(
                        call["id"].as_str().unwrap_or_default(),
                        call["name"].as_str().unwrap_or_default(),
                        call.get("arguments")
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!({})),
                    )
                })
                .collect())
        }

        fn render_results(&self, results: &[(ToolCall, ToolResult)]) -> RenderedResults {
            let messages: Vec<serde_json::Value> = results
                .iter()
                .map(|(call, result)| {
                    let content = match result {
                        ToolResult::Ok { .. } => result.text_content(),
                        ToolResult::Err(err) => format!("error: {err}"),
                    };
                    serde_json::json!({
                        "role": "tool",
                        "tool_call_id": call.id,
                        "content": content,
                    })
                })
                .collect();
            RenderedResults::JsonMessages(serde_json::json!(messages))
        }
    }

    struct EchoHandler;

    #[async_trait]
    impl ToolHandler for EchoHandler {
        fn name(&self) -> &str {
            "echo"
        }

        async fn execute(&self, call: ToolCall, _ctx: &ToolContext) -> ToolResult {
            ToolResult::text(call.arguments.to_string())
        }
    }

    struct TwoStepBackend {
        call_count: AtomicUsize,
    }

    impl TwoStepBackend {
        fn new() -> Self {
            Self {
                call_count: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl LlmBackend for TwoStepBackend {
        async fn send_turn(
            &self,
            _messages: &[serde_json::Value],
            _tools: &RenderedTools,
            _session: &crate::translate::SessionState,
        ) -> Result<BackendResponse, LlmError> {
            let call = self.call_count.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                Ok(BackendResponse::Json(serde_json::json!({
                    "tool_calls": [{
                        "id": "call-1",
                        "name": "echo",
                        "arguments": { "value": 1 }
                    }]
                })))
            } else {
                Ok(BackendResponse::Json(
                    serde_json::json!({"message": {"content": "final answer"}}),
                ))
            }
        }
    }

    /// Calls the echo tool on every turn and never answers.
    struct LoopingBackend;

    #[async_trait]
    impl LlmBackend for LoopingBackend {
        async fn send_turn(
            &self,
            _messages: &[serde_json::Value],
            _tools: &RenderedTools,
            _session: &crate::translate::SessionState,
        ) -> Result<BackendResponse, LlmError> {
            Ok(BackendResponse::Json(serde_json::json!({
                "tool_calls": [{
                    "id": "call-loop",
                    "name": "echo",
                    "arguments": { "value": 1 }
                }]
            })))
        }
    }

    struct ErrorBackend;

    #[async_trait]
    impl LlmBackend for ErrorBackend {
        async fn send_turn(
            &self,
            _messages: &[serde_json::Value],
            _tools: &RenderedTools,
            _session: &crate::translate::SessionState,
        ) -> Result<BackendResponse, LlmError> {
            Err(LlmError::Backend("server error".into()))
        }
    }

    fn test_tools() -> Vec<ToolDef> {
        vec![
            ToolDef::new(
                "echo",
                "echo args",
                ToolCategory::Meta,
                ToolPermission::read_only(),
            )
            .with_concurrency(ToolConcurrency::Parallel),
        ]
    }

    fn make_tool_loop(backend: Arc<dyn LlmBackend>) -> ToolLoop {
        let registry: Arc<dyn roko_core::tool::ToolRegistry> =
            Arc::new(VecToolRegistry::from_tools(test_tools()));
        let resolver: Arc<dyn HandlerResolver> =
            Arc::new(|name: &str| -> Option<Arc<dyn ToolHandler>> {
                if name == "echo" {
                    Some(Arc::new(EchoHandler) as Arc<dyn ToolHandler>)
                } else {
                    None
                }
            });
        let dispatcher = build_tool_dispatcher(registry, resolver);
        let translator: Arc<dyn Translator> = Arc::new(MockTranslator);
        ToolLoop::new(translator, dispatcher, backend)
    }

    #[test]
    fn tool_loop_selects_provider_correct_multimodal_initial_format() {
        let input = vec![roko_core::ModelInputMessage::new(
            roko_core::MessageRole::User,
            vec![
                roko_core::ModelInputBlock::text("before"),
                roko_core::ModelInputBlock::image("image/png", "aGVsbG8="),
                roko_core::ModelInputBlock::text("after"),
            ],
        )];

        let anthropic = ToolLoopAgent::new(make_tool_loop(Arc::new(ErrorBackend)))
            .with_input_messages(input.clone())
            .with_multimodal_input_format(MultimodalInputFormat::Anthropic)
            .structured_messages();
        assert_eq!(anthropic[0]["content"][0]["text"], "before");
        assert_eq!(anthropic[0]["content"][1]["source"]["data"], "aGVsbG8=");
        assert_eq!(anthropic[0]["content"][2]["text"], "after");

        let openai = ToolLoopAgent::new(make_tool_loop(Arc::new(ErrorBackend)))
            .with_input_messages(input.clone())
            .with_multimodal_input_format(MultimodalInputFormat::OpenAi)
            .structured_messages();
        assert_eq!(openai[0]["content"][0]["text"], "before");
        assert_eq!(
            openai[0]["content"][1]["image_url"]["url"],
            "data:image/png;base64,aGVsbG8="
        );
        assert_eq!(openai[0]["content"][2]["text"], "after");

        let gemini = ToolLoopAgent::new(make_tool_loop(Arc::new(ErrorBackend)))
            .with_input_messages(input)
            .with_multimodal_input_format(MultimodalInputFormat::Gemini)
            .structured_messages();
        assert_eq!(gemini[0]["parts"][0]["text"], "before");
        assert_eq!(gemini[0]["parts"][1]["inlineData"]["data"], "aGVsbG8=");
        assert_eq!(gemini[0]["parts"][2]["text"], "after");
    }

    /// On the OpenAI wire, guidance given both as the system prompt and as a
    /// system message in the history goes once, in one leading system
    /// message, and the images keep their place and bytes.
    #[test]
    fn openai_structured_messages_send_system_guidance_once() {
        let input = vec![
            roko_core::ModelInputMessage::new(
                roko_core::MessageRole::System,
                vec![roko_core::ModelInputBlock::text("shared guidance")],
            ),
            roko_core::ModelInputMessage::new(
                roko_core::MessageRole::User,
                vec![
                    roko_core::ModelInputBlock::text("before"),
                    roko_core::ModelInputBlock::image("image/webp", "aGVsbG8="),
                    roko_core::ModelInputBlock::text("after"),
                ],
            ),
        ];
        let messages = ToolLoopAgent::new(make_tool_loop(Arc::new(ErrorBackend)))
            .with_system_prompt("shared guidance")
            .with_input_messages(input)
            .with_multimodal_input_format(MultimodalInputFormat::OpenAi)
            .structured_messages();

        let system: Vec<_> = messages
            .iter()
            .filter(|message| message["role"] == "system")
            .collect();
        assert_eq!(system.len(), 1, "{messages:?}");
        assert_eq!(messages[0]["content"], "shared guidance");
        assert_eq!(messages[1]["role"], "user");
        assert_eq!(
            messages[1]["content"][1]["image_url"]["url"],
            "data:image/webp;base64,aGVsbG8="
        );
    }

    #[tokio::test]
    async fn tool_loop_agent_wrapper_runs_tool_loop() {
        let workspace = tempfile::tempdir().unwrap();
        let agent = ToolLoopAgent::new(make_tool_loop(Arc::new(TwoStepBackend::new())))
            .with_name("glm-tool-loop")
            .with_system_prompt("system prompt")
            .with_tools(test_tools())
            .with_worktree_path(workspace.path());
        let ancestor = Signal::builder(Kind::Prompt)
            .body(Body::text("ancestor"))
            .build();
        let input = Signal::builder(Kind::Prompt)
            .body(Body::text("call the tool"))
            .lineage([ancestor.id])
            .build();

        let result = agent.run(&input, &Context::now()).await;

        assert!(result.success);
        assert_eq!(
            result.output.body.as_text().expect("text output"),
            "final answer"
        );
        assert_eq!(result.output.lineage, vec![ancestor.id, input.id]);
        assert_eq!(result.output.tag("stop_reason"), Some("stop"));
        assert_eq!(result.output.tag("iterations"), Some("1"));
        assert_eq!(agent.name(), "glm-tool-loop");
        assert!(agent.supports_streaming());
    }

    #[tokio::test]
    async fn tool_loop_agent_wrapper_maps_backend_errors_to_failures() {
        let workspace = tempfile::tempdir().unwrap();
        let agent = ToolLoopAgent::new(make_tool_loop(Arc::new(ErrorBackend)))
            .with_tools(test_tools())
            .with_worktree_path(workspace.path());
        let input = Signal::builder(Kind::Prompt)
            .body(Body::text("fail"))
            .build();

        let result = agent.run(&input, &Context::now()).await;

        assert!(!result.success);
        assert_eq!(
            result.output.body.as_text().expect("text output"),
            "backend error: server error"
        );
        assert_eq!(result.output.tag("stop_reason"), Some("backend_error"));
    }

    #[test]
    fn tool_loop_agent_hands_env_passthrough_to_its_tool_context() {
        let agent = ToolLoopAgent::new(make_tool_loop(Arc::new(ErrorBackend)))
            .with_env_passthrough(vec!["DATABASE_URL".to_string()]);

        let ctx = agent.build_tool_context();

        assert_eq!(ctx.env_passthrough, ["DATABASE_URL"]);
    }

    /// Calls the echo tool on every turn but the last, and names
    /// `models[turn]` as the served model on each response (`None`: that
    /// response names no model).
    struct ServedModelBackend {
        models: Vec<Option<&'static str>>,
        call_count: AtomicUsize,
    }

    #[async_trait]
    impl LlmBackend for ServedModelBackend {
        async fn send_turn(
            &self,
            _messages: &[serde_json::Value],
            _tools: &RenderedTools,
            _session: &crate::translate::SessionState,
        ) -> Result<BackendResponse, LlmError> {
            let call = self.call_count.fetch_add(1, Ordering::SeqCst);
            let mut response = if call + 1 < self.models.len() {
                serde_json::json!({
                    "tool_calls": [{
                        "id": format!("call-{call}"),
                        "name": "echo",
                        "arguments": { "value": call }
                    }]
                })
            } else {
                serde_json::json!({"message": {"content": "final answer"}})
            };
            if let Some(model) = self.models.get(call).copied().flatten() {
                response["model"] = serde_json::json!(model);
            }
            Ok(BackendResponse::Json(response))
        }
    }

    /// The configured slug is the model asked for; the result reports the
    /// model the provider named, counts every model call as a turn, and
    /// lists the models when the responses disagree.
    #[tokio::test]
    async fn tool_loop_agent_reports_the_served_model_and_counts_its_calls() {
        let workspace = tempfile::tempdir().unwrap();
        let input = Signal::builder(Kind::Prompt)
            .body(Body::text("call the tool"))
            .build();
        let run = |models: Vec<Option<&'static str>>| {
            let profile = roko_core::config::schema::ModelProfile {
                provider: "openai_compat".to_string(),
                slug: "gpt-oss-120b".to_string(),
                ..Default::default()
            };
            let backend = ServedModelBackend {
                models,
                call_count: AtomicUsize::new(0),
            };
            let agent =
                ToolLoopAgent::new(make_tool_loop(Arc::new(backend)).with_model_profile(profile))
                    .with_tools(test_tools())
                    .with_worktree_path(workspace.path());
            let input = input.clone();
            async move { agent.run(&input, &Context::now()).await }
        };

        let substituted = run(vec![Some("glm-4.7"); 3]).await;
        assert!(substituted.success);
        assert_eq!(substituted.output.tag("model"), Some("gpt-oss-120b"));
        assert_eq!(substituted.output.tag("num_turns"), Some("3"));
        assert_eq!(substituted.output.tag("models_reported"), None);
        let usage_obs = substituted.usage_obs.expect("usage_obs populated");
        assert_eq!(usage_obs.model.as_deref(), Some("glm-4.7"));

        let mixed = run(vec![Some("gpt-oss-120b"), None, Some("glm-4.7")]).await;
        assert_eq!(
            mixed.usage_obs.and_then(|usage| usage.model).as_deref(),
            Some("glm-4.7"),
            "the last response's model"
        );
        assert_eq!(
            mixed.output.tag("models_reported"),
            Some("gpt-oss-120b,glm-4.7")
        );

        let silent = run(vec![None, None]).await;
        assert_eq!(silent.output.tag("num_turns"), Some("2"));
        assert_eq!(
            silent.usage_obs.expect("usage_obs populated").model,
            None,
            "a provider that names no model has no reported model"
        );
    }

    /// Calls the echo tool on every turn but the last, and reports usage on
    /// the turns `reported` marks.
    struct UsageReportingBackend {
        reported: Vec<bool>,
        call_count: AtomicUsize,
    }

    #[async_trait]
    impl LlmBackend for UsageReportingBackend {
        async fn send_turn(
            &self,
            _messages: &[serde_json::Value],
            _tools: &RenderedTools,
            _session: &crate::translate::SessionState,
        ) -> Result<BackendResponse, LlmError> {
            let call = self.call_count.fetch_add(1, Ordering::SeqCst);
            let mut response = if call + 1 < self.reported.len() {
                serde_json::json!({
                    "tool_calls": [{
                        "id": format!("call-{call}"),
                        "name": "echo",
                        "arguments": { "value": call }
                    }]
                })
            } else {
                serde_json::json!({"message": {"content": "final answer"}})
            };
            if self.reported.get(call).copied().unwrap_or(false) {
                response["usage"] =
                    serde_json::json!({"prompt_tokens": 10, "completion_tokens": 5});
            }
            Ok(BackendResponse::Json(response))
        }
    }

    /// The loop's usage names its source (bug-c65bfe): provider-reported
    /// when every call reported usage, an estimate when only some did, and
    /// unknown when none did.
    #[tokio::test]
    async fn tool_loop_usage_names_its_source() {
        let workspace = tempfile::tempdir().unwrap();
        use crate::usage::UsageSource;

        let input = Signal::builder(Kind::Prompt)
            .body(Body::text("call the tool"))
            .build();
        let source_of = |reported: Vec<bool>| {
            let backend = UsageReportingBackend {
                reported,
                call_count: AtomicUsize::new(0),
            };
            let agent = ToolLoopAgent::new(make_tool_loop(Arc::new(backend)))
                .with_tools(test_tools())
                .with_worktree_path(workspace.path());
            let input = input.clone();
            async move {
                agent
                    .run(&input, &Context::now())
                    .await
                    .usage_obs
                    .expect("usage_obs populated")
                    .source
            }
        };

        assert_eq!(
            source_of(vec![true, true, true]).await,
            UsageSource::ProviderReported
        );
        assert_eq!(
            source_of(vec![true, false, true]).await,
            UsageSource::Estimated
        );
        assert_eq!(source_of(vec![false, false]).await, UsageSource::Unknown);
    }

    #[tokio::test]
    async fn a_loop_stopped_at_its_turn_cap_reports_a_turn_cap_hit() {
        let workspace = tempfile::tempdir().unwrap();
        let input = Signal::builder(Kind::Prompt)
            .body(Body::text("keep calling the tool"))
            .build();
        let looping = || make_tool_loop(Arc::new(LoopingBackend)).with_max_iterations(3);

        let capped = ToolLoopAgent::new(looping())
            .with_turn_cap(3)
            .with_tools(test_tools())
            .with_worktree_path(workspace.path());
        let result = capped.run(&input, &Context::now()).await;

        assert!(!result.success);
        let text = result.output.body.as_text().expect("text output");
        assert_eq!(
            crate::provider::error_classify::detect_turn_cap(text),
            Some(crate::provider::error_classify::TurnCapHit {
                num_turns: Some(3),
                cap: Some(3),
            }),
            "{text}"
        );
        assert_eq!(result.output.tag("stop_reason"), Some("max_iterations"));
        assert_eq!(result.output.tag("iterations"), Some("3"));

        // Without a turn cap, the same stop keeps the plain message.
        let uncapped = ToolLoopAgent::new(looping())
            .with_tools(test_tools())
            .with_worktree_path(workspace.path());
        let result = uncapped.run(&input, &Context::now()).await;
        assert_eq!(
            result.output.body.as_text().expect("text output"),
            "Max iterations (3) reached"
        );
    }

    /// Refuses every model call.
    #[derive(Debug)]
    struct NoBudget;

    impl crate::tool_loop::TurnBudget for NoBudget {
        fn refuse_turn(&self) -> Option<String> {
            Some("the plan's cap is spent".to_string())
        }

        fn record_turn(&self, _usage: &crate::usage::Usage) {}
    }

    /// bug-4fabd0: a loop its budget stopped fails with the budget's reason
    /// and says so in its `stop_reason`, which dispatch reads.
    #[tokio::test]
    async fn a_loop_its_budget_stopped_reports_the_reason() {
        let workspace = tempfile::tempdir().unwrap();
        let input = Signal::builder(Kind::Prompt)
            .body(Body::text("keep calling the tool"))
            .build();
        let budget: Arc<dyn crate::tool_loop::TurnBudget> = Arc::new(NoBudget);
        let agent = ToolLoopAgent::new(
            make_tool_loop(Arc::new(LoopingBackend)).with_optional_turn_budget(Some(budget)),
        )
        .with_tools(test_tools())
        .with_worktree_path(workspace.path());

        let result = agent.run(&input, &Context::now()).await;

        assert!(!result.success);
        assert_eq!(
            result.output.body.as_text().expect("text output"),
            "Budget exhausted: the plan's cap is spent"
        );
        assert_eq!(result.output.tag("stop_reason"), Some("budget_exhausted"));
        assert_eq!(result.output.tag("num_turns"), Some("0"));
    }

    /// The agent a provider adapter builds for a run of `role`'s contract
    /// (`None`: no contract at all).
    fn adapter_agent(role: Option<&str>) -> ToolLoopAgent {
        let options = crate::provider::AgentOptions {
            agent_contract: role.map(|role| {
                crate::safety::contract::AgentContract::load_for_role_with_mode(
                    role,
                    crate::safety::contract::ContractLoadMode::RestrictedFallback,
                )
                .unwrap()
            }),
            ..Default::default()
        };
        crate::provider::with_tool_call_settings(
            ToolLoopAgent::new(make_tool_loop(Arc::new(ErrorBackend))),
            &options,
        )
    }

    /// gap-da31f2: a researcher's in-process tool loop grants its tool calls
    /// the network, so `web_fetch`, `web_search` and open-world MCP tools pass
    /// the dispatcher's capability check. Every other role, a role roko does
    /// not know and a run without a contract stay off it, and every role keeps
    /// read, write, exec and git, which its contract governs by tool name.
    #[test]
    fn researcher_tool_loop_context_grants_network() {
        let researcher = adapter_agent(Some("researcher")).build_tool_context();
        assert!(researcher.capabilities.network);

        for role in [
            Some("implementer"),
            Some("auditor"),
            Some("scribe"),
            Some("strategist"),
            Some("architect"),
            Some("auto-fixer"),
            Some("not-a-role"),
            None,
        ] {
            let capabilities = adapter_agent(role).build_tool_context().capabilities;
            assert!(!capabilities.network, "{role:?} reached the network");
            assert_eq!(
                capabilities,
                ToolPermission {
                    network: false,
                    ..researcher.capabilities
                },
                "{role:?}"
            );
        }
        assert!(
            researcher.capabilities.read
                && researcher.capabilities.write
                && researcher.capabilities.exec
                && researcher.capabilities.git
        );
    }

    /// gap-da31f2: the grant reaches the dispatcher. An open-world tool (one
    /// that needs the network) passes the capability check in a researcher's
    /// loop and is refused there in an implementer's.
    #[tokio::test]
    async fn only_a_researchers_loop_passes_a_network_tool_through_the_capability_check() {
        let workspace = tempfile::tempdir().unwrap();
        for (role, granted) in [("researcher", true), ("implementer", false)] {
            let contract = crate::safety::contract::AgentContract::load_for_role(role).unwrap();
            let lookup = ToolDef::new(
                "open_world_lookup",
                "reads a remote service",
                ToolCategory::Mcp,
                ToolPermission::networked(),
            );
            let registry: Arc<dyn roko_core::tool::ToolRegistry> =
                Arc::new(VecToolRegistry::from_tools(vec![lookup]));
            let resolver: Arc<dyn HandlerResolver> =
                Arc::new(|_: &str| Some(Arc::new(EchoHandler) as Arc<dyn ToolHandler>));
            let dispatcher = crate::dispatcher::ToolDispatcher::new(registry, resolver)
                .with_safety(crate::SafetyLayer::with_defaults().with_contract(contract));
            let ctx = adapter_agent(Some(role))
                .with_worktree_path(workspace.path())
                .build_tool_context();

            let result = dispatcher
                .dispatch(
                    ToolCall::new("call-1", "open_world_lookup", serde_json::json!({})),
                    &ctx,
                )
                .await;

            let refused_for_capability = matches!(
                &result,
                ToolResult::Err(roko_core::tool::ToolError::PermissionDenied(reason))
                    if reason.contains("role grants")
            );
            assert_eq!(refused_for_capability, !granted, "{role}: {result:?}");
        }
    }
}
