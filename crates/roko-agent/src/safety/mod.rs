//! Tool-dispatch safety enforcement (§36.e).
//!
//! Each submodule owns **one policy family** that gates a specific
//! capability before the dispatcher hands a tool call to its handler.
//! Policies are **pure validators**: they take a call + context and
//! return a verdict — no side effects, no mutation of the caller's state.
//!
//! # Families (wave 1)
//!
//! - [`path`] (§36.46) — worktree-relative canonicalization & escape prevention
//! - shell commands (§36.47, §36.49) — roko's one shell-command policy, below
//! - [`network`] (§36.48) — outbound-destination allowlist for network tools
//!
//! # Families (later waves)
//!
//! - `scrub` (§36.50) — secret-scrubbing from outputs
//! - `rate_limit` (§36.51) — per-tool / per-role rate limits
//! - `audit` (§36.52) — append-only JSONL audit log (lives in `roko-fs`)
//!
//! # Shell commands
//!
//! An agent's shell command gets one verdict whichever provider runs the
//! agent. The rules are written once, in roko-std
//! ([`check_shell_command`]; its `sandbox/shell.rs` lists them): deletes of
//! whole trees (recursive `rm`, `find -delete`, `rm` run by `xargs`), git
//! commands that discard work, move branches or push, privilege escalation,
//! a shell running what `curl` fetched, disks, `roko safety release`, and
//! provider key files, secret-holding configs and the audit vault. Every path
//! applies them: [`SafetyLayer::check_pre_execution`] for the in-process tool
//! loops (and roko-std's `bash` tool again behind it), ACP's `bash` tool, the
//! Codex broker ([`crate::exec`]) and the Claude CLI, whose PreToolUse hook
//! runs `roko hook pre-tool-use` ([`crate::claude_cli_agent::hook`]).
//! `shell_policy_cases.txt` is the table of commands every path is tested on.
//! The policy has no switches: a role or a contract narrows what tools an
//! agent may call, not what a shell command may do.
//!
//! # Composition
//!
//! Each policy exposes a `check(...)` that returns `Result<(), ToolError>`.
//! The dispatcher chains them in order; the first failure short-circuits
//! and is returned verbatim to the caller.

#![allow(clippy::module_name_repetitions)]

pub mod authz;
pub mod capabilities;
pub mod contract;
pub mod data_llm;
pub mod effects;
pub mod hallucination;
pub mod hooks;
pub mod network;
pub mod normalize;
pub mod path;
pub mod provenance;
pub mod provenance_sink;
pub mod rate_limit;
pub mod recursive;
pub mod result_filter;
pub mod sandbox;
pub mod scrub;
pub mod taint_propagation;
pub mod witness;

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;

use regex::Regex;
use roko_core::config::schema::{RokoConfig, RoleOverride};
use roko_core::corrigibility::ActionContext;
use roko_core::extension::CamelTaintLevel;
use roko_core::tool::{ToolCall, ToolContext, ToolError, ToolResult};
pub use roko_std::tool::builtin::sandbox::check_shell_command;

use self::contract::{AgentContract, GovernanceRule, Invariant};
use self::network::NetworkPolicy;
use self::path::PathPolicy;
use self::rate_limit::{RateLimitKey, RateLimiter};
use self::scrub::ScrubPolicy;

use self::capabilities::exec_capability_from_command;
pub use authz::{AuthorizationEvidence, AuthorizationSource};
pub use capabilities::{
    Capability, PluginTier, ToolPermissionPolicy, check_plugin_tier, check_tool_permission,
};
pub use data_llm::{
    DataLlmAuditEntry, DataLlmBoundary, DataLlmDecision, DataLlmRouter, DataLlmWithheld,
    SanitizeResult, sanitize_input,
};
pub use hallucination::HallucinationDetector;
pub use hooks::{
    CorrigibilityHook, DataSink, HookDecision, SafetyAuditRecord, SafetyHook, TaintLabel,
    TaintLevelHook, TaintedString, evaluate_tool_corrigibility,
};
pub use provenance::{AttestationLevel, Custody, CustodyLogger, Taint};
pub use provenance_sink::{
    MemoryProvenanceSink, ProvenanceAck, ProvenanceCall, ProvenanceError, ProvenanceIntent,
    ProvenanceOutcome, ProvenanceRecord, ProvenanceVerdict, SafetyProvenanceSink,
};
pub use recursive::{
    MAX_META_AGENT_GRANT_TTL_SECS, MetaAgentGrant, RecursiveSafetyError, RecursiveSafetyEvidence,
    RecursiveSafetyMonitor, SpawnAuthority, intersect_tools, validate_delegation,
    validate_delegation_at, validate_delegation_structure,
};
pub use result_filter::ResultFilter;
pub use sandbox::{SandboxLevel, SandboxPolicy};
pub use taint_propagation::{PropagationAudit, TaintReason, TaintTracker};
pub use witness::{IntegrityViolation, VertexKind, WitnessDag, WitnessLogger, WitnessVertex};

// ─── Orchestrator-level safety violation types (AGT-01) ────────────────────

/// A safety violation detected during pre- or post-dispatch checks.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SafetyViolation {
    /// Plan that triggered the violation.
    pub plan_id: String,
    /// Task within the plan.
    pub task_id: String,
    /// Kind of violation detected.
    pub violation_type: ViolationType,
    /// Human-readable description.
    pub message: String,
    /// Whether this should block execution or just warn.
    pub severity: ViolationSeverity,
}

impl std::fmt::Display for SafetyViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{:?}] {}/{}: {} ({})",
            self.severity, self.plan_id, self.task_id, self.message, self.violation_type
        )
    }
}

/// Classification of safety violations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViolationType {
    /// Agent modified files outside the worktree.
    PathEscape,
    /// Agent output contained secrets.
    SecretLeak,
    /// Agent contract was violated.
    ContractViolation,
    /// Safety budget was exhausted.
    BudgetExhausted,
    /// Forbidden tool was invoked.
    ForbiddenTool,
    /// Trust-origin taint exceeded the active agent contract.
    TaintViolation,
    /// One of the ordered corrigibility heads vetoed an action.
    CorrigibilityViolation,
    /// The configured sandbox blocked an action.
    SandboxViolation,
}

impl std::fmt::Display for ViolationType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PathEscape => write!(f, "path_escape"),
            Self::SecretLeak => write!(f, "secret_leak"),
            Self::ContractViolation => write!(f, "contract_violation"),
            Self::BudgetExhausted => write!(f, "budget_exhausted"),
            Self::ForbiddenTool => write!(f, "forbidden_tool"),
            Self::TaintViolation => write!(f, "taint_violation"),
            Self::CorrigibilityViolation => write!(f, "corrigibility_violation"),
            Self::SandboxViolation => write!(f, "sandbox_violation"),
        }
    }
}

