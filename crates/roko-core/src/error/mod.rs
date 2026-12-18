//! Error types for the Roko kernel.
//!
//! `RokoError` is the single error type returned by all kernel-level operations.
//! It uses `thiserror` and is `#[non_exhaustive]` so new variants can be added
//! without breaking downstream impls.
//!
//! # Philosophy
//!
//! Anti-pattern: using `anyhow::Error` in public APIs erases error structure
//! and prevents callers from responding intelligently to specific failures.
//! Roko exposes typed errors at crate boundaries.
//!
//! # §41.a — Unified error taxonomy
//!
//! `RokoError` is the root enum spanning every subsystem. Subsystems return
//! their own strongly-typed errors internally, but at crate boundaries they
//! convert into `RokoError`. The [`RokoError::kind`] method returns a stable
//! [`ErrorKind`] discriminant suitable for metrics labels and retry tables.
//! [`RokoError::is_transient`] provides a first-cut classification for retry
//! policies (see §41.6 for the full policy layer).
//!
//! # Submodules
//!
//! - [`retry`] — [`RetryPolicy`](retry::RetryPolicy) and
//!   [`CircuitBreaker`](retry::CircuitBreaker) for transient-error handling.
//! - [`rpc`] — JSON-RPC error code mapping via [`RpcError`](rpc::RpcError).

pub mod retry;
pub(crate) mod rpc;

use crate::defaults::{
    DEFAULT_RATE_LIMIT_RETRY_ATTEMPTS, DEFAULT_RATE_LIMIT_RETRY_BASE_DELAY_MS,
    DEFAULT_RATE_LIMIT_RETRY_MAX_BACKOFF_MS, DEFAULT_TIMEOUT_RETRY_ATTEMPTS,
    DEFAULT_TIMEOUT_RETRY_BASE_DELAY_MS, DEFAULT_TIMEOUT_RETRY_MAX_BACKOFF_MS,
    DEFAULT_TRANSIENT_RETRY_ATTEMPTS, DEFAULT_TRANSIENT_RETRY_BASE_DELAY_MS,
    DEFAULT_TRANSIENT_RETRY_MAX_BACKOFF_MS,
};
use thiserror::Error;

/// A `Result` alias with `RokoError` as the default error type.
pub type Result<T, E = RokoError> = std::result::Result<T, E>;

/// Kernel-level error type. Returned by trait methods and core operations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum RokoError {
    /// A substrate failed to store or retrieve a signal.
    #[error("substrate error: {0}")]
    Store(String),

    /// Signal not found in the queried substrate.
    #[error("signal not found: {0}")]
    NotFound(crate::ContentHash),

    /// Failed to encode a signal's body (serde error).
    #[error("body encode error: {0}")]
    BodyEncode(String),

    /// Failed to decode a signal's body (wrong type or malformed).
    #[error("body decode error: {0}")]
    BodyDecode(String),

    /// A gate rejected its input with a reason.
    #[error("gate rejected: {0}")]
    Rejected(String),

    /// A budget was exceeded during composition or routing.
    #[error("budget exceeded: {dimension} (used {used}, limit {limit})")]
    BudgetExceeded {
        /// Which budget dimension was exceeded (e.g. "tokens", "signals", "bytes").
        dimension: &'static str,
        /// Amount actually consumed.
        used: usize,
        /// Budget limit.
        limit: usize,
    },

    /// An I/O error from a substrate backed by disk/network.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// A JSON serialization/deserialization error not specific to a body.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// Generic invalid-input error with human-readable detail.
    #[error("invalid input: {0}")]
    Invalid(String),

    // §41.1 — cross-subsystem variants
    /// Planning/plan-discovery failure.
    #[error("planning error: {0}")]
    Planning(String),

    /// Agent backend failure (Claude/Codex/Cursor/Ollama/OpenAI).
    #[error("agent error ({backend}): {message}")]
    Agent {
        /// Backend identifier (e.g. "claude", "codex", "ollama").
        backend: String,
        /// Human-readable error detail from the backend.
        message: String,
    },

    /// An agent run stopped at its turn cap (Claude CLI `error_max_turns`).
    ///
    /// Its partial work stays in the workspace, so a retry should raise the
    /// cap and resume rather than rerun the same cap from scratch.
    #[error(
        "agent turn cap reached ({backend}): stopped after {num_turns} turns at the \
         {limit}-turn cap; partial work remains in the workspace"
    )]
    TurnLimitReached {
        /// Backend identifier (e.g. "claude_cli").
        backend: String,
        /// Turn cap the attempt ran with.
        limit: u32,
        /// Turns the provider reported using.
        num_turns: u32,
    },

    /// Verify rejected with structured verdict detail (superset of existing `Rejected`).
    #[error("gate error ({gate}): {message}")]
    Verify {
        /// Verify identifier (e.g. "compile", "clippy", "test").
        gate: String,
        /// Verdict detail from the gate.
        message: String,
    },

    /// Tool invocation failure.
    #[error("tool error ({tool}): {message}")]
    Tool {
        /// Tool identifier (e.g. `read_file`, `shell`, `search`).
        tool: String,
        /// Human-readable error detail from the tool handler.
        message: String,
    },

    /// Chain / on-chain interaction failure.
    #[error("chain error: {0}")]
    Chain(String),

    /// Configuration load / parse error.
    #[error("config error: {0}")]
    Config(String),

    /// Transport (HTTP / RPC / WS) failure.
    #[error("transport error: {0}")]
    Transport(String),

    /// User-facing / user-input validation error (not a bug; user must fix).
    #[error("user error: {0}")]
    User(String),

    /// Timeout.
    #[error("timeout after {timeout_ms}ms: {operation}")]
    Timeout {
        /// The operation that timed out.
        operation: String,
        /// The elapsed time budget in milliseconds.
        timeout_ms: u64,
    },

    /// Cancelled by user / token.
    #[error("cancelled: {0}")]
    Cancelled(String),

    /// Permission denied by safety layer.
    #[error("permission denied: {0}")]
    PermissionDenied(String),

    /// Rate limit exceeded.
    #[error("rate limit: {0}")]
    RateLimited(String),

    /// Gateway pipeline error with preserved category and retry semantics.
    ///
    /// Maps losslessly from [`crate::foundation::GatewayError`] so callers
    /// can inspect the failure category and decide whether to retry.
    #[error("gateway error ({category}): {message}")]
    Gateway {
        /// Failure category: `"provider"`, `"budget"`, `"rate_limit"`,
        /// `"cache"`, `"cancelled"`, or `"convergence"`.
        category: &'static str,
        /// Whether retrying this error could succeed.
        retryable: bool,
        /// Human-readable error detail.
        message: String,
    },

    /// The harness stopped an attempt for a reason of its own: no provider
    /// failed, so a retry waits no provider backoff ([`HarnessStop`] says
    /// whether there is one). It reaches the Graph engine typed, so neither
    /// the engine nor the task's settlement reads its text (gap-4f5adb).
    #[error("harness stop ({stop}): {message}")]
    Harness {
        /// Why the harness stopped the attempt.
        stop: HarnessStop,
        /// Human-readable detail.
        message: String,
    },
}

