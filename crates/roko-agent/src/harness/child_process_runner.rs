//! Shared subprocess lifecycle manager for one-shot agent harnesses (the
//! Hermes one-shot CLI and `openclaw infer`).
//!
//! [`ChildProcessRunner`] encapsulates the common plumbing those agents
//! need: spawn in its own process group, pipe stdin, stream stdout/stderr
//! through an [`EventParser`], enforce the timeout and register/unregister
//! the PID. A timed-out child is dropped, and `kill_on_drop` ends it.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::process::env::{AgentEnv, apply_agent_env, apply_credential_scrub};
use crate::process::group::set_process_group;
use crate::process::limits::{ResourceLimits, confined_command};
use crate::process::registry::{register_spawned_pid, unregister_pid};
use crate::process::write_prompt;
use roko_core::child_env::CredentialScrub;

use super::error::HarnessError;
use super::events::{EventParser, HarnessEvent};

/// Environment variable overrides for a child process.
#[derive(Clone, Debug, Default)]
pub struct ScrubbedEnv {
    /// Key-value pairs to inject into the child's environment.
    pub inject: Vec<(String, String)>,
    /// Keys to remove from the child's environment.
    pub remove: Vec<String>,
}

impl ScrubbedEnv {
    /// Apply the env overrides to a `Command`.
    pub fn apply(&self, cmd: &mut Command) {
        let agent_env = AgentEnv {
            vars: self.inject.iter().cloned().collect(),
            remove: self.remove.clone(),
            working_dir: None,
        };
        apply_agent_env(cmd, &agent_env);
    }
}

/// Whether to track PIDs in the global registry.
///
/// Disabled during `#[cfg(test)]` to avoid poisoning the global
/// registry from concurrent test runs.
const fn track_pids() -> bool {
    !cfg!(test)
}

/// Shared subprocess lifecycle manager.
///
/// Encapsulates spawn, stdin piping, stdout/stderr streaming through
/// an [`EventParser`], timeout enforcement, PID registration, and
/// cleanup. Each agent adapter constructs a `ChildProcessRunner` with
/// the harness binary path and working directory, then calls
/// [`run_one_shot()`].
pub struct ChildProcessRunner {
    /// Path to the harness binary.
    program: PathBuf,
    /// Working directory for the child process.
    current_dir: PathBuf,
    /// Timeout for one-shot runs.
    timeout: Duration,
    /// Environment overrides.
    env: ScrubbedEnv,
    /// Which inherited provider credentials the child loses.
    credential_scrub: CredentialScrub,
    /// Agent name (for log messages).
    name: String,
    /// Whether to print heartbeat messages during long runs.
    heartbeat_enabled: bool,
    resource_limits: Option<ResourceLimits>,
}

impl ChildProcessRunner {
    /// Create a new runner for the given program and working directory.
    pub fn new(program: impl AsRef<OsStr>, current_dir: impl AsRef<Path>) -> Self {
        Self {
            program: PathBuf::from(program.as_ref()),
            current_dir: current_dir.as_ref().to_path_buf(),
            timeout: Duration::from_secs(600),
            env: ScrubbedEnv::default(),
            credential_scrub: CredentialScrub::default(),
            name: String::new(),
            heartbeat_enabled: true,
            resource_limits: None,
        }
    }

    /// Set the timeout for one-shot runs.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Set environment overrides.
    pub fn with_env(mut self, env: ScrubbedEnv) -> Self {
        self.env = env;
        self
    }

    /// Replace the policy for which inherited provider credentials the
    /// child loses. The default owns no provider credential.
    pub fn with_credential_scrub(mut self, scrub: CredentialScrub) -> Self {
        self.credential_scrub = scrub;
        self
    }

    /// Set the agent name (used in log messages).
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Enable or disable heartbeat messages during long runs.
    pub fn with_heartbeat(mut self, enabled: bool) -> Self {
        self.heartbeat_enabled = enabled;
        self
    }

