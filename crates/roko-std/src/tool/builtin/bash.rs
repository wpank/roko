//! `bash` — execute a shell command.
//!
//! Category: [`ToolCategory::Exec`]. Permission: read + exec.
//! Concurrency: [`ToolConcurrency::Serial`] (shared shell state).
//! Idempotent: no.

use async_trait::async_trait;
use roko_core::child_env;
use roko_core::defaults::DEFAULT_REQUEST_TIMEOUT_MS;
use roko_core::tool::{
    ToolCall, ToolCategory, ToolConcurrency, ToolContext, ToolDef, ToolError, ToolHandler,
    ToolPermission, ToolResult, ToolSchema,
};
use std::ffi::OsString;

use super::child_group;
use super::sandbox::{check_shell_command, require_string};

/// Canonical `snake_case` name.
pub const NAME: &str = "bash";

/// Human-readable description sent to the LLM.
pub const DESCRIPTION: &str = "Execute a shell command via `bash -c` and return its output.";

/// Build the [`ToolDef`] for `bash`.
#[must_use]
pub fn tool_def() -> ToolDef {
    super::std_tool_def(
        NAME,
        DESCRIPTION,
        ToolCategory::Exec,
        ToolPermission::executes(),
    )
    .with_parameters(ToolSchema::from_value(serde_json::json!({
        "type": "object",
        "properties": {
            "command": {
                "type": "string",
                "description": "The shell command to execute via `bash -c`."
            },
            "timeout_ms": {
                "type": "integer",
                "description": "Optional wall-clock timeout in milliseconds. Default 120000 \
                    (`[timeouts] tool_execution_ms`); a longer one, such as for a build, is \
                    honoured up to 600000 (`[timeouts] tool_execution_max_ms`)."
            }
        },
        "required": ["command"],
        "additionalProperties": false
    })))
    .with_concurrency(ToolConcurrency::Serial)
    .with_idempotent(false)
    .with_timeout_ms(DEFAULT_REQUEST_TIMEOUT_MS)
}

// The handler applies roko's shell policy itself (`check_shell_command`,
// the same check SafetyLayer runs before it), so the block holds whichever
// dispatcher runs it, as for the file tools.

/// Handler for `bash` (§36.20).
///
/// Spawns `bash -c <command>` in the worktree with the call's own
/// `timeout_ms`, up to [`ToolContext::max_timeout`], else
/// [`ToolContext::timeout`], as the wall-clock budget
/// ([`ToolContext::call_timeout`], bug-c22bd9). The command's combined
/// stdout+stderr is returned as the tool result's content.
///
/// The command leads a process group of its own, which a call dropped or
/// timed out before the command ends kills ([`child_group`], bug-c83c84).
///
/// The command gets the environment verify steps get
/// ([`child_env::apply_gate_env`]): system, locale and toolchain variables,
/// never a provider key, a secret-looking name, a URL with credentials or a
/// name roko loaded from a `.env` file, unless
/// [`ToolContext::env_passthrough`] names it. It also
/// gets [`child_env::AGENT_ID_ENV`], set to the calling agent's id
/// ([`ToolContext::correlation`]), which marks it and every script it runs
/// as an agent's, so `roko safety release` refuses there (gap-31e8a7).
///
/// Per the sandbox contract, the handler only runs when
/// [`ToolPermission::exec`] is granted; safety policies layer additional
/// allowlist/blocklist checks on top.
#[derive(Debug, Clone, Copy, Default)]
pub struct Handler;

#[async_trait]
impl ToolHandler for Handler {
    fn name(&self) -> &str {
        NAME
    }

    async fn execute(&self, call: ToolCall, ctx: &ToolContext) -> ToolResult {
        run(call, ctx, None).await
    }
}