/// Why the harness stopped an attempt ([`RokoError::Harness`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HarnessStop {
    /// No rung of the routing ladder can run the task: every rung's model
    /// failed its probe at plan start. Another attempt would be refused the
    /// same way, so the task is not retried; a resume runs it again.
    NoRung,
    /// The try used up its rung's spend or time allowance: the agent's
    /// failure on its rung, which the task retries at once.
    RungAllowance,
}

impl HarnessStop {
    /// The stop's stable name: `no_rung` or `rung_allowance`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoRung => "no_rung",
            Self::RungAllowance => "rung_allowance",
        }
    }

    /// Whether another attempt could get past the stop: a try that used up
    /// its rung's allowance can, a task no rung can run cannot.
    #[must_use]
    pub const fn retryable(self) -> bool {
        match self {
            Self::NoRung => false,
            Self::RungAllowance => true,
        }
    }
}

impl std::fmt::Display for HarnessStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl RokoError {
    /// Construct a body-encode error from any displayable cause.
    #[must_use]
    pub fn body_encode(err: impl std::fmt::Display) -> Self {
        Self::BodyEncode(err.to_string())
    }

    /// Construct a body-decode error from any displayable cause.
    #[must_use]
    pub fn body_decode(err: impl std::fmt::Display) -> Self {
        Self::BodyDecode(err.to_string())
    }

    /// Construct a substrate error from any displayable cause.
    #[must_use]
    pub fn substrate(err: impl std::fmt::Display) -> Self {
        Self::Store(err.to_string())
    }

    /// Construct an invalid-input error.
    #[must_use]
    pub fn invalid(msg: impl Into<String>) -> Self {
        Self::Invalid(msg.into())
    }

    // §41.1 — constructor helpers for cross-subsystem variants

    /// Construct an agent-backend error.
    #[must_use]
    pub fn agent(backend: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Agent {
            backend: backend.into(),
            message: message.into(),
        }
    }

    /// Construct a gate error with a structured verdict message.
    #[must_use]
    pub fn gate(gate: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Verify {
            gate: gate.into(),
            message: message.into(),
        }
    }

    /// Construct a tool invocation error.
    #[must_use]
    pub fn tool(tool: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Tool {
            tool: tool.into(),
            message: message.into(),
        }
    }

    /// Construct a chain/on-chain interaction error from any displayable cause.
    #[must_use]
    pub fn chain(err: impl std::fmt::Display) -> Self {
        Self::Chain(err.to_string())
    }

    /// Construct a configuration error from any displayable cause.
    #[must_use]
    pub fn config(err: impl std::fmt::Display) -> Self {
        Self::Config(err.to_string())
    }

    /// Construct a transport error (HTTP/RPC/WS) from any displayable cause.
    #[must_use]
    pub fn transport(err: impl std::fmt::Display) -> Self {
        Self::Transport(err.to_string())
    }

    /// Construct a user-facing / validation error.
    #[must_use]
    pub fn user(msg: impl Into<String>) -> Self {
        Self::User(msg.into())
    }

    /// Construct a timeout error.
    #[must_use]
    pub fn timeout(op: impl Into<String>, ms: u64) -> Self {
        Self::Timeout {
            operation: op.into(),
            timeout_ms: ms,
        }
    }