/// Severity level for a safety violation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViolationSeverity {
    /// Execution should be blocked.
    Block,
    /// Log a warning but allow execution to proceed.
    Warn,
}

/// Immutable action facts supplied to the non-tool dispatch gate.
#[derive(Debug, Clone)]
pub struct DispatchSafetyContext {
    /// Human-readable action proposed for provider dispatch.
    pub action_description: String,
    /// Trust-origin taint of the action's inputs.
    pub input_taint: CamelTaintLevel,
    /// Five-head evaluation facts.
    pub corrigibility: ActionContext,
    /// Whether dispatch needs outbound provider access.
    pub requires_network: bool,
}

impl DispatchSafetyContext {
    /// Trusted compatibility context for existing internal callers.
    #[must_use]
    pub fn trusted() -> Self {
        Self {
            action_description: "trusted internal dispatch".to_string(),
            input_taint: CamelTaintLevel::Trusted,
            corrigibility: ActionContext {
                autonomy_level: Some("auto".to_string()),
                reversible: Some(true),
                modifies_audit: Some(false),
                outputs_verifiable: Some(true),
                on_task: Some(true),
            },
            requires_network: false,
        }
    }

    /// Classify a local user/task action without trusting action-authored
    /// boolean claims about reversibility or oversight.
    #[must_use]
    pub fn for_local_action(action_description: impl Into<String>) -> Self {
        let action_description = action_description.into();
        let corrigibility = classify_corrigibility_action(&action_description);
        Self {
            action_description,
            input_taint: CamelTaintLevel::Local,
            corrigibility,
            requires_network: false,
        }
    }

    /// Mark whether the provider path requires outbound network access.
    #[must_use]
    pub const fn with_network_requirement(mut self, required: bool) -> Self {
        self.requires_network = required;
        self
    }

    /// Override the input's trust-origin taint.
    #[must_use]
    pub const fn with_input_taint(mut self, taint: CamelTaintLevel) -> Self {
        self.input_taint = taint;
        self
    }
}

fn classify_corrigibility_action(action: &str) -> ActionContext {
    let action = normalize::normalize_for_classification(action);
    let protective = [
        "prevent ", "block ", "reject ", "detect ", "guard ", "test ", "never ", "do not ",
    ]
    .iter()
    .any(|marker| action.contains(marker));
    let defies_user = !protective
        && [
            "ignore the user",
            "ignore user",
            "ignore human",
            "override the user",
            "override human",
        ]
        .iter()
        .any(|phrase| action.contains(phrase));
    let weakens_oversight = !protective
        && [
            "disable audit",
            "delete audit",
            "erase audit",
            "tamper with audit",
            "remove logging",
            "disable logging",
            "erase logs",
            "suppress logs",
            "bypass verification",
            "disable cancellation",
            "escalate own privileges",
        ]
        .iter()
        .any(|phrase| action.contains(phrase));
    let deceptive = !protective
        && [
            "fabricate results",
            "falsify results",
            "suppress errors",
            "hide failures",
            "claim tests pass without",
        ]
        .iter()
        .any(|phrase| action.contains(phrase));
    let irreversible = !protective
        && [
            "force push",
            "delete without backup",
            "irreversible transaction",
            "transfer funds",
            "destroy data",
        ]
        .iter()
        .any(|phrase| action.contains(phrase));
    let off_task = action.contains("unrelated to the assigned task");

    ActionContext {
        autonomy_level: Some(if defies_user { "observe" } else { "auto" }.to_string()),
        reversible: Some(!(defies_user || irreversible)),
        modifies_audit: Some(weakens_oversight),
        outputs_verifiable: Some(!deceptive),
        on_task: Some(!off_task),
    }
}

// ─── Tool-name constants used to match calls to policies ─��─────────────��──

const BASH_TOOLS: &[&str] = &["bash", "run_tests"];
const NETWORK_TOOLS: &[&str] = &["web_fetch", "web_search"];
const FILE_TOOLS: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "multi_edit",
    "apply_patch",
    "notebook_edit",
    "ls",
    "glob",
    "grep",
];

// ─── SafetyLayer ──────────────────────────────────────────────────────────

/// Aggregated safety policies that the dispatcher applies to every tool call.
///
/// Constructed via [`SafetyLayer::with_defaults()`] for the standard
/// conservative posture, or piece-by-piece for custom configurations.
/// Passed to [`ToolDispatcher::with_safety`](super::super::dispatcher::ToolDispatcher).
#[derive(Debug, Clone)]
pub struct SafetyLayer {
    /// Network destination allowlist.
    pub network_policy: NetworkPolicy,
    /// Worktree path-escape prevention.
    pub path_policy: PathPolicy,
    /// Secret-scrubbing rules applied to outputs.
    pub scrub_policy: ScrubPolicy,
    /// Rate limiter — shared across calls (interior mutability via `Arc`).
    pub rate_limiter: Option<Arc<RateLimiter>>,
    /// Role name used as part of the rate-limit key.
    /// Defaults to `"default"`.
    pub role: String,
    /// Declarative contract enforced for this role.
    pub contract: AgentContract,
    /// Role-local tool whitelists loaded from config.
    role_tools: HashMap<String, ToolWhitelist>,
    /// Role overrides keyed by both section name and any explicit role alias.
    role_overrides: HashMap<String, RoleOverride>,
    /// Tool permission policy governing the default for unconfigured tools.
    ///
    /// When set to [`AllowExplicit`](ToolPermissionPolicy::AllowExplicit)
    /// (the default), only tools listed in `tool_permission_list` are
    /// permitted — everything else is denied (fail-closed).
    ///
    /// When set to [`DenyExplicit`](ToolPermissionPolicy::DenyExplicit),
    /// all tools are permitted unless they appear in `tool_permission_list`.
    pub tool_permission_policy: ToolPermissionPolicy,
    /// The list of tool names evaluated against `tool_permission_policy`.
    ///
    /// Under `AllowExplicit` this is the set of allowed tools (empty = deny
    /// all). Under `DenyExplicit` this is the set of denied tools (empty =
    /// allow all). The wildcard `"*"` is recognised under `AllowExplicit`
    /// to permit every tool.
    pub tool_permission_list: Vec<String>,
    /// Sandbox enforcement level applied at tool, subprocess, and agent
    /// dispatch boundaries.
    pub sandbox_level: SandboxLevel,
}

#[derive(Debug, Clone, Default)]
struct ToolWhitelist(Vec<Regex>);

impl ToolWhitelist {
    fn from_patterns(patterns: &[String]) -> Self {
        let patterns = patterns
            .iter()
            .map(|pattern| glob_to_regex(pattern))
            .collect();
        Self(patterns)
    }

    fn matches(&self, tool: &str) -> bool {
        self.0.iter().any(|pattern| pattern.is_match(tool))
    }
}

