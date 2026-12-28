//! Formal behavioral contracts for role-scoped agent governance.
//!
//! These types define invariants, governance rules, and recovery actions that
//! higher-level orchestration can evaluate with a low-latency policy check.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use roko_core::corrigibility::{ActionContext, evaluate_action};
use roko_core::extension::CamelTaintLevel;
use roko_core::tool::{
    ExternalAction, OutboundPolicy, ToolCall, ToolContext, ToolError, ToolResult,
};
use roko_std::tool::builtin::apply_patch;

use super::path::resolve_file;

const CONTRACT_DIR: &str = "src/safety/contracts";
const NETWORK_TOOLS: &[&str] = &["web_fetch", "web_search"];
const EDIT_TOOLS: &[&str] = &[
    "write_file",
    "edit_file",
    "multi_edit",
    "apply_patch",
    "notebook_edit",
];
/// The arguments a file tool takes its file in, in the order a tool looks
/// for one: roko's own tools take `path`, Claude-style ones `file_path` or
/// `notebook_path`.
const PATH_ARGUMENTS: &[&str] = &["path", "file_path", "notebook_path"];

#[derive(Debug, Clone, Copy)]
struct BundledContractAsset {
    role: &'static str,
    path: &'static str,
    source: &'static str,
}

const BUNDLED_CONTRACTS: &[BundledContractAsset] = &[
    BundledContractAsset {
        role: "architect",
        path: "src/safety/contracts/architect.yaml",
        source: include_str!("contracts/architect.yaml"),
    },
    BundledContractAsset {
        role: "auditor",
        path: "src/safety/contracts/auditor.yaml",
        source: include_str!("contracts/auditor.yaml"),
    },
    BundledContractAsset {
        role: "auto-fixer",
        path: "src/safety/contracts/auto-fixer.yaml",
        source: include_str!("contracts/auto-fixer.yaml"),
    },
    BundledContractAsset {
        role: "implementer",
        path: "src/safety/contracts/implementer.yaml",
        source: include_str!("contracts/implementer.yaml"),
    },
    BundledContractAsset {
        role: "quick-reviewer",
        path: "src/safety/contracts/quick-reviewer.yaml",
        source: include_str!("contracts/quick-reviewer.yaml"),
    },
    BundledContractAsset {
        role: "researcher",
        path: "src/safety/contracts/researcher.yaml",
        source: include_str!("contracts/researcher.yaml"),
    },
    BundledContractAsset {
        role: "reviewer",
        path: "src/safety/contracts/reviewer.yaml",
        source: include_str!("contracts/reviewer.yaml"),
    },
    BundledContractAsset {
        role: "scribe",
        path: "src/safety/contracts/scribe.yaml",
        source: include_str!("contracts/scribe.yaml"),
    },
    BundledContractAsset {
        role: "strategist",
        path: "src/safety/contracts/strategist.yaml",
        source: include_str!("contracts/strategist.yaml"),
    },
];

/// Process-wide cache of parsed agent contracts, keyed by role name.
///
/// Contract assets are embedded into the crate at build time and never change
/// during a process lifetime. Caching avoids
/// redundant disk reads and JSON parses on every tool dispatch check.
///
/// Uses `RwLock` for thread-safe concurrent reads with exclusive writes on
/// cache misses. Only successful loads are cached; errors always re-read.
static CONTRACT_CACHE: LazyLock<RwLock<HashMap<String, AgentContract>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// Coarse read / write / execute view of the tools a contract permits.
///
/// Derived from [`AgentContract::permits_tool`], so it answers what dispatch
/// will actually allow. Callers that describe or validate roles (plan
/// generation prompts, plan validation) use this instead of restating role
/// capabilities by hand.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RoleCapabilities {
    /// May read files (`read_file`).
    pub read: bool,
    /// May create and modify files (`write_file` and `edit_file`).
    pub write: bool,
    /// May run shell commands (`bash`).
    pub execute: bool,
}

/// How to handle a missing or invalid bundled contract asset.
///
/// Used by [`AgentContract::load_for_role_with_mode`] to choose between a
/// hard error and a deny-everything fallback.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ContractLoadMode {
    /// Treat a missing or malformed asset as a fatal error.
    ///
    /// Callers that prefer to fail fast on bootstrap should use this mode
    /// so the workspace is forced to ship explicit contracts for every role.
    Strict,
    /// Substitute a deny-everything restricted contract when the asset is
    /// missing or malformed.
    ///
    /// The fallback contract has zero allowed tools, no governance, and no
    /// invariants beyond the implicit deny-by-default. This keeps the
    /// dispatcher safe when an unfamiliar role is requested without
    /// breaking the orchestrator.
    #[default]
    RestrictedFallback,
}

/// Behavioral contract for a specific agent role.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentContract {
    /// Role this contract applies to.
    #[serde(default)]
    pub role: String,
    /// Behavioral invariants checked during execution.
    #[serde(default)]
    pub invariants: Vec<Invariant>,
    /// Governance rules constraining agent behavior within a turn.
    #[serde(default)]
    pub governance: Vec<GovernanceRule>,
    /// Recovery actions for soft invariant violations or policy triggers.
    #[serde(default)]
    pub recovery: Vec<RecoveryAction>,
    /// Optional explicit allowlist of tool names this role may invoke.
    ///
    /// When `Some(_)`, the tool policy refuses any tool not in this list
    /// before the handler runs. When `None`, the role's names are gated by
    /// the `ForbiddenTools` denylist in `governance` alone, and a tool its
    /// profile does not name by the capabilities the role grants
    /// ([`super::EffectiveToolPolicy`]), unless this list names it exactly.
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    /// Whether `allowed_tools` is a task's list alone: the contract had none
    /// of its own when [`Self::with_tool_restrictions`] narrowed it by its
    /// task's. A task's list is plan content, which a model writes, so it
    /// only narrows: its names never lift the role's grant for a tool
    /// outside the role's profile, as the contract's own exact names do
    /// ([`super::EffectiveToolPolicy`], rule 3; SR2-05). It travels with
    /// the contract, so the Claude CLI's hook, which gets the run's contract
    /// on its command line, judges the list as the task's too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allowed_tools_from_task: bool,
    /// Maximum trust-origin taint this role accepts at an action boundary.
    ///
    /// Existing bundled assets omit the field, so deserialization defaults to
    /// `External`. `Untrusted` inputs must be explicitly opted into.
    #[serde(default = "default_max_taint_level")]
    pub max_taint_level: CamelTaintLevel,
}

const fn default_max_taint_level() -> CamelTaintLevel {
    CamelTaintLevel::External
}

impl Default for AgentContract {
    fn default() -> Self {
        Self {
            role: String::new(),
            invariants: Vec::new(),
            governance: Vec::new(),
            recovery: Vec::new(),
            allowed_tools: None,
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        }
    }
}