/// Run `call`. The command inherits `parent_env` in place of roko's own
/// environment when given, filtered by the same policy.
async fn run(
    call: ToolCall,
    ctx: &ToolContext,
    parent_env: Option<Vec<(String, OsString)>>,
) -> ToolResult {
    if !ctx.capabilities.exec {
        return ToolResult::Err(ToolError::PermissionDenied(
            "bash requires exec capability".into(),
        ));
    }
    let command = match require_string(&call.arguments, "command") {
        Ok(c) => c,
        Err(e) => return ToolResult::Err(e),
    };
    if let Err(e) = check_shell_command(&command, ctx.worktree()) {
        return ToolResult::Err(e);
    }
    let timeout = ctx.call_timeout(&call);
    let mut cmd = tokio::process::Command::new("bash");
    cmd.arg("-c").arg(&command);
    cmd.current_dir(ctx.worktree());
    child_env::apply_gate_env(
        cmd.as_std_mut(),
        parent_env.unwrap_or_else(child_env::process_env),
        &ctx.env_passthrough,
    );
    // A call with no agent id (a test's or a tool runner's context) is
    // marked as an unnamed agent's.
    child_env::mark_agent_process(cmd.as_std_mut(), &ctx.correlation.agent_id);

    let output = match child_group::output_within(cmd, timeout.budget).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => {
            return ToolResult::Err(ToolError::Other(format!("bash: spawn failed: {e}")));
        }
        Err(_) => {
            return ToolResult::Err(
                timeout.timed_out(u64::try_from(timeout.budget.as_millis()).unwrap_or(u64::MAX)),
            );
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let combined = if stderr.is_empty() {
        stdout
    } else {
        format!("{stdout}{stderr}")
    };
    if output.status.success() {
        ToolResult::text(combined)
    } else {
        ToolResult::Err(ToolError::Other(format!(
            "bash: exited with status {:?}: {combined}",
            output.status.code()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::tool::ToolContext;
    use std::time::Duration;

    /// Whether process `pid` still exists.
    #[cfg(unix)]
    fn alive(pid: i32) -> bool {
        rustix::process::Pid::from_raw(pid)
            .is_some_and(|pid| rustix::process::test_kill_process(pid).is_ok())
    }

    /// The PID a command wrote to `file`, once it is there (within ten
    /// seconds).
    #[cfg(unix)]
    async fn written_pid(file: &std::path::Path) -> i32 {
        for _ in 0..500 {
            if let Some(pid) = std::fs::read_to_string(file)
                .ok()
                .and_then(|text| text.trim().parse().ok())
            {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no PID in {}", file.display());
    }

    /// Wait up to five seconds for process `pid` to be gone.
    #[cfg(unix)]
    async fn gone(pid: i32) -> bool {
        for _ in 0..100 {
            if !alive(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    /// bug-c83c84: a command leads a process group of its own, apart from
    /// roko's. A signal it sends its own group (`kill -INT 0`) therefore never
    /// reaches roko, where a `roko serve` would take a SIGINT as Ctrl-C.
    #[cfg(unix)]
    #[tokio::test]
    async fn bash_commands_run_in_their_own_process_group() {
        let call = ToolCall::new(
            "c",
            NAME,
            serde_json::json!({"command": "echo $$ $(ps -o pgid= -p $$)"}),
        );
        let ctx = ToolContext::testing(std::env::temp_dir());

        let output = env_output(Handler.execute(call, &ctx).await);
        let ids = output
            .split_whitespace()
            .map(|id| id.parse::<i32>().expect("a process id"))
            .collect::<Vec<_>>();

        assert_eq!(ids.len(), 2, "{output}");
        assert_eq!(ids[0], ids[1], "the command leads its group: {output}");
        let ours = rustix::process::getpgrp().as_raw_nonzero().get();
        assert_ne!(ids[1], ours, "the command shares roko's group: {output}");
    }

    /// bug-c83c84: a call dropped while its command runs, as a cancelled
    /// attempt's is, kills what the command started; so does a timeout.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_stopped_bash_call_kills_what_its_command_started() {
        let dir = tempfile::tempdir().expect("tempdir");
        let command = |file: &str| {
            ToolCall::new(
                "c",
                NAME,
                serde_json::json!({"command": format!("sleep 30 & echo $! > {file}; wait")}),
            )
        };

        let ctx = ToolContext::testing(dir.path());
        let dropped = dir.path().join("dropped.pid");
        let running = Handler.execute(command("dropped.pid"), &ctx);
        let pid = tokio::select! {
            result = running => panic!("the command ended early: {result:?}"),
            pid = written_pid(&dropped) => pid,
        };
        assert!(gone(pid).await, "the dropped call's child outlived it");

        let mut ctx = ToolContext::testing(dir.path());
        ctx.timeout = Duration::from_secs(1);
        let result = Handler.execute(command("timed-out.pid"), &ctx).await;
        assert!(
            matches!(result, ToolResult::Err(ToolError::Timeout { .. })),
            "{result:?}"
        );
        let pid = written_pid(&dir.path().join("timed-out.pid")).await;
        assert!(gone(pid).await, "the timed-out call's child outlived it");
    }

    /// `items` as an inherited environment, after this process's `PATH`.
    #[cfg(unix)]
    fn parent_env(items: &[(&str, &str)]) -> Vec<(String, OsString)> {
        let path = std::env::var_os("PATH")
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| "/usr/bin:/bin".into());
        let mut env = vec![("PATH".to_string(), path)];
        for (name, value) in items {
            env.push(((*name).to_string(), OsString::from(*value)));
        }
        env
    }

    fn env_output(result: ToolResult) -> String {
        match result {
            ToolResult::Ok { .. } => result.text_content(),
            ToolResult::Err(e) => panic!("bash handler failed unexpectedly: {e}"),
        }
    }

    /// With roko's own environment, the command sees no variable that looks
    /// like a credential, whatever this process was started with, and still
    /// sees `PATH`.
    #[tokio::test]
    async fn env_scrubbing_hides_secrets_preserves_safe_keys() {
        let call = ToolCall::new("c", NAME, serde_json::json!({"command": "env"}));
        let ctx = ToolContext::testing(std::env::temp_dir());

        let output = env_output(Handler.execute(call, &ctx).await);

        assert!(
            output.lines().any(|line| line.starts_with("PATH=")),
            "PATH should be inherited by the child process:\n{output}"
        );
        for line in output.lines() {
            let Some((name, _)) = line.split_once('=') else {
                continue;
            };
            assert!(
                !child_env::is_secret_env_name(name) && !child_env::is_provider_key_var(name),
                "{name} leaked into the child env"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bash_tool_keeps_toolchain_env() {
        let parent = parent_env(&[
            ("HOME", "/tmp/tool-home"),
            ("CARGO_HOME", "/tmp/tool-cargo"),
            ("RUSTUP_HOME", "/tmp/tool-rustup"),
            ("CARGO_TARGET_DIR", "/tmp/tool-target"),
            ("DATABASE_URL", "postgres://tool-db"),
            ("OPENAI_API_KEY", "sk-test-not-real"),
            ("MY_SECRET_TOKEN", "tok-test-not-real"),
            ("UNRELATED_SETTING", "not-inherited"),
        ]);
        let call = ToolCall::new("c", NAME, serde_json::json!({"command": "env"}));
        let ctx = ToolContext::testing(std::env::temp_dir())
            .with_env_passthrough(vec!["DATABASE_URL".to_string()]);

        let output = env_output(run(call, &ctx, Some(parent)).await);

        for leaked in ["sk-test-not-real", "tok-test-not-real", "not-inherited"] {
            assert!(!output.contains(leaked), "{leaked} leaked:\n{output}");
        }
        for kept in [
            "HOME=/tmp/tool-home",
            "CARGO_HOME=/tmp/tool-cargo",
            "RUSTUP_HOME=/tmp/tool-rustup",
            "CARGO_TARGET_DIR=/tmp/tool-target",
            "DATABASE_URL=postgres://tool-db",
        ] {
            assert!(output.contains(kept), "{kept} missing:\n{output}");
        }
    }

    /// SR2-04 (bug-751680): a command sees no credential the allowlist's
    /// prefixes used to admit, by name (`NPM_CONFIG__AUTH`, npm's password)
    /// or by value (a `GOPROXY` or npm registry URL with a password), and no
    /// `PGPASSWORD` or `DATABASE_URL` with a password; the toolchain's own
    /// settings and a proxy's URL stay.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_bash_tool_drops_credentials_its_allowlist_admits() {
        let parent = parent_env(&[
            ("HOME", "/tmp/tool-home"),
            ("CARGO_HOME", "/tmp/tool-cargo"),
            ("NPM_CONFIG__AUTH", "npm-auth-not-real"),
            ("npm_config__auth", "npm-auth-lower-not-real"),
            ("npm_config_cache", "/tmp/tool-npm"),
            (
                "npm_config_registry",
                "https://npm-user:npm-pass-not-real@npm.example.com/",
            ),
            (
                "GOPROXY",
                "https://go-user:go-pass-not-real@goproxy.example.com",
            ),
            ("HTTPS_PROXY", "http://proxy-user:proxy-pass@proxy:3128"),
            ("PGPASSWORD", "pg-pass-not-real"),
            (
                "DATABASE_URL",
                "postgres://roko:db-pass-not-real@db.internal/roko",
            ),
        ]);
        let call = ToolCall::new("c", NAME, serde_json::json!({"command": "env"}));
        let ctx = ToolContext::testing(std::env::temp_dir());

        let output = env_output(run(call, &ctx, Some(parent)).await);

        for leaked in [
            "npm-auth-not-real",
            "npm-auth-lower-not-real",
            "npm-pass-not-real",
            "go-pass-not-real",
            "pg-pass-not-real",
            "db-pass-not-real",
        ] {
            assert!(!output.contains(leaked), "{leaked} leaked:\n{output}");
        }
        for kept in [
            "HOME=/tmp/tool-home",
            "CARGO_HOME=/tmp/tool-cargo",
            "npm_config_cache=/tmp/tool-npm",
            "HTTPS_PROXY=http://proxy-user:proxy-pass@proxy:3128",
        ] {
            assert!(output.contains(kept), "{kept} missing:\n{output}");
        }
    }

    /// gap-31e8a7: a command carries `ROKO_AGENT_ID`, set to the calling
    /// agent's id over any value roko inherited, and so does a script it
    /// writes and runs; a call with no agent id is marked all the same.
    #[cfg(unix)]
    #[tokio::test]
    async fn bash_commands_carry_the_agent_id() {
        let dir = tempfile::tempdir().expect("tempdir");
        let command = "printf '%s\\n' 'printf %s \"$ROKO_AGENT_ID\"' > id.sh && sh id.sh";
        let call = || ToolCall::new("c", NAME, serde_json::json!({ "command": command }));
        let parent = parent_env(&[(child_env::AGENT_ID_ENV, "outer")]);
        let agent = ToolContext::testing(dir.path()).with_correlation(
            roko_core::tool::CorrelationEnvelope {
                agent_id: "live-a/glm".to_string(),
                ..roko_core::tool::CorrelationEnvelope::empty()
            },
        );

        let named = env_output(run(call(), &agent, Some(parent.clone())).await);
        let unnamed =
            env_output(run(call(), &ToolContext::testing(dir.path()), Some(parent)).await);

        assert_eq!(named, "live-a/glm");
        assert_eq!(unnamed, child_env::UNNAMED_AGENT_ID);
    }
}