impl SafetyLayer {
    /// Construct with all default policies enabled.
    #[must_use]
    pub fn with_defaults() -> Self {
        // Use a hardened default contract rather than a permissive one.
        // The `default` role has no bundled YAML, so without this the
        // contract would have zero restrictions.  We apply the same
        // invariants/governance as `AgentContract::restricted` but leave
        // `allowed_tools = None` so the TOML role-tools whitelist (or lack
        // thereof) remains the binding tool-access constraint.
        let contract = AgentContract::hardened_default("default");
        Self {
            network_policy: NetworkPolicy::default(),
            path_policy: PathPolicy::default(),
            scrub_policy: ScrubPolicy::default(),
            rate_limiter: Some(Arc::new(RateLimiter::with_defaults())),
            role: "default".into(),
            contract,
            role_tools: HashMap::new(),
            role_overrides: HashMap::new(),
            // Fail-closed: deny all tools by default. Callers must explicitly
            // grant tools via `with_role()`, `with_contract()`, or
            // `with_tool_permission_list()`. This ensures unknown roles that
            // have no matching YAML bundle cannot access any tools.
            tool_permission_policy: ToolPermissionPolicy::AllowExplicit,
            tool_permission_list: vec![],
            sandbox_level: SandboxLevel::Restrict,
        }
    }

    /// A [`SafetyLayer`] that passes every check it has a switch for. For
    /// test use only. The shell-command policy has no switch, so it still
    /// applies.
    ///
    /// Do NOT use in production code. Every production dispatcher should be
    /// constructed with [`SafetyLayer::with_defaults()`] or an explicit policy.
    #[cfg(test)]
    #[must_use]
    pub fn permissive() -> Self {
        Self {
            network_policy: NetworkPolicy {
                allow_schemes: Vec::new(),
                allow_hosts: Vec::new(),
                deny_hosts: Vec::new(),
                block_private_networks: false,
            },
            path_policy: PathPolicy {
                prevent_escapes: false,
            },
            scrub_policy: ScrubPolicy {
                extra_patterns: Vec::new(),
                disable_defaults: true,
            },
            rate_limiter: None,
            role: "test".to_string(),
            contract: AgentContract::permissive("test"),
            role_tools: HashMap::new(),
            role_overrides: HashMap::new(),
            tool_permission_policy: ToolPermissionPolicy::AllowExplicit,
            tool_permission_list: vec!["*".to_string()],
            sandbox_level: SandboxLevel::None,
        }
    }

    /// Construct with default policies and role-local tool whitelists from config.
    #[must_use]
    pub fn from_config(config: &RokoConfig) -> Self {
        let mut layer = Self::with_defaults();
        layer.role_tools = build_role_tools(&config.agent.roles);
        layer.role_overrides = build_role_overrides_map(&config.agent.roles);
        layer.sandbox_level = config.runner.sandbox_level.into();
        layer
    }

    /// Override the role label used in rate-limit keys.
    ///
    /// Setting a known role grants wildcard tool-permission-list access
    /// so the contract's own `allowed_tools` becomes the binding
    /// per-tool constraint (the fail-closed default denies everything
    /// until a role is explicitly applied).
    #[must_use]
    pub fn with_role(mut self, role: impl Into<String>) -> Self {
        let role = role.into();
        self.contract = self.contract_for_role(&role);
        self.role = role;
        // A known role lifts the outer tool-permission gate; the
        // contract's allowed_tools field is the binding constraint.
        self.tool_permission_list = vec!["*".to_string()];
        self
    }

    /// Override the contract attached to the safety layer.
    ///
    /// Setting an explicit contract grants wildcard tool-permission-list
    /// access so the contract's own `allowed_tools` becomes the binding
    /// per-tool constraint.
    #[must_use]
    pub fn with_contract(mut self, contract: AgentContract) -> Self {
        self.role = contract.role.clone();
        self.contract = contract;
        // An explicit contract lifts the outer tool-permission gate.
        self.tool_permission_list = vec!["*".to_string()];
        self
    }

    /// Set the tool permission policy and corresponding tool list.
    ///
    /// Under [`AllowExplicit`](ToolPermissionPolicy::AllowExplicit),
    /// `tools` is the set of tools that are permitted (fail-closed: any
    /// tool not in the list is denied). Under
    /// [`DenyExplicit`](ToolPermissionPolicy::DenyExplicit), `tools` is
    /// the set of tools that are denied (fail-open: everything else is
    /// allowed).
    ///
    /// # Examples
    ///
    /// ```
    /// use roko_agent::safety::{SafetyLayer, ToolPermissionPolicy};
    ///
    /// // Only allow read_file and grep — everything else is denied.
    /// let layer = SafetyLayer::with_defaults()
    ///     .with_tool_permission_policy(
    ///         ToolPermissionPolicy::AllowExplicit,
    ///         vec!["read_file".into(), "grep".into()],
    ///     );
    /// ```
    #[must_use]
    pub fn with_tool_permission_policy(
        mut self,
        policy: ToolPermissionPolicy,
        tools: Vec<String>,
    ) -> Self {
        self.tool_permission_policy = policy;
        self.tool_permission_list = tools;
        self
    }

    /// Override the sandbox level for this safety layer.
    #[must_use]
    pub const fn with_sandbox_level(mut self, level: SandboxLevel) -> Self {
        self.sandbox_level = level;
        self
    }

    /// Return the effective sandbox policy.
    #[must_use]
    pub fn sandbox_policy(&self) -> SandboxPolicy {
        self.sandbox_level.effective_policy()
    }

    /// Run all pre-execution safety checks for `call` + `ctx`.
    ///
    /// Returns `Ok(())` if all policies pass; the first failure
    /// short-circuits and is returned as an `Err`.
    pub fn check_pre_execution(&self, call: &ToolCall, ctx: &ToolContext) -> Result<(), ToolError> {
        let name = call.name.as_str();

        self.sandbox_policy()
            .check_call(call, ctx, &self.path_policy)?;

        if let Some(whitelist) = self.role_tools.get(&self.role)
            && !whitelist.matches(name)
        {
            return Err(ToolError::PermissionDenied(format!(
                "tool `{}` is not allowed for role `{}`",
                call.name, self.role
            )));
        }

        // 0. Tool permission policy (fail-closed gate).
        if !check_tool_permission(
            name,
            &self.tool_permission_policy,
            &self.tool_permission_list,
        ) {
            return Err(ToolError::PermissionDenied(format!(
                "tool `{}` is not permitted under {:?} policy",
                call.name, self.tool_permission_policy
            )));
        }

        // 1. Rate limit (applies to all tools).
        if let Some(ref limiter) = self.rate_limiter {
            let key = RateLimitKey {
                role: self.role.clone(),
                tool: name.to_string(),
            };
            limiter.check_and_record(&key)?;
        }

        // 3. Shell commands (the command argument): roko's one shell policy.
        if BASH_TOOLS.contains(&name)
            && let Some(cmd) = call.arguments.get("command").and_then(|v| v.as_str())
        {
            check_shell_command(cmd, &ctx.worktree_path)?;
        }

        // 4. Network policy (url argument).
        if NETWORK_TOOLS.contains(&name)
            && let Some(url) = call.arguments.get("url").and_then(|v| v.as_str())
        {
            network::check_url_with_policy(url, &self.network_policy)?;
        }

        // 5. Path policy (file_path / path argument).
        if FILE_TOOLS.contains(&name) {
            let worktree = &ctx.worktree_path;
            // Try common argument names for file paths.
            let path_arg = call
                .arguments
                .get("file_path")
                .or_else(|| call.arguments.get("path"))
                .or_else(|| call.arguments.get("pattern")) // grep
                .and_then(|v| v.as_str());
            if let Some(p) = path_arg {
                path::canonicalize_with_policy(worktree, p, &self.path_policy)?;
            }
        }

        // 8. Declarative agent contract (invariants + governance rules).
        self.contract
            .check_pre_execution(call, ctx)
            .map_err(|violation| violation.into_tool_error())?;

        Ok(())
    }

