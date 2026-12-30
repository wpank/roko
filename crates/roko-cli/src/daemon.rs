//! `roko daemon`: a long-lived roko serve with the loops that run nowhere
//! else.
//!
//! `roko daemon start --foreground` builds roko serve's server the way `roko
//! serve` builds it ([`crate::serve_runtime::build_server`]), so the daemon's
//! serve advertises itself in `.roko/runtime/serve.json`, and `roko serve
//! status`, plan runs and the Hermes plugin find it like any other. On top it
//! runs the subscription scheduler, the file watchers and the resident dream
//! loop (gap-4d1bff's hold keeps that loop out of `roko serve`), a
//! Unix-socket IPC server ([`DaemonCmd`]: status, stop, reload,
//! subscriptions), SIGHUP reload, and its own record in `.roko/daemon.json`,
//! which `roko daemon status|stop|logs` read. Without `--foreground` it starts
//! itself detached; `roko daemon install` keeps the project's daemon running
//! under launchd or systemd, one login item or user service per project
//! ([`project_service_id`], bug-6d651d).

use std::fs::{self, File as StdFile};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sysinfo::{Pid, ProcessesToUpdate, System};
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader, SeekFrom};
use tokio::net::{UnixListener, UnixStream};
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, instrument, warn};

/// macOS LaunchAgents plist helpers for daemon installation.
#[cfg(target_os = "macos")]
pub mod launchd;
/// Linux systemd user-service helpers for daemon installation.
#[cfg(target_os = "linux")]
pub mod systemd;

// ─── DaemonCmd IPC protocol ──────────────────────────────────────────────────

/// Commands accepted over the Unix-domain-socket IPC protocol.
///
/// The daemon listens on `$ROKO_STATE_DIR/daemon.sock` (typically
/// `~/.roko/daemon.sock`). Clients send a JSON-encoded `DaemonCmd` and
/// receive a JSON-encoded [`DaemonResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum DaemonCmd {
    /// Return daemon status: uptime, active agents, subscription count,
    /// memory usage.
    Status,
    /// Graceful shutdown: flush pending, backup state, deregister.
    Stop,
    /// Stop then restart with config reload.
    Restart,
    /// Reload configuration, templates, and subscriptions without restart.
    Reload,
    /// Return a snapshot of all monitored subscriptions.
    ListSubscriptions,
    /// Temporarily pause monitoring for a subscription by ID.
    PauseSubscription {
        /// Subscription ID to pause.
        id: String,
    },
    /// Resume a previously paused subscription.
    ResumeSubscription {
        /// Subscription ID to resume.
        id: String,
    },
}

/// Response returned over the daemon IPC socket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonResponse {
    /// Whether the command succeeded.
    pub ok: bool,
    /// The command that was executed.
    pub command: String,
    /// Optional payload (command-specific).
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub data: serde_json::Value,
    /// Error message if `ok` is `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl DaemonResponse {
    fn success(command: &str) -> Self {
        Self {
            ok: true,
            command: command.to_string(),
            data: serde_json::Value::Null,
            error: None,
        }
    }

    fn success_with_data(command: &str, data: serde_json::Value) -> Self {
        Self {
            ok: true,
            command: command.to_string(),
            data,
            error: None,
        }
    }

    fn failure(command: &str, error: impl Into<String>) -> Self {
        Self {
            ok: false,
            command: command.to_string(),
            data: serde_json::Value::Null,
            error: Some(error.into()),
        }
    }
}

/// Subscription summary returned by `ListSubscriptions` and the IPC
/// pause/resume commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionSummary {
    /// Subscription ID.
    pub id: String,
    /// Agent template name.
    pub template: String,
    /// Trigger pattern.
    pub trigger: String,
    /// Whether the subscription is currently enabled.
    pub enabled: bool,
    /// Maximum concurrent dispatches.
    pub concurrency_limit: usize,
}

use crate::load_resolved_config;
use roko_core::config::loader::load_config_unified;
use roko_serve::{self, dreams, fswatcher, scheduler, state::AppState};

/// State of the headless daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DaemonState {
    /// Daemon is initializing.
    Starting,
    /// Daemon is ready and accepting commands.
    Running,
    /// Daemon is shutting down.
    Stopping,
    /// Daemon has stopped.
    Stopped,
}

/// Combined health classification from PID liveness + HTTP probe.
///
/// This is computed by [`classify_daemon_health`] and surfaced in
/// `roko daemon status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonHealthState {
    /// PID is alive and the HTTP `/api/health` endpoint responded OK.
    Running {
        /// Round-trip latency of the HTTP health probe in milliseconds.
        latency_ms: u64,
    },
    /// PID is alive but the HTTP health endpoint did not respond (or returned
    /// a non-2xx status).  The daemon process is present but may be stuck.
    Degraded {
        /// Human-readable reason (e.g. "connection refused", "timeout").
        reason: String,
    },
    /// PID is dead.  If a stale `daemon.json` / PID file was found it has been
    /// cleaned up automatically.
    Stale,
}

impl std::fmt::Display for DaemonHealthState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Running { latency_ms } => write!(f, "running (HTTP {latency_ms}ms)"),
            Self::Degraded { reason } => write!(f, "degraded ({reason})"),
            Self::Stale => write!(f, "stopped (stale PID file cleaned)"),
        }
    }
}

/// HTTP health probe timeout.
const HEALTH_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Classify the health of a daemon whose [`DaemonInfo`] is known.
///
/// 1. If the PID is dead, cleans up stale runtime files and returns
///    [`DaemonHealthState::Stale`].
/// 2. If the PID is alive, sends a GET to `http://127.0.0.1:{port}/health`
///    with a [`HEALTH_PROBE_TIMEOUT`] deadline.
///    - 2xx response → [`DaemonHealthState::Running`] with measured latency.
///    - Any error (connection refused, timeout, non-2xx) →
///      [`DaemonHealthState::Degraded`].
pub async fn classify_daemon_health(workdir: &Path, info: &DaemonInfo) -> DaemonHealthState {
    match pid_is_alive(info.pid) {
        Ok(false) | Err(_) => {
            cleanup_stale_runtime_files(workdir);
            return DaemonHealthState::Stale;
        }
        Ok(true) => {}
    }

    // PID is alive — probe the HTTP health endpoint.
    http_health_probe(info.port).await
}

/// Send a GET request to `http://127.0.0.1:{port}/health`, roko serve's
/// public liveness route, with a [`HEALTH_PROBE_TIMEOUT`] deadline. The API's
/// own `/api/health` needs the serve's credentials when auth is on. Returns
/// the measured latency on success.
pub async fn http_health_probe(port: u16) -> DaemonHealthState {
    let url = format!("http://127.0.0.1:{port}/health");
    let start = std::time::Instant::now();

    let client = match reqwest::Client::builder()
        .timeout(HEALTH_PROBE_TIMEOUT)
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            return DaemonHealthState::Degraded {
                reason: format!("failed to build HTTP client: {err}"),
            };
        }
    };

    match client.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => {
            let latency_ms = start.elapsed().as_millis() as u64;
            DaemonHealthState::Running { latency_ms }
        }
        Ok(resp) => DaemonHealthState::Degraded {
            reason: format!("HTTP {}", resp.status()),
        },
        Err(err) if err.is_timeout() => DaemonHealthState::Degraded {
            reason: "timeout".to_string(),
        },
        Err(err) => DaemonHealthState::Degraded {
            reason: err.to_string(),
        },
    }
}

impl std::fmt::Display for DaemonState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Starting => write!(f, "starting"),
            Self::Running => write!(f, "running"),
            Self::Stopping => write!(f, "stopping"),
            Self::Stopped => write!(f, "stopped"),
        }
    }
}

/// Configuration for the headless daemon.
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    /// Directory for the Unix socket and PID file.
    pub runtime_dir: PathBuf,
    /// Session ID for this daemon instance.
    pub session_id: String,
}

impl DaemonConfig {
    /// Compute the socket path for this daemon session.
    #[must_use]
    pub fn socket_path(&self) -> PathBuf {
        self.runtime_dir
            .join(format!("roko-{}.sock", self.session_id))
    }

    /// Compute the PID file path for this daemon session.
    #[must_use]
    pub fn pid_path(&self) -> PathBuf {
        self.runtime_dir
            .join(format!("roko-{}.pid", self.session_id))
    }
}

/// Persistent daemon metadata stored in `.roko/daemon.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonInfo {
    /// Process identifier.
    pub pid: u32,
    /// HTTP listen port.
    pub port: u16,
    /// Stable session identifier for this daemon instance.
    pub session_id: String,
    /// When the daemon started.
    pub started_at: DateTime<Utc>,
    /// Current daemon state.
    pub state: DaemonState,
}

/// Headless daemon context.
#[derive(Debug)]
pub struct DaemonMode {
    /// Daemon configuration.
    pub config: DaemonConfig,
    /// Current state of the daemon.
    pub state: DaemonState,
    /// Number of commands processed.
    pub commands_processed: usize,
}

impl DaemonMode {
    /// Create a new daemon instance.
    #[must_use]
    pub const fn new(config: DaemonConfig) -> Self {
        Self {
            config,
            state: DaemonState::Starting,
            commands_processed: 0,
        }
    }

    /// Create a daemon with default runtime directory under the given workdir.
    #[must_use]
    pub fn with_workdir(workdir: &Path, session_id: String) -> Self {
        let config = DaemonConfig {
            runtime_dir: roko_fs::RokoLayout::for_project(workdir).daemon_runtime_dir(),
            session_id,
        };
        Self::new(config)
    }

    /// Transition the daemon to the running state.
    pub const fn start(&mut self) {
        self.state = DaemonState::Running;
    }

    /// Request the daemon to stop.
    pub const fn stop(&mut self) {
        self.state = DaemonState::Stopping;
    }

    /// Mark the daemon as fully stopped.
    pub const fn mark_stopped(&mut self) {
        self.state = DaemonState::Stopped;
    }

    /// Record that a command was processed.
    pub const fn record_command(&mut self) {
        self.commands_processed += 1;
    }

    /// Check if the daemon is in a state that accepts commands.
    #[must_use]
    pub fn is_accepting(&self) -> bool {
        self.state == DaemonState::Running
    }

    /// Generate a status summary for the daemon.
    #[must_use]
    pub fn status_summary(&self) -> DaemonStatus {
        DaemonStatus {
            session_id: self.config.session_id.clone(),
            state: self.state.clone(),
            socket_path: self.config.socket_path(),
            commands_processed: self.commands_processed,
            pid: std::process::id(),
        }
    }
}