    /// Construct a cancellation error with a human-readable reason.
    #[must_use]
    pub fn cancelled(reason: impl Into<String>) -> Self {
        Self::Cancelled(reason.into())
    }

    /// The reason of a [`Self::Cancelled`] error that was turned into text,
    /// such as a graph node's error, or `None` for any other error's text: the
    /// work was stopped, not failed (bug-1d09e8).
    #[must_use]
    pub fn cancelled_reason(text: &str) -> Option<&str> {
        text.strip_prefix("cancelled: ")
    }

    /// Construct a permission-denied error.
    #[must_use]
    pub fn permission_denied(msg: impl Into<String>) -> Self {
        Self::PermissionDenied(msg.into())
    }

    /// Construct a rate-limit error.
    #[must_use]
    pub fn rate_limited(msg: impl Into<String>) -> Self {
        Self::RateLimited(msg.into())
    }

    /// Construct a planning error from any displayable cause.
    #[must_use]
    pub fn planning(err: impl std::fmt::Display) -> Self {
        Self::Planning(err.to_string())
    }

    /// Construct a gateway error with category and retry semantics.
    #[must_use]
    pub fn gateway(category: &'static str, retryable: bool, message: impl Into<String>) -> Self {
        Self::Gateway {
            category,
            retryable,
            message: message.into(),
        }
    }

    /// Construct the harness's stop of an attempt, for `message`.
    #[must_use]
    pub fn harness(stop: HarnessStop, message: impl Into<String>) -> Self {
        Self::Harness {
            stop,
            message: message.into(),
        }
    }

    /// Returns a stable discriminant suitable for metrics and retry tables.
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        match self {
            Self::Store(_) => ErrorKind::Store,
            Self::NotFound(_) => ErrorKind::NotFound,
            Self::BodyEncode(_) => ErrorKind::BodyEncode,
            Self::BodyDecode(_) => ErrorKind::BodyDecode,
            Self::Rejected(_) => ErrorKind::Rejected,
            Self::BudgetExceeded { .. } => ErrorKind::BudgetExceeded,
            Self::Io(_) => ErrorKind::Io,
            Self::Json(_) => ErrorKind::Json,
            Self::Invalid(_) => ErrorKind::Invalid,
            Self::Planning(_) => ErrorKind::Planning,
            Self::Agent { .. } | Self::TurnLimitReached { .. } => ErrorKind::Agent,
            Self::Verify { .. } => ErrorKind::Verify,
            Self::Tool { .. } => ErrorKind::Tool,
            Self::Chain(_) => ErrorKind::Chain,
            Self::Config(_) => ErrorKind::Config,
            Self::Transport(_) => ErrorKind::Transport,
            Self::User(_) => ErrorKind::User,
            Self::Timeout { .. } => ErrorKind::Timeout,
            Self::Cancelled(_) => ErrorKind::Cancelled,
            Self::PermissionDenied(_) => ErrorKind::PermissionDenied,
            Self::RateLimited(_) => ErrorKind::RateLimited,
            Self::Gateway { .. } => ErrorKind::Gateway,
            Self::Harness { .. } => ErrorKind::Harness,
        }
    }

    /// Indicates whether retrying this error could succeed.
    ///
    /// - **Transient**: `Timeout`, `RateLimited`, `Io`, `Transport`, `Chain`,
    ///   `Store`, `Agent` -- retry may succeed under a backoff policy.
    /// - **Permanent**: `NotFound`, `Rejected`, `Invalid`, `User`,
    ///   `PermissionDenied`, `BudgetExceeded`, `BodyEncode`, `BodyDecode`,
    ///   `Json`, `Config`, `Planning`, `Verify`, `Tool`, `Cancelled` -- retry
    ///   will not succeed without caller intervention.
    /// - **Gateway**: uses the per-instance `retryable` field set during
    ///   `GatewayError` conversion (provider/rate-limit/cache errors are
    ///   retryable; budget/cancelled/convergence errors are not).
    /// - **Harness**: never transient: no backoff gets past a harness stop.
    ///   Whether another attempt can is [`HarnessStop::retryable`].
    #[must_use]
    pub const fn is_transient(&self) -> bool {
        match self {
            Self::Gateway { retryable, .. } => *retryable,
            _ => self.kind().is_transient(),
        }
    }

    /// Returns the recommended retry policy for this error, or `None` if the
    /// error is permanent and should not be retried.
    ///
    /// Transient errors each get a tuned policy:
    /// - `RateLimited`: aggressive backoff (longer base, 5 attempts)
    /// - `Timeout`: moderate backoff (3 attempts)
    /// - `Io`, `Transport`, `Chain`, `Store`: standard backoff (3 attempts)
    /// - `Agent`: standard backoff (3 attempts)
    #[must_use]
    pub fn retry_policy(&self) -> Option<retry::RetryPolicy> {
        self.kind().retry_policy()
    }

    /// Maps this error to a log level string suitable for structured logging.
    ///
    /// - `"error"` -- permanent failures, permission denied, budget exceeded
    /// - `"warn"`  -- transient failures that will be retried
    /// - `"info"`  -- cancellations, user errors (expected flow)
    #[must_use]
    pub const fn log_level(&self) -> &'static str {
        self.kind().log_level()
    }

    /// How long the provider asked the caller to wait before a retry, when
    /// the error's text carries it (backlog 1117): `retry after 2000 ms`, as
    /// a rate limit renders, or `retry after 30s`, as a long retry-after
    /// does.
    #[must_use]
    pub fn retry_after(&self) -> Option<std::time::Duration> {
        parse_retry_after(&self.to_string())
    }
}

