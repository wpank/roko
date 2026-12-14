//! The report of a one-task `roko run`: [`WorkflowRunReport`] with its
//! per-gate [`GateOutcome`]s.
//!
//! roko-cli's `run.rs` builds it from the one-task plan run, `roko run`
//! reports from it (`commands/run_cmd.rs`) and serve's runtime reads it
//! (`serve_runtime.rs`). It is not a run record: what persists a run is
//! `.roko/runs/<run>/manifest.json` (roko-cli's
//! `graph_execution/run_manifest.rs`), the run's `attempts.jsonl` and the
//! Graph checkpoint under `.roko/state/graph/<plan>/`.

use roko_core::runtime_event::RuntimeEventEnvelope;
use serde::{Deserialize, Serialize};

/// Canonical workflow outcome, re-exported from `roko-core`.
pub use roko_core::runtime_event::WorkflowOutcome;

/// Per-gate result included in a workflow run report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateOutcome {
    /// Gate name.
    pub name: String,
    /// Whether the gate passed.
    pub passed: bool,
    /// Optional gate output or failure details.
    pub output: Option<String>,
    /// Gate runtime in milliseconds.
    pub duration_ms: u64,
}

/// Summary returned after a workflow run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowRunReport {
    /// Workflow run id.
    pub run_id: String,
    /// Whether the workflow completed successfully.
    pub success: bool,
    /// Primary model used by the workflow.
    pub model: String,
    /// Provider used for the primary model, when known.
    pub provider: Option<String>,
    /// Short summary of the prompt.
    pub prompt_summary: String,
    /// Final workflow output.
    pub output: String,
    /// Number of agent turns used.
    pub agent_turns: u32,
    /// Total tokens used (sum of input + output; retained for backward compat).
    pub token_usage: u64,
    /// Input tokens used (prompt/context).
    #[serde(default)]
    pub input_tokens: u64,
    /// Output tokens used (completion/generation).
    #[serde(default)]
    pub output_tokens: u64,
    /// Cache-read tokens (prompt tokens served from cache).
    #[serde(default)]
    pub cache_read_tokens: u64,
    /// Total cost, when known.
    pub cost: Option<f64>,
    /// Total runtime in seconds.
    pub duration_secs: f64,
    /// Gate outcomes collected during the run.
    pub gates: Vec<GateOutcome>,
    /// Runtime events emitted during the run.
    pub events: Vec<RuntimeEventEnvelope>,
    /// Last checkpoint path, when one was written.
    pub checkpoint_path: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_outcome_serde() {
        let gate = GateOutcome {
            name: "compile".to_string(),
            passed: true,
            output: None,
            duration_ms: 42,
        };
        let json = serde_json::to_string(&gate).unwrap();
        let back: GateOutcome = serde_json::from_str(&json).unwrap();
        assert_eq!(back.name, "compile");
        assert!(back.passed);
    }

    #[test]
    fn workflow_run_report_serde() {
        let report = WorkflowRunReport {
            run_id: "run-1".to_string(),
            success: true,
            model: "claude".to_string(),
            provider: Some("anthropic".to_string()),
            prompt_summary: "fix bug".to_string(),
            output: "done".to_string(),
            agent_turns: 2,
            token_usage: 1000,
            input_tokens: 600,
            output_tokens: 400,
            cache_read_tokens: 0,
            cost: Some(0.05),
            duration_secs: 12.5,
            gates: vec![],
            events: vec![],
            checkpoint_path: None,
        };
        let json = serde_json::to_string(&report).unwrap();
        let back: WorkflowRunReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back.run_id, "run-1");
        assert!(back.success);
    }
}