/// Status snapshot of a running daemon, returned by `roko status`.
#[derive(Debug, Clone)]
pub struct DaemonStatus {
    /// Session ID.
    pub session_id: String,
    /// Current state.
    pub state: DaemonState,
    /// Path to the Unix socket.
    pub socket_path: PathBuf,
    /// Number of commands processed.
    pub commands_processed: usize,
    /// Process ID.
    pub pid: u32,
}

impl std::fmt::Display for DaemonStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "session : {}", self.session_id)?;
        writeln!(f, "state   : {}", self.state)?;
        writeln!(f, "socket  : {}", self.socket_path.display())?;
        writeln!(f, "commands: {}", self.commands_processed)?;
        write!(f, "pid     : {}", self.pid)
    }
}

/// Start the daemon in foreground or background mode.
#[instrument(skip_all, fields(workdir = %workdir.display(), foreground, port))]
pub async fn daemon_start(workdir: &Path, foreground: bool, port: u16) -> Result<()> {
    ensure_runtime_dirs(workdir)?;

    if let Some(info) = read_daemon_info(workdir)? {
        if pid_is_alive(info.pid)? {
            return Err(anyhow!(
                "daemon already running (pid {}, port {})",
                info.pid,
                info.port
            ));
        }

        cleanup_stale_runtime_files(workdir);
    }

    if !foreground {
        // A bind the safety check refuses fails here, in the caller's
        // terminal, before a child starts (bug-96b6d9).
        daemon_http_addr(&load_config_unified(workdir)?, port)?;
        spawn_detached_child(workdir, port)?;
        return Ok(());
    }

    // The detached parent returns immediately; the foreground child owns the
    // single-writer guard for the daemon's complete state-mutating lifetime.
    let _workspace_lock = crate::workspace_lock::acquire_workspace_lock(
        roko_fs::RokoLayout::for_project(&workdir).root(),
    )?;

    let core_config = load_config_unified(workdir)?;
    // Refuse an unsafe bind before daemon.json and the loops (bug-96b6d9);
    // the server checks the address it binds again.
    daemon_http_addr(&core_config, port)?;
    let cli_config = load_resolved_config(workdir)?.config;
    let dream_config = cli_config.dream_loop_config();
    dream_config
        .effective_schedule()
        .validate()
        .context("validate dream schedule")?;
    let strategy_space = cli_config.daimon.strategy_space.clone();

    // roko serve's own server, built as `roko serve` builds it: it
    // advertises itself in serve.json, so `roko serve status`, plan runs and
    // the Hermes plugin find the daemon's serve (find-018585). It binds
    // before daemon.json is written, so a port in use fails the start.
    let workdir_path = workdir
        .canonicalize()
        .unwrap_or_else(|_| workdir.to_path_buf());
    let built = crate::serve_runtime::build_server(
        &workdir_path,
        cli_config,
        crate::serve_runtime::ServeLaunch {
            port: Some(port),
            build: roko_serve::BuildInfo::from_build_script(
                env!("ROKO_GIT_HASH"),
                env!("ROKO_GIT_DIRTY"),
            ),
            ..crate::serve_runtime::ServeLaunch::default()
        },
    )
    .await?;
    let (state, server_task) = built.builder.start_background().await?;
    // The daimon explores the workspace's `[daimon] strategy_space`.
    let _ = state
        .affect_engine
        .lock()
        .await
        .configure_strategy_space(strategy_space);

    let info = DaemonInfo {
        pid: std::process::id(),
        port,
        session_id: format!("daemon-{}", uuid::Uuid::new_v4()),
        started_at: Utc::now(),
        state: DaemonState::Running,
    };
    write_daemon_info(workdir, &info)?;

    // The server runs the dispatch and feedback loops, as every roko serve
    // does; the daemon adds its scheduler, its file watchers and the resident
    // dream loop, which gap-4d1bff's hold keeps out of roko serve.
    let _scheduler = scheduler::start_scheduler(Arc::clone(&state));
    let _watchers = fswatcher::start_watchers(Arc::clone(&state));
    let _dreams = dreams::start_dream_loop(Arc::clone(&state), dream_config)?;
    let shutdown_request = CancellationToken::new();
    let ipc_server = match start_ipc_server(Arc::clone(&state), shutdown_request.clone()).await {
        Ok(handle) => handle,
        Err(err) => {
            shutdown_request.cancel();
            state.shutdown().await;
            return Err(err);
        }
    };

    // A server that stops by itself (an error) stops the daemon.
    let server_shutdown = shutdown_request.clone();
    let server = tokio::spawn(async move {
        let result = server_task
            .await
            .unwrap_or_else(|join_err| Err(anyhow!("the server task failed: {join_err}")));
        if !server_shutdown.is_cancelled() {
            server_shutdown.cancel();
        }
        result
    });
    let reload_signal_task = tokio::spawn(wait_for_reload_signal(Arc::clone(&state)));
    // The daemon stops gracefully on SIGINT and SIGTERM, as `roko serve`
    // does, rather than through the binary's exit-143 handler, so its server
    // removes the serve.json it wrote.
    let _signals = crate::cli_signals::claim_termination_signals();
    let signal_task = tokio::spawn(wait_for_shutdown_signal());

    tokio::select! {
        _ = shutdown_request.cancelled() => {}
        result = signal_task => {
            match result {
                Ok(()) => shutdown_request.cancel(),
                Err(join_err) => {
                    shutdown_request.cancel();
                    state.shutdown().await;
                    return Err(join_err.into());
                }
            }
        }
    }

    graceful_shutdown_daemon(
        workdir,
        Arc::clone(&state),
        &info,
        shutdown_request,
        reload_signal_task,
        server,
        ipc_server,
    )
    .await
}

/// Stop the active daemon for the current working directory.
#[instrument(skip_all, fields(workdir = %workdir.display()))]
pub async fn daemon_stop(workdir: &Path) -> Result<()> {
    let info = match read_daemon_info(&workdir)? {
        Some(info) => info,
        None => {
            cleanup_daemon_files(&workdir);
            return Ok(());
        }
    };

    let socket_path = daemon_bound_socket_path(&workdir);
    let mut ipc_stopped = false;
    if let Ok(mut stream) = UnixStream::connect(&socket_path).await {
        if stream.write_all(b"stop").await.is_ok() {
            let _ = stream.shutdown().await;
            ipc_stopped = true;
        }
    }

    if !ipc_stopped {
        #[cfg(unix)]
        {
            if let Err(err) = send_signal(info.pid, "TERM") {
                warn!(error = %err, pid = info.pid, "failed to send SIGTERM to daemon");
            }
        }
    }

    let graceful_timeout = Duration::from_secs(90);
    let poll_interval = Duration::from_millis(250);
    let started = std::time::Instant::now();
    while started.elapsed() < graceful_timeout {
        if !pid_is_alive(info.pid)? {
            cleanup_shutdown_runtime_files(&workdir);
            return Ok(());
        }
        sleep(poll_interval).await;
    }

    if pid_is_alive(info.pid)? {
        #[cfg(unix)]
        {
            if let Err(err) = send_signal(info.pid, "KILL") {
                warn!(error = %err, pid = info.pid, "failed to send SIGKILL to daemon");
            }
        }
    }

    cleanup_shutdown_runtime_files(&workdir);
    Ok(())
}

/// Restart the active daemon for the current working directory.
#[instrument(skip_all, fields(workdir = %workdir.display(), port))]
pub async fn daemon_restart(workdir: &Path, port: u16) -> Result<()> {
    daemon_stop(workdir).await?;
    daemon_start(workdir, false, port).await
}

/// What a project's service install is named by: the first 12 hex digits of
/// the sha256 of its path, so each project gets a launchd label and a
/// systemd unit of its own (bug-6d651d).
#[must_use]
pub fn project_service_id(project: &Path) -> String {
    use sha2::Digest as _;
    use std::fmt::Write as _;
    let digest = sha2::Sha256::digest(project.as_os_str().as_encoded_bytes());
    digest
        .iter()
        .take(6)
        .fold(String::with_capacity(12), |mut id, byte| {
            let _ = write!(id, "{byte:02x}");
            id
        })
}

/// Keep `workdir`'s daemon running under the host's service manager, on
/// `port`: a launchd login item on macOS, a systemd user service on Linux,
/// one per project (bug-6d651d). Installing again replaces the project's
/// item.
///
/// # Errors
///
/// The project cannot be resolved, the item cannot be written or loaded, or
/// this host has neither service manager.
pub fn daemon_install(workdir: &Path, port: u16) -> Result<()> {
    let project = workdir
        .canonicalize()
        .with_context(|| format!("resolve {}", workdir.display()))?;
    let logs_dir = roko_fs::RokoLayout::for_project(&project).logs_dir();
    fs::create_dir_all(&logs_dir).with_context(|| format!("create {}", logs_dir.display()))?;

    #[cfg(target_os = "macos")]
    {
        return daemon_install_launchd(&project, port);
    }

    #[cfg(target_os = "linux")]
    {
        return systemd::install_systemd(&project, port);
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (project, port);
        Err(anyhow!(
            "daemon install is only supported on macOS (launchd) and Linux (systemd)"
        ))
    }
}

/// Remove `workdir`'s daemon from the host's service manager; other
/// projects' items stay.
///
/// # Errors
///
/// The item cannot be removed, or this host has neither service manager.
pub fn daemon_uninstall(workdir: &Path) -> Result<()> {
    let project = workdir
        .canonicalize()
        .unwrap_or_else(|_| workdir.to_path_buf());

    #[cfg(target_os = "macos")]
    {
        return daemon_uninstall_launchd(&project);
    }

    #[cfg(target_os = "linux")]
    {
        return systemd::uninstall_systemd(&project);
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = project;
        Err(anyhow!(
            "daemon uninstall is only supported on macOS (launchd) and Linux (systemd)"
        ))
    }
}