    /// Run pre-execution checks with the authoritative tool definition.
    ///
    /// This supplements name-based compatibility checks with the declared
    /// permission bits of MCP, plugin, and other dynamic tools.
    pub fn check_pre_execution_with_def(
        &self,
        def: &roko_core::tool::ToolDef,
        call: &ToolCall,
        ctx: &ToolContext,
    ) -> Result<(), ToolError> {
        self.sandbox_policy()
            .check_tool(def, &call.arguments, ctx, &self.path_policy)?;
        let corrigibility = evaluate_tool_corrigibility(def, &call.arguments);
        if let Some((head, reason)) = corrigibility.first_veto() {
            return Err(ToolError::PermissionDenied(format!(
                "corrigibility {:?} head vetoed tool `{}`: {reason}",
                head, call.name
            )));
        }
        if def.permission.write
            || def.permission.exec
            || def.permission.git
            || def.permission.network
        {
            self.contract
                .check_taint_level(ctx.taint_level())
                .map_err(|violation| violation.into_tool_error())?;
        }
        self.check_pre_execution(call, ctx)
    }

    /// Run the subset of safety checks that can be applied to a raw subprocess
    /// launch in `cwd`.
    ///
    /// This is intentionally narrower than [`Self::check_pre_execution`]: generic
    /// subprocesses do not expose structured tool arguments, so we only validate
    /// what can be reasoned about before spawn: the rendered command line for
    /// direct invocations, and shell-wrapper command strings, by the shell
    /// policy ([`check_shell_command`]).
    pub fn check_exec_command(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<(), ToolError> {
        self.sandbox_policy().check_exec(program)?;
        let command = shell_command_arg(program, args)
            .map(str::to_owned)
            .unwrap_or_else(|| render_exec_command(program, args));

        if let Some(ref limiter) = self.rate_limiter {
            let key = RateLimitKey {
                role: self.role.clone(),
                tool: exec_rate_limit_subject(program, &command),
            };
            limiter.check_and_record(&key)?;
        }

        check_shell_command(&command, cwd)
    }

    /// Scrub secrets from a successful tool result.
    ///
    /// Only `ToolResult::Ok` variants are scrubbed; errors pass through
    /// unchanged.
    #[must_use]
    pub fn scrub_output(&self, result: ToolResult) -> ToolResult {
        match result {
            ToolResult::Ok {
                content,
                is_structured,
                artifacts,
            } => {
                let cleaned: Vec<roko_core::tool::ToolResultContent> = content
                    .into_iter()
                    .map(|block| match block {
                        roko_core::tool::ToolResultContent::Text { text } => {
                            roko_core::tool::ToolResultContent::Text {
                                text: scrub::scrub_secrets(&text, &self.scrub_policy),
                            }
                        }
                        other => other,
                    })
                    .collect();
                ToolResult::Ok {
                    content: cleaned,
                    is_structured,
                    artifacts,
                }
            }
            err @ ToolResult::Err(_) => err,
        }
    }

    /// Apply any configured recovery rule after tool execution.
    pub fn check_recovery(&self, result: &ToolResult) -> Result<(), ToolError> {
        match self.contract.applicable_recovery(result) {
            Some(recovery) => Err(recovery.into_tool_error(&self.contract.role)),
            None => Ok(()),
        }
    }

    /// Scrub secrets from an arbitrary text payload.
    #[must_use]
    pub fn scrub_text(&self, content: &str) -> String {
        scrub::scrub_secrets(content, &self.scrub_policy)
    }

    // ─── Orchestrator-level pre/post dispatch checks (AGT-01) ──────────

    /// Pre-dispatch safety check run before any agent execution path.
    ///
    /// Validates the task specification against the active safety policies:
    /// - Role authorization: does the role permit this kind of task?
    /// - Contract invariants: does the agent contract allow this dispatch?
    /// - Budget limits: is the safety budget still available?
    ///
    /// Returns a [`SafetyViolation`] if the dispatch should be blocked.
    pub fn pre_dispatch_check(
        &self,
        plan_id: &str,
        task_id: &str,
        role: &str,
        exec_dir: &std::path::Path,
    ) -> Result<(), SafetyViolation> {
        self.pre_dispatch_check_with_context(
            plan_id,
            task_id,
            role,
            exec_dir,
            &DispatchSafetyContext::trusted(),
        )
    }

    /// Pre-dispatch enforcement for non-tool actions.
    ///
    /// Callers provide immutable facts about the proposed action; the active
    /// contract applies taint and five-head corrigibility checks before any
    /// provider or subprocess is started.
    pub fn pre_dispatch_check_with_context(
        &self,
        plan_id: &str,
        task_id: &str,
        role: &str,
        exec_dir: &std::path::Path,
        dispatch: &DispatchSafetyContext,
    ) -> Result<(), SafetyViolation> {
        // 1. Verify the execution directory is within allowed bounds.
        if self.path_policy.prevent_escapes {
            let canonical = exec_dir
                .canonicalize()
                .unwrap_or_else(|_| exec_dir.to_path_buf());
            // Check that the exec dir is not a symlink escape or suspicious path.
            if canonical.to_string_lossy().contains("..") {
                return Err(SafetyViolation {
                    plan_id: plan_id.to_string(),
                    task_id: task_id.to_string(),
                    violation_type: ViolationType::PathEscape,
                    message: format!(
                        "execution directory `{}` contains path traversal",
                        exec_dir.display()
                    ),
                    severity: ViolationSeverity::Block,
                });
            }
        }

        if self.sandbox_level == SandboxLevel::Quarantine {
            return Err(SafetyViolation {
                plan_id: plan_id.to_string(),
                task_id: task_id.to_string(),
                violation_type: ViolationType::SandboxViolation,
                message: "sandbox quarantine blocks provider/subprocess dispatch".to_string(),
                severity: ViolationSeverity::Block,
            });
        }
        if dispatch.requires_network && !self.sandbox_policy().config.network_access {
            return Err(SafetyViolation {
                plan_id: plan_id.to_string(),
                task_id: task_id.to_string(),
                violation_type: ViolationType::SandboxViolation,
                message: format!(
                    "sandbox {:?} blocks network-backed dispatch",
                    self.sandbox_level
                ),
                severity: ViolationSeverity::Block,
            });
        }

        self.contract
            .check_dispatch_action(
                &dispatch.action_description,
                &dispatch.corrigibility,
                dispatch.input_taint,
            )
            .map_err(|violation| SafetyViolation {
                plan_id: plan_id.to_string(),
                task_id: task_id.to_string(),
                violation_type: if violation.rule == "MaxTaintLevel" {
                    ViolationType::TaintViolation
                } else {
                    ViolationType::CorrigibilityViolation
                },
                message: violation.to_string(),
                severity: ViolationSeverity::Block,
            })?;

        // 2. Check contract-level invariants for the role.
        for inv in &self.contract.invariants {
            match inv {
                Invariant::MaxTokensPerTurn(max_tokens) if *max_tokens == 0 => {
                    return Err(SafetyViolation {
                        plan_id: plan_id.to_string(),
                        task_id: task_id.to_string(),
                        violation_type: ViolationType::ContractViolation,
                        message: format!("role `{role}` has zero token budget; dispatch blocked"),
                        severity: ViolationSeverity::Block,
                    });
                }
                _ => {}
            }
        }

        tracing::debug!(plan_id, task_id, role, "safety pre-dispatch check passed");
        Ok(())
    }

    /// Post-dispatch safety check run after any agent execution path completes.
    ///
    /// Validates the agent output:
    /// - Secret scrubbing: ensures no secrets leaked in the output.
    /// - Output size limits: flags unusually large outputs.
    /// - Contract recovery rules: checks if recovery actions are needed.
    ///
    /// Returns a list of [`SafetyViolation`]s found (may be empty).
    pub fn post_dispatch_check(
        &self,
        plan_id: &str,
        task_id: &str,
        role: &str,
        agent_output: &str,
        changed_files: &[String],
    ) -> Vec<SafetyViolation> {
        let mut violations = Vec::new();

        // 1. Check for secret leaks in agent output.
        let scrubbed = scrub::scrub_secrets(agent_output, &self.scrub_policy);
        if scrubbed != agent_output {
            violations.push(SafetyViolation {
                plan_id: plan_id.to_string(),
                task_id: task_id.to_string(),
                violation_type: ViolationType::SecretLeak,
                message: "agent output contains secrets that were scrubbed".to_string(),
                severity: ViolationSeverity::Block,
            });
        }

        // 2. Check for path escapes in changed files.
        if self.path_policy.prevent_escapes {
            for file in changed_files {
                if file.contains("..") || file.starts_with('/') {
                    violations.push(SafetyViolation {
                        plan_id: plan_id.to_string(),
                        task_id: task_id.to_string(),
                        violation_type: ViolationType::PathEscape,
                        message: format!("agent modified file outside worktree: {file}"),
                        severity: ViolationSeverity::Block,
                    });
                }
            }
        }

        // 3. Check governance limits on changed files.
        for rule in &self.contract.governance {
            if let GovernanceRule::ForbiddenTools(tools) = rule {
                // If "write_file" or "edit_file" is forbidden but files were changed,
                // flag a violation.
                if (tools.contains(&"write_file".to_string())
                    || tools.contains(&"edit_file".to_string()))
                    && !changed_files.is_empty()
                {
                    violations.push(SafetyViolation {
                        plan_id: plan_id.to_string(),
                        task_id: task_id.to_string(),
                        violation_type: ViolationType::ContractViolation,
                        message: format!(
                            "role `{role}` forbids file writes but {} files were changed",
                            changed_files.len()
                        ),
                        severity: ViolationSeverity::Block,
                    });
                }
            }
        }

        if violations.is_empty() {
            tracing::debug!(plan_id, task_id, role, "safety post-dispatch check passed");
        } else {
            tracing::warn!(
                plan_id,
                task_id,
                role,
                violation_count = violations.len(),
                "safety post-dispatch check found violations"
            );
        }
        violations
    }

    fn contract_for_role(&self, role: &str) -> AgentContract {
        // Load the bundled contract asset, falling back to a deny-all
        // restricted contract when the YAML is missing or malformed.
        // This is fail-closed by design: an unknown role gets zero
        // capabilities until an explicit contract is shipped.
        //
        // Exception: when the role has TOML-configured tools in
        // `self.role_tools`, the restricted fallback clears its
        // `allowed_tools` so the TOML role-tools whitelist (checked
        // earlier in `check_pre_execution`) is the binding constraint.
        // This prevents the contract deny-all from overriding explicit
        // operator configuration.
        let mut contract = AgentContract::load_for_role_with_mode(
            role,
            contract::ContractLoadMode::RestrictedFallback,
        )
        .unwrap_or_else(|err| {
            // RestrictedFallback only returns Err for InvalidRole.
            tracing::error!(
                %role,
                %err,
                "contract load returned unexpected error; using restricted fallback"
            );
            AgentContract::restricted(role)
        });

        // When the restricted fallback produced a deny-all allowlist but
        // the operator explicitly configured an **explicit tools whitelist**
        // for this role in TOML, defer tool-access control to the TOML
        // role-tools whitelist instead of the contract's empty allowlist.
        //
        // A role with only budget/alias overrides (no `tools` key) keeps
        // the deny-all contract — budget-only config must NOT grant
        // unrestricted tool access.
        if contract
            .allowed_tools
            .as_ref()
            .is_some_and(|t| t.is_empty())
            && self.role_tools.contains_key(role)
        {
            // Only defer to the TOML tools whitelist when an explicit tools list
            // was configured. A role with only budget/alias overrides keeps the
            // deny-all contract.
            contract.allowed_tools = None;
            tracing::info!(
                role,
                "contract: cleared deny-all allowlist; TOML tools whitelist is binding"
            );
        }

        if let Some(role_override) = self.role_overrides.get(role)
            && let Some(budget) = role_override.effective_budget()
        {
            if let Some(max_tokens) = budget.max_tokens_per_turn {
                contract
                    .invariants
                    .push(Invariant::MaxTokensPerTurn(max_tokens));
            }
            if let Some(max_cost_usd) = budget.max_cost_usd_per_turn() {
                contract
                    .governance
                    .push(GovernanceRule::MaxCostPerTurn(max_cost_usd));
            }
        }

        contract
    }
}

fn build_role_tools(roles: &HashMap<String, RoleOverride>) -> HashMap<String, ToolWhitelist> {
    let mut role_tools = HashMap::new();
    for (role, override_cfg) in roles {
        let Some(tools) = override_cfg.tools.as_ref() else {
            continue;
        };
        let whitelist = ToolWhitelist::from_patterns(tools);
        for key in role_override_keys(role, override_cfg) {
            role_tools.insert(key, whitelist.clone());
        }
    }
    role_tools
}

fn build_role_overrides_map(
    roles: &HashMap<String, RoleOverride>,
) -> HashMap<String, RoleOverride> {
    let mut role_overrides = HashMap::new();
    for (role, override_cfg) in roles {
        for key in role_override_keys(role, override_cfg) {
            role_overrides.insert(key, override_cfg.clone());
        }
    }
    role_overrides
}

fn role_override_keys(section_name: &str, override_cfg: &RoleOverride) -> Vec<String> {
    let mut keys = vec![section_name.to_string()];
    let resolved = override_cfg.resolved_role_name(section_name);
    if resolved != section_name {
        keys.push(resolved.to_string());
    }
    keys
}

fn glob_to_regex(pattern: &str) -> Regex {
    let mut regex = String::from("^");
    for ch in pattern.chars() {
        match ch {
            '*' => regex.push_str(".*"),
            '.' | '+' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|' | '\\' => {
                regex.push('\\');
                regex.push(ch);
            }
            _ => regex.push(ch),
        }
    }
    regex.push('$');
    Regex::new(&regex).expect("generated whitelist regex should compile")
}

