//! Centralized timeout configuration.
//!
//! The operational timeouts roko reads live here so they can be tuned from
//! `roko.toml` without touching code. Each field has a default; the struct
//! derives `Default` via explicit `const fn` helpers for serde compatibility.
//! Keys that nothing read went to the loader's `REMOVED_CONFIG_KEYS`, so an
//! old file that sets one still loads, with a warning.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Centralized timeout configuration for all roko subsystems.
///
/// Serialized under `[timeouts]` in `roko.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeoutConfig {
    /// Agent dispatch wall-clock timeout (seconds; default 1800). A task
    /// that builds and verifies needs more than the former 600 (find-43768e).
    /// A task's `timeout_secs` overrides it, a retry after a timeout gets
    /// half as much again, and the stall watchdog (`[conductor]
    /// task_stall_secs`) ends a silent attempt sooner.
    #[serde(default = "default_agent_dispatch_secs")]
    pub agent_dispatch_secs: u64,

    /// Gate: compile step timeout (seconds).
    #[serde(default = "default_gate_compile_secs")]
    pub gate_compile_secs: u64,

    /// Gate: test step timeout (seconds).
    #[serde(default = "default_gate_test_secs")]
    pub gate_test_secs: u64,

    /// Gate: clippy step timeout (seconds).
    #[serde(default = "default_gate_clippy_secs")]
    pub gate_clippy_secs: u64,

    /// Single LLM call timeout (seconds).
    #[serde(default = "default_llm_call_secs")]
    pub llm_call_secs: u64,

    /// HTTP request timeout (seconds).
    #[serde(default = "default_http_request_secs")]
    pub http_request_secs: u64,

    /// Health check timeout (seconds).
    #[serde(default = "default_health_check_secs")]
    pub health_check_secs: u64,

    /// Total plan execution timeout (seconds).
    #[serde(default = "default_plan_total_secs")]
    pub plan_total_secs: u64,

    /// Tool execution wall-clock timeout (milliseconds). Applied to tool
    /// calls (bash, read, write, etc.) when no per-tool override is set.
    /// Replaces the previously-hardcoded `120_000` ms default scattered
    /// across `roko-std`, `roko-acp`, `roko-chain`, and tool definitions.
    /// An agent's tool calls get it unless they ask for their own
    /// (bug-c22bd9).
    #[serde(default = "default_tool_execution_ms")]
    pub tool_execution_ms: u64,

    /// The most a tool call may ask for with its own `timeout_ms` (`bash`,
    /// `run_tests`), in milliseconds (bug-c22bd9): a longer ask is cut to it.
    /// Default 600 000.
    #[serde(default = "default_tool_execution_max_ms")]
    pub tool_execution_max_ms: u64,
}

// ── Public named constants ────────────────────────────────────────────────
//
// These replace the magic `120` / `120_000` literals that were previously
// scattered across provider adapters, ACP bridge code, and tool defaults.
// Crates that cannot thread a full `TimeoutConfig` instance (e.g. in a
// `Default` impl) should reference these constants instead of hardcoding.

/// Default agent / LLM-call timeout in **seconds** (2 minutes).
///
/// The canonical "2-minute agent timeout" constant.  Referenced by
/// `TimeoutConfig::llm_call_secs`, provider adapters, dream runners,
/// and any production path that previously hardcoded `Duration::from_secs(120)`.
pub const DEFAULT_AGENT_TIMEOUT_SECS: u64 = 120;

/// Alias preserved for backward compatibility.
pub const DEFAULT_LLM_CALL_SECS: u64 = DEFAULT_AGENT_TIMEOUT_SECS;

/// Default agent / LLM-call timeout in **milliseconds** (2 minutes).
///
/// Millisecond counterpart of [`DEFAULT_AGENT_TIMEOUT_SECS`].  Used by
/// eval collectors, dream agent configs, SLA budgets, and cooldown filters
/// that previously hardcoded `120_000`.
pub const DEFAULT_AGENT_TIMEOUT_MS: u64 = DEFAULT_AGENT_TIMEOUT_SECS * 1_000;