/// The other projects' roko login items in `launch_agents` whose daemon
/// listens on `port`, beside `own`, `project`'s item: two daemons on one
/// port would fail to bind, and launchd would start the loser again and
/// again.
#[cfg(target_os = "macos")]
fn login_items_on_port(launch_agents: &Path, own: &Path, port: u16) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(launch_agents) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path != own)
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with(launchd::LABEL_PREFIX) && name.ends_with(".plist")
                })
        })
        .filter(|path| {
            fs::read_to_string(path)
                .ok()
                .and_then(|plist| launchd::plist_port(&plist))
                == Some(port)
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn daemon_install_launchd(project: &Path, port: u16) -> Result<()> {
    let plist_path = launchd::plist_path(project);
    let plist_dir = plist_path
        .parent()
        .context("resolve LaunchAgents directory")?;
    fs::create_dir_all(plist_dir).with_context(|| format!("create {}", plist_dir.display()))?;
    if let Some(other) = login_items_on_port(plist_dir, &plist_path, port).first() {
        return Err(anyhow!(
            "another project's roko daemon ({}) listens on port {port}; install this one on \
             another port with `roko daemon install --port <port>`",
            other.display()
        ));
    }

    let plist = launchd::generate_plist(project, port);
    fs::write(&plist_path, plist).with_context(|| format!("write {}", plist_path.display()))?;

    // Installing again replaces the loaded item.
    let uid = rustix::process::getuid().as_raw();
    let label = launchd::label(project);
    let _ = Command::new("launchctl")
        .args(launchd::bootout_args(uid, &label))
        .status();
    let args = launchd::bootstrap_args(uid, &plist_path);
    let status = Command::new("launchctl")
        .args(&args)
        .status()
        .with_context(|| format!("run launchctl {}", args.join(" ")))?;
    if !status.success() {
        return Err(anyhow!("launchctl {} failed with {status}", args.join(" ")));
    }

    Ok(())
}

#[cfg(target_os = "macos")]
fn daemon_uninstall_launchd(project: &Path) -> Result<()> {
    let plist_path = launchd::plist_path(project);

    // An item never installed is already uninstalled.
    if plist_path.exists() {
        let uid = rustix::process::getuid().as_raw();
        let args = launchd::bootout_args(uid, &launchd::label(project));
        let status = Command::new("launchctl")
            .args(&args)
            .status()
            .with_context(|| format!("run launchctl {}", args.join(" ")))?;

        if !status.success() {
            // Warn but continue so we still remove the stale plist file.
            warn!(
                "launchctl {} exited with {status}; the item may not have been loaded",
                args.join(" ")
            );
        }

        fs::remove_file(&plist_path).with_context(|| format!("remove {}", plist_path.display()))?;
    }

    Ok(())
}

/// Print daemon status for the current working directory.
///
/// Reports one of three health states:
/// - **Running** — PID alive and HTTP `/api/health` probe returned 2xx.
/// - **Degraded** — PID alive but HTTP probe failed (stuck / unhealthy).
/// - **Stale** — PID dead; stale runtime files cleaned up automatically.
#[instrument(skip_all, fields(workdir = %workdir.display()))]
pub async fn daemon_status(workdir: &Path) -> Result<()> {
    let info = match read_daemon_info(&workdir)? {
        Some(info) => info,
        None => {
            print_daemon_status_table(
                DaemonState::Stopped,
                None,
                None,
                None,
                None,
                None,
                None,
                count_signals_processed(&workdir).await?,
            );
            return Ok(());
        }
    };

    let signals_processed = count_signals_processed(&workdir).await?;
    let health = classify_daemon_health(&workdir, &info).await;

    match &health {
        DaemonHealthState::Stale => {
            // Runtime files already cleaned up by classify_daemon_health.
            print_daemon_status_table(
                DaemonState::Stopped,
                Some(info.pid),
                Some(info.port),
                None,
                None,
                None,
                Some(&health),
                signals_processed,
            );
            return Ok(());
        }
        DaemonHealthState::Degraded { .. } => {
            print_daemon_status_table(
                info.state.clone(),
                Some(info.pid),
                Some(info.port),
                None,
                None,
                None,
                Some(&health),
                signals_processed,
            );
            return Ok(());
        }
        DaemonHealthState::Running { .. } => {}
    }

    // PID is alive and HTTP is healthy — fetch richer IPC status.
    let ipc_result = ipc_status(&daemon_bound_socket_path(&workdir)).await;

    print_daemon_status_table(
        info.state.clone(),
        Some(info.pid),
        Some(info.port),
        ipc_result.as_ref().map(|r| r.uptime_secs),
        ipc_result.as_ref().map(|r| r.active_agents),
        ipc_result.as_ref().map(|r| r.subscriptions),
        Some(&health),
        signals_processed,
    );
    Ok(())
}

/// Reload daemon templates and subscriptions without restarting active agents.
#[instrument(skip_all, fields(workdir = %workdir.display()))]
pub async fn daemon_reload(workdir: &Path) -> Result<()> {
    let socket_path = daemon_bound_socket_path(&workdir);
    let mut stream = UnixStream::connect(&socket_path)
        .await
        .with_context(|| format!("connect {}", socket_path.display()))?;
    stream
        .write_all(b"reload")
        .await
        .context("send daemon reload request")?;
    stream
        .shutdown()
        .await
        .context("close daemon reload request")?;

    let mut buf = Vec::new();
    stream
        .read_to_end(&mut buf)
        .await
        .context("read daemon reload response")?;
    let reply: DaemonResponse = serde_json::from_slice(&buf).with_context(|| {
        format!(
            "parse daemon reload response from {}",
            socket_path.display()
        )
    })?;
    if !reply.ok {
        return Err(anyhow!(
            reply
                .error
                .unwrap_or_else(|| "daemon reload failed".to_string())
        ));
    }
    let reload: DaemonReloadCounts = serde_json::from_value(reply.data).with_context(|| {
        format!(
            "read the daemon's reload counts from {}",
            socket_path.display()
        )
    })?;

    println!(
        "daemon {}: subscriptions={}, templates={}, loaded={}",
        reply.command, reload.subscriptions, reload.templates, reload.loaded
    );
    if !reload.warnings.is_empty() {
        println!("warnings: {}", reload.warnings.join("; "));
    }
    Ok(())
}

/// Print daemon logs for the current working directory.
#[instrument(skip_all, fields(workdir = %workdir.display(), follow, lines))]
pub async fn daemon_logs(workdir: &Path, follow: bool, lines: usize) -> Result<()> {
    let path = log_path(&workdir, "daemon.log");

    if follow {
        follow_daemon_log(&path).await
    } else {
        print_recent_daemon_logs(&path, lines).await
    }
}

fn ensure_runtime_dirs(workdir: &Path) -> Result<()> {
    fs::create_dir_all(daemon_root_dir(workdir))
        .with_context(|| format!("create {}", daemon_root_dir(workdir).display()))?;
    fs::create_dir_all(daemon_logs_dir(workdir))
        .with_context(|| format!("create {}", daemon_logs_dir(workdir).display()))?;
    Ok(())
}

fn daemon_root_dir(workdir: &Path) -> PathBuf {
    roko_fs::RokoLayout::for_project(workdir)
        .root()
        .to_path_buf()
}

fn daemon_logs_dir(workdir: &Path) -> PathBuf {
    roko_fs::RokoLayout::for_project(workdir).logs_dir()
}

fn daemon_json_path(workdir: &Path) -> PathBuf {
    daemon_root_dir(workdir).join("daemon.json")
}

fn daemon_pid_path(workdir: &Path) -> PathBuf {
    daemon_root_dir(workdir).join("daemon.pid")
}

fn daemon_socket_path(workdir: &Path) -> PathBuf {
    daemon_root_dir(workdir).join("daemon.sock")
}

/// Where the daemon's control socket listens: `.roko/daemon.sock`, or the
/// short path its pointer file `daemon.sock.path` names when that is too
/// long for `sun_path` (gap-604ff6, as for the StateHub socket, 1224).
fn daemon_bound_socket_path(workdir: &Path) -> PathBuf {
    crate::state_hub_ipc::bound_socket_path(&daemon_socket_path(workdir))
}

/// Bind the daemon's control socket, owner-only: at `.roko/daemon.sock`, or
/// under a deep checkout in a short private directory that
/// `daemon.sock.path` names for clients ([`daemon_bound_socket_path`]).
/// Returns the listener and the path it is bound at.
fn bind_daemon_socket(workdir: &Path) -> Result<(UnixListener, PathBuf)> {
    let home = daemon_socket_path(workdir);
    if let Some(parent) = home.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    crate::state_hub_ipc::bind_socket(workdir, &home)
}

/// Remove the daemon's control socket, wherever it is bound, and its
/// pointer file (`state_hub_ipc::remove_bound_socket`).
fn remove_daemon_socket(workdir: &Path) {
    let home = daemon_socket_path(workdir);
    crate::state_hub_ipc::remove_bound_socket(&home, &daemon_bound_socket_path(workdir));
    let _ = fs::remove_file(home);
}

fn log_path(workdir: &Path, name: &str) -> PathBuf {
    daemon_logs_dir(workdir).join(name)
}

fn spawn_detached_child(workdir: &Path, port: u16) -> Result<()> {
    ensure_runtime_dirs(workdir)?;
    let exe = std::env::current_exe().context("resolve current executable")?;
    let port = port.to_string();
    let stdout = StdFile::create(log_path(workdir, "daemon.log"))
        .with_context(|| format!("open {}", log_path(workdir, "daemon.log").display()))?;
    let stderr = StdFile::create(log_path(workdir, "daemon.err"))
        .with_context(|| format!("open {}", log_path(workdir, "daemon.err").display()))?;
    let args: Vec<std::ffi::OsString> = ["daemon", "start", "--foreground", "--port", &port]
        .into_iter()
        .map(std::ffi::OsString::from)
        .collect();

    // The one detached spawn of the CLI, shared with `roko serve --detach`.
    let child = crate::serve_lifecycle::spawn_detached(&crate::serve_lifecycle::DetachedCommand {
        program: &exe,
        args: &args,
        cwd: workdir,
        stdout,
        stderr,
        env_remove: &[],
    })
    .context("spawn detached daemon")?;

    println!("daemon started (pid {})", child.id());
    Ok(())
}

fn read_daemon_info(workdir: &Path) -> Result<Option<DaemonInfo>> {
    let path = daemon_json_path(workdir);
    if !path.exists() {
        return Ok(None);
    }

    let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let info = serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    Ok(Some(info))
}

fn write_daemon_info(workdir: &Path, info: &DaemonInfo) -> Result<()> {
    write_daemon_json(workdir, info)?;
    let pid_path = daemon_pid_path(workdir);
    fs::write(&pid_path, info.pid.to_string())
        .with_context(|| format!("write {}", pid_path.display()))?;
    Ok(())
}

fn write_daemon_json(workdir: &Path, info: &DaemonInfo) -> Result<()> {
    let json_path = daemon_json_path(workdir);
    if let Some(parent) = json_path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(info).context("serialize daemon metadata")?;
    fs::write(&json_path, text).with_context(|| format!("write {}", json_path.display()))?;
    Ok(())
}

fn cleanup_stale_runtime_files(workdir: &Path) {
    let json_path = daemon_json_path(workdir);
    let pid_path = daemon_pid_path(workdir);
    let _ = fs::remove_file(json_path);
    let _ = fs::remove_file(pid_path);
    remove_daemon_socket(workdir);
}

fn cleanup_daemon_files(workdir: &Path) {
    let json_path = daemon_json_path(workdir);
    let pid_path = daemon_pid_path(workdir);
    let _ = fs::remove_file(json_path);
    let _ = fs::remove_file(pid_path);
    remove_daemon_socket(workdir);
}

fn cleanup_shutdown_runtime_files(workdir: &Path) {
    let pid_path = daemon_pid_path(workdir);
    let _ = fs::remove_file(pid_path);
    remove_daemon_socket(workdir);
}

fn pid_is_alive(pid: u32) -> Result<bool> {
    let mut system = System::new_all();
    system.refresh_processes(ProcessesToUpdate::All, true);
    Ok(system.process(Pid::from_u32(pid)).is_some())
}

async fn follow_daemon_log(path: &Path) -> Result<()> {
    let poll_interval = Duration::from_millis(200);

    loop {
        let file = match File::open(path).await {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                sleep(poll_interval).await;
                continue;
            }
            Err(err) => return Err(err).with_context(|| format!("open {}", path.display())),
        };

        let mut reader = BufReader::new(file);
        reader
            .seek(SeekFrom::End(0))
            .await
            .with_context(|| format!("seek {}", path.display()))?;

        loop {
            let mut line = String::new();
            let bytes = reader
                .read_line(&mut line)
                .await
                .with_context(|| format!("read {}", path.display()))?;
            if bytes == 0 {
                sleep(poll_interval).await;
                continue;
            }

            print!("{line}");
            std::io::stdout()
                .flush()
                .context("flush daemon log output")?;
        }
    }
}

async fn print_recent_daemon_logs(path: &Path, lines: usize) -> Result<()> {
    if lines == 0 {
        return Ok(());
    }

    let mut file = match File::open(path).await {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err).with_context(|| format!("open {}", path.display())),
    };

    let mut contents = Vec::new();
    file.read_to_end(&mut contents)
        .await
        .with_context(|| format!("read {}", path.display()))?;
    if contents.is_empty() {
        return Ok(());
    }

    let mut end = contents.len();
    let mut out = Vec::new();

    while end > 0 && contents[end - 1] == b'\n' {
        end -= 1;
    }

    while out.len() < lines {
        let start = contents[..end]
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map(|idx| idx + 1)
            .unwrap_or(0);

        let mut line = contents[start..end].to_vec();
        if matches!(line.last(), Some(b'\r')) {
            line.pop();
        }
        out.push(String::from_utf8_lossy(&line).into_owned());

        if start == 0 {
            break;
        }
        end = start - 1;
    }

    out.reverse();
    for line in out {
        println!("{line}");
    }
    Ok(())
}