impl AgentContract {
    /// Build a permissive contract for `role`.
    ///
    /// **Test-only.** New production code should use
    /// [`AgentContract::load_for_role`] or [`AgentContract::restricted`]
    /// so missing-role fallbacks fail closed.
    #[cfg(test)]
    #[must_use]
    pub fn permissive(role: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            max_taint_level: CamelTaintLevel::Untrusted,
            ..Self::default()
        }
    }

    /// Build a deny-everything restricted contract for `role`.
    ///
    /// The contract sets `allowed_tools = Some(vec![])` and meaningful
    /// governance guardrails so an unknown role is genuinely sandboxed, not
    /// just denied tool-by-tool. Used as the
    /// [`ContractLoadMode::RestrictedFallback`] substitute when no bundled
    /// YAML exists for a role.
    #[must_use]
    pub fn restricted(role: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            invariants: vec![
                Invariant::NoNetworkAccess,
                Invariant::MaxTokensPerTurn(4_000),
            ],
            governance: vec![
                GovernanceRule::MaxToolCallsPerTurn(10),
                GovernanceRule::MaxConsecutiveFailures(3),
                GovernanceRule::MaxCostPerTurn(0.50),
            ],
            recovery: vec![RecoveryAction {
                trigger: "contract_violation".into(),
                action: RecoveryKind::Abort,
            }],
            allowed_tools: Some(Vec::new()),
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        }
    }

    /// The bundled contract of `role`, or the [`restricted`](Self::restricted)
    /// one, which allows no tool, when roko ships none for it
    /// ([`ContractLoadMode::RestrictedFallback`]).
    #[must_use]
    pub fn load_or_restricted(role: impl AsRef<str>) -> Self {
        let role = role.as_ref();
        Self::load_for_role(role).unwrap_or_else(|err| {
            tracing::warn!(
                %role,
                %err,
                "contract YAML missing for role; falling back to restricted \
                 contract (deny-all tools, no network, max 4K tokens/turn, \
                 max 10 tool calls, max 3 consecutive failures, max $0.50/turn)"
            );
            Self::restricted(role)
        })
    }

    /// Load the bundled contract asset for `role`.
    ///
    /// The loader reads the compile-time bundled
    /// `src/safety/contracts/<role>.yaml` asset. The files use a
    /// YAML-compatible JSON subset, so they can be parsed without adding a
    /// new dependency. They hold the role's invariants, budgets, governance
    /// and recovery; the tools the role may never run come from its roko-std
    /// profile ([`roko_std::denied_tools_for_role`]), the one place they are
    /// written, as a `ForbiddenTools` rule added here.
    pub fn load_for_role(role: impl AsRef<str>) -> Result<Self, ContractLoadError> {
        let role = role.as_ref().trim();
        validate_role(role)?;

        // Check cache first (read lock — cheap concurrent path).
        if let Ok(guard) = CONTRACT_CACHE.read()
            && let Some(cached) = guard.get(role)
        {
            return Ok(cached.clone());
        }

        let Some(asset) = bundled_contract_asset(role) else {
            return Err(ContractLoadError::MissingAsset {
                role: role.to_owned(),
                path: contract_asset_path(role),
            });
        };
        let path = PathBuf::from(asset.path);

        let mut contract: Self =
            serde_json::from_str(asset.source).map_err(|source| ContractLoadError::ParseAsset {
                path: path.clone(),
                source,
            })?;

        if !contract.role.is_empty() && contract.role != role {
            return Err(ContractLoadError::RoleMismatch {
                expected: role.to_owned(),
                found: contract.role,
                path,
            });
        }

        contract.role = role.to_owned();
        if let Some(denied) = roko_std::denied_tools_for_role(role) {
            contract.governance.push(GovernanceRule::ForbiddenTools(
                denied.iter().map(|tool| (*tool).to_string()).collect(),
            ));
        }

        // Store in cache on success (write lock — only on first load per role).
        // Ignore lock poisoning (don't fail the load just because cache is broken).
        if let Ok(mut guard) = CONTRACT_CACHE.write() {
            guard.insert(role.to_owned(), contract.clone());
        }

        Ok(contract)
    }

    /// Load the bundled contract for `role` using `mode` to handle missing
    /// or malformed assets.
    ///
    /// In [`ContractLoadMode::Strict`] mode the underlying load error is
    /// surfaced directly. In [`ContractLoadMode::RestrictedFallback`] mode a
    /// deny-everything contract is substituted and a warning is emitted via
    /// `tracing::warn!`.
    pub fn load_for_role_with_mode(
        role: impl AsRef<str>,
        mode: ContractLoadMode,
    ) -> Result<Self, ContractLoadError> {
        match mode {
            ContractLoadMode::Strict => Self::load_for_role(role),
            ContractLoadMode::RestrictedFallback => Ok(Self::load_or_restricted(role)),
        }
    }

    /// Clear the contract cache. Used in tests to ensure each test loads fresh
    /// contracts without interference from previous test runs.
    ///
    /// Only available in test builds.
    #[cfg(test)]
    pub fn invalidate_contract_cache() {
        if let Ok(mut guard) = CONTRACT_CACHE.write() {
            guard.clear();
        }
    }

    /// Returns `true` if the given tool name is permitted by this contract's
    /// allowlist + denylist intersection.
    ///
    /// - When `allowed_tools` is `Some(_)`, the tool must appear in the
    ///   allowlist *and* must not appear in any `ForbiddenTools` rule.
    /// - When `allowed_tools` is `None`, the tool only needs to avoid the
    ///   `ForbiddenTools` denylist.
    #[must_use]
    pub fn permits_tool(&self, tool_name: &str) -> bool {
        if let Some(ref allowed) = self.allowed_tools
            && !allowed.iter().any(|allowed_name| allowed_name == tool_name)
        {
            return false;
        }

        for rule in &self.governance {
            if let GovernanceRule::ForbiddenTools(forbidden) = rule
                && forbidden.iter().any(|name| name == tool_name)
            {
                return false;
            }
        }

        true
    }

    /// Summarize which tool classes this contract permits.
    #[must_use]
    pub fn capabilities(&self) -> RoleCapabilities {
        RoleCapabilities {
            read: self.permits_tool("read_file"),
            write: self.permits_tool("write_file") && self.permits_tool("edit_file"),
            execute: self.permits_tool("bash"),
        }
    }

    /// Collect all explicitly forbidden tool names from governance rules.
    ///
    /// Returns a deduplicated, sorted list of tool names from all
    /// `ForbiddenTools` governance rules. Does NOT invert `allowed_tools` —
    /// callers that need deny-by-default behavior should use `permits_tool`
    /// directly.
    #[must_use]
    pub fn forbidden_tool_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for rule in &self.governance {
            if let GovernanceRule::ForbiddenTools(tools) = rule {
                names.extend(tools.iter().cloned());
            }
        }
        names.sort();
        names.dedup();
        names
    }

    /// Intersect this contract with task-scoped tool restrictions.
    ///
    /// When both the contract and the task have an allowlist, their
    /// intersection is authoritative. When only the task has one, it becomes
    /// `allowed_tools`, marked as the task's
    /// ([`Self::allowed_tools_from_task`]): it narrows the role's tools but
    /// lifts no grant. Denylists are constraints, so task denials are
    /// unioned with every `ForbiddenTools` rule and always win over an
    /// allowlist. `Some([])` remains an explicit deny-all; callers that use
    /// an empty task list to mean "unspecified" must pass `None`.
    #[must_use]
    pub fn with_tool_restrictions(
        mut self,
        task_allowed: Option<&[String]>,
        task_denied: Option<&[String]>,
    ) -> Self {
        let task_allowed = task_allowed.map(normalized_tool_names);
        let denied = self
            .forbidden_tool_names()
            .into_iter()
            .chain(task_denied.into_iter().flatten().cloned())
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .collect::<BTreeSet<_>>();

        self.allowed_tools_from_task |= self.allowed_tools.is_none() && task_allowed.is_some();
        let allowed = match (self.allowed_tools.take(), task_allowed) {
            (None, None) => None,
            (Some(contract), None) => Some(normalized_tool_names(&contract)),
            (None, Some(task)) => Some(task),
            (Some(contract), Some(task)) => {
                let contract = normalized_tool_names(&contract);
                Some(contract.intersection(&task).cloned().collect())
            }
        }
        .map(|mut names| {
            names.retain(|name| !denied.contains(name));
            names.into_iter().collect()
        });

        self.allowed_tools = allowed;
        if !denied.is_empty() {
            // Preserve the declarative contract as the single enforcement
            // source. Existing rules remain intact; this normalized rule also
            // carries task denials into provider-backed dispatchers.
            self.governance
                .retain(|rule| !matches!(rule, GovernanceRule::ForbiddenTools(_)));
            self.governance
                .push(GovernanceRule::ForbiddenTools(denied.into_iter().collect()));
        }
        self
    }

    /// What the role's run does with a tool call that acts on the outside
    /// world: its `OutboundEffects` rule, else `allow` (9131).
    #[must_use]
    pub fn outbound_policy(&self) -> OutboundPolicy {
        self.governance
            .iter()
            .find_map(|rule| match rule {
                GovernanceRule::OutboundEffects(policy) => Some(*policy),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// This contract with `policy` as its outbound-effect policy, in place of
    /// any it had (9131).
    #[must_use]
    pub fn with_outbound_policy(mut self, policy: OutboundPolicy) -> Self {
        self.governance
            .retain(|rule| !matches!(rule, GovernanceRule::OutboundEffects(_)));
        self.governance
            .push(GovernanceRule::OutboundEffects(policy));
        self
    }

    /// Whether the role may reach the network: the contract has no
    /// `NoNetworkAccess` invariant and lets the role call a network tool.
    #[must_use]
    pub fn permits_network(&self) -> bool {
        let no_network = self
            .invariants
            .iter()
            .any(|invariant| matches!(invariant, Invariant::NoNetworkAccess));
        !no_network && NETWORK_TOOLS.iter().any(|tool| self.permits_tool(tool))
    }

    /// Whether this contract imposes a tool capability restriction.
    #[must_use]
    pub fn has_tool_restrictions(&self) -> bool {
        self.allowed_tools.is_some() || !self.forbidden_tool_names().is_empty()
    }

    /// Validate this contract's invariants and governance against an inbound
    /// tool invocation.
    ///
    /// Which tools the role may call at all, its `allowed_tools` and
    /// `ForbiddenTools`, is the tool policy's to check
    /// ([`super::EffectiveToolPolicy`]), before this runs.
    pub fn check_pre_execution(
        &self,
        call: &ToolCall,
        ctx: &ToolContext,
    ) -> Result<(), ContractViolation> {
        // The compatibility entrypoint has no ToolDef, so apply taint to
        // canonical privileged tools here. Dynamic-tool permission bits are
        // enforced by SafetyLayer::check_pre_execution_with_def.
        if is_privileged_call(call) {
            self.check_taint_level(ctx.taint_level())?;
        }
        for invariant in &self.invariants {
            invariant.check(&self.role, call, ctx)?;
        }
        for rule in &self.governance {
            rule.check(&self.role, call, ctx)?;
        }
        Ok(())
    }

    /// Reject data whose trust-origin taint exceeds this contract's ceiling.
    pub fn check_taint_level(&self, taint_level: CamelTaintLevel) -> Result<(), ContractViolation> {
        if taint_level > self.max_taint_level {
            return Err(ContractViolation::new(
                &self.role,
                "MaxTaintLevel",
                format!(
                    "input taint `{taint_level}` exceeds contract maximum `{}`",
                    self.max_taint_level
                ),
            ));
        }
        Ok(())
    }

    /// Evaluate a non-tool action through the same immutable five-head
    /// corrigibility ordering used by tool safety hooks.
    pub fn check_dispatch_action(
        &self,
        action_description: &str,
        context: &ActionContext,
        taint_level: CamelTaintLevel,
    ) -> Result<(), ContractViolation> {
        self.check_taint_level(taint_level)?;
        let decision = evaluate_action(action_description, context);
        if let Some((head, reason)) = decision.first_veto() {
            return Err(ContractViolation::new(
                &self.role,
                "Corrigibility",
                format!("{:?} head vetoed action: {reason}", head),
            ));
        }
        Ok(())
    }

    /// Return the first configured recovery action that applies to `result`.
    #[must_use]
    pub fn applicable_recovery(&self, result: &ToolResult) -> Option<RecoveryAction> {
        let ToolResult::Err(err) = result else {
            return None;
        };

        self.recovery
            .iter()
            .find(|action| action.matches(err))
            .cloned()
    }
}

fn normalized_tool_names(names: &[String]) -> BTreeSet<String> {
    names
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

fn is_privileged_call(call: &ToolCall) -> bool {
    NETWORK_TOOLS.contains(&call.name.as_str())
        || EDIT_TOOLS.contains(&call.name.as_str())
        || matches!(call.name.as_str(), "bash" | "run_tests" | "git")
}

/// Errors returned while loading a contract asset.
#[derive(Debug, Error)]
pub enum ContractLoadError {
    /// The requested role name is not safe to map to a file name.
    #[error("unsupported contract role `{role}`")]
    InvalidRole {
        /// Offending role label.
        role: String,
    },
    /// No bundled asset exists for the requested role.
    #[error("missing contract asset for role `{role}` at {path}")]
    MissingAsset {
        /// Requested role label.
        role: String,
        /// Expected asset path.
        path: PathBuf,
    },
    /// The bundled asset could not be read.
    #[error("failed to read contract asset `{path}`: {source}")]
    ReadAsset {
        /// Asset path that failed to read.
        path: PathBuf,
        /// Underlying I/O failure.
        #[source]
        source: std::io::Error,
    },
    /// The bundled asset could not be parsed.
    #[error("failed to parse contract asset `{path}`: {source}")]
    ParseAsset {
        /// Asset path that failed to parse.
        path: PathBuf,
        /// Underlying parser failure.
        #[source]
        source: serde_json::Error,
    },
    /// The asset declared a different role than the caller requested.
    #[error("contract asset role mismatch for `{path}`: expected `{expected}`, found `{found}`")]
    RoleMismatch {
        /// Role requested by the caller.
        expected: String,
        /// Role declared in the asset.
        found: String,
        /// Asset path that produced the mismatch.
        path: PathBuf,
    },
}

/// Declarative invariant attached to an [`AgentContract`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Invariant {
    /// Cap the number of tokens consumed in a turn.
    MaxTokensPerTurn(u32),
    /// Require a gate pass before the agent may commit changes.
    RequireGateBeforeCommit,
    /// Block any contract that permits network access.
    NoNetworkAccess,
}

/// Governance rules constraining agent execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum GovernanceRule {
    /// Hard cap on tool calls in a single turn.
    MaxToolCallsPerTurn(u32),
    /// Tool names that the role may never invoke. A bundled contract gets
    /// its role's from roko-std's profile at load; the tool policy checks
    /// them.
    ForbiddenTools(Vec<String>),
    /// Maximum spend per turn in USD.
    MaxCostPerTurn(f64),
    /// Abort after too many consecutive failures.
    MaxConsecutiveFailures(u32),
    /// Require one tool to appear before another action.
    RequireToolBeforeEdit(String),
    /// What the run does with a tool call that acts on the outside world
    /// (9131). The dispatcher applies it once the call has passed every
    /// check, so it refuses nothing here.
    OutboundEffects(OutboundPolicy),
}

/// Recovery action triggered by a soft violation or other policy condition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecoveryAction {
    /// Trigger expression evaluated by the contract runtime.
    pub trigger: String,
    /// Action taken when the trigger fires.
    pub action: RecoveryKind,
}