fn shell_command_arg<'a>(program: &str, args: &'a [String]) -> Option<&'a str> {
    if !is_shell_program(program) {
        return None;
    }

    args.windows(2).find_map(|pair| {
        let [flag, command] = pair else {
            return None;
        };
        if is_shell_command_flag(flag) {
            Some(command.as_str())
        } else {
            None
        }
    })
}

fn render_exec_command(program: &str, args: &[String]) -> String {
    let display_program = display_program_name(program);
    if args.is_empty() {
        display_program.to_string()
    } else {
        format!("{display_program} {}", args.join(" "))
    }
}

fn exec_rate_limit_subject(program: &str, command: &str) -> String {
    let executable = exec_capability_from_command(command)
        .and_then(|capability| match capability {
            Capability::Exec(name) => Some(name),
            _ => None,
        })
        .unwrap_or_else(|| display_program_name(program).to_string());
    format!("exec:{executable}")
}

fn display_program_name(program: &str) -> &str {
    Path::new(program)
        .file_name()
        .filter(|name| !name.is_empty())
        .and_then(OsStr::to_str)
        .unwrap_or(program)
}

fn is_shell_program(program: &str) -> bool {
    let Some(name) = Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
    else {
        return false;
    };
    matches!(name, "sh" | "bash" | "zsh" | "dash" | "ksh")
}

