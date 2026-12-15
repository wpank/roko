//! `TestGate` — Rung 1 of the 6-rung verification ladder (§10.5).
//!
//! Runs the project's test suite via [`BuildSystem::test_args`], parses
//! `passed/failed/ignored` counts, and attaches them to the [`Verdict`]
//! via [`Verdict::with_test_count`] so downstream policies can classify
//! "mostly passing" runs (≥90% pass, ≥20 tests, ≥1 failure).
//!
//! Mori reference: `apps/mori/src/orchestrator/gates.rs::test_gate` +
//! `parse_test_counts`.

use crate::compile_errors::{render_failure_classification, structured_gate_failure};
use crate::payload::{BuildSystem, GatePayload, TestSelector};
use crate::tool_output::test_counts::parse_test_counts;
use async_trait::async_trait;
use roko_core::{Body, CellContext, Context, Kind, Provenance, Signal, Verdict, Verify};
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::time::timeout;

/// Rung 1 gate: run the project's test suite; pass iff every test passed.
///
/// The gate is build-system-aware: it looks up the test command via
/// [`BuildSystem::test_args`] and appends selector-specific args from
/// [`TestSelector::extra_args`].
pub struct TestGate {
    build_system: BuildSystem,
    selector: TestSelector,
    extra_args: Vec<String>,
    timeout_ms: u64,
    name: String,
}

fn timeout_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis())
        .unwrap_or(u64::MAX)
        .max(1)
}

fn default_timeout_ms() -> u64 {
    timeout_ms(roko_core::config::TimeoutConfig::default().gate_test())
}

impl TestGate {
    /// Construct a test gate for `build_system` running every test.
    #[must_use]
    pub fn new(build_system: BuildSystem) -> Self {
        Self {
            build_system,
            selector: TestSelector::All,
            extra_args: Vec::new(),
            timeout_ms: default_timeout_ms(),
            name: format!("test:{}", build_system.program()),
        }
    }

    /// Shortcut: a cargo-based test gate running every test.
    #[must_use]
    pub fn cargo() -> Self {
        Self::new(BuildSystem::Cargo)
    }

    /// Run only the quick (lib/unit) tier.
    #[must_use]
    pub fn quick(build_system: BuildSystem) -> Self {
        Self {
            selector: TestSelector::Quick,
            ..Self::new(build_system)
        }
    }

    /// Run only tests matching the given patterns.
    #[must_use]
    pub fn filtered(build_system: BuildSystem, patterns: Vec<String>) -> Self {
        Self {
            selector: TestSelector::Patterns(patterns),
            ..Self::new(build_system)
        }
    }

    /// Override the gate's selector.
    #[must_use]
    pub fn with_selector(mut self, selector: TestSelector) -> Self {
        self.selector = selector;
        self
    }

    /// Append additional arguments (applied after selector-specific args).
    #[must_use]
    pub fn with_extra_args(mut self, args: Vec<String>) -> Self {
        self.extra_args.extend(args);
        self
    }

    /// Override the timeout in milliseconds (default: 15 minutes).
    #[must_use]
    pub const fn with_timeout_ms(mut self, ms: u64) -> Self {
        self.timeout_ms = ms;
        self
    }
}

#[async_trait]
impl roko_core::Cell for TestGate {
    fn cell_id(&self) -> &str {
        "test-gate"
    }
    fn cell_name(&self) -> &str {
        "TestGate"
    }
    fn protocols(&self) -> Vec<roko_core::ProtocolId> {
        vec![roko_core::ProtocolId::Verify]
    }

    async fn execute(
        &self,
        input: Vec<Signal>,
        _ctx: &CellContext,
    ) -> roko_core::error::Result<Vec<Signal>> {
        let fallback = Signal::builder(Kind::Task)
            .body(Body::empty())
            .provenance(Provenance::agent(self.name()))
            .build();
        let signal = input.first().unwrap_or(&fallback);
        let verify_ctx = Context::now();
        let verdict = self.verify(signal, &verify_ctx).await;
        let body = Body::from_json(&verdict)?;
        let output = signal
            .derive_verdict(body)
            .provenance(Provenance::agent(self.name()))
            .tag("gate", verdict.gate.clone())
            .tag("passed", verdict.passed.to_string())
            .build();
        Ok(vec![output])
    }
}

