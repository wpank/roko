//! Filesystem-backed [`Store`](roko_core::Store).
//!
//! `FileSubstrate` persists signals to an append-only JSONL log under a
//! directory (typically `.roko/signals/`). It keeps an in-memory index of
//! all live signals for fast querying, and rebuilds that index from the log
//! on startup.
//!
//! # Why JSONL + in-memory?
//!
//! - **Append-only** writes are crash-safe: if the process dies mid-write,
//!   worst case is a partial last line that we skip on replay.
//! - **JSONL** is human-readable, grep-able, diff-able — helpful for debugging
//!   and for users inspecting their `.roko/` directory.
//! - **In-memory index** gives us the same query latency as `MemorySubstrate`.
//!   Memory cost is low: tens of MB per million signals.
//!
//! When workload grows beyond in-memory capacity, we can swap in a different
//! backend (`SQLite`, `sled`) behind the same `Store` trait — the callers
//! won't change.

/// Shared atomic-write helpers (write-tmp-rename pattern).
pub mod atomic;
/// Archive-backed [`ColdStore`](roko_core::ColdStore) for aged-out signals.
pub mod cold_substrate;
/// Cross-platform disk space checker and runtime monitor.
pub mod disk;
pub mod file_substrate;
pub mod jsonl_tail;
/// The `.roko/` layout catalog, which lives in roko-core.
pub use roko_core::layout;
pub mod log_rotation;
pub mod observability;
pub mod retention;
pub mod run_index;
pub mod target_cleanup;
/// roko-core's child-test support, shared by path: run one test in a child
/// process and check that it ran.
#[cfg(test)]
#[path = "../../roko-core/src/test_child.rs"]
mod test_child;
pub mod tool_audit;
pub mod trace_sink;
/// Where a workspace keeps its plans: `plans/`, or the legacy `.roko/plans/`.
pub mod workspace_plans;

pub use atomic::{
    atomic_write_bytes, atomic_write_json, lock_sibling, read_json_or_default_strict,
    read_json_or_default_strict_bounded, sibling_lock_path, with_locked_json_transaction,
    with_locked_json_transaction_bounded,
};
pub use cold_substrate::{ArchiveColdSubstrate, SubstrateMigrator};
pub use disk::{
    DiskError, DiskMonitor, DiskPressureLevel, DiskStatus, DiskUsage, DiskWarning,
    available_disk_mb, get_disk_usage,
};
pub use file_substrate::FileSubstrate;
pub use layout::{LayoutVersion, RokoLayout};
pub use observability::{
    CorrelationQuery, CorrelationResult, FsObservabilitySinks, MAX_METRIC_CARDINALITY,
    RetentionPolicy, RunScrubber, SinkTelemetry, SinkTelemetrySnapshot, validate_cardinality,
    validate_metric_key,
};
pub use target_cleanup::{
    CacheCandidateKind, CacheCleanupCandidate, CacheCleanupPolicy, CacheCleanupReport,
    ColdBuildRisk, ProtectedCachePath, TargetDir, cleanup_workspace_caches, scan_target_dirs,
};
pub use tool_audit::{AuditLine, ScrubAuditAdapter, ToolAuditLog};
pub use trace_sink::{JsonlTraceSink, TraceSinkHealth, default_trace_sink};
