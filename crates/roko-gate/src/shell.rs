//! `ShellGate` — runs an arbitrary shell command; passes on exit code 0.
//!
//! `ShellGate` is the simplest real gate. It's useful as a building block and
//! for bespoke checks (custom lints, site-specific invariants, pre-commit-style
//! hooks). It never consults the input signal's body beyond reading a
//! [`GatePayload`] if present (for `working_dir` and environment).
//!
//! The command does not inherit roko's whole environment, which holds the
//! provider keys roko loads from its `.env` files: it gets the check
//! environment described in [`crate::gate_env`] (allowlisted variables, no
//! GitHub login, no cargo target dir outside its directory) plus the
//! payload's explicit ones.

use crate::compile_errors::{
    GateFailureClassification, classify_step_failure, render_failure_classification,
};
use crate::gate_env::{check_env_error, inherit_gate_env, inherit_gate_env_from};
use crate::payload::GatePayload;
use async_trait::async_trait;
use roko_core::{Context, Signal, Verdict, Verify};
use std::ffi::OsString;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::time::timeout;

/// The stream of a command a line of its output came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputStream {
    /// Standard output.
    Stdout,
    /// Standard error.
    Stderr,
}

impl OutputStream {
    /// `stdout` or `stderr`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }
}

/// One line a command wrote, without its newline, and the stream it wrote it
/// to ([`ShellGate::with_output_sink`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputLine {
    /// The stream.
    pub stream: OutputStream,
    /// The line.
    pub line: String,
}

impl OutputLine {
    /// `line`, written to `stream`.
    #[must_use]
    pub fn new(stream: OutputStream, line: &str) -> Self {
        Self {
            stream,
            line: line.to_string(),
        }
    }
}

/// A gate that runs a fixed shell command; pass = exit code 0.
///
/// The signal's body (if a [`GatePayload`]) provides `working_dir` and
/// `extra_env`. If the body is missing or malformed, the gate uses the
/// current process's cwd and no extra env.
pub struct ShellGate {
    program: String,
    args: Vec<String>,
    timeout_ms: u64,
    name: String,
    /// The verify phase the command checks, such as `test`, when known: it
    /// classifies a failure (`classify_step_failure`).
    phase: Option<String>,
    /// Optional sender for live line-by-line output streaming.
    /// Each line from stdout/stderr is forwarded as it arrives.
    line_sink: Option<mpsc::UnboundedSender<String>>,
    /// Like `line_sink`, with the stream each line came from.
    output_sink: Option<mpsc::UnboundedSender<OutputLine>>,
    /// Variables inherited in place of roko's own environment, still
    /// filtered by the gate policy. `None` uses roko's environment.
    parent_env: Option<Vec<(String, OsString)>>,
}

impl ShellGate {
    /// Construct a shell gate that runs `program` with `args`.
    #[must_use]
    pub fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        let program = program.into();
        let name = format!("shell:{program}");
        Self {
            program,
            args,
            timeout_ms: 300_000, // 5 minutes
            name,
            phase: None,
            line_sink: None,
            output_sink: None,
            parent_env: None,
        }
    }

    /// A gate that runs `command` as a plan's verify steps run.
    ///
    /// It runs under `bash -o pipefail`, with any reader that may stop
    /// reading early drained so its writer is not cut off by a broken pipe
    /// ([`crate::verify_shell`], bug-11901c).
    #[must_use]
    pub fn verify_step(command: &str) -> Self {
        Self::new("bash", crate::verify_shell::bash_args(command))
    }

    /// Override the timeout in milliseconds (default: 5 minutes).
    #[must_use]
    pub const fn with_timeout_ms(mut self, ms: u64) -> Self {
        self.timeout_ms = ms;
        self
    }

    /// Override the gate's display name.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Name the verify phase the command checks, such as `test`, so a
    /// failure classifies by it rather than by the gate's name.
    #[must_use]
    pub fn with_phase(mut self, phase: impl Into<String>) -> Self {
        self.phase = Some(phase.into());
        self
    }

    /// Classify a failure whose output is `output` for the verdict's error
    /// digest, by the gate's phase when it has one.
    fn classify_failure(
        &self,
        output: &str,
        summary: String,
        duration_ms: u64,
    ) -> GateFailureClassification {
        classify_step_failure(&self.name, self.phase.as_deref(), output)
            .with_summary(summary)
            .with_duration_ms(duration_ms)
    }

    /// Attach a line sink for live output streaming.
    ///
    /// Each line from stdout and stderr will be sent through this channel as
    /// it arrives, enabling real-time TUI display during gate execution.
    #[must_use]
    pub fn with_line_sink(mut self, sink: mpsc::UnboundedSender<String>) -> Self {
        self.line_sink = Some(sink);
        self
    }

    /// Attach a sink that gets each line of stdout and stderr as it arrives,
    /// with the stream it came from.
    #[must_use]
    pub fn with_output_sink(mut self, sink: mpsc::UnboundedSender<OutputLine>) -> Self {
        self.output_sink = Some(sink);
        self
    }

    /// Inherit `vars` instead of roko's own environment. The gate policy
    /// still filters them, exactly as it filters roko's environment.
    #[must_use]
    pub fn with_parent_env<I, K, V>(mut self, vars: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<OsString>,
    {
        self.parent_env = Some(
            vars.into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        );
        self
    }
}