/// The first `retry after <n> ms` or `retry after <n>s` in `text`.
fn parse_retry_after(text: &str) -> Option<std::time::Duration> {
    const MARKER: &str = "retry after ";
    let lower = text.to_ascii_lowercase();
    lower.match_indices(MARKER).find_map(|(at, _)| {
        let rest = &lower[at + MARKER.len()..];
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        let amount: u64 = rest[..digits].parse().ok()?;
        let unit = rest[digits..].trim_start();
        if unit.starts_with("ms") {
            Some(std::time::Duration::from_millis(amount))
        } else if unit.starts_with('s') {
            Some(std::time::Duration::from_secs(amount))
        } else {
            None
        }
    })
}

/// Stable discriminant — maps variants to a flat set of error kinds for
/// metrics and retry decisions.
///
/// This enum is `#[non_exhaustive]` so new kinds can be added without breaking
/// downstream matches. It implements `Serialize`/`Deserialize` for transport
/// across crate boundaries (e.g. RPC error mapping, metrics sinks).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum ErrorKind {
    /// See [`RokoError::Store`].
    Store,
    /// See [`RokoError::NotFound`].
    NotFound,
    /// See [`RokoError::BodyEncode`].
    BodyEncode,
    /// See [`RokoError::BodyDecode`].
    BodyDecode,
    /// See [`RokoError::Rejected`].
    Rejected,
    /// See [`RokoError::BudgetExceeded`].
    BudgetExceeded,
    /// See [`RokoError::Io`].
    Io,
    /// See [`RokoError::Json`].
    Json,
    /// See [`RokoError::Invalid`].
    Invalid,
    /// See [`RokoError::Planning`].
    Planning,
    /// See [`RokoError::Agent`].
    Agent,
    /// See [`RokoError::Verify`].
    Verify,
    /// See [`RokoError::Tool`].
    Tool,
    /// See [`RokoError::Chain`].
    Chain,
    /// See [`RokoError::Config`].
    Config,
    /// See [`RokoError::Transport`].
    Transport,
    /// See [`RokoError::User`].
    User,
    /// See [`RokoError::Timeout`].
    Timeout,
    /// See [`RokoError::Cancelled`].
    Cancelled,
    /// See [`RokoError::PermissionDenied`].
    PermissionDenied,
    /// See [`RokoError::RateLimited`].
    RateLimited,
    /// See [`RokoError::Gateway`].
    Gateway,
    /// See [`RokoError::Harness`].
    Harness,
}