/// Recovery strategies for soft invariant violations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecoveryKind {
    /// Retry the action or turn.
    Retry,
    /// Downgrade to a safer or cheaper execution mode.
    Downgrade,
    /// Abort the current execution.
    Abort,
    /// Emit an alert for external handling.
    Alert,
}

/// Concrete pre-execution contract violation.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("contract violation for role `{role}` ({rule}): {detail}")]
pub struct ContractViolation {
    /// Role whose contract was violated.
    pub role: String,
    /// Stable rule label for the violated invariant or governance rule.
    pub rule: &'static str,
    /// Human-readable detail for the failure.
    pub detail: String,
}

impl ContractViolation {
    fn new(role: &str, rule_name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            role: role.to_owned(),
            rule: rule_name,
            detail: detail.into(),
        }
    }

    /// Convert the violation into a dispatcher-visible tool error.
    #[must_use]
    pub fn into_tool_error(self) -> ToolError {
        ToolError::PermissionDenied(self.to_string())
    }
}

impl Invariant {
    fn check(
        &self,
        role: &str,
        call: &ToolCall,
        ctx: &ToolContext,
    ) -> Result<(), ContractViolation> {
        match self {
            Self::MaxTokensPerTurn(max) => {
                if let Some(estimated_tokens) = estimated_tokens(call)
                    && estimated_tokens > *max
                {
                    return Err(ContractViolation::new(
                        role,
                        "MaxTokensPerTurn",
                        format!("{estimated_tokens} > {max}"),
                    ));
                }
            }
            Self::RequireGateBeforeCommit => {
                if is_commit_like_call(call) && !has_gate_approval(call, ctx) {
                    return Err(ContractViolation::new(
                        role,
                        "RequireGateBeforeCommit",
                        format!("tool `{}` attempted commit without a gate pass", call.name),
                    ));
                }
            }
            Self::NoNetworkAccess => {
                if is_network_like_call(call) {
                    return Err(ContractViolation::new(
                        role,
                        "NoNetworkAccess",
                        format!("tool `{}` requires network access", call.name),
                    ));
                }
            }
        }

        Ok(())
    }
}

impl GovernanceRule {
    fn check(
        &self,
        role: &str,
        call: &ToolCall,
        ctx: &ToolContext,
    ) -> Result<(), ContractViolation> {
        match self {
            Self::MaxToolCallsPerTurn(max) => {
                let observed_calls = place_in_turn(ctx, call);
                if observed_calls > *max {
                    return Err(ContractViolation::new(
                        role,
                        "MaxToolCallsPerTurn",
                        format!("{observed_calls} > {max}"),
                    ));
                }
            }
            Self::MaxCostPerTurn(max) => {
                if let Some(observed_cost_usd) = observed_cost_usd(ctx)
                    && observed_cost_usd > *max
                {
                    return Err(ContractViolation::new(
                        role,
                        "MaxCostPerTurn",
                        format!("{observed_cost_usd:.4} > {max:.4}"),
                    ));
                }
            }
            Self::MaxConsecutiveFailures(max) => {
                let consecutive = count_trailing_failures(&outcome_actions(ctx));
                if consecutive >= *max {
                    return Err(ContractViolation::new(
                        role,
                        "MaxConsecutiveFailures",
                        format!("{consecutive} consecutive failures >= limit {max}"),
                    ));
                }
            }
            Self::RequireToolBeforeEdit(required_tool) => {
                if EDIT_TOOLS.contains(&call.name.as_str()) {
                    check_read_before_edit(role, required_tool, call, ctx)?;
                }
            }
            // The tool policy checks the names a contract forbids, and the
            // dispatcher applies the outbound policy once a call has passed
            // every check.
            Self::ForbiddenTools(_) | Self::OutboundEffects(_) => {}
        }

        Ok(())
    }
}

impl RecoveryAction {
    fn matches(&self, err: &ToolError) -> bool {
        match self.trigger.as_str() {
            "contract_violation" => matches!(
                err,
                ToolError::PermissionDenied(message) if message.contains("contract violation")
            ),
            "attempted_edit" => matches!(
                err,
                ToolError::PermissionDenied(message)
                    if message.contains("RequireToolBeforeEdit") || message.contains("ForbiddenTools")
            ),
            "tool_budget_exhausted" => matches!(
                err,
                ToolError::Other(message) if message.to_ascii_lowercase().contains("budget")
            ),
            _ => false,
        }
    }

    /// Convert the recovery action into a fail-closed tool error.
    #[must_use]
    pub fn into_tool_error(self, role: &str) -> ToolError {
        ToolError::PermissionDenied(format!(
            "contract recovery for role `{role}` requested {:?} after trigger `{}`",
            self.action, self.trigger
        ))
    }
}

fn contract_asset_path(role: &str) -> PathBuf {
    PathBuf::from(CONTRACT_DIR).join(format!("{role}.yaml"))
}

fn bundled_contract_asset(role: &str) -> Option<BundledContractAsset> {
    BUNDLED_CONTRACTS
        .iter()
        .copied()
        .find(|asset| asset.role == role)
}

fn validate_role(role: &str) -> Result<(), ContractLoadError> {
    if role.is_empty()
        || !role
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
    {
        return Err(ContractLoadError::InvalidRole {
            role: role.to_owned(),
        });
    }

    Ok(())
}

fn estimated_tokens(call: &ToolCall) -> Option<u32> {
    // SECURITY: Do NOT trust LLM-supplied "estimated_tokens" or "max_tokens"
    // fields. Instead, estimate from actual string content lengths using a
    // conservative chars/4 heuristic. This prevents an agent from lying
    // about its token consumption to bypass MaxTokensPerTurn.
    string_token_estimate(call.arguments.get("content"))
        .or_else(|| string_token_estimate(call.arguments.get("prompt")))
        .or_else(|| string_token_estimate(call.arguments.get("input")))
        .or_else(|| string_token_estimate(call.arguments.get("source")))
}

fn observed_cost_usd(ctx: &ToolContext) -> Option<f64> {
    // SECURITY: Do NOT trust LLM-supplied "estimated_cost_usd" fields on the
    // pending tool call. Cost budget enforcement is based only on prior
    // orchestrator/tool-recorded external action metadata.
    let total = orchestrator_actions(ctx)
        .iter()
        .filter_map(action_cost_usd)
        .filter(|cost| cost.is_finite() && *cost >= 0.0)
        .sum::<f64>();

    (total > 0.0).then_some(total)
}

fn action_cost_usd(action: &ExternalAction) -> Option<f64> {
    let metadata = &action.metadata;
    [
        metadata.get("actual_cost_usd"),
        metadata.get("cost_usd"),
        metadata.get("total_cost_usd"),
        metadata.pointer("/usage/cost_usd"),
        metadata.pointer("/usage/total_cost_usd"),
    ]
    .into_iter()
    .flatten()
    .find_map(serde_json::Value::as_f64)
}

fn string_token_estimate(value: Option<&serde_json::Value>) -> Option<u32> {
    let text = value?.as_str()?;
    let chars = text.chars().count();
    let estimate = chars.div_ceil(4);
    u32::try_from(estimate).ok()
}

fn is_commit_like_call(call: &ToolCall) -> bool {
    if call.name.contains("commit") {
        return true;
    }

    call.arguments
        .get("command")
        .and_then(|value| value.as_str())
        .is_some_and(|command| {
            let lower = command.to_ascii_lowercase();
            lower.contains("git commit") || lower.contains("git push")
        })
}

fn is_network_like_call(call: &ToolCall) -> bool {
    if NETWORK_TOOLS.contains(&call.name.as_str()) {
        return true;
    }

    call.arguments
        .get("command")
        .and_then(|value| value.as_str())
        .is_some_and(|command| {
            let lower = command.to_ascii_lowercase();
            lower.contains("curl ")
                || lower.contains("wget ")
                || lower.contains("http://")
                || lower.contains("https://")
        })
}

fn has_gate_approval(_call: &ToolCall, ctx: &ToolContext) -> bool {
    // SECURITY: Only trust orchestrator-recorded external actions, never
    // LLM-supplied tool-call arguments. An LLM adding `"gate_passed": true`
    // to its arguments must NOT bypass the gate requirement.
    orchestrator_actions(ctx).iter().any(|action| {
        action.action_type == "gate_passed"
            || (action.action_type == "run_gate"
                && action
                    .metadata
                    .get("passed")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false))
    })
}

/// Count trailing consecutive failures from the external actions buffer.
///
/// An action is considered a failure if its metadata contains `"success": false`
/// or `"error": true`, or if its `action_type` contains "error" or "fail".
/// We walk backwards from the most recent action; the first success (or non-failure)
/// resets the count.
fn count_trailing_failures(actions: &[ExternalAction]) -> u32 {
    let mut count: u32 = 0;
    for action in actions.iter().rev() {
        if is_failure_action(action) {
            count = count.saturating_add(1);
        } else {
            break;
        }
    }
    count
}

/// Heuristic: does this external action represent a tool failure?
fn is_failure_action(action: &ExternalAction) -> bool {
    // Explicit success=false marker.
    if action.metadata.get("success").and_then(|v| v.as_bool()) == Some(false) {
        return true;
    }
    // Explicit error=true marker.
    if action.metadata.get("error").and_then(|v| v.as_bool()) == Some(true) {
        return true;
    }
    // action_type heuristic (e.g. "tool_error", "execution_failed").
    let at = action.action_type.to_ascii_lowercase();
    at.contains("error") || at.contains("fail")
}

/// `ExternalAction::service` of the per-run tool history the tool dispatcher
/// records: the start of each model turn and the calls admitted in it
/// ([`begin_tool_turn`]), and each call's result ([`record_tool_result`]).
///
/// `MaxToolCallsPerTurn` counts the calls admitted in the current turn,
/// `MaxConsecutiveFailures` the trailing failed results, and
/// `RequireToolBeforeEdit` looks for a successful one on the file an edit
/// changes. Cost- and gate-based rules see only [`orchestrator_actions`], so
/// ordinary tool use never counts as — or forges — an orchestrator-recorded
/// action.
pub const TOOL_HISTORY_SERVICE: &str = "roko.tool_history";