impl roko_core::Cell for ShellGate {
    fn cell_id(&self) -> &str {
        "shell-gate"
    }
    fn cell_name(&self) -> &str {
        "ShellGate"
    }
    fn protocols(&self) -> Vec<roko_core::ProtocolId> {
        vec![roko_core::ProtocolId::Verify]
    }
}

#[async_trait]
impl Verify for ShellGate {
    async fn verify(&self, signal: &Signal, _ctx: &Context) -> Verdict {
        let started = Instant::now();
        let payload: Option<GatePayload> = signal.body.as_json().ok();

        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args);
        cmd.kill_on_drop(true);
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
        configure_child_process_group(&mut cmd);

        let passthrough = payload
            .as_ref()
            .map_or(&[][..], |p| p.env_passthrough.as_slice());
        // The directory goes first: the check environment keeps a cargo
        // target dir only inside it (bug-be2a53).
        if let Some(ref p) = payload {
            cmd.current_dir(&p.working_dir);
        }
        let prepared = match &self.parent_env {
            Some(vars) => inherit_gate_env_from(&mut cmd, vars.iter().cloned(), passthrough),
            None => inherit_gate_env(&mut cmd, passthrough),
        };
        if let Err(error) = prepared {
            #[allow(clippy::cast_possible_truncation)]
            let elapsed = started.elapsed().as_millis() as u64;
            let reason = check_env_error(&error);
            let classification = self.classify_failure(&reason, reason.clone(), elapsed);
            return Verdict::fail(&self.name, reason)
                .with_error_digest(render_failure_classification(&classification))
                .with_duration(elapsed);
        }
        if let Some(ref p) = payload {
            if let Some(ref tgt) = p.target_dir {
                cmd.env("CARGO_TARGET_DIR", tgt);
            }
            for (k, v) in &p.extra_env {
                cmd.env(k, v);
            }
        }