/// What the daemon's `status` command reports, the `data` of its
/// [`DaemonResponse`] ([`dispatch_daemon_cmd`]).
#[derive(Debug, Deserialize)]
struct DaemonStatusResponse {
    active_agents: usize,
    subscriptions: usize,
    uptime_secs: u64,
}

/// Ask the daemon listening on `socket_path` for its status; `None` when it
/// cannot be asked, refuses, or its reply cannot be read.
async fn ipc_status(socket_path: &Path) -> Option<DaemonStatusResponse> {
    let mut stream = UnixStream::connect(socket_path).await.ok()?;
    let _ = stream.write_all(b"status").await;
    let _ = stream.shutdown().await;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.ok()?;
    let reply: DaemonResponse = serde_json::from_slice(&buf).ok()?;
    if !reply.ok {
        return None;
    }
    serde_json::from_value(reply.data).ok()
}

/// What the daemon's `reload` command reports, the `data` of its
/// [`DaemonResponse`] ([`dispatch_daemon_cmd`]).
#[derive(Debug, Deserialize)]
struct DaemonReloadCounts {
    subscriptions: usize,
    templates: usize,
    loaded: usize,
    #[serde(default)]
    warnings: Vec<String>,
}

/// How the daemon's own reload went ([`reload_daemon_runtime`]); the IPC
/// reply carries it as a [`DaemonResponse`].
#[derive(Debug)]
struct DaemonReloadResponse {
    ok: bool,
    subscriptions: usize,
    templates: usize,
    loaded: usize,
    warnings: Vec<String>,
    error: Option<String>,
}

fn print_daemon_status_table(
    state: DaemonState,
    pid: Option<u32>,
    port: Option<u16>,
    uptime_secs: Option<u64>,
    active_agents: Option<usize>,
    subscriptions: Option<usize>,
    health: Option<&DaemonHealthState>,
    total_signals_processed: usize,
) {
    println!("{:<26}{}", "field", "value");
    println!("{:-<26}{}", "", "");
    println!("{:<26}{}", "state", state);
    println!(
        "{:<26}{}",
        "PID",
        pid.map_or_else(|| "n/a".to_string(), |value| value.to_string())
    );
    println!(
        "{:<26}{}",
        "port",
        port.map_or_else(|| "n/a".to_string(), |value| value.to_string())
    );
    println!(
        "{:<26}{}",
        "uptime",
        uptime_secs.map_or_else(|| "n/a".to_string(), format_uptime)
    );
    println!(
        "{:<26}{}",
        "active agents",
        active_agents.map_or_else(|| "n/a".to_string(), |value| value.to_string())
    );
    println!(
        "{:<26}{}",
        "subscriptions",
        subscriptions.map_or_else(|| "n/a".to_string(), |value| value.to_string())
    );
    // Health: show the classified state and latency_ms when available.
    if let Some(h) = health {
        println!("{:<26}{}", "health", h);
        if let DaemonHealthState::Running { latency_ms } = h {
            println!("{:<26}{}ms", "health probe latency", latency_ms);
        }
    }
    println!(
        "{:<26}{}",
        "total signals processed", total_signals_processed
    );
}

fn format_uptime(total_secs: u64) -> String {
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let minutes = (total_secs % 3_600) / 60;
    let seconds = total_secs % 60;

    if days > 0 {
        format!("{days}d {hours:02}h {minutes:02}m {seconds:02}s")
    } else if hours > 0 {
        format!("{hours}h {minutes:02}m {seconds:02}s")
    } else if minutes > 0 {
        format!("{minutes}m {seconds:02}s")
    } else {
        format!("{seconds}s")
    }
}

/// The signals in the workspace's signal log: the lines of
/// `.roko/signals.jsonl`, which roko serve and the daemon write, or of the
/// legacy `engrams.jsonl` when only that exists (bug-a615fd).
async fn count_signals_processed(workdir: &Path) -> Result<usize> {
    let path = roko_fs::RokoLayout::for_project(workdir).signals_path_with_fallback();
    match tokio::fs::read_to_string(&path).await {
        Ok(text) => Ok(text.lines().filter(|line| !line.trim().is_empty()).count()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(err) => Err(err).with_context(|| format!("read {}", path.display())),
    }
}

#[cfg(unix)]
fn send_signal(pid: u32, signal: &str) -> Result<()> {
    let pid = pid.to_string();
    let status = Command::new("kill")
        .arg(format!("-{signal}"))
        .arg(&pid)
        .status()
        .with_context(|| format!("run kill -{signal} {pid}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(anyhow!("kill -{signal} {pid} exited with {status}"))
    }
}

async fn start_ipc_server(
    state: Arc<AppState>,
    shutdown_request: CancellationToken,
) -> Result<JoinHandle<()>> {
    let (listener, socket_path) = bind_daemon_socket(&state.workdir)?;
    let pointer = crate::state_hub_ipc::socket_pointer_path(&daemon_socket_path(&state.workdir));

    Ok(tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown_request.cancelled() => {
                    break;
                }
                result = listener.accept() => {
                    let (stream, _) = match result {
                        Ok(pair) => pair,
                        Err(err) => {
                            warn!(error = %err, path = %socket_path.display(), "daemon IPC accept failed");
                            shutdown_request.cancel();
                            break;
                        }
                    };

                    let state = Arc::clone(&state);
                    let shutdown_request = shutdown_request.clone();
                    tokio::spawn(async move {
                        if let Err(err) = handle_ipc_command(stream, state, shutdown_request).await {
                            warn!(error = %err, "daemon IPC command failed");
                        }
                    });
                }
            }
        }

        let _ = tokio::fs::remove_file(&socket_path).await;
        let _ = tokio::fs::remove_file(&pointer).await;
    }))
}

/// Parse an IPC request as either a JSON `DaemonCmd` or a legacy plain-text
/// command. Plain-text commands (`status`, `stop`, `reload`, `shutdown`) are
/// still accepted for backward compatibility with existing `daemon_stop` and
/// `daemon_status` callers.
fn parse_ipc_request(raw: &str) -> Result<DaemonCmd, String> {
    let trimmed = raw.trim();
    // Try JSON first.
    if trimmed.starts_with('{') {
        return serde_json::from_str(trimmed).map_err(|e| format!("invalid JSON command: {e}"));
    }
    // Legacy plain-text fallback.
    match trimmed.to_ascii_lowercase().as_str() {
        "status" => Ok(DaemonCmd::Status),
        "stop" | "shutdown" => Ok(DaemonCmd::Stop),
        "reload" => Ok(DaemonCmd::Reload),
        "restart" => Ok(DaemonCmd::Restart),
        "list_subscriptions" => Ok(DaemonCmd::ListSubscriptions),
        other => Err(format!("unknown command: {other}")),
    }
}

/// The most a daemon IPC request may hold.
const MAX_IPC_REQUEST_BYTES: u64 = 64 * 1024;

/// How long a client has to send its request once it has connected.
const IPC_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// Answer the one request a client sends on `stream` ([`read_ipc_request`]).
async fn handle_ipc_command(
    stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    state: Arc<AppState>,
    shutdown_request: CancellationToken,
) -> Result<()> {
    answer_ipc_request(stream, state, shutdown_request, IPC_REQUEST_TIMEOUT).await
}

/// The request on `stream` (ASYNC-11): one line, up to a newline or the
/// client's end of its side, whichever comes first, however many reads it
/// takes to arrive. `None` when it is longer than [`MAX_IPC_REQUEST_BYTES`].
///
/// # Errors
///
/// When the client sends nothing within `within`, or the read fails.
async fn read_ipc_request(
    stream: &mut (impl tokio::io::AsyncRead + Unpin),
    within: Duration,
) -> Result<Option<String>> {
    let mut request = Vec::new();
    let mut limited = BufReader::new(stream.take(MAX_IPC_REQUEST_BYTES + 1));
    timeout(within, limited.read_until(b'\n', &mut request))
        .await
        .map_err(|_| anyhow!("no daemon IPC request within {}s", within.as_secs()))?
        .context("read daemon IPC request")?;
    if request.len() as u64 > MAX_IPC_REQUEST_BYTES {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&request).into_owned()))
}