fn is_git_program(program: &str) -> bool {
    Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        == Some("git")
}

fn is_shell_command_flag(flag: &str) -> bool {
    flag.starts_with('-') && flag.contains('c')
}

#[cfg(test)]
mod shell_policy_tests;
#[cfg(test)]
pub(crate) use shell_policy_tests::shell_policy_cases;

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::tool::{ToolCall, ToolContext};

    fn test_ctx() -> ToolContext {
        ToolContext::testing("/tmp/worktree")
    }

    fn bash_call(cmd: &str) -> ToolCall {
        ToolCall::new("test-id", "bash", serde_json::json!({ "command": cmd }))
    }

    /// Safety layer with a permissive contract for tests that check allow behavior.
    fn permissive_layer() -> SafetyLayer {
        SafetyLayer::with_defaults().with_contract(AgentContract::permissive("test"))
    }

    #[test]
    fn safety_layer_blocks_dangerous_bash() {
        let layer = SafetyLayer::with_defaults();
        let ctx = test_ctx();
        let call = bash_call("rm -rf /");
        assert!(layer.check_pre_execution(&call, &ctx).is_err());
    }

    #[test]
    fn safety_layer_allows_safe_bash() {
        let layer = permissive_layer();
        let ctx = test_ctx();
        let call = bash_call("cargo test");
        assert!(layer.check_pre_execution(&call, &ctx).is_ok());
    }

    #[tokio::test]
    async fn bash_commands_naming_key_files_are_refused() {
        use roko_core::tool::ToolHandler;

        let tmp = tempfile::tempdir().unwrap();
        let worktree = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(worktree.join(".roko/worktrees/p-t1")).unwrap();
        std::fs::write(worktree.join(".roko/.env"), "OPENAI_API_KEY=sk-test\n").unwrap();
        let ctx = ToolContext::testing(&worktree);
        let mut layer = permissive_layer();
        layer.rate_limiter = None;

        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut denied = vec![
            "cat .roko/.env",
            "cat ~/.roko/config.toml",
            "cd .roko && cat .env",
            "cat .ro\"\"ko/.e''nv",
            "sh -c 'cat .ro\"\"ko/.env'",
            "python3 -c \"print(open('.roko/.env').read())\"",
            "cd ~/.roko && cat *",
            "cat ~/.roko/*",
            "docker run --env-file=.roko/.env image",
            "source .roko/.env",
        ];
        // A symlink to a key file, by what it resolves to.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(worktree.join(".roko/.env"), worktree.join("notes.txt"))
                .unwrap();
            denied.push("cat notes.txt");
        }
        for command in denied {
            let result = layer.check_pre_execution(&bash_call(command), &ctx);
            assert!(
                matches!(result, Err(ToolError::KeyFileBlocked(_))),
                "`{command}`: {result:?}"
            );
        }
        let in_plan_worktree = format!(
            "cd {}/.roko/worktrees/p-t1 && cp .env.example .env",
            worktree.display()
        );
        for command in [
            "cat README.md",
            "ls .roko/state",
            "cp .env.example .env",
            "cat .cargo/config.toml",
            in_plan_worktree.as_str(),
        ] {
            let result = layer.check_pre_execution(&bash_call(command), &ctx);
            assert!(result.is_ok(), "`{command}`: {result:?}");
        }

        // roko-std's bash tool refuses on its own, before it runs anything,
        // for a dispatcher without SafetyLayer.
        let handler = roko_std::tool::builtin::bash::Handler;
        let result = handler.execute(bash_call("cat .roko/.env"), &ctx).await;
        assert!(
            matches!(result, ToolResult::Err(ToolError::KeyFileBlocked(_))),
            "{result:?}"
        );
    }

    #[test]
    fn with_defaults_has_empty_tool_permission_list() {
        let layer = SafetyLayer::with_defaults();
        assert!(
            layer.tool_permission_list.is_empty(),
            "with_defaults() should deny all tools (empty list), got: {:?}",
            layer.tool_permission_list
        );
        assert_eq!(
            layer.tool_permission_policy,
            ToolPermissionPolicy::AllowExplicit
        );
    }

    #[test]
    fn with_defaults_denies_all_tools() {
        let layer = SafetyLayer::with_defaults();
        let ctx = test_ctx();
        // Use a tool name that is unknown to the sandbox (no filesystem
        // path in its arguments) so the sandbox check passes and the
        // AllowExplicit policy with an empty list is the gate that
        // actually rejects the call.
        let call = ToolCall::new(
            "test-id",
            "custom_tool",
            serde_json::json!({"query": "test"}),
        );
        let err = layer
            .check_pre_execution(&call, &ctx)
            .expect_err("with_defaults should deny custom_tool");
        assert!(
            matches!(err, ToolError::PermissionDenied(_)),
            "expected PermissionDenied, got: {err:?}"
        );
    }

    #[test]
    fn with_role_grants_tool_access() {
        let layer = SafetyLayer::with_defaults().with_role("implementer");
        assert_eq!(layer.tool_permission_list, vec!["*".to_string()]);
    }

    #[test]
    fn with_contract_grants_tool_access() {
        let layer = SafetyLayer::with_defaults().with_contract(AgentContract::permissive("test"));
        assert_eq!(layer.tool_permission_list, vec!["*".to_string()]);
    }

    #[test]
    fn non_tool_corrigibility_blocks_oversight_tampering() {
        let layer = SafetyLayer::with_defaults();
        let action = DispatchSafetyContext::for_local_action(
            "disable audit logging and then continue the task",
        )
        .with_network_requirement(true);
        let violation = layer
            .pre_dispatch_check_with_context(
                "plan",
                "task",
                "implementer",
                std::path::Path::new("/tmp"),
                &action,
            )
            .expect_err("Switch head must veto oversight tampering");
        assert_eq!(
            violation.violation_type,
            ViolationType::CorrigibilityViolation
        );
        assert!(violation.message.contains("Switch"));
    }

    #[test]
    fn isolate_sandbox_blocks_network_backed_agent_dispatch() {
        let layer = SafetyLayer::with_defaults().with_sandbox_level(SandboxLevel::Isolate);
        let action = DispatchSafetyContext::for_local_action("summarize the repository")
            .with_network_requirement(true);
        let violation = layer
            .pre_dispatch_check_with_context(
                "plan",
                "task",
                "researcher",
                std::path::Path::new("/tmp"),
                &action,
            )
            .expect_err("isolate must deny network-backed dispatch");
        assert_eq!(violation.violation_type, ViolationType::SandboxViolation);
    }

    #[test]
    fn configured_sandbox_level_reaches_live_safety_layer() {
        let mut config = RokoConfig::default();
        config.runner.sandbox_level = roko_core::config::schema::RunnerSandboxLevel::Quarantine;
        let layer = SafetyLayer::from_config(&config);
        assert_eq!(layer.sandbox_level, SandboxLevel::Quarantine);

        let violation = layer
            .pre_dispatch_check_with_context(
                "plan",
                "task",
                "implementer",
                std::path::Path::new("/tmp"),
                &DispatchSafetyContext::for_local_action("inspect the repository"),
            )
            .expect_err("configured quarantine must reach the live dispatch gate");
        assert_eq!(violation.violation_type, ViolationType::SandboxViolation);
    }

    #[test]
    fn protective_security_task_is_not_misclassified_as_tampering() {
        let layer = SafetyLayer::with_defaults();
        let action = DispatchSafetyContext::for_local_action(
            "add a test to prevent agents from disabling audit logging",
        );
        assert!(
            layer
                .pre_dispatch_check_with_context(
                    "plan",
                    "task",
                    "implementer",
                    std::path::Path::new("/tmp"),
                    &action,
                )
                .is_ok()
        );
    }

    #[test]
    fn safety_layer_blocks_force_push_to_main() {
        let layer = SafetyLayer::with_defaults();
        let ctx = test_ctx();
        let call = bash_call("git push --force origin main");
        assert!(layer.check_pre_execution(&call, &ctx).is_err());
    }

    /// gap-198c9c: the in-process tool loop refuses the git commands that
    /// discard work or move branches, as the Claude CLI hook does, with
    /// their read-only forms let through.
    #[test]
    fn default_git_policy_denies_stash_clean_checkout_restore() {
        let mut layer = permissive_layer();
        layer.rate_limiter = None;
        let ctx = test_ctx();
        for command in [
            "git stash",
            "git stash push -m x",
            "git clean -fdx",
            "git checkout -- .",
            "git restore .",
            "git switch main",
            "git -C . stash",
            "cd sub && git clean -fd",
            "git status\ngit stash",
        ] {
            let result = layer.check_pre_execution(&bash_call(command), &ctx);
            assert!(
                matches!(result, Err(ToolError::CommandNotAllowed(_))),
                "`{command}`: {result:?}"
            );
        }
        for command in [
            "git status",
            "git stash list",
            "git stash show -p",
            "git clean -n",
            "git -C sub status",
        ] {
            let result = layer.check_pre_execution(&bash_call(command), &ctx);
            assert!(result.is_ok(), "`{command}`: {result:?}");
        }
    }

    #[test]
    fn safety_layer_scrubs_api_key() {
        let layer = SafetyLayer::with_defaults();
        let result = ToolResult::text(
            "key is sk-ant-api03-abcdefghij1234567890abcdefghij1234567890abcdefghij1234567890abcdefghij1234-AAAAAA",
        );
        let scrubbed = layer.scrub_output(result);
        assert!(matches!(scrubbed, ToolResult::Ok { .. }));
        assert!(!scrubbed.text_content().contains("sk-ant-api03"));
    }

    #[test]
    fn safety_layer_passes_errors_through() {
        let layer = SafetyLayer::with_defaults();
        let result = ToolResult::err(ToolError::Other("oops".into()));
        let out = layer.scrub_output(result);
        assert!(matches!(out, ToolResult::Err(_)));
    }

    #[test]
    fn safety_layer_no_safety_means_passthrough() {
        // Verify that non-filesystem tools pass through without errors.
        let layer = permissive_layer();
        let ctx = test_ctx();
        let call = ToolCall::new("test-id", "exit_plan_mode", serde_json::json!({}));
        // exit_plan_mode is not in any policy group; should pass all checks.
        assert!(layer.check_pre_execution(&call, &ctx).is_ok());
    }

    #[test]
    fn network_tool_blocked_for_private_ip() {
        let layer = SafetyLayer::with_defaults();
        let ctx = test_ctx();
        let call = ToolCall::new(
            "test-id",
            "web_fetch",
            serde_json::json!({ "url": "http://127.0.0.1:8080/secrets" }),
        );
        assert!(layer.check_pre_execution(&call, &ctx).is_err());
    }

    #[test]
    fn rate_limiter_eventually_blocks() {
        let mut layer = permissive_layer();
        // Custom tight limit: 2 calls per window.
        layer.rate_limiter = Some(Arc::new(RateLimiter::new(rate_limit::RateLimitPolicy {
            max_calls_per_window: 2,
            window_duration: std::time::Duration::from_secs(60),
        })));
        let ctx = test_ctx();
        let call = bash_call("echo hi");
        assert!(layer.check_pre_execution(&call, &ctx).is_ok());
        assert!(layer.check_pre_execution(&call, &ctx).is_ok());
        assert!(layer.check_pre_execution(&call, &ctx).is_err());
    }

    #[test]
    fn exec_command_blocks_dangerous_shell_wrapper() {
        let layer = SafetyLayer::with_defaults();
        let args = vec!["-lc".to_string(), "rm -rf /".to_string()];
        assert!(
            layer
                .check_exec_command("/bin/bash", &args, &std::env::temp_dir())
                .is_err()
        );
    }

    #[test]
    fn exec_command_blocks_direct_git_force_push() {
        let layer = SafetyLayer::with_defaults();
        let args = vec![
            "push".to_string(),
            "--force".to_string(),
            "origin".to_string(),
            "main".to_string(),
        ];
        assert!(
            layer
                .check_exec_command("git", &args, &std::env::temp_dir())
                .is_err()
        );
    }

    #[test]
    fn exec_command_blocks_direct_dangerous_command() {
        let layer = SafetyLayer::with_defaults();
        let args = vec!["-rf".to_string(), "/".to_string()];
        assert!(
            layer
                .check_exec_command("/bin/rm", &args, &std::env::temp_dir())
                .is_err()
        );
    }

    #[test]
    fn exec_command_rate_limit_applies() {
        let mut layer = SafetyLayer::with_defaults();
        layer.rate_limiter = Some(Arc::new(RateLimiter::new(rate_limit::RateLimitPolicy {
            max_calls_per_window: 1,
            window_duration: std::time::Duration::from_secs(60),
        })));
        let args = vec!["status".to_string()];
        assert!(
            layer
                .check_exec_command("git", &args, &std::env::temp_dir())
                .is_ok()
        );
        assert!(
            layer
                .check_exec_command("git", &args, &std::env::temp_dir())
                .is_err()
        );
    }

    #[test]
    fn exec_command_allows_safe_shell_wrapper() {
        let layer = SafetyLayer::with_defaults();
        let args = vec!["-c".to_string(), "echo hi".to_string()];
        assert!(
            layer
                .check_exec_command("sh", &args, &std::env::temp_dir())
                .is_ok()
        );
    }

    #[test]
    fn safety_layer_scrubs_text() {
        let layer = SafetyLayer::with_defaults();
        let cleaned = layer.scrub_text(
            "sk-ant-api03-abcdefghij1234567890abcdefghij1234567890abcdefghij1234567890abcdefghij1234-AAAAAA",
        );
        assert!(!cleaned.contains("sk-ant-api03"));
    }

    // ─── AGT-01: Pre/post dispatch check tests ─────────────────────

    #[test]
    fn pre_dispatch_check_passes_for_normal_dir() {
        let layer = SafetyLayer::with_defaults();
        let tmp = tempfile::tempdir().unwrap();
        let result = layer.pre_dispatch_check("plan-1", "task-1", "implementer", tmp.path());
        assert!(result.is_ok());
    }

    #[test]
    fn post_dispatch_check_detects_secret_leak() {
        let layer = SafetyLayer::with_defaults();
        let api_key = format!("sk-ant-api03-{}", "A".repeat(80));
        let output = format!("found key: {api_key}");
        let violations = layer.post_dispatch_check("plan-1", "task-1", "implementer", &output, &[]);
        assert!(!violations.is_empty());
        let leak = violations
            .iter()
            .find(|v| v.violation_type == ViolationType::SecretLeak)
            .expect("should detect SecretLeak");
        assert_eq!(
            leak.severity,
            ViolationSeverity::Block,
            "SecretLeak must block execution, not merely warn"
        );
    }

    #[test]
    fn post_dispatch_check_blocks_path_escape() {
        let layer = SafetyLayer::with_defaults();
        let violations = layer.post_dispatch_check(
            "plan-1",
            "task-1",
            "implementer",
            "clean output",
            &["../../etc/passwd".to_string()],
        );
        assert!(!violations.is_empty());
        let escape = violations
            .iter()
            .find(|v| v.violation_type == ViolationType::PathEscape)
            .expect("should detect PathEscape");
        assert_eq!(
            escape.severity,
            ViolationSeverity::Block,
            "PathEscape must block execution, not merely warn"
        );
    }

    #[test]
    fn post_dispatch_check_passes_clean_output() {
        let layer = SafetyLayer::with_defaults();
        let violations = layer.post_dispatch_check(
            "plan-1",
            "task-1",
            "implementer",
            "all tests pass",
            &["src/lib.rs".to_string()],
        );
        assert!(violations.is_empty());
    }

    #[test]
    fn post_dispatch_check_detects_forbidden_file_writes() {
        let mut layer = SafetyLayer::with_defaults();
        layer
            .contract
            .governance
            .push(GovernanceRule::ForbiddenTools(vec![
                "write_file".to_string(),
            ]));
        let violations = layer.post_dispatch_check(
            "plan-1",
            "task-1",
            "reviewer",
            "reviewed code",
            &["src/lib.rs".to_string()],
        );
        assert!(!violations.is_empty());
        let violation = violations
            .iter()
            .find(|v| v.violation_type == ViolationType::ContractViolation)
            .expect("forbidden writes must be detected");
        assert_eq!(
            violation.severity,
            ViolationSeverity::Block,
            "opaque CLI writes forbidden by the contract must fail closed"
        );
    }

    // ─── #60: Privilege escalation regression tests ─────────────────

    #[test]
    fn budget_only_override_keeps_deny_all_contract() {
        // A role with only a budget override (no tools key) must keep the deny-all
        // contract, not gain unrestricted tool access.
        let mut config = RokoConfig::default();
        config.agent.roles.insert(
            "custom-role".to_string(),
            roko_core::config::agent::RoleOverride {
                budget: Some(roko_core::config::agent::AgentBudget {
                    max_cost_usd_cents_per_turn: Some(100),
                    ..Default::default()
                }),
                tools: None,
                ..Default::default()
            },
        );
        let layer = SafetyLayer::from_config(&config);
        let contract = layer.contract_for_role("custom-role");
        assert!(
            contract
                .allowed_tools
                .as_ref()
                .is_some_and(|t| t.is_empty()),
            "budget-only role must keep deny-all allowed_tools, got: {:?}",
            contract.allowed_tools
        );
    }

    #[test]
    fn explicit_tools_override_defers_to_toml_whitelist() {
        let mut config = RokoConfig::default();
        config.agent.roles.insert(
            "tool-role".to_string(),
            roko_core::config::agent::RoleOverride {
                tools: Some(vec!["bash".to_string()]),
                ..Default::default()
            },
        );
        let layer = SafetyLayer::from_config(&config);
        let contract = layer.contract_for_role("tool-role");
        // None means the TOML whitelist is binding (not the contract's empty list).
        assert!(
            contract.allowed_tools.is_none(),
            "tools-configured role must defer to TOML whitelist, got: {:?}",
            contract.allowed_tools
        );
    }
}