        let child = cmd.spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(io_err) => {
                #[allow(clippy::cast_possible_truncation)]
                let elapsed = started.elapsed().as_millis() as u64;
                let reason = format!("spawn failed: {io_err}");
                let classification = self.classify_failure(&reason, reason.clone(), elapsed);
                return Verdict::fail(&self.name, reason)
                    .with_error_digest(render_failure_classification(&classification))
                    .with_duration(elapsed);
            }
        };

        let child_pid = child.id();
        // An interrupted plan run stops the command with its agents
        // (gap-b367bf).
        let _registered = crate::cancel_safe_command::RegisteredCommand::new(child_pid);
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let line_sink = self.line_sink.clone();
        let output_sink = self.output_sink.clone();

        // Stream stdout and stderr line-by-line, forwarding each line through
        // the optional sinks for live display while accumulating the full
        // output for the final verdict.
        let stream_output = async {
            let mut stdout_buf = String::new();
            let mut stderr_buf = String::new();

            let stdout_task = {
                let sink = line_sink.clone();
                let output = output_sink.clone();
                async move {
                    if let Some(pipe) = stdout_pipe {
                        let reader = BufReader::new(pipe);
                        let mut lines = reader.lines();
                        while let Ok(Some(line)) = lines.next_line().await {
                            if let Some(ref sink) = sink {
                                let _ = sink.send(line.clone());
                            }
                            if let Some(ref output) = output {
                                let _ = output.send(OutputLine::new(OutputStream::Stdout, &line));
                            }
                            stdout_buf.push_str(&line);
                            stdout_buf.push('\n');
                        }
                    }
                    stdout_buf
                }
            };

            let stderr_task = async move {
                if let Some(pipe) = stderr_pipe {
                    let reader = BufReader::new(pipe);
                    let mut lines = reader.lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        if let Some(ref line_sink) = line_sink {
                            let _ = line_sink.send(line.clone());
                        }
                        if let Some(ref output) = output_sink {
                            let _ = output.send(OutputLine::new(OutputStream::Stderr, &line));
                        }
                        stderr_buf.push_str(&line);
                        stderr_buf.push('\n');
                    }
                }
                stderr_buf
            };

            let (stdout_out, stderr_out) = tokio::join!(stdout_task, stderr_task);
            let status = child.wait().await;
            (stdout_out, stderr_out, status)
        };

        let result = timeout(Duration::from_millis(self.timeout_ms), stream_output).await;

        #[allow(clippy::cast_possible_truncation)]
        let elapsed = started.elapsed().as_millis() as u64;

        match result {
            Err(_timeout) => {
                terminate_child_process_group(child_pid).await;
                let reason = format!("timed out after {} ms", self.timeout_ms);
                let classification = self
                    .classify_failure(&reason, reason.clone(), elapsed)
                    .timed_out();
                Verdict::fail(&self.name, reason)
                    .with_error_digest(render_failure_classification(&classification))
                    .with_duration(elapsed)
            }
            Ok((_stdout, _stderr, Err(io_err))) => {
                let reason = format!("wait failed: {io_err}");
                let classification = self.classify_failure(&reason, reason.clone(), elapsed);
                Verdict::fail(&self.name, reason)
                    .with_error_digest(render_failure_classification(&classification))
                    .with_duration(elapsed)
            }
            Ok((stdout, stderr, Ok(status))) => {
                // The live lines went out as they came; the verdict reads them
                // plain (bug-4debc8).
                let (stdout, stderr) = (
                    crate::verify_chain_gate::strip_ansi(&stdout),
                    crate::verify_chain_gate::strip_ansi(&stderr),
                );
                let combined = if stderr.is_empty() {
                    stdout
                } else {
                    format!("{stdout}\n---stderr---\n{stderr}")
                };
                if status.success() {
                    Verdict::pass(&self.name)
                        .with_detail(combined)
                        .with_duration(elapsed)
                } else {
                    let code = status
                        .code()
                        .map_or_else(|| "terminated by signal".into(), |c| c.to_string());
                    let reason = format!("exit code: {code}");
                    let classification = self.classify_failure(&combined, reason.clone(), elapsed);
                    Verdict::fail(&self.name, reason)
                        .with_detail(combined)
                        .with_error_digest(render_failure_classification(&classification))
                        .with_duration(elapsed)
                }
            }
        }
    }

    fn name(&self) -> &str {
        &self.name
    }
}

#[cfg(unix)]
fn configure_child_process_group(cmd: &mut Command) {
    cmd.process_group(0);
}

#[cfg(not(unix))]
fn configure_child_process_group(_cmd: &mut Command) {}

#[cfg(unix)]
async fn terminate_child_process_group(child_pid: Option<u32>) {
    let Some(pid) = child_pid else {
        return;
    };
    let group_arg = format!("-{pid}");
    let _ = Command::new("kill")
        .arg("-TERM")
        .arg(&group_arg)
        .status()
        .await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    let _ = Command::new("kill")
        .arg("-KILL")
        .arg(group_arg)
        .status()
        .await;
}