/// The most a tool call may ask for with its own `timeout_ms`, in
/// **milliseconds** (10 minutes; bug-c22bd9).
pub const DEFAULT_TOOL_EXECUTION_MAX_MS: u64 = 600_000;

/// Default ACP / tool-execution request timeout in **milliseconds** (2 minutes).
///
/// Used by `TimeoutConfig::tool_execution_ms` and as the fallback for ACP
/// bridge `ToolContext` construction.
pub const DEFAULT_ACP_REQUEST_MS: u64 = DEFAULT_AGENT_TIMEOUT_MS;

// ── Default helpers (const fn for serde) ─────────────────────────────────

const fn default_agent_dispatch_secs() -> u64 {
    1800
}
const fn default_gate_compile_secs() -> u64 {
    600
}
const fn default_gate_test_secs() -> u64 {
    900
}
const fn default_gate_clippy_secs() -> u64 {
    300
}
const fn default_llm_call_secs() -> u64 {
    DEFAULT_LLM_CALL_SECS
}
const fn default_http_request_secs() -> u64 {
    30
}
const fn default_health_check_secs() -> u64 {
    3
}
const fn default_plan_total_secs() -> u64 {
    3_600
}
const fn default_tool_execution_ms() -> u64 {
    DEFAULT_ACP_REQUEST_MS
}
const fn default_tool_execution_max_ms() -> u64 {
    DEFAULT_TOOL_EXECUTION_MAX_MS
}

// ── Duration accessors ───────────────────────────────────────────────────

impl TimeoutConfig {
    /// Agent dispatch as [`Duration`].
    pub fn agent_dispatch(&self) -> Duration {
        Duration::from_secs(self.agent_dispatch_secs)
    }

    /// Gate compile as [`Duration`].
    pub fn gate_compile(&self) -> Duration {
        Duration::from_secs(self.gate_compile_secs)
    }

    /// Gate test as [`Duration`].
    pub fn gate_test(&self) -> Duration {
        Duration::from_secs(self.gate_test_secs)
    }

    /// Gate clippy as [`Duration`].
    pub fn gate_clippy(&self) -> Duration {
        Duration::from_secs(self.gate_clippy_secs)
    }

    /// LLM call as [`Duration`].
    pub fn llm_call(&self) -> Duration {
        Duration::from_secs(self.llm_call_secs)
    }

    /// HTTP request as [`Duration`].
    pub fn http_request(&self) -> Duration {
        Duration::from_secs(self.http_request_secs)
    }

    /// Health check as [`Duration`].
    pub fn health_check(&self) -> Duration {
        Duration::from_secs(self.health_check_secs)
    }

    /// Plan total as [`Duration`].
    pub fn plan_total(&self) -> Duration {
        Duration::from_secs(self.plan_total_secs)
    }

    /// Tool execution timeout as [`Duration`].
    ///
    /// Used as the wall-clock budget for tool calls (bash, read, write, etc.)
    /// when no per-tool override is present. Expressed in milliseconds because
    /// tool definitions use millisecond granularity.
    pub fn tool_execution(&self) -> Duration {
        Duration::from_millis(self.tool_execution_ms)
    }

    /// The most a tool call may ask for with its own `timeout_ms`, as
    /// [`Duration`] (bug-c22bd9).
    pub fn tool_execution_max(&self) -> Duration {
        Duration::from_millis(self.tool_execution_max_ms)
    }
}