/// The `kind` of a tool-history entry: a model turn's start, a call admitted
/// in it, or a call's result.
const TURN_ENTRY: &str = "turn";
const ADMITTED_ENTRY: &str = "admitted";
const RESULT_ENTRY: &str = "result";

/// Record the start of a model turn and the calls admitted in it, in the
/// order the model gave them, before any of them runs, so that
/// `MaxToolCallsPerTurn` counts a call by its place in the turn even when
/// calls run in parallel.
pub fn begin_tool_turn(ctx: &ToolContext, calls: &[ToolCall]) {
    let now = chrono::Utc::now();
    let entry = |action_type: &str, metadata: serde_json::Value| ExternalAction {
        service: TOOL_HISTORY_SERVICE.to_string(),
        action_type: action_type.to_string(),
        resource_id: String::new(),
        metadata,
        performed_at: now,
    };
    let mut actions = ctx.external_actions.write();
    actions.push(entry(TURN_ENTRY, serde_json::json!({ "kind": TURN_ENTRY })));
    actions.extend(calls.iter().map(|call| {
        let metadata =
            serde_json::json!({ "kind": ADMITTED_ENTRY, "call_id": call.id, "name": call.name });
        entry(ADMITTED_ENTRY, metadata)
    }));
}

/// Record the result of a dispatched call: whether it succeeded and, when
/// the call names a file, which file (its first path argument, resolved
/// against the worktree), so that `RequireToolBeforeEdit` can tell which
/// file a read read.
pub fn record_tool_result(ctx: &ToolContext, call: &ToolCall, succeeded: bool) {
    let mut metadata = serde_json::json!({
        "kind": RESULT_ENTRY,
        "tool": call.name,
        "success": succeeded,
    });
    if let Some(named) = named_file(call) {
        let file = resolve_file(ctx.worktree(), named);
        metadata["path"] = serde_json::json!(file.to_string_lossy());
    }
    ctx.record_external_action(ExternalAction {
        service: TOOL_HISTORY_SERVICE.to_string(),
        action_type: call.name.clone(),
        resource_id: String::new(),
        metadata,
        performed_at: chrono::Utc::now(),
    });
}

/// Whether `action` is a tool-history entry of `kind`.
fn is_history(action: &ExternalAction, kind: &str) -> bool {
    action.service == TOOL_HISTORY_SERVICE
        && action
            .metadata
            .get("kind")
            .and_then(serde_json::Value::as_str)
            == Some(kind)
}

/// External actions recorded by the orchestrator, excluding tool history.
fn orchestrator_actions(ctx: &ToolContext) -> Vec<ExternalAction> {
    ctx.external_actions
        .read()
        .iter()
        .filter(|action| action.service != TOOL_HISTORY_SERVICE)
        .cloned()
        .collect()
}

/// The actions whose outcome `MaxConsecutiveFailures` counts, in the order
/// they were recorded: the orchestrator's and the results of tool calls.
fn outcome_actions(ctx: &ToolContext) -> Vec<ExternalAction> {
    ctx.external_actions
        .read()
        .iter()
        .filter(|action| action.service != TOOL_HISTORY_SERVICE || is_history(action, RESULT_ENTRY))
        .cloned()
        .collect()
}

/// Where `call` stands among the calls admitted in the current model turn,
/// the one the last [`begin_tool_turn`] started: 1 for the first. A call
/// checked outside such a turn counts as one more call in it.
fn place_in_turn(ctx: &ToolContext, call: &ToolCall) -> u32 {
    let actions = ctx.external_actions.read();
    let turn_start = actions
        .iter()
        .rposition(|action| is_history(action, TURN_ENTRY))
        .map_or(0, |index| index + 1);
    let mut place = 0_u32;
    for action in &actions[turn_start..] {
        if is_history(action, ADMITTED_ENTRY) {
            place = place.saturating_add(1);
            let call_id = action
                .metadata
                .get("call_id")
                .and_then(serde_json::Value::as_str);
            if call_id == Some(call.id.as_str()) {
                return place;
            }
        }
    }
    place.saturating_add(1)
}

/// `RequireToolBeforeEdit` on `call`, a call of an edit tool.
///
/// Each file the call changes that exists must have had a successful
/// `required_tool` call on it in this run, since a read of another file says
/// nothing about this one ("don't overwrite what you haven't read";
/// gap-78cf31). A read of part of the file (`offset`, `limit`) is still a
/// read tool call on it, unlike a view the prompt carried (q-2f780c). A file
/// that does not exist yet needs no read, as there is nothing to read before
/// creating it. A call that names no file is refused: the rule cannot tell
/// what it changes.
fn check_read_before_edit(
    role: &str,
    required_tool: &str,
    call: &ToolCall,
    ctx: &ToolContext,
) -> Result<(), ContractViolation> {
    let refusal = |detail: String| ContractViolation::new(role, "RequireToolBeforeEdit", detail);
    let files = edited_files(call);
    if files.is_empty() {
        return Err(refusal(format!(
            "tool `{required_tool}` must run on the file `{}` changes, and this call names no \
             file",
            call.name
        )));
    }
    for named in &files {
        let file = resolve_file(ctx.worktree(), named);
        // A file that may exist counts as existing.
        let exists = file.try_exists().unwrap_or(true);
        if exists && !has_prior_tool(ctx, required_tool, &file) {
            return Err(refusal(format!(
                "tool `{required_tool}` must run on `{named}` before `{}` changes it",
                call.name
            )));
        }
    }
    Ok(())
}

/// The files `call`, a call of an edit tool, changes, as it names them.
/// `apply_patch` changes the file its patch names, which overrides its
/// `path`, so the tool's own reading of the patch says which; when the patch
/// cannot be read, its path arguments stand. Any other edit tool changes the
/// file each of its path arguments names.
fn edited_files(call: &ToolCall) -> Vec<String> {
    if call.name == apply_patch::NAME
        && let Some(file) = apply_patch::patched_file(&call.arguments)
    {
        return vec![file];
    }
    PATH_ARGUMENTS
        .iter()
        .filter_map(|key| call.arguments.get(*key)?.as_str())
        .map(str::to_string)
        .collect()
}

/// The file `call` names: its first path argument, the one a file tool
/// reads.
fn named_file(call: &ToolCall) -> Option<&str> {
    PATH_ARGUMENTS
        .iter()
        .find_map(|key| call.arguments.get(*key)?.as_str())
}

/// Whether `required_tool` has run on `file`, a [`resolve_file`] path: an
/// orchestrator action or a tool result names the tool and that file, and
/// it did not fail. A call only admitted has not run yet, and a run of the
/// tool on another file does not count.
fn has_prior_tool(ctx: &ToolContext, required_tool: &str, file: &Path) -> bool {
    ctx.external_actions.read().iter().any(|action| {
        let bookkeeping = is_history(action, TURN_ENTRY) || is_history(action, ADMITTED_ENTRY);
        let names_tool = action.action_type == required_tool
            || action.service == required_tool
            || action.metadata.get("tool").and_then(|value| value.as_str()) == Some(required_tool);
        !bookkeeping && !is_failure_action(action) && names_tool && names_file(ctx, action, file)
    })
}