#[cfg(not(unix))]
async fn terminate_child_process_group(_child_pid: Option<u32>) {}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::{Body, Kind};

    fn empty_signal() -> Signal {
        Signal::builder(Kind::Task).body(Body::empty()).build()
    }

    #[tokio::test]
    async fn true_command_passes() {
        let gate = ShellGate::new("true", vec![]);
        let v = gate.verify(&empty_signal(), &Context::at(0)).await;
        assert!(v.passed);
        assert_eq!(v.gate, "shell:true");
    }

    #[tokio::test]
    async fn false_command_fails() {
        let gate = ShellGate::new("false", vec![]);
        let v = gate.verify(&empty_signal(), &Context::at(0)).await;
        assert!(!v.passed);
        assert!(v.reason.contains("exit code"));
        let digest = v.error_digest.as_deref().expect("structured digest");
        let classification: crate::compile_errors::GateFailureClassification =
            serde_json::from_str(digest).expect("digest parses");
        assert_eq!(classification.gate, "shell:false");
        assert_eq!(classification.summary, v.reason);
        assert_eq!(classification.duration_ms, Some(v.duration_ms));
        assert!(!crate::compile_errors::verdict_timed_out(&v));
    }

    /// gap-f45a6d: the output sink gets each line as it is written, with the
    /// stream it came from.
    #[tokio::test]
    async fn output_sink_tags_each_line_with_its_stream() {
        let (sink, mut lines) = mpsc::unbounded_channel();
        let gate = ShellGate::new("sh", vec!["-c".into(), "echo out; echo err >&2".into()])
            .with_output_sink(sink);

        let v = gate.verify(&empty_signal(), &Context::at(0)).await;
        drop(gate);

        assert!(v.passed);
        let mut got = Vec::new();
        while let Some(line) = lines.recv().await {
            got.push(line);
        }
        got.sort_by_key(|line| line.stream.as_str());
        assert_eq!(
            got,
            [
                OutputLine::new(OutputStream::Stderr, "err"),
                OutputLine::new(OutputStream::Stdout, "out"),
            ]
        );
    }

    #[tokio::test]
    async fn echo_command_captures_output() {
        let gate = ShellGate::new("echo", vec!["hello from gate".into()]);
        let v = gate.verify(&empty_signal(), &Context::at(0)).await;
        assert!(v.passed);
        let detail = v.detail.as_deref().unwrap();
        assert!(detail.contains("hello from gate"));
    }

    #[tokio::test]
    async fn nonexistent_command_fails_gracefully() {
        let gate = ShellGate::new("definitely_not_a_real_command_xyz", vec![]);
        let v = gate.verify(&empty_signal(), &Context::at(0)).await;
        assert!(!v.passed);
        assert!(v.reason.contains("spawn failed"));
    }

    /// The timeout must fire, so it stays short: `sleep 10` outlasts it on any
    /// machine, however loaded.
    #[tokio::test]
    async fn timeout_causes_failure() {
        let gate = ShellGate::new("sleep", vec!["10".into()]).with_timeout_ms(100);
        let v = gate.verify(&empty_signal(), &Context::at(0)).await;
        assert!(!v.passed);
        assert!(v.reason.contains("timed out"));
        assert!(
            crate::compile_errors::verdict_timed_out(&v),
            "the digest records the timeout: {:?}",
            v.error_digest
        );
    }

    /// The timeout fires 100 ms in, well before the descendant's `sleep 1`
    /// ends, and the check after it waits past that second. Neither scales
    /// with the machine's load: a longer timeout would race the descendant,
    /// and a slow machine can only make the check pass without having seen
    /// the descendant run.
    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_kills_shell_descendants() {
        let tempdir = tempfile::tempdir().expect("tempdir should be created");
        let marker = tempdir.path().join("timeout-marker");
        let marker_arg = marker.to_string_lossy();
        assert!(!marker_arg.contains('\''));
        let command = format!("(sleep 1; touch '{marker_arg}') & wait");
        let gate = ShellGate::new("bash", vec!["-c".into(), command]).with_timeout_ms(100);

        let v = gate.verify(&empty_signal(), &Context::at(0)).await;

        assert!(!v.passed);
        assert!(v.reason.contains("timed out"));
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        assert!(
            !marker.exists(),
            "timed-out shell descendants should not keep running"
        );
    }

    #[tokio::test]
    async fn records_duration() {
        let gate = ShellGate::new("true", vec![]);
        let v = gate.verify(&empty_signal(), &Context::at(0)).await;
        assert!(v.passed);
        // Duration should be non-zero but small.
        assert!(v.duration_ms < 5000);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn verify_command_cannot_see_provider_keys() {
        let path = std::env::var_os("PATH")
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| "/usr/bin:/bin".into());
        let payload = GatePayload::in_dir(std::env::temp_dir())
            .with_env("ROKO_GATE_TASK_ID", "T01")
            .with_env_passthrough(["DATABASE_URL"]);
        let signal = Signal::builder(Kind::Task)
            .body(Body::from_json(&payload).expect("payload serializes"))
            .build();
        let gate = ShellGate::new("bash", vec!["-c".into(), "env".into()]).with_parent_env([
            ("PATH", path),
            ("HOME", "/tmp/gate-home".into()),
            ("CARGO_HOME", "/tmp/gate-cargo".into()),
            ("ROKO_BIN", "/tmp/roko".into()),
            ("DATABASE_URL", "postgres://gate-db".into()),
            ("OPENAI_API_KEY", "sk-test-not-real".into()),
            ("ANTHROPIC_API_KEY", "sk-ant-test-not-real".into()),
            ("CARGO_REGISTRY_TOKEN", "cio-test-not-real".into()),
            ("UNRELATED_SETTING", "not-inherited".into()),
        ]);

        let v = gate.verify(&signal, &Context::at(0)).await;

        assert!(v.passed, "env should run: {}", v.reason);
        let detail = v.detail.as_deref().expect("env output");
        for leaked in [
            "sk-test-not-real",
            "sk-ant-test-not-real",
            "cio-test-not-real",
            "not-inherited",
        ] {
            assert!(!detail.contains(leaked), "{leaked} leaked:\n{detail}");
        }
        for kept in [
            "HOME=/tmp/gate-home",
            "CARGO_HOME=/tmp/gate-cargo",
            "ROKO_BIN=/tmp/roko",
            "DATABASE_URL=postgres://gate-db",
            "ROKO_GATE_TASK_ID=T01",
        ] {
            assert!(detail.contains(kept), "{kept} missing:\n{detail}");
        }
        assert!(detail.lines().any(|line| line.starts_with("PATH=/")));
    }

    /// bug-3c4600: a verify step or rung runs without GitHub tokens, the
    /// person's `gh` login or a key roko loaded, and with the names
    /// `[gates] env_passthrough` lists.
    #[cfg(unix)]
    #[test]
    fn verify_steps_get_the_check_environment() {
        crate::check_env_probe::run_child("shell::tests::verify_step_check_env_child");
    }

    /// Run by [`verify_steps_get_the_check_environment`] only.
    #[cfg(unix)]
    #[tokio::test]
    async fn verify_step_check_env_child() {
        use crate::check_env_probe::{PASSED, assert_check_env, begin_child, dump_env_command};
        let Some(_run) = begin_child() else {
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let out = dir.path().join("step.env");
        let payload = GatePayload::in_dir(dir.path()).with_env_passthrough([PASSED]);
        let signal = Signal::builder(Kind::Task)
            .body(Body::from_json(&payload).expect("payload serializes"))
            .build();
        let gate = ShellGate::verify_step(&dump_env_command(&out));

        let v = gate.verify(&signal, &Context::at(0)).await;

        assert!(v.passed, "{}", v.reason);
        assert_check_env(&out, "a verify step");
    }

    /// Tells [`verify_step_fail_closed_child`] where its step would leave a
    /// mark.
    const FAIL_CLOSED_CHILD: &str = "ROKO_SHELL_GATE_FAIL_CLOSED_CHILD";

    /// bug-3c4600: a verify step whose check environment cannot be set up
    /// (no temp directory for its empty `GH_CONFIG_DIR`) fails, saying why,
    /// and does not run. The temp directory is set for a child test process.
    #[cfg(unix)]
    #[test]
    fn a_verify_step_without_its_environment_does_not_run() {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("ran");
        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "shell::tests::verify_step_fail_closed_child",
                "--nocapture",
            ])
            .env(FAIL_CLOSED_CHILD, &marker)
            .env("TMPDIR", dir.path().join("gone"))
            .output()
            .expect("run the child test");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert!(
            stdout.contains("1 passed"),
            "the child test did not run: {stdout}"
        );
        assert!(!marker.exists(), "the step ran");
    }

    /// Run by [`a_verify_step_without_its_environment_does_not_run`] only.
    #[cfg(unix)]
    #[tokio::test]
    async fn verify_step_fail_closed_child() {
        let Some(marker) = std::env::var_os(FAIL_CLOSED_CHILD) else {
            return;
        };
        let marker = std::path::Path::new(&marker);
        let gate = ShellGate::verify_step(&format!("touch '{}'", marker.display()));

        let v = gate.verify(&empty_signal(), &Context::at(0)).await;

        assert!(!v.passed, "the step passed");
        assert!(v.reason.contains("the check did not run"), "{}", v.reason);
        assert!(v.reason.contains("GH_CONFIG_DIR"), "{}", v.reason);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn verify_command_can_run_cargo_with_the_allowlisted_env() {
        let gate = ShellGate::new("bash", vec!["-c".into(), "cargo --version".into()]);
        let v = gate.verify(&empty_signal(), &Context::at(0)).await;
        assert!(v.passed, "cargo should still be found: {}", v.reason);
    }

    #[tokio::test]
    async fn custom_name_appears_in_verdict() {
        let gate = ShellGate::new("true", vec![]).with_name("my_custom_gate");
        let v = gate.verify(&empty_signal(), &Context::at(0)).await;
        assert_eq!(v.gate, "my_custom_gate");
    }
}