impl Default for TimeoutConfig {
    fn default() -> Self {
        Self {
            agent_dispatch_secs: default_agent_dispatch_secs(),
            gate_compile_secs: default_gate_compile_secs(),
            gate_test_secs: default_gate_test_secs(),
            gate_clippy_secs: default_gate_clippy_secs(),
            llm_call_secs: default_llm_call_secs(),
            http_request_secs: default_http_request_secs(),
            health_check_secs: default_health_check_secs(),
            plan_total_secs: default_plan_total_secs(),
            tool_execution_ms: default_tool_execution_ms(),
            tool_execution_max_ms: default_tool_execution_max_ms(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sensible() {
        let cfg = TimeoutConfig::default();
        assert_eq!(cfg.agent_dispatch_secs, 1800);
        assert_eq!(cfg.gate_compile_secs, 600);
        assert_eq!(cfg.gate_test_secs, 900);
        assert_eq!(cfg.gate_clippy_secs, 300);
        assert_eq!(cfg.llm_call_secs, 120);
        assert_eq!(cfg.http_request_secs, 30);
        assert_eq!(cfg.health_check_secs, 3);
        assert_eq!(cfg.plan_total_secs, 3_600);
        assert_eq!(cfg.tool_execution_ms, 120_000);
        assert_eq!(cfg.tool_execution_max_ms, 600_000);
    }

    #[test]
    fn duration_accessors_match_secs() {
        let cfg = TimeoutConfig::default();
        assert_eq!(cfg.agent_dispatch(), Duration::from_secs(1800));
        assert_eq!(cfg.gate_compile(), Duration::from_secs(600));
        assert_eq!(cfg.gate_test(), Duration::from_secs(900));
        assert_eq!(cfg.gate_clippy(), Duration::from_secs(300));
        assert_eq!(cfg.llm_call(), Duration::from_secs(120));
        assert_eq!(cfg.http_request(), Duration::from_secs(30));
        assert_eq!(cfg.health_check(), Duration::from_secs(3));
        assert_eq!(cfg.plan_total(), Duration::from_secs(3_600));
        assert_eq!(cfg.tool_execution(), Duration::from_millis(120_000));
        assert_eq!(cfg.tool_execution_max(), Duration::from_millis(600_000));
    }

    #[test]
    fn serde_roundtrip() {
        let cfg = TimeoutConfig {
            agent_dispatch_secs: 900,
            gate_compile_secs: 180,
            gate_test_secs: 600,
            gate_clippy_secs: 90,
            llm_call_secs: 240,
            http_request_secs: 60,
            health_check_secs: 5,
            plan_total_secs: 7_200,
            tool_execution_ms: 60_000,
            tool_execution_max_ms: 300_000,
        };
        let toml_str = toml::to_string_pretty(&cfg).expect("serialize");
        let parsed: TimeoutConfig = toml::from_str(&toml_str).expect("deserialize");
        assert_eq!(cfg, parsed);
    }

    #[test]
    fn partial_toml_fills_defaults() {
        let toml_str = "agent_dispatch_secs = 1200\n";
        let parsed: TimeoutConfig = toml::from_str(toml_str).expect("deserialize partial");
        assert_eq!(parsed.agent_dispatch_secs, 1200);
        // Other fields should be defaults.
        assert_eq!(parsed.gate_compile_secs, 600);
        assert_eq!(parsed.plan_total_secs, 3_600);
    }

    #[test]
    fn empty_toml_yields_default() {
        let parsed: TimeoutConfig = toml::from_str("").expect("deserialize empty");
        assert_eq!(parsed, TimeoutConfig::default());
    }

    #[test]
    fn gate_timeouts_are_ordered() {
        let cfg = TimeoutConfig::default();
        // Clippy should be fastest, then compile, then test.
        assert!(cfg.gate_clippy_secs < cfg.gate_compile_secs);
        assert!(cfg.gate_compile_secs < cfg.gate_test_secs);
    }

    #[test]
    fn plan_total_exceeds_individual_timeouts() {
        let cfg = TimeoutConfig::default();
        assert!(cfg.plan_total_secs > cfg.agent_dispatch_secs);
        assert!(cfg.plan_total_secs > cfg.gate_test_secs);
    }
}