#[async_trait]
impl Verify for TestGate {
    async fn verify(&self, signal: &Signal, _ctx: &Context) -> Verdict {
        let started = Instant::now();
        let payload: GatePayload = match signal.body.as_json() {
            Ok(p) => p,
            Err(e) => {
                let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                return Verdict::fail(&self.name, format!("signal body is not a GatePayload: {e}"))
                    .with_duration(elapsed);
            }
        };

        if !self.build_system.is_available() {
            let reason = format!(
                "{} not available: '{}' not found on PATH",
                self.build_system.name(),
                self.build_system.program()
            );
            tracing::warn!(gate = %self.name, "{reason}");
            let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            return Verdict::pass(&self.name)
                .with_detail(format!("skipped: {reason}"))
                .with_duration(elapsed);
        }

        let mut cmd = Command::new(self.build_system.program());
        for arg in self.build_system.scoped_test_args(&payload.target_crates) {
            cmd.arg(arg);
        }
        if self.build_system == BuildSystem::Cargo
            && let Some(profile) = payload.cargo_profile.as_deref()
        {
            cmd.args(["--profile", profile]);
        }
        for arg in self.selector.extra_args(self.build_system) {
            cmd.arg(arg);
        }
        for arg in &self.extra_args {
            cmd.arg(arg);
        }
        cmd.current_dir(&payload.working_dir);
        cmd.kill_on_drop(true);
        if let Err(error) = payload.apply_env(&mut cmd) {
            let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let reason = crate::gate_env::check_env_error(&error);
            let classification =
                structured_gate_failure(&self.name, &reason, reason.clone(), elapsed);
            return Verdict::fail(&self.name, reason)
                .with_error_digest(render_failure_classification(&classification))
                .with_duration(elapsed);
        }

        let output = match timeout(Duration::from_millis(self.timeout_ms), cmd.output()).await {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => {
                let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                let reason = format!("spawn failed: {e}");
                let classification =
                    structured_gate_failure(&self.name, &reason, reason.clone(), elapsed);
                return Verdict::fail(&self.name, reason)
                    .with_error_digest(render_failure_classification(&classification))
                    .with_duration(elapsed);
            }
            Err(_) => {
                let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                let reason = format!("timed out after {} ms", self.timeout_ms);
                let classification =
                    structured_gate_failure(&self.name, &reason, reason.clone(), elapsed);
                return Verdict::fail(&self.name, reason)
                    .with_error_digest(render_failure_classification(&classification))
                    .with_duration(elapsed);
            }
        };

        let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let stdout = crate::output_text::output_text(&output.stdout);
        let stderr = crate::output_text::output_text(&output.stderr);
        let combined = format!("{stdout}\n{stderr}");
        let counts = parse_test_counts(&combined, self.build_system);

        let mut verdict = if output.status.success() {
            Verdict::pass(&self.name)
                .with_detail(combined)
                .with_duration(elapsed)
        } else {
            let reason = summarize_test_failures(&combined, 3);
            let classification =
                structured_gate_failure(&self.name, &combined, reason.clone(), elapsed);
            Verdict::fail(&self.name, reason)
                .with_detail(combined)
                .with_error_digest(render_failure_classification(&classification))
                .with_duration(elapsed)
        };
        if let Some(tc) = counts {
            verdict = verdict.with_test_count(tc);
        }
        verdict
    }

    fn name(&self) -> &str {
        &self.name
    }
}

/// Summarize up to `max` failing test names/lines for a concise reason.
fn summarize_test_failures(output: &str, max: usize) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in output.lines() {
        let t = line.trim();
        let is_failure = (t.starts_with("---- ") && t.ends_with(" stdout ----"))
            || (t.starts_with("test ") && t.ends_with(" ... FAILED"))
            || t.starts_with("FAIL\t")
            || t.starts_with("--- FAIL:");
        if is_failure {
            lines.push(t);
        }
        if lines.len() >= max {
            break;
        }
    }
    if !lines.is_empty() {
        return lines.join("; ");
    }
    output
        .lines()
        .find(|l| l.contains("FAILED") || l.contains("FAIL"))
        .unwrap_or("tests failed")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_failures_joins_failed_tests() {
        let out = "test foo::bar ... FAILED\ntest foo::baz ... FAILED\nok";
        let s = summarize_test_failures(out, 2);
        assert!(s.contains("foo::bar"));
        assert!(s.contains("foo::baz"));
    }

    #[test]
    fn summarize_falls_back_when_no_failed_markers() {
        let out = "generic FAIL message here";
        let s = summarize_test_failures(out, 2);
        assert!(s.contains("FAIL"));
    }

    #[test]
    fn test_gate_builder() {
        let g = TestGate::cargo()
            .with_selector(TestSelector::Quick)
            .with_extra_args(vec!["--nocapture".into()])
            .with_timeout_ms(60_000);
        assert_eq!(g.name(), "test:cargo");
        assert_eq!(g.timeout_ms, 60_000);
    }

    #[test]
    fn test_gate_quick_constructor_sets_quick_selector() {
        let g = TestGate::quick(BuildSystem::Cargo);
        assert!(matches!(g.selector, TestSelector::Quick));
    }

    #[test]
    fn test_gate_filtered_constructor_sets_patterns() {
        let g = TestGate::filtered(BuildSystem::Cargo, vec!["auth".into(), "login".into()]);
        match &g.selector {
            TestSelector::Patterns(p) => assert_eq!(p, &vec!["auth".to_string(), "login".into()]),
            _ => panic!("expected Patterns selector"),
        }
    }

    #[test]
    fn test_selector_quick_cargo_adds_lib_flag() {
        let args = TestSelector::Quick.extra_args(BuildSystem::Cargo);
        assert_eq!(args, vec!["--lib".to_string()]);
    }

    #[test]
    fn test_selector_patterns_go_joins_with_pipe() {
        let sel = TestSelector::Patterns(vec!["TestFoo".into(), "TestBar".into()]);
        let args = sel.extra_args(BuildSystem::Go);
        assert_eq!(
            args,
            vec!["-run".to_string(), "TestFoo|TestBar".to_string()]
        );
    }
}