/// [`handle_ipc_command`] with `within` as the time the client has to send
/// its request.
async fn answer_ipc_request(
    mut stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    state: Arc<AppState>,
    shutdown_request: CancellationToken,
    within: Duration,
) -> Result<()> {
    let Some(raw) = read_ipc_request(&mut stream, within).await? else {
        let error = format!("request longer than {MAX_IPC_REQUEST_BYTES} bytes");
        let resp = DaemonResponse::failure("unknown", &error);
        let bytes = serde_json::to_vec(&resp).unwrap_or_default();
        stream.write_all(&bytes).await?;
        stream.write_all(b"\n").await?;
        return Ok(());
    };

    let cmd = match parse_ipc_request(&raw) {
        Ok(cmd) => cmd,
        Err(err) => {
            let resp = DaemonResponse::failure("unknown", &err);
            let bytes = serde_json::to_vec(&resp).unwrap_or_default();
            stream.write_all(&bytes).await?;
            stream.write_all(b"\n").await?;
            return Ok(());
        }
    };

    let response = dispatch_daemon_cmd(cmd, &state, &shutdown_request).await;
    let bytes = serde_json::to_vec(&response).unwrap_or_default();
    stream.write_all(&bytes).await?;
    stream.write_all(b"\n").await?;
    Ok(())
}

/// Execute a parsed `DaemonCmd` and produce a response.
async fn dispatch_daemon_cmd(
    cmd: DaemonCmd,
    state: &AppState,
    shutdown_request: &CancellationToken,
) -> DaemonResponse {
    match cmd {
        DaemonCmd::Status => {
            let active_agents = state.supervisor.count().await;
            let subscriptions = state.subscriptions.all().len();
            let uptime_secs = state.started_at.elapsed().as_secs();
            DaemonResponse::success_with_data(
                "status",
                json!({
                    "pid": std::process::id(),
                    "active_agents": active_agents,
                    "subscriptions": subscriptions,
                    "uptime_secs": uptime_secs,
                }),
            )
        }
        DaemonCmd::Stop => {
            shutdown_request.cancel();
            DaemonResponse::success("stop")
        }
        DaemonCmd::Restart => {
            // Restart is handled by the caller re-invoking daemon_start after
            // daemon_stop completes. From the IPC perspective we trigger stop.
            shutdown_request.cancel();
            DaemonResponse::success("restart")
        }
        DaemonCmd::Reload => {
            let reload = reload_daemon_runtime(state).await;
            if reload.ok {
                if reload.warnings.is_empty() {
                    info!(
                        subscriptions = reload.subscriptions,
                        templates = reload.templates,
                        loaded = reload.loaded,
                        "daemon config reloaded after IPC request"
                    );
                } else {
                    warn!(
                        subscriptions = reload.subscriptions,
                        templates = reload.templates,
                        loaded = reload.loaded,
                        warnings = ?reload.warnings,
                        "daemon config reloaded after IPC request with warnings"
                    );
                }
                DaemonResponse::success_with_data(
                    "reload",
                    json!({
                        "subscriptions": reload.subscriptions,
                        "templates": reload.templates,
                        "loaded": reload.loaded,
                        "warnings": reload.warnings,
                    }),
                )
            } else {
                DaemonResponse::failure(
                    "reload",
                    reload
                        .error
                        .unwrap_or_else(|| "daemon reload failed".into()),
                )
            }
        }
        DaemonCmd::ListSubscriptions => {
            let subs: Vec<SubscriptionSummary> = state
                .subscriptions
                .all()
                .iter()
                .map(|s| SubscriptionSummary {
                    id: s.id.clone(),
                    template: s.template.clone(),
                    trigger: s.trigger.clone(),
                    enabled: s.enabled,
                    concurrency_limit: s.concurrency_limit,
                })
                .collect();
            DaemonResponse::success_with_data(
                "list_subscriptions",
                serde_json::to_value(&subs).unwrap_or_default(),
            )
        }
        DaemonCmd::PauseSubscription { id } => match state.subscriptions.get_by_id(&id) {
            Some(mut sub) => {
                sub.enabled = false;
                let _ = state.subscriptions.update_by_id(&id, sub);
                info!(subscription_id = %id, "subscription paused via IPC");
                DaemonResponse::success_with_data(
                    "pause_subscription",
                    json!({ "id": id, "enabled": false }),
                )
            }
            None => DaemonResponse::failure(
                "pause_subscription",
                format!("subscription not found: {id}"),
            ),
        },
        DaemonCmd::ResumeSubscription { id } => match state.subscriptions.get_by_id(&id) {
            Some(mut sub) => {
                sub.enabled = true;
                let _ = state.subscriptions.update_by_id(&id, sub);
                info!(subscription_id = %id, "subscription resumed via IPC");
                DaemonResponse::success_with_data(
                    "resume_subscription",
                    json!({ "id": id, "enabled": true }),
                )
            }
            None => DaemonResponse::failure(
                "resume_subscription",
                format!("subscription not found: {id}"),
            ),
        },
    }
}

async fn reload_daemon_runtime(state: &AppState) -> DaemonReloadResponse {
    let warnings = match roko_serve::reload_config_from_disk(state) {
        Ok(warnings) => warnings,
        Err(err) => {
            error!(error = %err, "daemon config reload failed; keeping previous config");
            return DaemonReloadResponse {
                ok: false,
                subscriptions: 0,
                templates: 0,
                loaded: 0,
                warnings: Vec::new(),
                error: Some(err.to_string()),
            };
        }
    };

    let subscriptions_report = {
        let roko_config = state.load_roko_config().as_ref().clone();
        let registry = roko_serve::dispatch::SubscriptionRegistry::load_from_project(
            &state.workdir,
            &roko_config,
        );
        state.subscriptions.replace_with(registry.all())
    };

    let templates_report = {
        let mut templates = state.templates.write().await;
        templates.scan()
    };

    DaemonReloadResponse {
        ok: true,
        subscriptions: subscriptions_report,
        templates: templates_report.loaded,
        loaded: subscriptions_report + templates_report.loaded,
        warnings,
        error: None,
    }
}

async fn wait_for_reload_signal(state: Arc<AppState>) {
    #[cfg(unix)]
    {
        let mut sighup = signal(SignalKind::hangup()).expect("install SIGHUP handler");
        while sighup.recv().await.is_some() {
            info!("SIGHUP received, reloading config");
            let response = reload_daemon_runtime(&state).await;
            if response.ok {
                if response.warnings.is_empty() {
                    info!(
                        subscriptions = response.subscriptions,
                        templates = response.templates,
                        loaded = response.loaded,
                        "daemon config reloaded after SIGHUP"
                    );
                } else {
                    warn!(
                        subscriptions = response.subscriptions,
                        templates = response.templates,
                        loaded = response.loaded,
                        warnings = ?response.warnings,
                        "daemon config reloaded after SIGHUP with warnings"
                    );
                }
            }
        }
        return;
    }

    #[cfg(not(unix))]
    {
        let _ = state;
    }
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        let mut sigterm = signal(SignalKind::terminate()).expect("install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = sigterm.recv() => {}
        }
        return;
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn daemon_http_addr(config: &roko_core::config::RokoConfig, port: u16) -> Result<String> {
    // The daemon must bind to the same address used to initialize AppState's
    // immutable listener-security facts. Hard-coding a public bind here would
    // make a default loopback/no-auth configuration publicly reachable while
    // private run-observability routes still believed they were loopback-only.
    let addr = format!("{}:{port}", config.server.bind);
    roko_serve::validate_bind_safety(&addr, &config.serve)?;
    Ok(addr)
}

async fn graceful_shutdown_daemon(
    workdir: &Path,
    state: Arc<AppState>,
    info: &DaemonInfo,
    shutdown_request: CancellationToken,
    reload_signal_task: JoinHandle<()>,
    server: JoinHandle<Result<()>>,
    ipc_server: JoinHandle<()>,
) -> Result<()> {
    let mut stopping = info.clone();
    stopping.state = DaemonState::Stopping;
    write_daemon_info(workdir, &stopping)?;

    // The server stops on its cancel token, and removes the serve.json it
    // wrote.
    state.cancel.cancel();

    // A server that stopped with an error (an address in use) fails the
    // daemon once it has shut down cleanly, so its exit status says so.
    let mut server_error = None;
    match timeout(Duration::from_secs(10), server).await {
        Ok(join_result) => match join_result {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                warn!(error = %err, "daemon HTTP server stopped with error");
                server_error = Some(err);
            }
            Err(join_err) => {
                warn!(error = %join_err, "daemon HTTP server join failed");
            }
        },
        Err(_) => {
            warn!("daemon HTTP server did not stop within timeout");
        }
    }

    shutdown_request.cancel();
    reload_signal_task.abort();
    let _ = reload_signal_task.await;

    let active_agents = state.supervisor.count().await;
    if active_agents > 0 {
        info!(active_agents, "waiting for active agents to complete");
    }

    let completed = state.supervisor.wait_all(Duration::from_secs(60)).await;
    if !completed.is_empty() {
        info!(
            completed = completed.len(),
            "active agents exited during graceful shutdown"
        );
    }

    let remaining = state.supervisor.count().await;
    if remaining > 0 {
        info!(remaining, "killing remaining agents");
        let killed = state.supervisor.kill_all().await;
        if !killed.is_empty() {
            info!(killed = killed.len(), "killed remaining agents");
        }
    }

    flush_daemon_artifacts(workdir).await?;

    cleanup_shutdown_runtime_files(workdir);

    let _ = ipc_server.await;

    let mut stopped = info.clone();
    stopped.state = DaemonState::Stopped;
    write_daemon_json(workdir, &stopped)?;

    server_error.map_or(Ok(()), Err)
}

async fn flush_daemon_artifacts(workdir: &Path) -> Result<()> {
    let layout = roko_fs::RokoLayout::for_project(workdir);
    flush_file(layout.signals_path()).await?;
    flush_file(layout.episodes_path()).await?;
    flush_file(log_path(workdir, "daemon.log")).await?;
    flush_file(log_path(workdir, "daemon.err")).await?;
    std::io::stdout().flush().context("flush stdout")?;
    std::io::stderr().flush().context("flush stderr")?;
    Ok(())
}

async fn flush_file(path: PathBuf) -> Result<()> {
    match File::open(&path).await {
        Ok(file) => file
            .sync_all()
            .await
            .with_context(|| format!("sync {}", path.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("open {}", path.display())),
    }
}

// ─── DEPLOY-11: Multi-repo daemon coordination ──────────────────────────────

/// Per-repository subscription managed by the daemon (DEPLOY-11).
///
/// Each repo has its own `.roko/` state directory, agent budget, and
/// scheduling priority. The daemon's [`SubscriptionManager`] coordinates
/// them under a shared agent concurrency limit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepoSubscription {
    /// Unique subscription identifier (e.g. `"repo-0"`).
    pub id: String,
    /// Absolute path to the repository root.
    pub repo_path: PathBuf,
    /// Repository-local `.roko/` directory (derived from `repo_path`).
    pub state_dir: PathBuf,
    /// Whether the subscription is currently active.
    pub enabled: bool,
    /// Per-repo USD budget limit (0 = unlimited).
    pub budget_limit_usd: f64,
    /// USD spent so far in the current billing period.
    pub budget_spent_usd: f64,
    /// Current number of active agents for this repo.
    pub active_agents: usize,
    /// Scheduling priority (higher = more urgent; recent changes bump this).
    pub priority: u32,
    /// Trigger configuration from `roko.toml`.
    pub trigger: String,
    /// Agent template name.
    pub template: String,
}