impl ErrorKind {
    /// A stable string label suitable for metrics (`snake_case`).
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Store => "substrate",
            Self::NotFound => "not_found",
            Self::BodyEncode => "body_encode",
            Self::BodyDecode => "body_decode",
            Self::Rejected => "rejected",
            Self::BudgetExceeded => "budget_exceeded",
            Self::Io => "io",
            Self::Json => "json",
            Self::Invalid => "invalid",
            Self::Planning => "planning",
            Self::Agent => "agent",
            Self::Verify => "gate",
            Self::Tool => "tool",
            Self::Chain => "chain",
            Self::Config => "config",
            Self::Transport => "transport",
            Self::User => "user",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
            Self::PermissionDenied => "permission_denied",
            Self::RateLimited => "rate_limited",
            Self::Gateway => "gateway",
            Self::Harness => "harness",
        }
    }

    /// Whether this kind represents a transient failure that retrying may
    /// resolve. See [`RokoError::is_transient`] for the full contract.
    #[must_use]
    pub const fn is_transient(&self) -> bool {
        match self {
            // Transient -- retry under backoff may succeed.
            Self::Timeout
            | Self::RateLimited
            | Self::Io
            | Self::Transport
            | Self::Chain
            | Self::Store
            | Self::Agent => true,

            // Mixed -- gateway errors carry per-instance retryability;
            // at the kind level we default to transient.
            Self::Gateway => true,

            // Permanent -- caller must change input or give up.
            Self::NotFound
            | Self::Rejected
            | Self::Invalid
            | Self::User
            | Self::PermissionDenied
            | Self::BudgetExceeded
            | Self::BodyEncode
            | Self::BodyDecode
            | Self::Json
            | Self::Config
            | Self::Planning
            | Self::Verify
            | Self::Tool
            | Self::Cancelled
            | Self::Harness => false,
        }
    }

    /// Returns the recommended [`RetryPolicy`](retry::RetryPolicy) for this
    /// error kind, or `None` if the error is permanent.
    #[must_use]
    pub fn retry_policy(&self) -> Option<retry::RetryPolicy> {
        if !self.is_transient() {
            return None;
        }
        Some(match self {
            // Rate limits: longer base delay, more attempts.
            Self::RateLimited => retry::RetryPolicy::new(
                DEFAULT_RATE_LIMIT_RETRY_ATTEMPTS,
                DEFAULT_RATE_LIMIT_RETRY_BASE_DELAY_MS,
                DEFAULT_RATE_LIMIT_RETRY_MAX_BACKOFF_MS,
                true,
            ),
            // Timeouts: moderate.
            Self::Timeout => retry::RetryPolicy::new(
                DEFAULT_TIMEOUT_RETRY_ATTEMPTS,
                DEFAULT_TIMEOUT_RETRY_BASE_DELAY_MS,
                DEFAULT_TIMEOUT_RETRY_MAX_BACKOFF_MS,
                true,
            ),
            // Everything else transient: standard.
            _ => retry::RetryPolicy::new(
                DEFAULT_TRANSIENT_RETRY_ATTEMPTS,
                DEFAULT_TRANSIENT_RETRY_BASE_DELAY_MS,
                DEFAULT_TRANSIENT_RETRY_MAX_BACKOFF_MS,
                true,
            ),
        })
    }

    /// Maps this error kind to a log level string.
    ///
    /// - `"error"` -- permanent failures that indicate bugs or hard stops
    /// - `"warn"`  -- transient failures that will be retried
    /// - `"info"`  -- cancellations, user errors (expected control flow)
    #[must_use]
    pub const fn log_level(&self) -> &'static str {
        match self {
            // Expected flow -- user-initiated or informational.
            Self::Cancelled | Self::User => "info",
            // Transient -- will be retried, warn operators. A harness stop
            // is the run's own policy at work.
            Self::Timeout
            | Self::RateLimited
            | Self::Io
            | Self::Transport
            | Self::Chain
            | Self::Store
            | Self::Agent
            | Self::Gateway
            | Self::Harness => "warn",
            // Permanent -- something is wrong and needs attention.
            Self::NotFound
            | Self::Rejected
            | Self::Invalid
            | Self::PermissionDenied
            | Self::BudgetExceeded
            | Self::BodyEncode
            | Self::BodyDecode
            | Self::Json
            | Self::Config
            | Self::Planning
            | Self::Verify
            | Self::Tool => "error",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_is_useful() {
        let e = RokoError::Rejected("no way".into());
        assert!(format!("{e}").contains("no way"));
    }

    /// backlog 1117: both forms in which a provider's retry-after reaches
    /// an error.
    #[test]
    fn retry_after_reads_both_message_forms() {
        use std::time::Duration;

        let limited = RokoError::agent("openai", "rate limited; retry after 2000 ms");
        assert_eq!(limited.retry_after(), Some(Duration::from_millis(2_000)));
        let long = RokoError::gateway("provider", true, "slow down (retry after 3600s)");
        assert_eq!(long.retry_after(), Some(Duration::from_secs(3_600)));
        let unparsed = [
            RokoError::agent("openai", "rate limited"),
            RokoError::agent("cli", "retry after a pause"),
        ];
        for error in unparsed {
            assert_eq!(error.retry_after(), None, "{error}");
        }
    }

    #[test]
    fn budget_exceeded_includes_dimension() {
        let e = RokoError::BudgetExceeded {
            dimension: "tokens",
            used: 100,
            limit: 50,
        };
        let msg = format!("{e}");
        assert!(msg.contains("tokens"));
        assert!(msg.contains("100"));
        assert!(msg.contains("50"));
    }

    #[test]
    fn constructors_preserve_message() {
        let e = RokoError::body_decode("bad json");
        assert!(matches!(e, RokoError::BodyDecode(s) if s == "bad json"));
    }

    // §41 tests

    /// Build one example `RokoError` for each `ErrorKind` variant, and assert
    /// that `.kind()` reports the matching discriminant. This is the exhaustive
    /// coverage check called out in the spec.
    #[test]
    fn kind_covers_all_variants() {
        // Force exhaustive matching on `ErrorKind` so that adding a new kind
        // breaks this test until it is covered here.
        fn example(kind: ErrorKind) -> RokoError {
            match kind {
                ErrorKind::Store => RokoError::substrate("down"),
                ErrorKind::NotFound => RokoError::NotFound(crate::ContentHash([0; 32])),
                ErrorKind::BodyEncode => RokoError::body_encode("bad"),
                ErrorKind::BodyDecode => RokoError::body_decode("bad"),
                ErrorKind::Rejected => RokoError::Rejected("nope".into()),
                ErrorKind::BudgetExceeded => RokoError::BudgetExceeded {
                    dimension: "tokens",
                    used: 10,
                    limit: 5,
                },
                ErrorKind::Io => {
                    RokoError::Io(std::io::Error::new(std::io::ErrorKind::Other, "oops"))
                }
                ErrorKind::Json => {
                    RokoError::Json(serde_json::from_str::<serde_json::Value>("{ bad").unwrap_err())
                }
                ErrorKind::Invalid => RokoError::invalid("bad input"),
                ErrorKind::Planning => RokoError::planning("no plan"),
                ErrorKind::Agent => RokoError::agent("claude", "rate-limited"),
                ErrorKind::Verify => RokoError::gate("compile", "failed"),
                ErrorKind::Tool => RokoError::tool("read_file", "not found"),
                ErrorKind::Chain => RokoError::chain("rpc down"),
                ErrorKind::Config => RokoError::config("bad toml"),
                ErrorKind::Transport => RokoError::transport("dns"),
                ErrorKind::User => RokoError::user("please fix"),
                ErrorKind::Timeout => RokoError::timeout("compile", 30_000),
                ErrorKind::Cancelled => RokoError::cancelled("user ctrl-c"),
                ErrorKind::PermissionDenied => RokoError::permission_denied("no fs write"),
                ErrorKind::RateLimited => RokoError::rate_limited("429"),
                ErrorKind::Gateway => RokoError::gateway("provider", true, "model down"),
                ErrorKind::Harness => RokoError::harness(HarnessStop::NoRung, "no rung"),
            }
        }

        let all = [
            ErrorKind::Store,
            ErrorKind::NotFound,
            ErrorKind::BodyEncode,
            ErrorKind::BodyDecode,
            ErrorKind::Rejected,
            ErrorKind::BudgetExceeded,
            ErrorKind::Io,
            ErrorKind::Json,
            ErrorKind::Invalid,
            ErrorKind::Planning,
            ErrorKind::Agent,
            ErrorKind::Verify,
            ErrorKind::Tool,
            ErrorKind::Chain,
            ErrorKind::Config,
            ErrorKind::Transport,
            ErrorKind::User,
            ErrorKind::Timeout,
            ErrorKind::Cancelled,
            ErrorKind::PermissionDenied,
            ErrorKind::RateLimited,
            ErrorKind::Gateway,
            ErrorKind::Harness,
        ];

        for kind in all {
            let err = example(kind);
            assert_eq!(err.kind(), kind, "mismatch for {kind:?}");
        }
    }

    #[test]
    fn error_kind_as_str_stable() {
        assert_eq!(ErrorKind::Store.as_str(), "substrate");
        assert_eq!(ErrorKind::NotFound.as_str(), "not_found");
        assert_eq!(ErrorKind::BodyEncode.as_str(), "body_encode");
        assert_eq!(ErrorKind::BodyDecode.as_str(), "body_decode");
        assert_eq!(ErrorKind::Rejected.as_str(), "rejected");
        assert_eq!(ErrorKind::BudgetExceeded.as_str(), "budget_exceeded");
        assert_eq!(ErrorKind::Io.as_str(), "io");
        assert_eq!(ErrorKind::Json.as_str(), "json");
        assert_eq!(ErrorKind::Invalid.as_str(), "invalid");
        assert_eq!(ErrorKind::Planning.as_str(), "planning");
        assert_eq!(ErrorKind::Agent.as_str(), "agent");
        assert_eq!(ErrorKind::Verify.as_str(), "gate");
        assert_eq!(ErrorKind::Tool.as_str(), "tool");
        assert_eq!(ErrorKind::Chain.as_str(), "chain");
        assert_eq!(ErrorKind::Config.as_str(), "config");
        assert_eq!(ErrorKind::Transport.as_str(), "transport");
        assert_eq!(ErrorKind::User.as_str(), "user");
        assert_eq!(ErrorKind::Timeout.as_str(), "timeout");
        assert_eq!(ErrorKind::Cancelled.as_str(), "cancelled");
        assert_eq!(ErrorKind::PermissionDenied.as_str(), "permission_denied");
        assert_eq!(ErrorKind::RateLimited.as_str(), "rate_limited");
        assert_eq!(ErrorKind::Gateway.as_str(), "gateway");
        assert_eq!(ErrorKind::Harness.as_str(), "harness");
    }

    /// gap-4f5adb: a harness stop is typed, says which stop it is, and is no
    /// transient failure, whether or not another attempt can get past it.
    #[test]
    fn a_harness_stop_says_which_stop_and_whether_a_retry_can_pass_it() {
        let spent = RokoError::harness(HarnessStop::RungAllowance, "spent $0.50");
        assert_eq!(spent.kind(), ErrorKind::Harness);
        assert_eq!(
            spent.to_string(),
            "harness stop (rung_allowance): spent $0.50"
        );
        assert!(!spent.is_transient());
        assert!(HarnessStop::RungAllowance.retryable());
        let refused = RokoError::harness(HarnessStop::NoRung, "every rung failed its probe");
        assert_eq!(
            refused.to_string(),
            "harness stop (no_rung): every rung failed its probe"
        );
        assert!(!refused.is_transient());
        assert!(!HarnessStop::NoRung.retryable());
        assert_eq!(
            serde_json::to_string(&HarnessStop::RungAllowance).expect("serialize"),
            "\"rung_allowance\""
        );
    }

    #[test]
    fn is_transient_classifies_timeout_as_transient() {
        assert!(RokoError::timeout("compile", 1_000).is_transient());
    }

    #[test]
    fn is_transient_classifies_not_found_as_permanent() {
        let err = RokoError::NotFound(crate::ContentHash([0; 32]));
        assert!(!err.is_transient());
    }

    #[test]
    fn is_transient_classifies_rate_limited_as_transient() {
        assert!(RokoError::rate_limited("429 too many").is_transient());
    }

    #[test]
    fn is_transient_classifies_user_as_permanent() {
        assert!(!RokoError::user("fix your config").is_transient());
    }

    #[test]
    fn constructors_populate_fields() {
        let err = RokoError::agent("claude", "rate-limited");
        assert_eq!(err.kind(), ErrorKind::Agent);
        match err {
            RokoError::Agent { backend, message } => {
                assert_eq!(backend, "claude");
                assert_eq!(message, "rate-limited");
            }
            _ => panic!("wrong variant"),
        }

        let err = RokoError::gate("compile", "boom");
        assert_eq!(err.kind(), ErrorKind::Verify);
        match err {
            RokoError::Verify { gate, message } => {
                assert_eq!(gate, "compile");
                assert_eq!(message, "boom");
            }
            _ => panic!("wrong variant"),
        }

        let err = RokoError::tool("shell", "exit 1");
        assert_eq!(err.kind(), ErrorKind::Tool);
        match err {
            RokoError::Tool { tool, message } => {
                assert_eq!(tool, "shell");
                assert_eq!(message, "exit 1");
            }
            _ => panic!("wrong variant"),
        }

        let err = RokoError::timeout("compile", 5_000);
        assert_eq!(err.kind(), ErrorKind::Timeout);
        match err {
            RokoError::Timeout {
                operation,
                timeout_ms,
            } => {
                assert_eq!(operation, "compile");
                assert_eq!(timeout_ms, 5_000);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn display_contains_component_name() {
        let err = RokoError::agent("claude", "rate-limited");
        let msg = format!("{err}");
        assert!(msg.contains("claude"), "display missing backend: {msg}");
        assert!(
            msg.contains("rate-limited"),
            "display missing message: {msg}"
        );

        let err = RokoError::gate("compile", "boom");
        let msg = format!("{err}");
        assert!(msg.contains("compile"), "display missing gate: {msg}");

        let err = RokoError::tool("read_file", "enoent");
        let msg = format!("{err}");
        assert!(msg.contains("read_file"), "display missing tool: {msg}");

        let err = RokoError::timeout("step", 1_234);
        let msg = format!("{err}");
        assert!(msg.contains("1234"), "display missing timeout_ms: {msg}");
        assert!(msg.contains("step"), "display missing operation: {msg}");
    }

    #[test]
    fn json_roundtrip_of_error_kind() {
        let kinds = [
            ErrorKind::Store,
            ErrorKind::NotFound,
            ErrorKind::Agent,
            ErrorKind::Verify,
            ErrorKind::Tool,
            ErrorKind::Timeout,
            ErrorKind::RateLimited,
            ErrorKind::PermissionDenied,
        ];
        for kind in kinds {
            let s = serde_json::to_string(&kind).expect("serialize");
            let back: ErrorKind = serde_json::from_str(&s).expect("deserialize");
            assert_eq!(back, kind);
        }
    }

    // §41.6 — retry_policy tests

    #[test]
    fn retry_policy_returns_none_for_permanent_errors() {
        let permanent = [
            ErrorKind::NotFound,
            ErrorKind::Rejected,
            ErrorKind::Invalid,
            ErrorKind::User,
            ErrorKind::PermissionDenied,
            ErrorKind::BudgetExceeded,
            ErrorKind::BodyEncode,
            ErrorKind::BodyDecode,
            ErrorKind::Json,
            ErrorKind::Config,
            ErrorKind::Planning,
            ErrorKind::Verify,
            ErrorKind::Tool,
            ErrorKind::Cancelled,
            ErrorKind::Harness,
        ];
        for kind in permanent {
            assert!(
                kind.retry_policy().is_none(),
                "{kind:?} should have no retry policy"
            );
        }
    }

    #[test]
    fn retry_policy_returns_some_for_transient_errors() {
        let transient = [
            ErrorKind::Timeout,
            ErrorKind::RateLimited,
            ErrorKind::Io,
            ErrorKind::Transport,
            ErrorKind::Chain,
            ErrorKind::Store,
            ErrorKind::Agent,
            ErrorKind::Gateway,
        ];
        for kind in transient {
            assert!(
                kind.retry_policy().is_some(),
                "{kind:?} should have a retry policy"
            );
        }
    }

    #[test]
    fn retry_policy_rate_limited_has_higher_attempts() {
        let rl = ErrorKind::RateLimited.retry_policy().unwrap();
        let io = ErrorKind::Io.retry_policy().unwrap();
        assert!(
            rl.max_attempts() > io.max_attempts(),
            "rate-limited should have more attempts than io"
        );
    }

    #[test]
    fn retry_policy_uses_default_constants() {
        assert_eq!(
            ErrorKind::RateLimited.retry_policy().unwrap(),
            retry::RetryPolicy::new(
                DEFAULT_RATE_LIMIT_RETRY_ATTEMPTS,
                DEFAULT_RATE_LIMIT_RETRY_BASE_DELAY_MS,
                DEFAULT_RATE_LIMIT_RETRY_MAX_BACKOFF_MS,
                true,
            )
        );
        assert_eq!(
            ErrorKind::Timeout.retry_policy().unwrap(),
            retry::RetryPolicy::new(
                DEFAULT_TIMEOUT_RETRY_ATTEMPTS,
                DEFAULT_TIMEOUT_RETRY_BASE_DELAY_MS,
                DEFAULT_TIMEOUT_RETRY_MAX_BACKOFF_MS,
                true,
            )
        );
        assert_eq!(
            ErrorKind::Io.retry_policy().unwrap(),
            retry::RetryPolicy::new(
                DEFAULT_TRANSIENT_RETRY_ATTEMPTS,
                DEFAULT_TRANSIENT_RETRY_BASE_DELAY_MS,
                DEFAULT_TRANSIENT_RETRY_MAX_BACKOFF_MS,
                true,
            )
        );
    }

    #[test]
    fn retry_policy_via_roko_error() {
        let err = RokoError::timeout("compile", 5_000);
        assert!(err.retry_policy().is_some());

        let err = RokoError::user("bad input");
        assert!(err.retry_policy().is_none());
    }

    // §41.6 — log_level tests

    #[test]
    fn log_level_classifies_all_kinds() {
        // Transient -> warn
        assert_eq!(ErrorKind::Timeout.log_level(), "warn");
        assert_eq!(ErrorKind::RateLimited.log_level(), "warn");
        assert_eq!(ErrorKind::Io.log_level(), "warn");
        assert_eq!(ErrorKind::Transport.log_level(), "warn");
        assert_eq!(ErrorKind::Chain.log_level(), "warn");
        assert_eq!(ErrorKind::Store.log_level(), "warn");
        assert_eq!(ErrorKind::Agent.log_level(), "warn");

        // Expected flow -> info
        assert_eq!(ErrorKind::Cancelled.log_level(), "info");
        assert_eq!(ErrorKind::User.log_level(), "info");

        // Permanent -> error
        assert_eq!(ErrorKind::NotFound.log_level(), "error");
        assert_eq!(ErrorKind::Rejected.log_level(), "error");
        assert_eq!(ErrorKind::BudgetExceeded.log_level(), "error");
        assert_eq!(ErrorKind::Config.log_level(), "error");
        assert_eq!(ErrorKind::PermissionDenied.log_level(), "error");
    }

    #[test]
    fn log_level_via_roko_error() {
        assert_eq!(RokoError::timeout("x", 1).log_level(), "warn");
        assert_eq!(RokoError::cancelled("ctrl-c").log_level(), "info");
        assert_eq!(RokoError::invalid("bad").log_level(), "error");
    }

    /// bug-1d09e8: a cancellation is told apart once it is only text, as a
    /// graph node keeps its error; no other error's text passes for one.
    #[test]
    fn a_cancellation_is_told_apart_by_its_text() {
        let text = RokoError::cancelled("its plan run is stopping").to_string();
        assert_eq!(
            RokoError::cancelled_reason(&text),
            Some("its plan run is stopping")
        );
        for other in [
            RokoError::timeout("cancelled: x", 1),
            RokoError::invalid("cancelled: x"),
            RokoError::user("the task was cancelled"),
        ] {
            assert_eq!(
                RokoError::cancelled_reason(&other.to_string()),
                None,
                "{other}"
            );
        }
    }

    #[test]
    fn gateway_retryable_instance_overrides_kind() {
        // Transient gateway error (provider failure).
        let transient = RokoError::gateway("provider", true, "model down");
        assert!(transient.is_transient());
        assert_eq!(transient.kind(), ErrorKind::Gateway);

        // Permanent gateway error (budget exceeded).
        let permanent = RokoError::gateway("budget", false, "budget exceeded: max 1.0 USD");
        assert!(!permanent.is_transient());
        assert_eq!(permanent.kind(), ErrorKind::Gateway);
    }

    #[test]
    fn gateway_error_display_includes_category() {
        let err = RokoError::gateway("provider", true, "model timeout");
        let msg = format!("{err}");
        assert!(msg.contains("provider"), "display missing category: {msg}");
        assert!(
            msg.contains("model timeout"),
            "display missing message: {msg}"
        );
    }

    #[test]
    fn gateway_error_from_all_variants() {
        use crate::foundation::GatewayError;

        let cases: Vec<(GatewayError, &str, bool)> = vec![
            (GatewayError::ProviderError("down".into()), "provider", true),
            (
                GatewayError::BudgetExceeded {
                    detail: "max".into(),
                },
                "budget",
                false,
            ),
            (
                GatewayError::RateLimited {
                    retry_after_ms: Some(1000),
                },
                "rate_limit",
                true,
            ),
            (GatewayError::CacheError("corrupt".into()), "cache", true),
            (GatewayError::Cancelled, "cancelled", false),
            (
                GatewayError::ConvergenceDetected { consecutive: 3 },
                "convergence",
                false,
            ),
        ];

        for (gw_err, expected_category, expected_retryable) in cases {
            let roko_err: RokoError = gw_err.into();
            match &roko_err {
                RokoError::Gateway {
                    category,
                    retryable,
                    ..
                } => {
                    assert_eq!(
                        *category, expected_category,
                        "category mismatch for {expected_category}"
                    );
                    assert_eq!(
                        *retryable, expected_retryable,
                        "retryable mismatch for {expected_category}"
                    );
                }
                other => panic!("expected Gateway variant, got: {other:?}"),
            }
        }
    }
}