    /// Apply OS resource limits to every child spawned by this runner.
    pub fn with_resource_limits(mut self, limits: ResourceLimits) -> Self {
        self.resource_limits = Some(limits);
        self
    }

    /// Mark `cmd` as an agent's process (gap-31e8a7), before the caller's
    /// variables so an explicit id wins: `ROKO_AGENT_ID` is the runner's
    /// name (`hermes-oneshot`), or an unnamed agent's when it has none.
    fn mark_agent(&self, cmd: &mut Command) {
        roko_core::child_env::mark_agent_process(cmd.as_std_mut(), &self.name);
    }

    /// Run a one-shot command, stream its output through a parser, and
    /// return the collected events.
    ///
    /// The process is spawned with `stdin_data` written to its stdin (else
    /// its stdin closed at once), stdout/stderr are streamed line-by-line
    /// through the parser, and the process is awaited. The timeout covers
    /// all of it, the stdin write included, so a child that never reads its
    /// input cannot hold the run past it; on timeout the child is dropped and
    /// `kill_on_drop` ends it. A child that exits before reading all of its
    /// input took what it wanted, and its exit decides the run
    /// ([`write_prompt`], bug-7d13f0); any other write error fails the run.
    ///
    /// # Arguments
    ///
    /// * `args` - Command-line arguments.
    /// * `stdin_data` - Optional data to write to the child's stdin.
    /// * `parser` - Protocol-specific line parser.
    pub async fn run_one_shot(
        &self,
        args: &[&str],
        stdin_data: Option<&[u8]>,
        parser: &mut dyn EventParser,
    ) -> Result<Vec<HarnessEvent>, HarnessError> {
        let started = Instant::now();

        let mut cmd = confined_command(&self.program, self.resource_limits.as_ref())
            .map_err(HarnessError::Io)?;
        cmd.args(args)
            .current_dir(&self.current_dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);

        set_process_group(&mut cmd);
        apply_credential_scrub(&mut cmd, &self.credential_scrub);
        self.mark_agent(&mut cmd);
        self.env.apply(&mut cmd);
        let mut child = cmd.spawn().map_err(HarnessError::Io)?;

        let pid = child.id();
        if let Some(pid) = pid
            && track_pids()
        {
            register_spawned_pid(pid);
        }

        let stdin = child.stdin.take();
        let stdin_data = stdin_data.map(<[u8]>::to_vec);
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let mut events = Vec::new();
        let mut stderr_lines = Vec::new();

        // Write stdin and stream stdout and stderr concurrently, all within
        // the timeout.
        let stream_result = tokio::time::timeout(self.timeout, async {
            // The input goes in beside the output pumps, so a child that
            // writes before it reads cannot block on a full pipe. Without
            // input, stdin closes at once so the child doesn't wait for it.
            let writer = match (stdin, stdin_data) {
                (Some(stdin), Some(data)) => {
                    Some(tokio::spawn(
                        async move { write_prompt(stdin, &data).await },
                    ))
                }
                _ => None,
            };
            let mut handles = Vec::new();

            // Stdout reader.
            if let Some(stdout) = stdout {
                let (tx, mut rx) = mpsc::channel::<String>(256);
                handles.push(tokio::spawn(async move {
                    let reader = BufReader::new(stdout);
                    let mut lines = reader.lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        if tx.send(line).await.is_err() {
                            break;
                        }
                    }
                }));

                // Stderr reader.
                let (tx_err, mut rx_err) = mpsc::channel::<String>(256);
                if let Some(stderr) = stderr {
                    handles.push(tokio::spawn(async move {
                        let reader = BufReader::new(stderr);
                        let mut lines = reader.lines();
                        while let Ok(Some(line)) = lines.next_line().await {
                            if tx_err.send(line).await.is_err() {
                                break;
                            }
                        }
                    }));
                }

                // Collect events from both streams.
                loop {
                    tokio::select! {
                        Some(line) = rx.recv() => {
                            events.extend(parser.parse_stdout_line(&line));
                        }
                        Some(line) = rx_err.recv() => {
                            stderr_lines.push(line.clone());
                            events.extend(parser.parse_stderr_line(&line));
                        }
                        else => break,
                    }
                }
            }

            // Wait for the child to exit, then for its input's writer.
            let status = child.wait().await?;
            if let Some(writer) = writer {
                writer.await.map_err(std::io::Error::other)??;
            }
            Ok::<_, std::io::Error>(status)
        })
        .await;