impl RepoSubscription {
    /// Create a subscription for a repository.
    #[must_use]
    pub fn new(id: String, repo_path: PathBuf, template: String, trigger: String) -> Self {
        let state_dir = roko_fs::RokoLayout::for_project(&repo_path)
            .root()
            .to_path_buf();
        Self {
            id,
            repo_path,
            state_dir,
            enabled: true,
            budget_limit_usd: 0.0,
            budget_spent_usd: 0.0,
            active_agents: 0,
            priority: 0,
            trigger,
            template,
        }
    }

    /// Whether the subscription has remaining budget (or unlimited).
    #[must_use]
    pub fn has_budget(&self) -> bool {
        self.budget_limit_usd <= 0.0 || self.budget_spent_usd < self.budget_limit_usd
    }

    /// Record spending against this repo's budget.
    pub fn record_spend(&mut self, amount_usd: f64) {
        self.budget_spent_usd += amount_usd;
    }
}

/// Manages N repository subscriptions under a shared agent limit (DEPLOY-11).
///
/// The daemon creates one `SubscriptionManager` on startup, loads repos
/// from the `[[subscriptions]]` config, and distributes agent slots using
/// priority-based scheduling.
#[derive(Debug, Clone)]
pub struct SubscriptionManager {
    /// All registered repository subscriptions.
    pub repos: Vec<RepoSubscription>,
    /// Maximum total agents across all repos.
    pub max_total_agents: usize,
    /// Current total active agents.
    pub total_active_agents: usize,
}

impl Default for SubscriptionManager {
    fn default() -> Self {
        Self {
            repos: Vec::new(),
            max_total_agents: 8,
            total_active_agents: 0,
        }
    }
}

impl SubscriptionManager {
    /// Create a manager with the given agent concurrency limit.
    #[must_use]
    pub fn new(max_total_agents: usize) -> Self {
        Self {
            repos: Vec::new(),
            max_total_agents,
            total_active_agents: 0,
        }
    }

    /// Load subscriptions from the config's `[[subscriptions]]` entries.
    ///
    /// Each subscription that has a `path` field in its trigger_config
    /// becomes a repo subscription. Subscriptions without paths are
    /// skipped (they belong to the primary repo).
    pub fn load_from_config(
        &mut self,
        subscriptions: &[roko_core::config::schema::SubscriptionConfig],
        primary_workdir: &Path,
    ) {
        self.repos.clear();
        for (i, sub) in subscriptions.iter().enumerate() {
            let repo_path = if let Some(ref trigger_cfg) = sub.trigger_config {
                match trigger_cfg {
                    roko_core::config::SubscriptionTrigger::FileWatch { paths, .. } => {
                        // If the watch path looks absolute, derive repo from it.
                        paths
                            .first()
                            .and_then(|p| {
                                let path = PathBuf::from(p);
                                if path.is_absolute() {
                                    path.parent().map(|p| p.to_path_buf())
                                } else {
                                    None
                                }
                            })
                            .unwrap_or_else(|| primary_workdir.to_path_buf())
                    }
                    _ => primary_workdir.to_path_buf(),
                }
            } else {
                primary_workdir.to_path_buf()
            };

            let id = format!("sub-{i}");
            self.repos.push(RepoSubscription::new(
                id,
                repo_path,
                sub.template.clone(),
                sub.trigger.clone(),
            ));
        }
    }

    /// Whether we can schedule another agent (global limit not reached).
    #[must_use]
    pub fn can_schedule(&self) -> bool {
        self.total_active_agents < self.max_total_agents
    }

    /// Try to allocate an agent slot for the given repo.
    ///
    /// Returns `true` if the slot was granted.
    pub fn allocate_agent(&mut self, repo_id: &str) -> bool {
        if !self.can_schedule() {
            return false;
        }
        if let Some(repo) = self.repos.iter_mut().find(|r| r.id == repo_id) {
            if !repo.enabled || !repo.has_budget() {
                return false;
            }
            repo.active_agents += 1;
            self.total_active_agents += 1;
            true
        } else {
            false
        }
    }

    /// Release an agent slot for the given repo.
    pub fn release_agent(&mut self, repo_id: &str) {
        if let Some(repo) = self.repos.iter_mut().find(|r| r.id == repo_id) {
            repo.active_agents = repo.active_agents.saturating_sub(1);
            self.total_active_agents = self.total_active_agents.saturating_sub(1);
        }
    }

    /// Return the next repo that should receive an agent slot, based on
    /// priority. Repos with higher priority and fewer active agents are
    /// preferred.
    #[must_use]
    pub fn next_schedulable(&self) -> Option<&RepoSubscription> {
        self.repos
            .iter()
            .filter(|r| r.enabled && r.has_budget())
            .max_by_key(|r| {
                // Higher priority wins; tie-break by fewer active agents.
                (r.priority, usize::MAX - r.active_agents)
            })
    }

    /// Pause a subscription by ID.
    pub fn pause(&mut self, repo_id: &str) -> Result<()> {
        if let Some(repo) = self.repos.iter_mut().find(|r| r.id == repo_id) {
            repo.enabled = false;
            Ok(())
        } else {
            Err(anyhow!("subscription not found: {repo_id}"))
        }
    }

    /// Resume a subscription by ID.
    pub fn resume(&mut self, repo_id: &str) -> Result<()> {
        if let Some(repo) = self.repos.iter_mut().find(|r| r.id == repo_id) {
            repo.enabled = true;
            Ok(())
        } else {
            Err(anyhow!("subscription not found: {repo_id}"))
        }
    }

    /// Bump the priority of a repo (e.g. when recent changes detected).
    pub fn bump_priority(&mut self, repo_id: &str, amount: u32) {
        if let Some(repo) = self.repos.iter_mut().find(|r| r.id == repo_id) {
            repo.priority = repo.priority.saturating_add(amount);
        }
    }

    /// Return summaries of all subscriptions.
    #[must_use]
    pub fn summaries(&self) -> Vec<SubscriptionSummary> {
        self.repos
            .iter()
            .map(|r| SubscriptionSummary {
                id: r.id.clone(),
                template: r.template.clone(),
                trigger: r.trigger.clone(),
                enabled: r.enabled,
                concurrency_limit: self.max_total_agents,
            })
            .collect()
    }

    /// Number of registered repos.
    #[must_use]
    pub fn repo_count(&self) -> usize {
        self.repos.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn test_config() -> DaemonConfig {
        DaemonConfig {
            runtime_dir: PathBuf::from("/tmp/roko-test"),
            session_id: "test-session".into(),
        }
    }

    /// bug-a615fd: `roko daemon status` and the session status count the
    /// signal log roko writes, `.roko/signals.jsonl`; the legacy
    /// `engrams.jsonl` is read only when that log does not exist.
    #[tokio::test]
    async fn status_counts_the_signal_log() {
        let dir = tempfile::tempdir().unwrap();
        let layout = roko_fs::RokoLayout::for_project(dir.path());
        std::fs::create_dir_all(layout.root()).unwrap();
        std::fs::write(layout.signals_path(), "{\"a\":1}\n\n{\"b\":2}\n").unwrap();

        assert_eq!(count_signals_processed(dir.path()).await.unwrap(), 2);
        let status = crate::status::collect_session_status(dir.path());
        assert_eq!(status.signal_count, Some(2));

        // A workspace with only the legacy log still counts it.
        let legacy = tempfile::tempdir().unwrap();
        let legacy_layout = roko_fs::RokoLayout::for_project(legacy.path());
        std::fs::create_dir_all(legacy_layout.root()).unwrap();
        std::fs::write(legacy_layout.engrams_path(), "{}\n{}\n{}\n").unwrap();
        assert_eq!(count_signals_processed(legacy.path()).await.unwrap(), 3);
        let status = crate::status::collect_session_status(legacy.path());
        assert_eq!(status.signal_count, Some(3));
    }

    #[test]
    fn daemon_http_uses_configured_loopback_bind() {
        let config = roko_core::config::RokoConfig::default();
        assert_eq!(
            daemon_http_addr(&config, 6677).expect("default daemon bind"),
            "127.0.0.1:6677"
        );
    }

    /// bug-96b6d9: a bind the safety check refuses fails `roko daemon start`
    /// with the refusal's text before anything starts: no daemon.json, no
    /// loops, no workspace lock left held.
    #[tokio::test]
    async fn daemon_start_refuses_unsafe_bind_before_starting() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("roko.toml"),
            "[server]\nbind = \"0.0.0.0\"\n\n[serve.auth]\nenabled = false\n",
        )
        .unwrap();

        let error = daemon_start(dir.path(), true, 0)
            .await
            .expect_err("an unsafe public bind is refused");
        assert!(
            format!("{error:#}").contains("Public bind requires"),
            "{error:#}"
        );
        assert!(!daemon_json_path(dir.path()).exists(), "nothing started");
        assert!(
            !crate::workspace_lock::workspace_lock_is_held(&dir.path().join(".roko")),
            "the workspace lock is free again"
        );