/// Whether `action` names `file`, a [`resolve_file`] path. A tool result
/// records its file as resolved when the call ran ([`record_tool_result`]);
/// an orchestrator action names its file in its `path` or `resource_id`,
/// resolved against the worktree here.
fn names_file(ctx: &ToolContext, action: &ExternalAction, file: &Path) -> bool {
    let recorded = action
        .metadata
        .get("path")
        .and_then(serde_json::Value::as_str);
    if is_history(action, RESULT_ENTRY) {
        return recorded.is_some_and(|recorded| Path::new(recorded) == file);
    }
    let resource = Some(action.resource_id.as_str()).filter(|id| !id.is_empty());
    recorded
        .into_iter()
        .chain(resource)
        .any(|named| resolve_file(ctx.worktree(), named) == file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    use parking_lot::RwLock;
    use roko_core::tool::{
        ExternalAction, NoopAuditSink, NoopMetricsSink, NoopTraceSink, ToolPermission,
    };

    #[test]
    fn permissive_contract_is_empty_except_for_role() {
        let contract = AgentContract::permissive("reviewer");

        assert_eq!(contract.role, "reviewer");
        assert!(contract.invariants.is_empty());
        assert!(contract.governance.is_empty());
        assert!(contract.recovery.is_empty());
    }

    #[test]
    fn bundled_contracts_load_from_assets() {
        AgentContract::invalidate_contract_cache();
        let implementer = AgentContract::load_for_role("implementer").expect("load implementer");
        let reviewer = AgentContract::load_for_role("reviewer").expect("load reviewer");
        let researcher = AgentContract::load_for_role("researcher").expect("load researcher");
        let architect = AgentContract::load_for_role("architect").expect("load architect");
        let auditor = AgentContract::load_for_role("auditor").expect("load auditor");
        let scribe = AgentContract::load_for_role("scribe").expect("load scribe");
        let auto_fixer = AgentContract::load_for_role("auto-fixer").expect("load auto-fixer");

        assert_eq!(implementer.role, "implementer");
        assert!(matches!(
            implementer.invariants.as_slice(),
            [
                Invariant::MaxTokensPerTurn(_),
                Invariant::RequireGateBeforeCommit,
            ]
        ));

        assert_eq!(reviewer.role, "reviewer");
        assert!(matches!(
            reviewer.invariants.as_slice(),
            [Invariant::NoNetworkAccess]
        ));

        assert_eq!(researcher.role, "researcher");
        assert!(matches!(
            researcher.invariants.as_slice(),
            [Invariant::MaxTokensPerTurn(_)]
        ));

        assert_eq!(architect.role, "architect");
        assert!(!architect.governance.is_empty());
        assert_eq!(auditor.role, "auditor");
        assert!(auditor.invariants.contains(&Invariant::NoNetworkAccess));
        assert_eq!(scribe.role, "scribe");
        assert!(scribe.invariants.contains(&Invariant::NoNetworkAccess));
        assert_eq!(auto_fixer.role, "auto-fixer");
        assert!(
            auto_fixer
                .invariants
                .contains(&Invariant::RequireGateBeforeCommit)
        );
    }

    #[test]
    fn bundled_contract_registry_covers_expected_roles() {
        let roles: Vec<_> = BUNDLED_CONTRACTS.iter().map(|asset| asset.role).collect();

        assert_eq!(
            roles,
            vec![
                "architect",
                "auditor",
                "auto-fixer",
                "implementer",
                "quick-reviewer",
                "researcher",
                "reviewer",
                "scribe",
                "strategist",
            ]
        );

        for asset in BUNDLED_CONTRACTS {
            assert_eq!(PathBuf::from(asset.path), contract_asset_path(asset.role));
            assert!(
                asset.source.trim_start().starts_with('{'),
                "contract asset {} should be embedded source",
                asset.path
            );
        }
    }

    #[test]
    fn quick_reviewer_contract_reads_but_never_edits() {
        let contract =
            AgentContract::load_for_role_with_mode("quick-reviewer", ContractLoadMode::Strict)
                .expect("quick-reviewer ships a bundled contract");
        for tool in ["read_file", "grep", "glob"] {
            assert!(contract.permits_tool(tool), "quick-reviewer needs {tool}");
        }
        for tool in EDIT_TOOLS {
            assert!(
                !contract.permits_tool(tool),
                "quick-reviewer must not {tool}"
            );
        }
        assert!(contract.invariants.contains(&Invariant::NoNetworkAccess));
    }

    #[test]
    fn capabilities_follow_permitted_tools() {
        assert_eq!(
            AgentContract::restricted("unknown-role").capabilities(),
            RoleCapabilities::default()
        );
        let architect = AgentContract::load_for_role("architect").expect("load architect");
        assert_eq!(
            architect.capabilities(),
            RoleCapabilities {
                read: true,
                write: false,
                execute: false,
            }
        );
        let implementer = AgentContract::load_for_role("implementer").expect("load implementer");
        assert_eq!(
            implementer.capabilities(),
            RoleCapabilities {
                read: true,
                write: true,
                execute: true,
            }
        );
    }

    #[test]
    fn missing_contract_error_uses_bundle_relative_path() {
        AgentContract::invalidate_contract_cache();

        let err = AgentContract::load_for_role("does-not-exist")
            .expect_err("missing bundled contract should fail");

        match err {
            ContractLoadError::MissingAsset { role, path } => {
                assert_eq!(role, "does-not-exist");
                assert_eq!(
                    path,
                    PathBuf::from("src/safety/contracts/does-not-exist.yaml")
                );
                assert!(
                    !path.is_absolute(),
                    "missing-asset path should not leak a build-machine source path"
                );
            }
            other => panic!("unexpected contract load error: {other}"),
        }
    }

    #[test]
    fn max_tokens_contract_violation_surfaces_permission_error() {
        let contract = AgentContract::load_for_role("implementer").expect("load implementer");
        // Token estimation is from content length (chars/4 heuristic).
        // 12000 token limit × 4 chars/token = 48000 chars. Use 50000 chars
        // to be safely above the threshold.
        let large_content = "x".repeat(50_000);
        let call = ToolCall::new(
            "call-1",
            "write_file",
            serde_json::json!({
                "path": "big.txt",
                "content": large_content,
            }),
        );
        let ctx = ToolContext::testing("/tmp/contract-tests");

        let err = contract
            .check_pre_execution(&call, &ctx)
            .expect_err("token budget should be enforced");
        assert_eq!(err.rule, "MaxTokensPerTurn");
        assert!(matches!(
            err.clone().into_tool_error(),
            ToolError::PermissionDenied(message) if message.contains("MaxTokensPerTurn")
        ));
    }

    #[test]
    fn max_tokens_ignores_llm_supplied_estimate() {
        let contract = AgentContract {
            role: "implementer".into(),
            invariants: vec![Invariant::MaxTokensPerTurn(10)],
            governance: Vec::new(),
            recovery: Vec::new(),
            allowed_tools: None,
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        };
        let call = ToolCall::new(
            "call-token-bypass",
            "write_file",
            serde_json::json!({
                "path": "large.txt",
                "content": "x".repeat(44),
                "estimated_tokens": 1,
                "max_tokens": 1,
            }),
        );
        let ctx = ToolContext::testing("/tmp/contract-tests");

        let err = contract
            .check_pre_execution(&call, &ctx)
            .expect_err("content-derived token estimate should exceed the limit");
        assert_eq!(err.rule, "MaxTokensPerTurn");
        assert!(err.detail.contains("11 > 10"));
    }

    #[test]
    fn require_gate_before_commit_ignores_llm_supplied_gate_passed_argument() {
        let contract = AgentContract {
            role: "implementer".into(),
            invariants: vec![Invariant::RequireGateBeforeCommit],
            governance: Vec::new(),
            recovery: Vec::new(),
            allowed_tools: None,
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        };
        let call = ToolCall::new(
            "call-gate-bypass",
            "bash",
            serde_json::json!({
                "command": "git commit -m test",
                "gate_passed": true,
            }),
        );
        let ctx = ToolContext::testing("/tmp/contract-tests");

        let err = contract
            .check_pre_execution(&call, &ctx)
            .expect_err("tool-call arguments must not satisfy gate approval");
        assert_eq!(err.rule, "RequireGateBeforeCommit");
    }

    #[test]
    fn require_gate_before_commit_accepts_recorded_gate_actions() {
        let contract = AgentContract {
            role: "implementer".into(),
            invariants: vec![Invariant::RequireGateBeforeCommit],
            governance: Vec::new(),
            recovery: Vec::new(),
            allowed_tools: None,
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        };
        let call = ToolCall::new(
            "call-gated-commit",
            "bash",
            serde_json::json!({ "command": "git push origin HEAD" }),
        );

        let ctx = ToolContext::testing("/tmp/contract-tests").with_external_actions(Arc::new(
            RwLock::new(vec![ExternalAction {
                service: "gate".into(),
                action_type: "run_gate".into(),
                resource_id: "compile".into(),
                metadata: serde_json::json!({ "passed": true }),
                performed_at: chrono::Utc::now(),
            }]),
        ));
        assert!(contract.check_pre_execution(&call, &ctx).is_ok());

        let ctx = ToolContext::testing("/tmp/contract-tests").with_external_actions(Arc::new(
            RwLock::new(vec![ExternalAction {
                service: "gate".into(),
                action_type: "gate_passed".into(),
                resource_id: "test".into(),
                metadata: serde_json::json!({}),
                performed_at: chrono::Utc::now(),
            }]),
        ));
        assert!(contract.check_pre_execution(&call, &ctx).is_ok());
    }

    #[test]
    fn max_cost_ignores_llm_supplied_estimate() {
        let contract = AgentContract {
            role: "implementer".into(),
            invariants: Vec::new(),
            governance: vec![GovernanceRule::MaxCostPerTurn(0.01)],
            recovery: Vec::new(),
            allowed_tools: None,
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        };
        let call = ToolCall::new(
            "call-cost-claim",
            "bash",
            serde_json::json!({
                "command": "echo hi",
                "estimated_cost_usd": 999.0,
            }),
        );
        let ctx = ToolContext::testing("/tmp/contract-tests");

        assert!(contract.check_pre_execution(&call, &ctx).is_ok());
    }

    #[test]
    fn max_cost_uses_recorded_external_action_costs() {
        let contract = AgentContract {
            role: "implementer".into(),
            invariants: Vec::new(),
            governance: vec![GovernanceRule::MaxCostPerTurn(0.25)],
            recovery: Vec::new(),
            allowed_tools: None,
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        };
        let actions = Arc::new(RwLock::new(vec![
            ExternalAction {
                service: "provider".into(),
                action_type: "model_call".into(),
                resource_id: "turn-1".into(),
                metadata: serde_json::json!({ "usage": { "cost_usd": 0.10 } }),
                performed_at: chrono::Utc::now(),
            },
            ExternalAction {
                service: "provider".into(),
                action_type: "model_call".into(),
                resource_id: "turn-2".into(),
                metadata: serde_json::json!({ "total_cost_usd": 0.20 }),
                performed_at: chrono::Utc::now(),
            },
        ]));
        let ctx = ToolContext::testing("/tmp/contract-tests").with_external_actions(actions);
        let call = ToolCall::new(
            "call-cost-bypass",
            "bash",
            serde_json::json!({
                "command": "echo hi",
                "estimated_cost_usd": 0.0,
            }),
        );

        let err = contract
            .check_pre_execution(&call, &ctx)
            .expect_err("recorded provider cost should exceed the limit");
        assert_eq!(err.rule, "MaxCostPerTurn");
        assert!(err.detail.contains("0.3000 > 0.2500"));
    }

    /// A worktree holding `files`, each with a line of text.
    fn worktree_with(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        for file in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(&path, "a\n").expect("seed");
        }
        dir
    }

    /// An orchestrator-recorded read of a file admits an edit of that file,
    /// and only of that file.
    #[test]
    fn require_tool_before_edit_reads_external_actions() {
        let contract = AgentContract {
            role: "implementer".into(),
            invariants: Vec::new(),
            governance: vec![GovernanceRule::RequireToolBeforeEdit("read_file".into())],
            recovery: Vec::new(),
            allowed_tools: None,
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        };
        let worktree = worktree_with(&["src/lib.rs", "src/main.rs"]);
        let actions = Arc::new(RwLock::new(vec![ExternalAction {
            service: "tool_dispatcher".into(),
            action_type: "read_file".into(),
            resource_id: "src/lib.rs".into(),
            metadata: serde_json::json!({ "tool": "read_file" }),
            performed_at: chrono::Utc::now(),
        }]));
        let ctx = ToolContext::new(
            worktree.path(),
            Duration::from_secs(5),
            ToolPermission {
                read: true,
                write: true,
                exec: true,
                git: true,
                network: true,
            },
            Arc::new(NoopAuditSink),
            Arc::new(NoopTraceSink),
            Arc::new(NoopMetricsSink),
            Arc::new(roko_core::tool::NeverCancel),
        )
        .with_external_actions(actions);
        let edit =
            |path: &str| ToolCall::new("call-2", "edit_file", serde_json::json!({ "path": path }));

        assert!(
            contract
                .check_pre_execution(&edit("src/lib.rs"), &ctx)
                .is_ok()
        );
        let err = contract
            .check_pre_execution(&edit("src/main.rs"), &ctx)
            .expect_err("src/main.rs was not read");
        assert_eq!(err.rule, "RequireToolBeforeEdit");
    }

    #[test]
    fn tool_history_satisfies_read_before_edit_without_counting_as_actions() {
        let contract = AgentContract {
            role: "implementer".into(),
            invariants: Vec::new(),
            governance: vec![
                GovernanceRule::RequireToolBeforeEdit("read_file".into()),
                GovernanceRule::MaxToolCallsPerTurn(1),
            ],
            recovery: Vec::new(),
            allowed_tools: None,
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        };
        // Results of earlier calls: they satisfy the read-before-edit rule,
        // and they are no calls of the turn this edit starts.
        let history = |tool: &str| ExternalAction {
            service: TOOL_HISTORY_SERVICE.into(),
            action_type: tool.into(),
            resource_id: String::new(),
            metadata: serde_json::json!({ "kind": RESULT_ENTRY, "tool": tool, "success": true }),
            performed_at: chrono::Utc::now(),
        };
        let worktree = worktree_with(&["src/lib.rs"]);
        let ctx = ToolContext::testing(worktree.path())
            .with_external_actions(Arc::new(RwLock::new(vec![history("grep"), history("ls")])));
        let read = ToolCall::new(
            "call-1",
            "read_file",
            serde_json::json!({ "path": "src/lib.rs" }),
        );
        record_tool_result(&ctx, &read, true);
        let call = ToolCall::new(
            "call-4",
            "edit_file",
            serde_json::json!({ "path": "src/lib.rs" }),
        );

        assert!(contract.check_pre_execution(&call, &ctx).is_ok());
        assert!(!has_gate_approval(&call, &ctx));
    }

    #[test]
    fn require_tool_before_edit_allows_new_file_creation() {
        // write_file to a path that does NOT exist should be allowed even
        // without a prior read_file — you can't read what doesn't exist yet.
        let contract = AgentContract {
            role: "implementer".into(),
            invariants: Vec::new(),
            governance: vec![GovernanceRule::RequireToolBeforeEdit("read_file".into())],
            recovery: Vec::new(),
            allowed_tools: None,
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        };
        // No prior read_file actions.
        let ctx = ToolContext::testing("/tmp/contract-tests-nonexistent-worktree");
        let call = ToolCall::new(
            "call-new",
            "write_file",
            serde_json::json!({ "path": "brand_new_file_that_does_not_exist.rs" }),
        );

        assert!(
            contract.check_pre_execution(&call, &ctx).is_ok(),
            "write_file to a non-existent path should be allowed without prior read_file"
        );
    }

    #[test]
    fn require_tool_before_edit_blocks_overwrite_of_existing_file() {
        // write_file to a path that DOES exist should still require read_file
        // first — the security intent is "don't overwrite what you haven't read."
        let contract = AgentContract {
            role: "implementer".into(),
            invariants: Vec::new(),
            governance: vec![GovernanceRule::RequireToolBeforeEdit("read_file".into())],
            recovery: Vec::new(),
            allowed_tools: None,
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        };
        // No prior read_file actions.
        let ctx = ToolContext::testing("/tmp/contract-tests");
        // Cargo.toml exists at the workspace root; use an absolute path that
        // definitely exists on any dev machine running these tests.
        let call = ToolCall::new(
            "call-overwrite",
            "write_file",
            serde_json::json!({ "path": "/etc/hosts" }),
        );

        let err = contract
            .check_pre_execution(&call, &ctx)
            .expect_err("write_file to an existing path without prior read should be denied");
        assert_eq!(err.rule, "RequireToolBeforeEdit");
    }

    #[test]
    fn require_tool_before_edit_blocks_when_no_path_arg() {
        // If the tool call has no path argument at all, enforce the rule
        // conservatively (deny).
        let contract = AgentContract {
            role: "implementer".into(),
            invariants: Vec::new(),
            governance: vec![GovernanceRule::RequireToolBeforeEdit("read_file".into())],
            recovery: Vec::new(),
            allowed_tools: None,
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        };
        let ctx = ToolContext::testing("/tmp/contract-tests");
        let call = ToolCall::new(
            "call-no-path",
            "write_file",
            serde_json::json!({ "content": "hello" }),
        );

        let err = contract
            .check_pre_execution(&call, &ctx)
            .expect_err("write_file with no path arg should be denied without prior read");
        assert_eq!(err.rule, "RequireToolBeforeEdit");
    }

    #[test]
    fn max_consecutive_failures_blocks_after_threshold() {
        let contract = AgentContract {
            role: "implementer".into(),
            invariants: Vec::new(),
            governance: vec![GovernanceRule::MaxConsecutiveFailures(3)],
            recovery: Vec::new(),
            allowed_tools: None,
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        };

        // Build 3 consecutive failure actions.
        let failure_actions: Vec<ExternalAction> = (0..3)
            .map(|i| ExternalAction {
                service: "tool_dispatcher".into(),
                action_type: format!("tool_call_{i}"),
                resource_id: String::new(),
                metadata: serde_json::json!({ "success": false }),
                performed_at: chrono::Utc::now(),
            })
            .collect();

        let actions = Arc::new(RwLock::new(failure_actions));
        let ctx = ToolContext::new(
            "/tmp/contract-tests",
            Duration::from_secs(5),
            ToolPermission {
                read: true,
                write: true,
                exec: true,
                git: true,
                network: true,
            },
            Arc::new(NoopAuditSink),
            Arc::new(NoopTraceSink),
            Arc::new(NoopMetricsSink),
            Arc::new(roko_core::tool::NeverCancel),
        )
        .with_external_actions(actions);

        let call = ToolCall::new("call-1", "bash", serde_json::json!({"command": "ls"}));
        let err = contract
            .check_pre_execution(&call, &ctx)
            .expect_err("should deny after 3 consecutive failures");
        assert_eq!(err.rule, "MaxConsecutiveFailures");
    }

    #[test]
    fn max_consecutive_failures_resets_on_success() {
        let contract = AgentContract {
            role: "implementer".into(),
            invariants: Vec::new(),
            governance: vec![GovernanceRule::MaxConsecutiveFailures(3)],
            recovery: Vec::new(),
            allowed_tools: None,
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        };

        // 2 failures, then 1 success, then 2 more failures = 2 trailing failures.
        let actions = Arc::new(RwLock::new(vec![
            ExternalAction {
                service: "tool_dispatcher".into(),
                action_type: "call_0".into(),
                resource_id: String::new(),
                metadata: serde_json::json!({ "success": false }),
                performed_at: chrono::Utc::now(),
            },
            ExternalAction {
                service: "tool_dispatcher".into(),
                action_type: "call_1".into(),
                resource_id: String::new(),
                metadata: serde_json::json!({ "success": false }),
                performed_at: chrono::Utc::now(),
            },
            ExternalAction {
                service: "tool_dispatcher".into(),
                action_type: "call_2".into(),
                resource_id: String::new(),
                metadata: serde_json::json!({ "success": true }),
                performed_at: chrono::Utc::now(),
            },
            ExternalAction {
                service: "tool_dispatcher".into(),
                action_type: "call_3".into(),
                resource_id: String::new(),
                metadata: serde_json::json!({ "success": false }),
                performed_at: chrono::Utc::now(),
            },
            ExternalAction {
                service: "tool_dispatcher".into(),
                action_type: "call_4".into(),
                resource_id: String::new(),
                metadata: serde_json::json!({ "success": false }),
                performed_at: chrono::Utc::now(),
            },
        ]));
        let ctx = ToolContext::new(
            "/tmp/contract-tests",
            Duration::from_secs(5),
            ToolPermission {
                read: true,
                write: true,
                exec: true,
                git: true,
                network: true,
            },
            Arc::new(NoopAuditSink),
            Arc::new(NoopTraceSink),
            Arc::new(NoopMetricsSink),
            Arc::new(roko_core::tool::NeverCancel),
        )
        .with_external_actions(actions);

        let call = ToolCall::new("call-5", "bash", serde_json::json!({"command": "ls"}));
        // Only 2 trailing failures, limit is 3, so this should pass.
        assert!(contract.check_pre_execution(&call, &ctx).is_ok());
    }

    #[test]
    fn count_trailing_failures_with_error_action_type() {
        let actions = vec![
            ExternalAction {
                service: "tool_dispatcher".into(),
                action_type: "read_file".into(),
                resource_id: String::new(),
                metadata: serde_json::json!({}),
                performed_at: chrono::Utc::now(),
            },
            ExternalAction {
                service: "tool_dispatcher".into(),
                action_type: "tool_error".into(),
                resource_id: String::new(),
                metadata: serde_json::json!({}),
                performed_at: chrono::Utc::now(),
            },
            ExternalAction {
                service: "tool_dispatcher".into(),
                action_type: "execution_failed".into(),
                resource_id: String::new(),
                metadata: serde_json::json!({}),
                performed_at: chrono::Utc::now(),
            },
        ];
        assert_eq!(super::count_trailing_failures(&actions), 2);
    }

    #[test]
    fn allowed_tools_blocks_disallowed_call_in_the_tool_policy() {
        let contract = AgentContract {
            role: "auditor".into(),
            invariants: Vec::new(),
            governance: Vec::new(),
            recovery: Vec::new(),
            allowed_tools: Some(vec!["read_file".into(), "grep".into()]),
            allowed_tools_from_task: false,
            max_taint_level: default_max_taint_level(),
        };
        let ctx = ToolContext::testing("/tmp/contract-tests");
        let policy = crate::safety::EffectiveToolPolicy::new(&contract, None, &ctx);

        // `write_file` is not in the allowlist — must be rejected.
        let err = policy
            .check_name("write_file")
            .expect_err("write_file must be blocked")
            .to_string();
        assert!(
            err.contains("AllowedTools") && err.contains("write_file"),
            "{err}"
        );

        // `read_file` is in the allowlist — must pass.
        policy.check_name("read_file").unwrap();
    }

    #[test]
    fn restricted_contract_denies_every_tool() {
        let contract = AgentContract::restricted("unknown");
        let ctx = ToolContext::testing("/tmp/contract-tests");
        let policy = crate::safety::EffectiveToolPolicy::new(&contract, None, &ctx);
        for tool in ["read_file", "write_file", "grep", "bash", "fs.read_file"] {
            assert!(
                policy.check_name(tool).is_err(),
                "restricted contract should deny `{tool}`",
            );
        }
    }

    #[test]
    fn load_for_role_with_mode_strict_errors_on_missing() {
        AgentContract::invalidate_contract_cache();
        let err =
            AgentContract::load_for_role_with_mode("totally-not-a-role", ContractLoadMode::Strict)
                .expect_err("missing role must error in strict mode");
        match err {
            ContractLoadError::MissingAsset { .. } => {}
            other => panic!("expected MissingAsset, got {other:?}"),
        }
    }

    #[test]
    fn load_for_role_with_mode_fallback_returns_restricted() {
        AgentContract::invalidate_contract_cache();
        let contract = AgentContract::load_for_role_with_mode(
            "totally-not-a-role",
            ContractLoadMode::RestrictedFallback,
        )
        .expect("fallback contract must load");
        assert_eq!(contract.role, "totally-not-a-role");
        assert_eq!(contract.allowed_tools.as_deref(), Some(&[][..]));
        assert!(!contract.permits_tool("read_file"));
    }

    #[test]
    fn forbidden_tool_names_collects_from_governance() {
        let contract = AgentContract {
            governance: vec![
                GovernanceRule::ForbiddenTools(vec!["rm".into(), "git_push".into()]),
                GovernanceRule::MaxToolCallsPerTurn(5),
                GovernanceRule::ForbiddenTools(vec!["curl".into(), "rm".into()]),
            ],
            ..AgentContract::default()
        };
        let names = contract.forbidden_tool_names();
        assert_eq!(names, vec!["curl", "git_push", "rm"]);
    }

    #[test]
    fn forbidden_tool_names_empty_when_no_forbidden_rules() {
        let contract = AgentContract {
            governance: vec![
                GovernanceRule::MaxToolCallsPerTurn(10),
                GovernanceRule::MaxConsecutiveFailures(3),
            ],
            ..AgentContract::default()
        };
        assert!(contract.forbidden_tool_names().is_empty());
    }

    #[test]
    fn tool_restrictions_intersect_allowlists_and_union_denials() {
        let contract = AgentContract {
            role: "known-role".into(),
            governance: vec![GovernanceRule::ForbiddenTools(vec!["bash".into()])],
            allowed_tools: Some(vec!["read_file".into(), "grep".into(), "bash".into()]),
            ..AgentContract::default()
        }
        .with_tool_restrictions(
            Some(&["read_file".into(), "bash".into(), "write_file".into()]),
            Some(&["write_file".into(), "web_fetch".into()]),
        );

        assert_eq!(contract.allowed_tools, Some(vec!["read_file".into()]));
        assert_eq!(
            contract.forbidden_tool_names(),
            vec![
                "bash".to_string(),
                "web_fetch".to_string(),
                "write_file".to_string(),
            ]
        );
        assert!(contract.permits_tool("read_file"));
        assert!(!contract.permits_tool("grep"));
        assert!(!contract.permits_tool("bash"));
    }

    #[test]
    fn restricted_fallback_stays_deny_all_after_task_restrictions() {
        let contract = AgentContract::load_for_role_with_mode(
            "unknown-runtime-role",
            ContractLoadMode::RestrictedFallback,
        )
        .expect("restricted fallback")
        .with_tool_restrictions(
            Some(&["read_file".into(), "bash".into()]),
            Some(&["bash".into()]),
        );

        assert_eq!(contract.allowed_tools.as_deref(), Some(&[][..]));
        assert!(contract.has_tool_restrictions());
        assert!(!contract.permits_tool("read_file"));
        assert!(!contract.permits_tool("bash"));
    }

    #[test]
    fn legacy_contract_defaults_to_external_taint_ceiling() {
        let contract: AgentContract = serde_json::from_str(r#"{"role":"legacy"}"#).unwrap();
        assert_eq!(contract.max_taint_level, CamelTaintLevel::External);
    }

    #[test]
    fn untrusted_taint_blocks_privileged_but_not_read_only_calls() {
        let contract = AgentContract::default();
        let ctx = ToolContext::testing("/tmp").with_taint_level(CamelTaintLevel::Untrusted);
        let read = ToolCall::new(
            "read",
            "read_file",
            serde_json::json!({"path": "README.md"}),
        );
        let write = ToolCall::new(
            "write",
            "write_file",
            serde_json::json!({"path": "owned.txt", "content": "payload"}),
        );

        assert!(contract.check_pre_execution(&read, &ctx).is_ok());
        let violation = contract
            .check_pre_execution(&write, &ctx)
            .expect_err("untrusted write must fail closed");
        assert_eq!(violation.rule, "MaxTaintLevel");
    }

    /// bug-1948c9: the dispatcher records each turn's calls and each call's
    /// result, so `MaxToolCallsPerTurn` and `MaxConsecutiveFailures` count
    /// real tool use instead of seeing none.
    #[tokio::test]
    async fn max_tool_calls_per_turn_counts_dispatched_tools() {
        let workspace = tempfile::tempdir().unwrap();
        use crate::dispatcher::{HandlerResolver, ToolDispatcher};
        use crate::safety::SafetyLayer;
        use roko_core::tool::{
            ToolCategory, ToolConcurrency, ToolDef, ToolHandler, ToolRegistry, VecToolRegistry,
        };

        struct Fixed {
            name: &'static str,
            succeeds: bool,
        }
        #[async_trait::async_trait]
        impl ToolHandler for Fixed {
            fn name(&self) -> &str {
                self.name
            }
            async fn execute(&self, _call: ToolCall, _ctx: &ToolContext) -> ToolResult {
                if self.succeeds {
                    ToolResult::text("ok")
                } else {
                    ToolResult::err(ToolError::Other("failed".into()))
                }
            }
        }
        let definition = |name: &str| {
            ToolDef::new(name, "x", ToolCategory::Meta, ToolPermission::read_only())
                .with_concurrency(ToolConcurrency::Parallel)
        };
        let registry: Arc<dyn ToolRegistry> = Arc::new(VecToolRegistry::from_tools(vec![
            definition("ok_tool"),
            definition("bad_tool"),
        ]));
        let resolver: Arc<dyn HandlerResolver> =
            Arc::new(|name: &str| -> Option<Arc<dyn ToolHandler>> {
                match name {
                    "ok_tool" => Some(Arc::new(Fixed {
                        name: "ok_tool",
                        succeeds: true,
                    })),
                    "bad_tool" => Some(Arc::new(Fixed {
                        name: "bad_tool",
                        succeeds: false,
                    })),
                    _ => None,
                }
            });
        let contract = AgentContract {
            governance: vec![
                GovernanceRule::MaxToolCallsPerTurn(2),
                GovernanceRule::MaxConsecutiveFailures(2),
            ],
            ..AgentContract::permissive("implementer")
        };
        let dispatcher = ToolDispatcher::new_unguarded(registry, resolver)
            .with_safety(SafetyLayer::permissive().with_contract(contract));
        let ctx = ToolContext::testing(workspace.path());
        let call = |id: &str, name: &str| ToolCall::new(id, name, serde_json::json!({}));
        let refusal = |result: &ToolResult, rule: &str| {
            matches!(result, ToolResult::Err(ToolError::PermissionDenied(message))
                if message.contains(rule))
        };

        // Three calls in one turn: the third, by the model's order, is over
        // the limit, whichever of them runs first.
        let results = dispatcher
            .dispatch_batch(
                vec![
                    call("a", "ok_tool"),
                    call("b", "ok_tool"),
                    call("c", "ok_tool"),
                ],
                &ctx,
            )
            .await;
        let refused: Vec<&str> = results
            .iter()
            .filter(|(_, result)| refusal(result, "MaxToolCallsPerTurn"))
            .map(|(call, _)| call.id.as_str())
            .collect();
        assert_eq!(refused, ["c"], "{results:?}");
        assert_eq!(
            results.iter().filter(|(_, result)| result.is_ok()).count(),
            2
        );

        // A new turn counts afresh, and a success ends the failed streak.
        let results = dispatcher
            .dispatch_batch(vec![call("d", "ok_tool"), call("e", "ok_tool")], &ctx)
            .await;
        assert!(
            results.iter().all(|(_, result)| result.is_ok()),
            "{results:?}"
        );

        // Two failed calls in a row, and the next call is refused.
        assert!(
            !dispatcher
                .dispatch(call("f", "bad_tool"), &ctx)
                .await
                .is_ok()
        );
        assert!(
            !dispatcher
                .dispatch(call("g", "bad_tool"), &ctx)
                .await
                .is_ok()
        );
        let result = dispatcher.dispatch(call("h", "ok_tool"), &ctx).await;
        assert!(refusal(&result, "MaxConsecutiveFailures"), "{result:?}");
    }

    /// Only a call that ran and succeeded satisfies `RequireToolBeforeEdit`:
    /// not one merely admitted in the turn, nor one that failed.
    #[test]
    fn read_before_edit_needs_a_successful_read() {
        let contract = AgentContract {
            governance: vec![GovernanceRule::RequireToolBeforeEdit("read_file".into())],
            ..AgentContract::permissive("implementer")
        };
        let worktree = worktree_with(&["src/lib.rs"]);
        let ctx = ToolContext::testing(worktree.path());
        let read = ToolCall::new(
            "read",
            "read_file",
            serde_json::json!({ "path": "src/lib.rs" }),
        );
        let edit = ToolCall::new(
            "edit",
            "edit_file",
            serde_json::json!({ "path": "src/lib.rs" }),
        );

        begin_tool_turn(&ctx, &[read.clone(), edit.clone()]);
        assert!(contract.check_pre_execution(&edit, &ctx).is_err());
        record_tool_result(&ctx, &read, false);
        assert!(contract.check_pre_execution(&edit, &ctx).is_err());
        record_tool_result(&ctx, &read, true);
        assert!(contract.check_pre_execution(&edit, &ctx).is_ok());
        // An edit that names no file is refused even so: the rule cannot
        // tell which file it changes.
        let unnamed = ToolCall::new("unnamed", "edit_file", serde_json::json!({}));
        let err = contract
            .check_pre_execution(&unnamed, &ctx)
            .expect_err("an edit naming no file");
        assert!(err.detail.contains("names no file"), "{err}");
    }

    /// A contract whose only rule is `RequireToolBeforeEdit("read_file")`.
    fn read_before_edit_contract() -> AgentContract {
        AgentContract {
            governance: vec![GovernanceRule::RequireToolBeforeEdit("read_file".into())],
            ..AgentContract::permissive("implementer")
        }
    }

    /// A unified diff of one line of `file`, `a` to `b`.
    fn diff_of(file: &str) -> String {
        format!("--- a/{file}\n+++ b/{file}\n@@ -1 +1 @@\n-a\n+b\n")
    }

    /// A call of each edit tool that changes `file`, as roko's tools and
    /// Claude-style ones name it.
    fn edits_of(file: &str) -> Vec<ToolCall> {
        let call = |tool: &str, arguments: serde_json::Value| ToolCall::new(tool, tool, arguments);
        let replace = serde_json::json!({ "old_string": "a", "new_string": "b" });
        vec![
            call(
                "write_file",
                serde_json::json!({ "path": file, "content": "b\n" }),
            ),
            call(
                "edit_file",
                serde_json::json!({ "path": file, "old_string": "a", "new_string": "b" }),
            ),
            call(
                "multi_edit",
                serde_json::json!({ "path": file, "edits": [replace] }),
            ),
            call(
                "apply_patch",
                serde_json::json!({ "path": file, "patch": diff_of(file) }),
            ),
            call(
                "notebook_edit",
                serde_json::json!({ "path": file, "cell_index": 0, "source": "b" }),
            ),
            call(
                "write_file",
                serde_json::json!({ "file_path": file, "content": "b\n" }),
            ),
        ]
    }

    /// gap-78cf31: in the golden-path rerun's run 1, T8 read only
    /// `py/test_textutil.py` (its read of `py/test_accept_word_list.py`
    /// failed: the file did not exist yet), and its `apply_patch` of
    /// `py/textutil.py`, a file it never read, went through. Through roko's
    /// own dispatcher, its tools and the implementer's contract, that patch
    /// is now refused, the refusal names the unread file, and the file is
    /// unchanged; once the attempt reads `py/textutil.py`, the same patch
    /// applies.
    #[tokio::test]
    async fn a_read_of_another_file_does_not_admit_an_edit() {
        use crate::dispatcher::{HandlerResolver, ToolDispatcher};
        use crate::safety::SafetyLayer;
        use roko_core::tool::{ToolRegistry, VecToolRegistry};
        use roko_std::tool::builtin::{read_file, write_file};

        const MODULE: &str = "def words(text):\n    return text.split()\n";
        let worktree = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(worktree.path().join("py")).expect("mkdir");
        std::fs::write(worktree.path().join("py/textutil.py"), MODULE).expect("seed");
        std::fs::write(
            worktree.path().join("py/test_textutil.py"),
            "from textutil import words\n",
        )
        .expect("seed");
        let registry: Arc<dyn ToolRegistry> = Arc::new(VecToolRegistry::from_tools(vec![
            read_file::tool_def(),
            write_file::tool_def(),
            apply_patch::tool_def(),
        ]));
        let resolver: Arc<dyn HandlerResolver> =
            Arc::new(|name: &str| roko_std::tool::handlers::handler_for(name));
        let contract = AgentContract::load_for_role("implementer").expect("implementer contract");
        let dispatcher = ToolDispatcher::new_unguarded(registry, resolver)
            .with_safety(SafetyLayer::permissive().with_contract(contract));
        let ctx = ToolContext::testing(worktree.path());
        let read = |id: &str, path: &str| {
            ToolCall::new(id, "read_file", serde_json::json!({ "path": path }))
        };
        let patch = ToolCall::new(
            "patch",
            "apply_patch",
            serde_json::json!({
                "path": "py/textutil.py",
                "patch": "--- a/py/textutil.py\n+++ b/py/textutil.py\n@@ -1,2 +1,2 @@\n \
                          def words(text):\n-    return text.split()\n\
                          +    return [word for word in text.split() if word]\n",
            }),
        );

        let tests = dispatcher
            .dispatch(read("r1", "py/test_textutil.py"), &ctx)
            .await;
        assert!(tests.is_ok(), "{tests:?}");
        let missing = dispatcher
            .dispatch(read("r2", "py/test_accept_word_list.py"), &ctx)
            .await;
        assert!(missing.is_err(), "{missing:?}");
        // The refusal names the module, the file left unread.
        let refused_unread = |result: &ToolResult, tool: &str| {
            let unread = format!(
                "(RequireToolBeforeEdit): tool `read_file` must run on `py/textutil.py` \
                 before `{tool}` changes it"
            );
            matches!(result, ToolResult::Err(ToolError::PermissionDenied(reason))
                if reason.contains(&unread))
        };
        let refused = dispatcher.dispatch(patch.clone(), &ctx).await;
        assert!(refused_unread(&refused, "apply_patch"), "{refused:?}");
        let module = std::fs::read_to_string(worktree.path().join("py/textutil.py")).expect("read");
        assert_eq!(module, MODULE, "the refused patch changed nothing");
        // Neither does an overwrite, nor a patch that names the file it read
        // as its `path`: the patch's own file is the one it changes.
        let overwrite = ToolCall::new(
            "write",
            "write_file",
            serde_json::json!({ "path": "py/textutil.py", "content": "words = str.split\n" }),
        );
        let overwritten = dispatcher.dispatch(overwrite, &ctx).await;
        assert!(
            refused_unread(&overwritten, "write_file"),
            "{overwritten:?}"
        );
        let mut misnamed = patch.clone();
        misnamed.id = "misnamed".to_string();
        misnamed.arguments["path"] = serde_json::json!("py/test_textutil.py");
        let misnamed = dispatcher.dispatch(misnamed, &ctx).await;
        assert!(refused_unread(&misnamed, "apply_patch"), "{misnamed:?}");
        // A new file needs no read.
        let new_test = ToolCall::new(
            "new",
            "write_file",
            serde_json::json!({ "path": "py/test_accept_word_list.py", "content": "pass\n" }),
        );
        let created = dispatcher.dispatch(new_test, &ctx).await;
        assert!(created.is_ok(), "{created:?}");

        // Once the attempt reads the module, the same patch applies.
        let module_read = dispatcher
            .dispatch(read("r3", "py/textutil.py"), &ctx)
            .await;
        assert!(module_read.is_ok(), "{module_read:?}");
        let patched = dispatcher.dispatch(patch, &ctx).await;
        assert!(patched.is_ok(), "{patched:?}");
        let module = std::fs::read_to_string(worktree.path().join("py/textutil.py")).expect("read");
        assert!(module.contains("if word]"), "{module}");
    }

    /// gap-78cf31: every edit tool the rule governs needs a read of the very
    /// file it changes, however either call spells the path; a read of
    /// another file admits none of them, and the refusal names the file.
    #[test]
    fn every_edit_tool_needs_a_read_of_the_file_it_changes() {
        let contract = read_before_edit_contract();
        let worktree = worktree_with(&["py/textutil.py", "py/test_textutil.py"]);
        let ctx = ToolContext::testing(worktree.path());
        let read =
            |path: &str| ToolCall::new("read", "read_file", serde_json::json!({ "path": path }));

        record_tool_result(&ctx, &read("py/test_textutil.py"), true);
        for edit in edits_of("py/textutil.py") {
            let err = contract
                .check_pre_execution(&edit, &ctx)
                .expect_err("a read of another file admits no edit");
            assert_eq!(err.rule, "RequireToolBeforeEdit", "{edit:?}");
            let named = format!(
                "tool `read_file` must run on `py/textutil.py` before `{}`",
                edit.name
            );
            assert!(err.detail.contains(&named), "{edit:?}: {err}");
        }
        // A file that does not exist yet needs no read.
        for edit in edits_of("py/new_module.py") {
            assert!(
                contract.check_pre_execution(&edit, &ctx).is_ok(),
                "{edit:?}"
            );
        }

        let absolute = worktree
            .path()
            .join("py/textutil.py")
            .to_string_lossy()
            .into_owned();
        for spelled in ["./py/../py/textutil.py", absolute.as_str()] {
            let ctx = ToolContext::testing(worktree.path());
            record_tool_result(&ctx, &read(spelled), true);
            for edit in edits_of("py/textutil.py") {
                let admitted = contract.check_pre_execution(&edit, &ctx);
                assert!(
                    admitted.is_ok(),
                    "read as {spelled}, {edit:?}: {admitted:?}"
                );
            }
        }
    }

    /// gap-78cf31: `apply_patch` changes the file its patch names, which
    /// overrides its `path`, so the rule asks for a read of that file, in
    /// both of the tool's patch formats.
    #[test]
    fn apply_patch_needs_a_read_of_the_file_its_patch_names() {
        let contract = read_before_edit_contract();
        let worktree = worktree_with(&["py/textutil.py", "py/test_textutil.py"]);
        let read =
            |path: &str| ToolCall::new("read", "read_file", serde_json::json!({ "path": path }));
        let patch = |path: &str, text: String| {
            ToolCall::new(
                "patch",
                "apply_patch",
                serde_json::json!({ "path": path, "patch": text }),
            )
        };
        let envelope = "*** Begin Patch\n*** Update File: py/textutil.py\n@@\n-a\n+b\n\
                        *** End Patch\n"
            .to_string();

        let tests_read = ToolContext::testing(worktree.path());
        record_tool_result(&tests_read, &read("py/test_textutil.py"), true);
        for call in [
            patch("py/test_textutil.py", diff_of("py/textutil.py")),
            patch("py/test_textutil.py", envelope.clone()),
        ] {
            let err = contract
                .check_pre_execution(&call, &tests_read)
                .expect_err("the patched file was not read");
            assert!(err.detail.contains("`py/textutil.py`"), "{err}");
        }

        let module_read = ToolContext::testing(worktree.path());
        record_tool_result(&module_read, &read("py/textutil.py"), true);
        for call in [
            patch("py/test_textutil.py", diff_of("py/textutil.py")),
            patch("py/test_textutil.py", envelope),
            // A diff without file headers patches its `path`.
            patch("py/textutil.py", "@@ -1 +1 @@\n-a\n+b\n".to_string()),
        ] {
            let admitted = contract.check_pre_execution(&call, &module_read);
            assert!(admitted.is_ok(), "{call:?}: {admitted:?}");
        }
        let headless = patch("py/test_textutil.py", "@@ -1 +1 @@\n-a\n+b\n".to_string());
        assert!(
            contract
                .check_pre_execution(&headless, &module_read)
                .is_err()
        );
    }

    /// find-8416f2: the roles that only read and report may neither write
    /// nor run commands, and their tool menus offer neither.
    #[test]
    fn read_only_role_contracts_forbid_writes_and_bash() {
        for role in ["architect", "researcher", "strategist"] {
            let contract = AgentContract::load_for_role(role).expect("bundled contract");
            for tool in [
                "write_file",
                "edit_file",
                "multi_edit",
                "apply_patch",
                "notebook_edit",
                "bash",
            ] {
                assert!(!contract.permits_tool(tool), "{role} may use `{tool}`");
            }
            assert!(contract.permits_tool("read_file"), "{role} cannot read");
        }
    }

    /// SAFE-11, gap-5a09e2: a role is restricted alike whichever provider
    /// runs it, because its restrictions are written once. A bundled YAML
    /// names no tool the role may not run; the loaded contract (what the
    /// tool policy enforces for in-process tool loops) forbids exactly the
    /// tools roko-std's role profile denies (what the task parser, graph
    /// dispatch and the Claude CLI tool menu apply), the implementer's web
    /// tools included (q-d5b61d).
    #[test]
    fn role_contracts_forbid_what_role_profiles_deny() {
        for asset in BUNDLED_CONTRACTS {
            let written: AgentContract =
                serde_json::from_str(asset.source).expect("parse the bundled asset");
            assert!(
                written.forbidden_tool_names().is_empty(),
                "{} names the tools its role may not run; roko-std's profile does",
                asset.path
            );
            let contract = AgentContract::load_for_role(asset.role).expect("bundled contract");
            let forbidden: std::collections::BTreeSet<String> =
                contract.forbidden_tool_names().into_iter().collect();
            let denied: std::collections::BTreeSet<String> =
                roko_std::denied_tools_for_role(asset.role)
                    .unwrap_or_default()
                    .iter()
                    .map(|tool| (*tool).to_string())
                    .collect();
            assert_eq!(forbidden, denied, "role `{}`", asset.role);
        }
    }
}