        // Clean up PID registration.
        if let Some(pid) = pid
            && track_pids()
        {
            unregister_pid(pid);
        }

        // Finalize the parser.
        events.extend(parser.finalize());

        match stream_result {
            Ok(Ok(status)) => {
                if status.success() {
                    Ok(events)
                } else {
                    Err(HarnessError::ProcessExit {
                        code: status.code(),
                        stderr: stderr_lines.join("\n"),
                    })
                }
            }
            Ok(Err(io_err)) => Err(HarnessError::Io(io_err)),
            Err(_timeout) => {
                // The child was moved into the timeout future.
                // `kill_on_drop(true)` ensures the process tree is cleaned up
                // when the future is dropped on timeout.
                Err(HarnessError::Timeout {
                    elapsed: started.elapsed(),
                    configured: self.timeout,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::config::provider::ProviderNetworkPolicy;
    use std::fs;
    use tempfile::tempdir;

    /// Minimal parser that collects stdout lines as Output events.
    struct EchoParser;
    impl EventParser for EchoParser {
        fn parse_stdout_line(&mut self, line: &str) -> Vec<HarnessEvent> {
            vec![HarnessEvent::Output(line.to_string())]
        }
    }

    /// Parser that also collects stderr lines.
    struct EchoAllParser;
    impl EventParser for EchoAllParser {
        fn parse_stdout_line(&mut self, line: &str) -> Vec<HarnessEvent> {
            vec![HarnessEvent::Output(format!("stdout:{line}"))]
        }
        fn parse_stderr_line(&mut self, line: &str) -> Vec<HarnessEvent> {
            vec![HarnessEvent::Error(format!("stderr:{line}"))]
        }
    }

    fn write_script(path: &std::path::Path, body: &str) {
        fs::write(path, body).expect("write script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(path).expect("script metadata").permissions();
            perms.set_mode(0o755);
            fs::set_permissions(path, perms).expect("chmod script");
        }
    }

    #[tokio::test]
    async fn run_one_shot_captures_stdout() {
        let dir = tempdir().unwrap();
        let script = dir.path().join("echo.sh");
        write_script(
            &script,
            "#!/bin/sh\necho 'hello from child'\necho 'second line'\n",
        );

        let runner = ChildProcessRunner::new(script.as_os_str(), dir.path()).with_heartbeat(false);
        let mut parser = EchoParser;
        let events = runner
            .run_one_shot(&[], None, &mut parser)
            .await
            .expect("run_one_shot should succeed");

        let texts: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                HarnessEvent::Output(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            texts.iter().any(|t| t.contains("hello from child")),
            "expected 'hello from child' in output, got: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("second line")),
            "expected 'second line' in output, got: {texts:?}"
        );
    }

    /// gap-31e8a7: the child is marked as an agent's: `ROKO_AGENT_ID` is the
    /// runner's name, or an unnamed agent's when it has none.
    #[tokio::test]
    async fn the_child_is_marked_as_an_agents() {
        let dir = tempdir().unwrap();
        let script = dir.path().join("id.sh");
        write_script(&script, "#!/bin/sh\necho \"$ROKO_AGENT_ID\"\n");
        let new_runner =
            || ChildProcessRunner::new(script.as_os_str(), dir.path()).with_heartbeat(false);

        for (runner, id) in [
            (new_runner().with_name("hermes-oneshot"), "hermes-oneshot"),
            (new_runner(), roko_core::child_env::UNNAMED_AGENT_ID),
        ] {
            let events = runner
                .run_one_shot(&[], None, &mut EchoParser)
                .await
                .expect("run_one_shot should succeed");
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, HarnessEvent::Output(line) if line == id)),
                "{id}: {events:?}"
            );
        }
    }

    #[tokio::test]
    async fn workload_path_accepts_explicit_network_allow_policy() {
        let dir = tempdir().unwrap();
        let script = dir.path().join("allowed.sh");
        write_script(&script, "#!/bin/sh\necho allowed\n");
        let runner = ChildProcessRunner::new(script.as_os_str(), dir.path())
            .with_resource_limits(ResourceLimits::default())
            .with_heartbeat(false);
        let mut parser = EchoParser;

        let events = runner
            .run_one_shot(&[], None, &mut parser)
            .await
            .expect("allowed workload should run without a confinement launcher");

        assert!(
            events
                .iter()
                .any(|event| matches!(event, HarnessEvent::Output(line) if line == "allowed"))
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn workload_network_denial_is_enforced_or_fails_closed() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback listener");
        let address = listener.local_addr().expect("listener address");
        let accept = tokio::spawn(async move {
            tokio::time::timeout(Duration::from_millis(750), listener.accept()).await
        });
        let limits = ResourceLimits {
            network: ProviderNetworkPolicy::Deny,
            ..Default::default()
        };
        let dir = tempdir().unwrap();
        let runner = ChildProcessRunner::new("/usr/bin/curl", dir.path())
            .with_resource_limits(limits)
            .with_timeout(Duration::from_secs(1))
            .with_heartbeat(false);
        let url = format!("http://{address}/");
        let mut parser = EchoAllParser;

        let result = runner
            .run_one_shot(&["--silent", "--max-time", "0.5", &url], None, &mut parser)
            .await;

        assert!(result.is_err(), "denied workload must not reach the server");
        assert!(
            accept.await.expect("accept task").is_err(),
            "network-denied workload reached a loopback socket"
        );
    }

    #[tokio::test]
    async fn run_one_shot_timeout_kills_process() {
        let dir = tempdir().unwrap();
        let script = dir.path().join("slow.sh");
        write_script(&script, "#!/bin/sh\nexec sleep 30\n");

        let runner = ChildProcessRunner::new(script.as_os_str(), dir.path())
            .with_timeout(Duration::from_millis(500))
            .with_heartbeat(false);
        let mut parser = EchoParser;
        let result = runner.run_one_shot(&[], None, &mut parser).await;

        assert!(result.is_err(), "should have timed out");
        let err = result.unwrap_err();
        match err {
            HarnessError::Timeout {
                elapsed,
                configured,
            } => {
                assert!(
                    elapsed >= Duration::from_millis(400),
                    "elapsed {elapsed:?} should be >= 400ms"
                );
                assert_eq!(configured, Duration::from_millis(500));
            }
            other => panic!("expected Timeout error, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn run_one_shot_nonzero_exit() {
        let dir = tempdir().unwrap();
        let script = dir.path().join("fail.sh");
        write_script(&script, "#!/bin/sh\necho 'about to fail' >&2\nexit 42\n");

        let runner = ChildProcessRunner::new(script.as_os_str(), dir.path()).with_heartbeat(false);
        let mut parser = EchoAllParser;
        let result = runner.run_one_shot(&[], None, &mut parser).await;

        assert!(result.is_err(), "should fail on non-zero exit");
        let err = result.unwrap_err();
        match err {
            HarnessError::ProcessExit { code, stderr } => {
                assert_eq!(code, Some(42));
                assert!(
                    stderr.contains("about to fail"),
                    "stderr should contain error message, got: {stderr:?}"
                );
            }
            other => panic!("expected ProcessExit error, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn scrubbed_env_injects_and_removes() {
        let dir = tempdir().unwrap();
        let script = dir.path().join("env.sh");
        write_script(
            &script,
            "#!/bin/sh\necho \"MY_VAR=$MY_VAR\"\necho \"HOME=${HOME:-unset}\"\n",
        );

        let env = ScrubbedEnv {
            inject: vec![("MY_VAR".into(), "hello_roko".into())],
            remove: vec!["HOME".into()],
        };
        let runner = ChildProcessRunner::new(script.as_os_str(), dir.path())
            .with_env(env)
            .with_heartbeat(false);
        let mut parser = EchoParser;
        let events = runner
            .run_one_shot(&[], None, &mut parser)
            .await
            .expect("run_one_shot should succeed");

        let texts: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                HarnessEvent::Output(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            texts.iter().any(|t| t.contains("MY_VAR=hello_roko")),
            "expected MY_VAR=hello_roko in output, got: {texts:?}"
        );
    }

    #[tokio::test]
    async fn run_one_shot_writes_stdin() {
        let dir = tempdir().unwrap();
        let script = dir.path().join("cat.sh");
        write_script(&script, "#!/bin/sh\ncat\n");

        let runner = ChildProcessRunner::new(script.as_os_str(), dir.path()).with_heartbeat(false);
        let mut parser = EchoParser;
        let stdin_data = b"data from stdin\nline two\n";
        let events = runner
            .run_one_shot(&[], Some(stdin_data), &mut parser)
            .await
            .expect("run_one_shot should succeed");

        let texts: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                HarnessEvent::Output(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            texts.iter().any(|t| t.contains("data from stdin")),
            "expected stdin data in output, got: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("line two")),
            "expected 'line two' in output, got: {texts:?}"
        );
    }

    /// PROV-10: a child that exits without reading its input took what it
    /// wanted, and its exit decides the run; 4 MiB is more than any pipe
    /// holds, so the write only ends at the exit.
    #[tokio::test]
    async fn a_child_that_exits_without_reading_its_input_ends_the_run_with_its_exit() {
        let dir = tempdir().unwrap();
        let script = dir.path().join("exit3.sh");
        write_script(&script, "#!/bin/sh\nexit 3\n");
        let runner = ChildProcessRunner::new(script.as_os_str(), dir.path())
            .with_timeout(Duration::from_secs(20))
            .with_heartbeat(false);
        let input = vec![b'x'; 4 * 1024 * 1024];

        let result = runner
            .run_one_shot(&[], Some(&input), &mut EchoParser)
            .await;

        assert!(
            matches!(result, Err(HarnessError::ProcessExit { code: Some(3), .. })),
            "{result:?}"
        );
    }

    /// PROV-10: the timeout covers writing the input, so a child that never
    /// reads it and never exits cannot hold the run past the timeout.
    #[tokio::test]
    async fn the_timeout_covers_writing_the_input() {
        let dir = tempdir().unwrap();
        let script = dir.path().join("sleep.sh");
        write_script(&script, "#!/bin/sh\nexec sleep 30\n");
        let runner = ChildProcessRunner::new(script.as_os_str(), dir.path())
            .with_timeout(Duration::from_millis(500))
            .with_heartbeat(false);
        let input = vec![b'x'; 4 * 1024 * 1024];

        let started = Instant::now();
        let result = runner
            .run_one_shot(&[], Some(&input), &mut EchoParser)
            .await;

        assert!(
            matches!(result, Err(HarnessError::Timeout { .. })),
            "{result:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the run outlived its timeout: {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn a_nonexistent_binary_is_an_io_error() {
        let dir = tempdir().unwrap();
        let runner = ChildProcessRunner::new("__roko_nonexistent_binary__", dir.path())
            .with_heartbeat(false);

        let result = runner.run_one_shot(&[], None, &mut EchoParser).await;

        assert!(
            matches!(result, Err(HarnessError::Io(_))),
            "expected HarnessError::Io for a nonexistent binary, got {result:?}"
        );
    }
}