        // The detached form refuses it before it spawns a child.
        let error = daemon_start(dir.path(), false, 0)
            .await
            .expect_err("refused before a child starts");
        assert!(
            format!("{error:#}").contains("Public bind requires"),
            "{error:#}"
        );
        assert!(
            !log_path(dir.path(), "daemon.log").exists(),
            "no child was spawned"
        );
    }

    #[test]
    fn daemon_http_rejects_unacknowledged_public_bind_without_auth() {
        let mut config = roko_core::config::RokoConfig::default();
        config.server.bind = "0.0.0.0".to_string();
        config.serve.auth.enabled = false;
        config.serve.acknowledge_public_risk = false;

        let error = daemon_http_addr(&config, 6677).expect_err("unsafe public daemon bind");
        assert!(error.to_string().contains("Public bind requires"));
    }

    #[test]
    fn socket_path_includes_session_id() {
        let cfg = test_config();
        let path = cfg.socket_path();
        assert_eq!(path, PathBuf::from("/tmp/roko-test/roko-test-session.sock"));
    }

    #[test]
    fn pid_path_includes_session_id() {
        let cfg = test_config();
        let path = cfg.pid_path();
        assert_eq!(path, PathBuf::from("/tmp/roko-test/roko-test-session.pid"));
    }

    #[test]
    fn daemon_lifecycle() {
        let mut daemon = DaemonMode::new(test_config());
        assert_eq!(daemon.state, DaemonState::Starting);
        assert!(!daemon.is_accepting());

        daemon.start();
        assert_eq!(daemon.state, DaemonState::Running);
        assert!(daemon.is_accepting());

        daemon.record_command();
        daemon.record_command();
        assert_eq!(daemon.commands_processed, 2);

        daemon.stop();
        assert_eq!(daemon.state, DaemonState::Stopping);
        assert!(!daemon.is_accepting());

        daemon.mark_stopped();
        assert_eq!(daemon.state, DaemonState::Stopped);
    }

    #[test]
    fn with_workdir_creates_config() {
        let daemon = DaemonMode::with_workdir(Path::new("/project"), "abc".into());
        assert_eq!(
            daemon.config.runtime_dir,
            PathBuf::from("/project/.roko/run")
        );
        assert_eq!(daemon.config.session_id, "abc");
    }

    #[test]
    fn status_summary_reflects_state() {
        let mut daemon = DaemonMode::new(test_config());
        daemon.start();
        daemon.record_command();

        let status = daemon.status_summary();
        assert_eq!(status.session_id, "test-session");
        assert_eq!(status.state, DaemonState::Running);
        assert_eq!(status.commands_processed, 1);
        assert!(status.pid > 0);
    }

    #[test]
    fn daemon_state_display() {
        assert_eq!(DaemonState::Starting.to_string(), "starting");
        assert_eq!(DaemonState::Running.to_string(), "running");
        assert_eq!(DaemonState::Stopping.to_string(), "stopping");
        assert_eq!(DaemonState::Stopped.to_string(), "stopped");
    }

    #[test]
    fn daemon_status_display() {
        let status = DaemonStatus {
            session_id: "s1".into(),
            state: DaemonState::Running,
            socket_path: PathBuf::from("/tmp/s1.sock"),
            commands_processed: 5,
            pid: 12345,
        };
        let text = status.to_string();
        assert!(text.contains("s1"));
        assert!(text.contains("running"));
        assert!(text.contains("/tmp/s1.sock"));
        assert!(text.contains("5"));
        assert!(text.contains("12345"));
    }

    // ─── DaemonCmd IPC protocol tests ────────────────────────────────────

    #[test]
    fn parse_ipc_plain_text_status() {
        let cmd = parse_ipc_request("status").unwrap();
        assert_eq!(cmd, DaemonCmd::Status);
    }

    #[test]
    fn parse_ipc_plain_text_stop() {
        let cmd = parse_ipc_request("stop").unwrap();
        assert_eq!(cmd, DaemonCmd::Stop);
    }

    #[test]
    fn parse_ipc_plain_text_shutdown_maps_to_stop() {
        let cmd = parse_ipc_request("shutdown").unwrap();
        assert_eq!(cmd, DaemonCmd::Stop);
    }

    #[test]
    fn parse_ipc_plain_text_reload() {
        let cmd = parse_ipc_request("reload").unwrap();
        assert_eq!(cmd, DaemonCmd::Reload);
    }

    #[test]
    fn parse_ipc_plain_text_list_subscriptions() {
        let cmd = parse_ipc_request("list_subscriptions").unwrap();
        assert_eq!(cmd, DaemonCmd::ListSubscriptions);
    }

    #[test]
    fn parse_ipc_json_status() {
        let cmd = parse_ipc_request(r#"{"cmd":"status"}"#).unwrap();
        assert_eq!(cmd, DaemonCmd::Status);
    }

    #[test]
    fn parse_ipc_json_pause_subscription() {
        let cmd = parse_ipc_request(r#"{"cmd":"pause_subscription","id":"config-0"}"#).unwrap();
        assert_eq!(
            cmd,
            DaemonCmd::PauseSubscription {
                id: "config-0".into()
            }
        );
    }

    #[test]
    fn parse_ipc_json_resume_subscription() {
        let cmd = parse_ipc_request(r#"{"cmd":"resume_subscription","id":"config-1"}"#).unwrap();
        assert_eq!(
            cmd,
            DaemonCmd::ResumeSubscription {
                id: "config-1".into()
            }
        );
    }

    #[test]
    fn parse_ipc_json_list_subscriptions() {
        let cmd = parse_ipc_request(r#"{"cmd":"list_subscriptions"}"#).unwrap();
        assert_eq!(cmd, DaemonCmd::ListSubscriptions);
    }

    #[test]
    fn parse_ipc_unknown_command_fails() {
        assert!(parse_ipc_request("wiggle").is_err());
    }

    #[test]
    fn parse_ipc_invalid_json_fails() {
        assert!(parse_ipc_request("{bad json").is_err());
    }

    #[test]
    fn daemon_response_success_serializes() {
        let resp = DaemonResponse::success("stop");
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"ok\":true"));
        assert!(json.contains("\"command\":\"stop\""));
    }

    #[test]
    fn daemon_response_failure_serializes() {
        let resp = DaemonResponse::failure("reload", "disk full");
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"ok\":false"));
        assert!(json.contains("\"error\":\"disk full\""));
    }

    #[test]
    fn subscription_summary_roundtrip() {
        let summary = SubscriptionSummary {
            id: "config-0".into(),
            template: "pr-review".into(),
            trigger: "github.pull_request.*".into(),
            enabled: true,
            concurrency_limit: 3,
        };
        let json = serde_json::to_string(&summary).unwrap();
        let parsed: SubscriptionSummary = serde_json::from_str(&json).unwrap();
        assert_eq!(summary, parsed);
    }

    // ─── DEPLOY-11: SubscriptionManager tests ───────────────────────────

    #[test]
    fn subscription_manager_default_limit() {
        let mgr = SubscriptionManager::default();
        assert_eq!(mgr.max_total_agents, 8);
        assert!(mgr.can_schedule());
    }

    #[test]
    fn subscription_manager_allocate_and_release() {
        let mut mgr = SubscriptionManager::new(2);
        mgr.repos.push(RepoSubscription::new(
            "r1".into(),
            PathBuf::from("/repo/a"),
            "template".into(),
            "watch".into(),
        ));
        mgr.repos.push(RepoSubscription::new(
            "r2".into(),
            PathBuf::from("/repo/b"),
            "template".into(),
            "cron".into(),
        ));

        assert!(mgr.allocate_agent("r1"));
        assert!(mgr.allocate_agent("r2"));
        assert!(!mgr.allocate_agent("r1"), "limit of 2 reached");
        assert_eq!(mgr.total_active_agents, 2);

        mgr.release_agent("r1");
        assert_eq!(mgr.total_active_agents, 1);
        assert!(mgr.allocate_agent("r1"));
    }

    #[test]
    fn subscription_manager_budget_enforcement() {
        let mut mgr = SubscriptionManager::new(10);
        let mut sub = RepoSubscription::new(
            "r1".into(),
            PathBuf::from("/repo"),
            "t".into(),
            "watch".into(),
        );
        sub.budget_limit_usd = 10.0;
        sub.budget_spent_usd = 9.5;
        mgr.repos.push(sub);

        assert!(mgr.allocate_agent("r1"), "still under budget");
        mgr.release_agent("r1");

        mgr.repos[0].budget_spent_usd = 10.0;
        assert!(!mgr.allocate_agent("r1"), "budget exhausted");
    }

    #[test]
    fn subscription_manager_pause_resume() {
        let mut mgr = SubscriptionManager::new(10);
        mgr.repos.push(RepoSubscription::new(
            "r1".into(),
            PathBuf::from("/repo"),
            "t".into(),
            "watch".into(),
        ));

        mgr.pause("r1").unwrap();
        assert!(!mgr.repos[0].enabled);
        assert!(!mgr.allocate_agent("r1"), "paused repo should not allocate");

        mgr.resume("r1").unwrap();
        assert!(mgr.repos[0].enabled);
        assert!(mgr.allocate_agent("r1"));
    }

    #[test]
    fn subscription_manager_priority_scheduling() {
        let mut mgr = SubscriptionManager::new(10);
        let mut sub1 =
            RepoSubscription::new("r1".into(), PathBuf::from("/a"), "t".into(), "w".into());
        sub1.priority = 5;
        let mut sub2 =
            RepoSubscription::new("r2".into(), PathBuf::from("/b"), "t".into(), "w".into());
        sub2.priority = 10;
        mgr.repos.push(sub1);
        mgr.repos.push(sub2);

        let next = mgr.next_schedulable().unwrap();
        assert_eq!(next.id, "r2", "higher priority should be scheduled first");
    }

    #[test]
    fn subscription_manager_summaries() {
        let mut mgr = SubscriptionManager::new(4);
        mgr.repos.push(RepoSubscription::new(
            "r1".into(),
            PathBuf::from("/a"),
            "template-a".into(),
            "cron".into(),
        ));
        let summaries = mgr.summaries();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].id, "r1");
        assert_eq!(summaries[0].template, "template-a");
    }

    #[test]
    fn repo_subscription_state_dir_derived() {
        let sub = RepoSubscription::new(
            "x".into(),
            PathBuf::from("/home/user/project"),
            "t".into(),
            "w".into(),
        );
        assert_eq!(sub.state_dir, PathBuf::from("/home/user/project/.roko"));
    }

    // ─── E43-T04: DaemonHealthState classification tests ─────────────────

    #[test]
    fn daemon_health_state_running_display() {
        let h = DaemonHealthState::Running { latency_ms: 12 };
        assert_eq!(h.to_string(), "running (HTTP 12ms)");
    }

    #[test]
    fn daemon_health_state_degraded_display() {
        let h = DaemonHealthState::Degraded {
            reason: "connection refused".to_string(),
        };
        assert_eq!(h.to_string(), "degraded (connection refused)");
    }

    #[test]
    fn daemon_health_state_stale_display() {
        assert_eq!(
            DaemonHealthState::Stale.to_string(),
            "stopped (stale PID file cleaned)"
        );
    }

    #[test]
    fn daemon_health_state_running_eq() {
        assert_eq!(
            DaemonHealthState::Running { latency_ms: 5 },
            DaemonHealthState::Running { latency_ms: 5 }
        );
        assert_ne!(
            DaemonHealthState::Running { latency_ms: 5 },
            DaemonHealthState::Running { latency_ms: 6 }
        );
    }

    #[test]
    fn daemon_health_state_degraded_eq() {
        assert_eq!(
            DaemonHealthState::Degraded {
                reason: "timeout".into()
            },
            DaemonHealthState::Degraded {
                reason: "timeout".into()
            }
        );
        assert_ne!(
            DaemonHealthState::Degraded {
                reason: "timeout".into()
            },
            DaemonHealthState::Degraded {
                reason: "refused".into()
            }
        );
    }

    #[test]
    fn daemon_health_state_stale_eq() {
        assert_eq!(DaemonHealthState::Stale, DaemonHealthState::Stale);
    }

    #[test]
    fn daemon_health_states_are_distinct() {
        assert_ne!(
            DaemonHealthState::Stale,
            DaemonHealthState::Running { latency_ms: 0 }
        );
        assert_ne!(
            DaemonHealthState::Stale,
            DaemonHealthState::Degraded { reason: "x".into() }
        );
    }

    /// gap-604ff6: under a workdir too deep for `sun_path`, the daemon's
    /// control socket binds in a short private directory that
    /// `daemon.sock.path` names, a client reaches it there, and removing the
    /// socket removes the pointer and that directory too, as for the
    /// StateHub socket (1224).
    #[tokio::test]
    async fn daemon_socket_binds_under_a_deep_workdir() {
        let root = tempfile::tempdir().expect("tempdir");
        let workdir = root
            .path()
            .join("a-checkout-nested-deeply-enough".repeat(3));
        std::fs::create_dir_all(&workdir).expect("create the deep workdir");
        let home = daemon_socket_path(&workdir);
        assert!(home.as_os_str().len() > 110, "{}", home.display());

        let (listener, bound) = bind_daemon_socket(&workdir).expect("bind the daemon socket");
        assert_ne!(bound, home, "the socket is bound away from its home");
        assert_eq!(daemon_bound_socket_path(&workdir), bound);
        let accepted = tokio::spawn(async move { listener.accept().await.map(|_| ()) });
        UnixStream::connect(daemon_bound_socket_path(&workdir))
            .await
            .expect("a client connects");
        accepted.await.expect("join").expect("the daemon accepts");

        remove_daemon_socket(&workdir);
        assert!(!bound.exists(), "the socket is removed");
        let pointer = crate::state_hub_ipc::socket_pointer_path(&home);
        assert!(!pointer.exists(), "the pointer is removed");
        // The short directory goes with its last socket (bug-d5cddf).
        let short_dir = bound.parent().expect("the short directory");
        assert!(!short_dir.exists(), "{} is removed", short_dir.display());

        // A socket bound again after that makes the directory again.
        let (_listener, again) = bind_daemon_socket(&workdir).expect("bind again");
        assert_eq!(again, bound);
        remove_daemon_socket(&workdir);
        assert!(!short_dir.exists());
    }

    /// A daemon's state for `workdir` with its IPC server listening, and the
    /// token that stops the server.
    async fn daemon_ipc_for(workdir: &Path) -> (Arc<AppState>, CancellationToken, JoinHandle<()>) {
        let deploy_backend = Arc::from(
            roko_serve::deploy::create_backend("manual", None, None, None).expect("manual backend"),
        );
        let runtime = crate::serve_runtime::RokoCliRuntime::new(
            crate::config::Config::default(),
            crate::config::RepoRegistry::default(),
        );
        let state = Arc::new(
            AppState::new(
                workdir.to_path_buf(),
                runtime.into_arc(),
                roko_core::config::schema::RokoConfig::default(),
                deploy_backend,
            )
            .expect("serve state"),
        );
        let shutdown = CancellationToken::new();
        let server = start_ipc_server(Arc::clone(&state), shutdown.clone())
            .await
            .expect("the daemon's IPC socket");
        (state, shutdown, server)
    }

    /// bug-e81ad3: `roko daemon status` reads the uptime, agents and
    /// subscriptions a running daemon reports over its IPC socket.
    #[tokio::test]
    async fn daemon_status_reads_the_ipc_status_reply() {
        let dir = tempfile::tempdir().expect("tempdir");
        let workdir = dir.path();
        let (state, shutdown, server) = daemon_ipc_for(workdir).await;

        let status = ipc_status(&daemon_bound_socket_path(workdir))
            .await
            .expect("the daemon's status");
        assert_eq!(status.active_agents, 0);
        assert_eq!(status.subscriptions, state.subscriptions.all().len());
        assert!(status.uptime_secs < 60, "{status:?}");

        shutdown.cancel();
        server.await.expect("the IPC server stops");
    }

    /// bug-6e20c3: `roko daemon reload` reloads a running daemon over its
    /// IPC socket and reads the reply's counts.
    #[tokio::test]
    async fn daemon_reload_reads_the_ipc_reload_reply() {
        let dir = tempfile::tempdir().expect("tempdir");
        let workdir = dir.path();
        let (_state, shutdown, server) = daemon_ipc_for(workdir).await;

        let reload = daemon_reload(workdir).await;
        assert!(reload.is_ok(), "{reload:?}");

        shutdown.cancel();
        server.await.expect("the IPC server stops");
    }

    /// A client of the daemon's socket as the server sees it: it sends
    /// `pieces`, one per read, then ends its side (`then_silent`: sends
    /// nothing more and never ends), and keeps what the server writes.
    struct ScriptedClient {
        pieces: std::collections::VecDeque<Vec<u8>>,
        then_silent: bool,
        written: Vec<u8>,
    }

    impl ScriptedClient {
        fn sending(pieces: &[&[u8]]) -> Self {
            Self {
                pieces: pieces.iter().map(|piece| piece.to_vec()).collect(),
                then_silent: false,
                written: Vec::new(),
            }
        }

        fn silent() -> Self {
            Self {
                then_silent: true,
                ..Self::sending(&[])
            }
        }

        /// The reply the server wrote.
        fn reply(&self) -> DaemonResponse {
            serde_json::from_slice(&self.written).expect("a JSON reply")
        }
    }

    impl tokio::io::AsyncRead for ScriptedClient {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            match self.pieces.pop_front() {
                Some(mut piece) => {
                    // What does not fit the reader's buffer comes on its next read.
                    let rest = piece.split_off(piece.len().min(buf.remaining()));
                    buf.put_slice(&piece);
                    if !rest.is_empty() {
                        self.pieces.push_front(rest);
                    }
                    std::task::Poll::Ready(Ok(()))
                }
                // A silent client never wakes the server.
                None if self.then_silent => std::task::Poll::Pending,
                None => std::task::Poll::Ready(Ok(())),
            }
        }
    }

    impl tokio::io::AsyncWrite for ScriptedClient {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            self.written.extend_from_slice(buf);
            std::task::Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    /// ASYNC-11: a request that reaches the socket in pieces is read whole,
    /// up to its end, and answered.
    #[tokio::test]
    async fn daemon_ipc_reads_a_request_sent_in_pieces() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (state, _shutdown, _server) = daemon_ipc_for(dir.path()).await;
        let mut client = ScriptedClient::sending(&[b"{\"cmd\":", b"\"status\"}"]);

        handle_ipc_command(&mut client, state, CancellationToken::new())
            .await
            .expect("the request is answered");

        let reply = client.reply();
        assert!(reply.ok, "{reply:?}");
        assert_eq!(reply.command, "status");
    }

    /// ASYNC-11: a request longer than the daemon reads is refused as too
    /// long, rather than parsed cut short.
    #[tokio::test]
    async fn daemon_ipc_refuses_a_request_too_long() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (state, _shutdown, _server) = daemon_ipc_for(dir.path()).await;
        let long = format!(
            "{{\"cmd\":\"status\",\"pad\":\"{}\"}}",
            "x".repeat(70 * 1024)
        );
        let mut client = ScriptedClient::sending(&[long.as_bytes()]);

        handle_ipc_command(&mut client, state, CancellationToken::new())
            .await
            .expect("the request is answered");

        let reply = client.reply();
        assert!(!reply.ok, "{reply:?}");
        let error = reply.error.unwrap_or_default();
        assert!(error.contains("longer than"), "{error}");
    }

    /// ASYNC-11: a client that connects and sends nothing is dropped once the
    /// request's time runs out, instead of holding its task forever.
    #[tokio::test]
    async fn daemon_ipc_drops_a_client_that_sends_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (state, _shutdown, _server) = daemon_ipc_for(dir.path()).await;
        let mut client = ScriptedClient::silent();

        // A wait that must run out stays short: the client never sends.
        let served = answer_ipc_request(
            &mut client,
            state,
            CancellationToken::new(),
            Duration::from_millis(100),
        )
        .await;

        let error = served.expect_err("the server gave up on the silent client");
        assert!(
            error.to_string().contains("no daemon IPC request"),
            "{error:#}"
        );
        assert!(client.written.is_empty(), "nothing was answered");
    }

    /// Verify that a dead PID results in `Stale` and that stale runtime files
    /// are cleaned up.  Uses PID 0 which is never a user process.
    #[tokio::test]
    async fn classify_daemon_health_dead_pid_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let workdir = dir.path();

        // Create the runtime files that would exist for a running daemon.
        let roko_dir = workdir.join(".roko");
        std::fs::create_dir_all(&roko_dir).unwrap();
        std::fs::write(roko_dir.join("daemon.json"), "{}").unwrap();
        std::fs::write(roko_dir.join("daemon.pid"), "0").unwrap();
        std::fs::write(roko_dir.join("daemon.sock"), "").unwrap();

        let info = DaemonInfo {
            pid: 0, // PID 0 is never a real user process.
            port: 19999,
            session_id: "test".into(),
            started_at: chrono::Utc::now(),
            state: DaemonState::Running,
        };

        let health = classify_daemon_health(workdir, &info).await;
        assert_eq!(health, DaemonHealthState::Stale);

        // Stale files must have been cleaned up.
        assert!(
            !roko_dir.join("daemon.json").exists(),
            "daemon.json should be removed"
        );
        assert!(
            !roko_dir.join("daemon.pid").exists(),
            "daemon.pid should be removed"
        );
        assert!(
            !roko_dir.join("daemon.sock").exists(),
            "daemon.sock should be removed"
        );
    }

    /// Verify that a live PID with a non-listening port results in `Degraded`
    /// (not Stale), because the process is alive but HTTP is unreachable.
    #[tokio::test]
    async fn classify_daemon_health_alive_pid_no_http_is_degraded() {
        let dir = tempfile::tempdir().unwrap();
        let workdir = dir.path();

        let info = DaemonInfo {
            // Use the current process's PID — guaranteed alive.
            pid: std::process::id(),
            // Use an ephemeral port that nothing is listening on.
            port: 1,
            session_id: "test".into(),
            started_at: chrono::Utc::now(),
            state: DaemonState::Running,
        };

        let health = classify_daemon_health(workdir, &info).await;
        assert!(
            matches!(health, DaemonHealthState::Degraded { .. }),
            "expected Degraded but got {health:?}"
        );
    }

    /// `http_health_probe` on a port with nothing listening must return
    /// `Degraded` within a reasonable time (well under the 2-second default).
    #[tokio::test]
    async fn health_probe_connection_refused_is_degraded() {
        // Port 1 requires no privileges to connect to (but nothing listens).
        let result = http_health_probe(1).await;
        assert!(
            matches!(result, DaemonHealthState::Degraded { .. }),
            "expected Degraded but got {result:?}"
        );
    }
}
