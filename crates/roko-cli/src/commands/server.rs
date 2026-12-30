//! server command handlers.

use crate::*;

#[derive(Debug, Subcommand)]
pub(crate) enum DaemonCmd {
    Start {
        #[arg(long)]
        foreground: bool,
        #[arg(long, default_value_t = roko_cli::DEFAULT_SERVE_PORT)]
        port: u16,
    },
    Stop,
    Status,
    Logs {
        #[arg(long, short = 'f')]
        follow: bool,
        #[arg(long, short = 'n', default_value = "50")]
        lines: usize,
    },
    Reload,
    // SIGHUP equivalent — re-scan subscriptions/templates without restart
    Restart {
        #[arg(long, default_value_t = roko_cli::DEFAULT_SERVE_PORT)]
        port: u16,
    },
    /// Keep this project's daemon running: a launchd login item on macOS, a
    /// systemd user service on Linux, one per project.
    Install {
        /// The port its serve listens on; default the project's `[server]
        /// port`.
        #[arg(long)]
        port: Option<u16>,
    },
    /// Remove this project's login item or user service.
    Uninstall,
}

/// `roko serve status|stop|restart|link` (gap-fb1594, gap-385e79).
#[derive(Debug, Subcommand)]
pub(crate) enum ServeCmd {
    /// Report whether a project's roko serve runs: its URL, PID, build,
    /// uptime and runs. Files a dead serve left are removed. Exits 0 when
    /// every serve asked about runs, 1 when one does not.
    Status {
        /// Every roko serve on this machine (~/.roko/runtime/serves).
        #[arg(long, conflicts_with = "workdir")]
        all: bool,
    },
    /// Stop a project's roko serve: SIGTERM, then SIGKILL after --timeout. A
    /// serve with runs going is left alone unless --force is given.
    Stop {
        /// Every roko serve on this machine; busy ones are skipped.
        #[arg(long, conflicts_with = "workdir")]
        all: bool,
        /// Stop it even while runs are going; they stop too, as interrupted.
        #[arg(long)]
        force: bool,
        /// Seconds to wait for it to exit before SIGKILL. It stops its runs
        /// first, which takes up to 10 seconds.
        #[arg(long, value_name = "SECS", default_value_t = 20)]
        timeout: u64,
    },
    /// Restart a project's roko serve on this roko binary, with the flags it
    /// was started with and its port when that is free again, once the old
    /// one has exited. A serve with runs going is left alone unless --force
    /// is given.
    Restart {
        /// Every roko serve on this machine; busy ones are skipped.
        #[arg(long, conflicts_with = "workdir")]
        all: bool,
        /// Restart it even while runs are going; they stop, as interrupted.
        #[arg(long)]
        force: bool,
    },
    /// Print the portal's sign-in link of a project's running roko serve: its
    /// URL with the launch token only you can read. Exits 1 when no serve runs
    /// there.
    Link {
        /// Open the link in the browser too.
        #[arg(long)]
        open: bool,
    },
}

/// `roko serve`'s options, as clap parses them: a subcommand that reports,
/// stops, restarts or links the servers that run, or the flags that start one.
#[derive(Debug, clap::Args)]
pub(crate) struct ServeArgs {
    #[command(subcommand)]
    pub(crate) action: Option<ServeCmd>,
    /// Address to bind to (default: 127.0.0.1).
    #[arg(long)]
    pub(crate) bind: Option<String>,
    /// Port number (default: `[server] port`, 6677). With --detach and no
    /// --port: the configured port when it is free, else one the OS
    /// picks; serve.json records it.
    #[arg(long)]
    pub(crate) port: Option<u16>,
    /// Run the interactive TUI dashboard embedded in the server process.
    /// The TUI reads live state directly from the server's StateHub
    /// (zero-copy, no file polling).
    #[arg(long, conflicts_with_all = ["detach", "idle_exit"])]
    pub(crate) tui: bool,
    /// Expose the PTY terminal routes.
    #[arg(long)]
    pub(crate) enable_terminal: bool,
    /// Start the server in the background, in its own session, and
    /// return once it answers. Idempotent: a server that runs for the
    /// workdir already is reported, not started again. Its output goes
    /// to <workdir>/.roko/logs/serve.log.
    #[arg(long)]
    pub(crate) detach: bool,
    /// Exit gracefully after this many seconds with no run, no open
    /// event stream or WebSocket, and no request but /health and /ready
    /// (0: never).
    #[arg(long, value_name = "SECS")]
    pub(crate) idle_exit: Option<u64>,
    /// With --detach: how long to wait for the server to answer
    /// (default: 60).
    #[arg(
        long,
        value_name = "SECS",
        requires = "detach",
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    pub(crate) wait: Option<u64>,
}

/// The flags of `roko serve` that start a server, in the foreground or with
/// `--detach`.
#[derive(Debug, Clone)]
pub(crate) struct ServeFlags {
    pub(crate) bind: Option<String>,
    pub(crate) port: Option<u16>,
    pub(crate) tui: bool,
    pub(crate) enable_terminal: bool,
    pub(crate) idle_exit: Option<u64>,
}

/// Run `roko serve`: its subcommand when one is given, else start a server,
/// in the foreground or with `--detach` in the background.
pub(crate) async fn dispatch_serve(cli: &Cli, args: ServeArgs) -> Result<i32> {
    if let Some(action) = args.action {
        return cmd_serve_action(cli, action).await;
    }
    let flags = ServeFlags {
        bind: args.bind,
        port: args.port,
        tui: args.tui,
        enable_terminal: args.enable_terminal,
        idle_exit: args.idle_exit,
    };
    if args.detach {
        cmd_serve_detach(cli, flags, args.wait).await
    } else {
        cmd_serve(cli, flags).await
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum DeployCmd {
    /// Deploy the current workspace to Railway via the public GraphQL API.
    ///
    /// Creates a Railway project with roko-serve as the control plane.
    /// Use --with-mirage to also deploy the chain relay, and --workers to
    /// deploy agent workers from the template registry.
    Railway {
        /// Also deploy the mirage chain relay service.
        #[arg(long)]
        with_mirage: bool,
        /// Deploy worker services for these template names (comma-separated).
        #[arg(long, value_delimiter = ',')]
        workers: Vec<String>,
        /// Skip the security posture check (WARNING: server will be public without auth).
        #[arg(long)]
        unsafe_public: bool,
        /// Show the deploy plan without performing any mutations.
        #[arg(long)]
        dry_run: bool,
    },
    /// Generate `fly.toml` and deploy the current workspace with Fly.io.
    ///
    /// Note: --with-mirage and --workers are not supported on Fly.io.
    Fly {
        /// Skip the security posture check (WARNING: server will be public without auth).
        #[arg(long)]
        unsafe_public: bool,
        /// Show the deploy plan without performing any mutations.
        #[arg(long)]
        dry_run: bool,
        /// Fly.io app name (default: the --fly-config file's, else roko-agent).
        #[arg(long)]
        app: Option<String>,
        /// Fly.io primary region (default: the --fly-config file's, else iad).
        #[arg(long)]
        region: Option<String>,
        /// An existing Fly config to deploy, such as fly.showcase.toml: its app, region, build
        /// target and tables are used, and the flags given override them. No fly.toml is written.
        /// It is not `--config`, which names roko's config: the posture check reads that one, so
        /// `--config docker/showcase.roko.toml` checks the showcase image's own.
        #[arg(long)]
        fly_config: Option<PathBuf>,
        /// The Dockerfile stage to build (default: the --fly-config file's, else the last stage).
        #[arg(long)]
        build_target: Option<String>,
        /// Path to the Dockerfile for the Fly build (default: Dockerfile).
        #[arg(long, default_value = "Dockerfile")]
        dockerfile: String,
        /// Healthcheck endpoint path (default: /health).
        #[arg(long, default_value = "/health")]
        health_path: String,
        /// Volume source name (default: roko_data).
        #[arg(long, default_value = "roko_data")]
        volume_source: String,
        /// Volume mount destination path, also set as `ROKO_STATE_ROOT` so state
        /// lives on the volume (default: /data/.roko).
        #[arg(long, default_value = "/data/.roko")]
        volume_destination: String,
        /// Overwrite an existing fly.toml even if it differs from the generated one.
        #[arg(long)]
        force: bool,
    },
    /// Build the local Docker image and tag it for the configured registry.
    Docker {
        /// Registry namespace to tag the image under.
        #[arg(long)]
        registry: Option<String>,
        /// Push the tagged image to the registry after a successful build.
        /// When omitted the image is built and tagged locally but NOT pushed.
        #[arg(long)]
        push: bool,
        /// Skip the security posture check (WARNING: server will be public without auth).
        #[arg(long)]
        unsafe_public: bool,
        /// Show the deploy plan without performing any mutations.
        #[arg(long)]
        dry_run: bool,
        /// Path to the Dockerfile (default: Dockerfile).
        #[arg(long, default_value = "Dockerfile")]
        dockerfile: String,
        /// Docker build target stage (e.g. runtime, distroless).
        #[arg(long)]
        target: Option<String>,
        /// Docker image name (default: roko).
        #[arg(long, default_value = "roko")]
        image: String,
    },
}

/// Give serve's admin canary route (5133) roko-cli's canary writers and
/// dry-run planner, which roko-serve cannot reach.
fn install_loop_canary(state: &roko_serve::state::AppState, workdir: &std::path::Path) {
    let runner = roko_cli::loop_canary::DryCanaryRunner::new(workdir);
    // A server is started once, so the runner is never set twice.
    let _ = state.loop_canary.set(std::sync::Arc::new(runner));
}

pub(crate) async fn cmd_serve(cli: &Cli, flags: ServeFlags) -> Result<i32> {
    let ServeFlags {
        bind,
        port,
        tui,
        enable_terminal,
        idle_exit,
    } = flags;
    let wd = resolve_workdir(cli);
    // serve.json, the registry and /health name the workspace by its
    // canonical path (gap-fb1594).
    let wd = wd.canonicalize().unwrap_or(wd);
    let _lock = roko_cli::workspace_lock::acquire_workspace_lock(
        roko_fs::RokoLayout::for_project(&wd).root(),
    )?;
    let config = resolve_config_for_workdir(cli, &wd)?;
    // `--bind`, `--port` and `--enable-terminal` hold for the server's life,
    // also when it reloads roko.toml (bug-3eec27). `serve.json` records the
    // build, `--idle-exit` and `--config` too, so `roko serve restart` starts
    // the server the same way (gap-fb1594).
    let built = roko_cli::serve_runtime::build_server(
        &wd,
        config,
        roko_cli::serve_runtime::ServeLaunch {
            bind,
            port,
            enable_terminal,
            idle_exit,
            config_file: cli
                .config
                .clone()
                .map(|path| std::path::absolute(&path).unwrap_or(path)),
            build: build_info(),
        },
    )
    .await?;
    // The portal line falls back to the bind and port when serve.json cannot
    // be read.
    let (serve_bind, serve_port, launch_token) = (built.bind, built.port, built.launch_token);
    #[cfg(unix)]
    let ipc_hub = built.state_hub.clone();
    let server_builder = built.builder;

    // Start the StateHub IPC server so `roko dashboard` in another terminal
    // can connect to the live event stream.  A bind failure (e.g. socket path
    // too long on some systems) is non-fatal and must never prevent the HTTP
    // server from starting.
    #[cfg(unix)]
    let ipc = {
        let token = tokio_util::sync::CancellationToken::new();
        let server = match roko_cli::state_hub_ipc::start_hub_ipc_server(
            ipc_hub,
            &wd,
            token.clone(),
        ) {
            Ok(server) => Some(server),
            Err(e) => {
                tracing::warn!(error = %e, "StateHub IPC server failed to bind; dashboard IPC unavailable");
                None
            }
        };
        (token, server)
    };

    if tui {
        let (state, server_handle) = server_builder.start_background().await?;
        install_loop_canary(&state, &wd);
        // Print portal URL after bind so the user can open the UI before the TUI takes over.
        let portal_base = roko_serve::endpoint::read_endpoint(&wd)
            .map(|ep| ep.url)
            .unwrap_or_else(|| format!("http://{}:{}", serve_bind, serve_port));
        if let Some(ref tok) = launch_token {
            println!("portal: {}/#token={}", portal_base, tok);
        } else {
            println!("portal: {}", portal_base);
        }
        let tui_result =
            super::dashboard::cmd_dashboard(cli, None, false, false, Some(state.state_hub.clone()))
                .await;
        // Closing the dashboard stops the server as SIGINT would: its runs
        // first (ASYNC-01).
        shut_down(&state, &wd, signal_exit_code("SIGINT")).await;
        match server_handle.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::error!(%e, "server error on shutdown"),
            Err(e) => tracing::error!(%e, "server task panicked"),
        }
        #[cfg(unix)]
        stop_hub_ipc(ipc).await;
        tui_result
    } else {
        // SIGINT, SIGTERM and SIGHUP stop the server gracefully, and so does
        // its own cancel (`--idle-exit`): it stops its runs and waits for them
        // (ASYNC-01), removes serve.json, serve.token and its registry entry,
        // releases the workspace lock and exits 0 (gap-fb1594, bug-06ac5f).
        // The listeners are installed before the server starts, so a signal
        // during startup is not lost.
        let mut signals = ServeSignals::install()?;
        let _claim = roko_cli::cli_signals::claim_termination_signals();
        // Expand run() inline so the portal line is printed after bind.
        let (state, handle) = server_builder.start_background().await?;
        install_loop_canary(&state, &wd);
        let portal_base = roko_serve::endpoint::read_endpoint(&wd)
            .map(|ep| ep.url)
            .unwrap_or_else(|| format!("http://{}:{}", serve_bind, serve_port));
        if let Some(ref tok) = launch_token {
            println!("portal: {}/#token={}", portal_base, tok);
        } else {
            println!("portal: {}", portal_base);
        }
        let forced_code = tokio::select! {
            signal = signals.next() => {
                tracing::info!(signal, "shutting down roko serve");
                println!("{signal}: shutting down");
                signal_exit_code(signal)
            }
            () = state.cancel.cancelled() => {
                tracing::info!("roko serve cancelled itself (idle exit); shutting down");
                println!("idle: shutting down");
                signal_exit_code("SIGTERM")
            }
        };
        // A second signal while shutting down forces the exit.
        let forced = tokio::spawn(exit_on_second_signal(signals, wd.clone()));
        shut_down(&state, &wd, forced_code).await;
        match handle.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::error!(%e, "server error on shutdown"),
            Err(e) => tracing::error!(%e, "server task panicked"),
        }
        forced.abort();
        #[cfg(unix)]
        stop_hub_ipc(ipc).await;
        Ok(EXIT_SUCCESS)
    }
}

/// Stop the StateHub IPC server and give it a moment to remove its socket,
/// pointer and token files, which it does as it ends; the process exits right
/// after.
#[cfg(unix)]
async fn stop_hub_ipc(
    (token, server): (
        tokio_util::sync::CancellationToken,
        Option<tokio::task::JoinHandle<()>>,
    ),
) {
    token.cancel();
    if let Some(server) = server {
        let _ = tokio::time::timeout(Duration::from_secs(2), server).await;
    }
}

/// The build `serve.json` and `/health` report: this binary's commit and
/// dirty flag from its build script.
fn build_info() -> roko_serve::BuildInfo {
    roko_serve::BuildInfo::from_build_script(env!("ROKO_GIT_HASH"), env!("ROKO_GIT_DIRTY"))
}

/// The signals that stop a foreground `roko serve`: SIGINT, SIGTERM, and
/// SIGHUP unless it is ignored (as under `nohup`).
struct ServeSignals {
    #[cfg(unix)]
    interrupt: tokio::signal::unix::Signal,
    #[cfg(unix)]
    terminate: tokio::signal::unix::Signal,
    #[cfg(unix)]
    hangup: Option<tokio::signal::unix::Signal>,
}

impl ServeSignals {
    #[cfg(unix)]
    fn install() -> Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            interrupt: signal(SignalKind::interrupt()).context("install SIGINT handler")?,
            terminate: signal(SignalKind::terminate()).context("install SIGTERM handler")?,
            hangup: if roko_cli::cli_signals::hangup_ignored() {
                None
            } else {
                Some(signal(SignalKind::hangup()).context("install SIGHUP handler")?)
            },
        })
    }

    #[cfg(not(unix))]
    fn install() -> Result<Self> {
        Ok(Self {})
    }

    /// The name of the next signal.
    #[cfg(unix)]
    async fn next(&mut self) -> &'static str {
        let hangup = async {
            match self.hangup.as_mut() {
                Some(hangup) => hangup.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = self.interrupt.recv() => "SIGINT",
            _ = self.terminate.recv() => "SIGTERM",
            _ = hangup => "SIGHUP",
        }
    }

    #[cfg(not(unix))]
    async fn next(&mut self) -> &'static str {
        let _ = tokio::signal::ctrl_c().await;
        "SIGINT"
    }
}

/// After a first signal began the shutdown, a second one ends the process at
/// once ([`force_serve_exit`]), with its conventional status.
async fn exit_on_second_signal(mut signals: ServeSignals, workdir: PathBuf) {
    let signal = signals.next().await;
    tracing::warn!(signal, "second signal while shutting down; exiting now");
    force_serve_exit(
        &workdir,
        &format!("{signal} while shutting down"),
        signal_exit_code(signal),
    );
}

/// The conventional status of a process `signal` (`SIGHUP`, `SIGINT` or
/// `SIGTERM`) ended: 128 + its number.
fn signal_exit_code(signal: &str) -> i32 {
    match signal {
        "SIGHUP" => 129,
        "SIGINT" => 130,
        _ => 143,
    }
}

/// Shut `state`'s server down ([`roko_serve::state::AppState::shutdown`]):
/// stop its runs, which end `interrupted`, and wait for them to settle while
/// this serve still holds its workspace (ASYNC-01). Runs that did not settle
/// within the grace end the process at once ([`force_serve_exit`]) with
/// `code`: otherwise it would go on running their work after it let go of
/// its workspace.
async fn shut_down(state: &roko_serve::state::AppState, workdir: &Path, code: i32) {
    let report = state.shutdown().await;
    if !report.stopped.is_empty() {
        println!(
            "stopped {} run(s), which end interrupted: {}",
            report.stopped.len(),
            report.stopped.join(", ")
        );
    }
    if !report.unsettled.is_empty() {
        force_serve_exit(
            workdir,
            &format!(
                "{} run(s) did not stop within {}s of the shutdown: {}",
                report.unsettled.len(),
                roko_serve::state::RUN_SETTLE_GRACE.as_secs(),
                report.unsettled.join(", ")
            ),
            code,
        );
    }
}

/// End this serve now, after `why`, with `code`: kill every process it
/// started (its runs' agents, its sidecars), mark the running plans'
/// checkpoints `interrupted`, remove what it advertised, and exit. The
/// process ends holding the workspace lock, so `roko serve stop` and
/// `restart` see this serve go only once nothing of it runs (ASYNC-01).
fn force_serve_exit(workdir: &Path, why: &str, code: i32) -> ! {
    use roko_cli::graph_execution::plan_runner::{PlanRunInterrupt, kill_descendants};

    let killed = kill_descendants();
    let marked = roko_cli::graph_checkpoint::mark_open_checkpoints_interrupted(
        PlanRunInterrupt::Shutdown.label(),
        FORCED_EXIT_CHECKPOINT_TIMEOUT,
    );
    tracing::error!(
        why,
        killed,
        checkpoints_interrupted = marked,
        "roko serve is exiting now"
    );
    eprintln!(
        "roko serve: exiting now ({why}); killed {killed} process(es) and marked {marked} \
         checkpoint(s) interrupted"
    );
    roko_serve::endpoint::remove_advertisement_if_owned(
        workdir,
        roko_serve::endpoint::registry_dir().as_deref(),
        std::process::id(),
    );
    std::process::exit(code);
}

/// How long a forced exit waits to mark the running plans' checkpoints
/// `interrupted` before it exits without them.
const FORCED_EXIT_CHECKPOINT_TIMEOUT: Duration = Duration::from_secs(2);

/// `roko serve --detach`: start the workdir's server in the background, or
/// report the one that runs, as a JSON object or short lines (gap-fb1594).
pub(crate) async fn cmd_serve_detach(
    cli: &Cli,
    flags: ServeFlags,
    wait: Option<u64>,
) -> Result<i32> {
    let json = cli.json;
    use roko_cli::serve_lifecycle::{DEFAULT_DETACH_WAIT, DetachOptions, detach};

    let options = DetachOptions {
        workdir: resolve_workdir(cli),
        port: flags.port,
        port_fallback: false,
        bind: flags.bind,
        idle_exit_secs: flags.idle_exit,
        enable_terminal: flags.enable_terminal,
        config: cli
            .config
            .clone()
            .map(|path| std::path::absolute(&path).unwrap_or(path)),
        wait: wait.map_or(DEFAULT_DETACH_WAIT, Duration::from_secs),
    };
    let result = tokio::task::spawn_blocking(move || detach(&options))
        .await
        .context("join the detached start")?;
    match result {
        Ok(detached) => {
            if json {
                println!("{}", detached.to_json());
            } else {
                let served = &detached.endpoint;
                let verb = if detached.started {
                    "started roko serve"
                } else {
                    "roko serve runs"
                };
                println!(
                    "{verb} for {} at {} (pid {})",
                    served.workdir.display(),
                    served.url,
                    served.pid
                );
                println!("  log: {}", detached.log.display());
            }
            Ok(EXIT_SUCCESS)
        }
        Err(error) => Ok(print_lifecycle_error(&error, json)),
    }
}

/// Print a failed lifecycle command, as JSON on stdout or as lines on
/// stderr, and return its exit status.
fn print_lifecycle_error(error: &roko_cli::serve_lifecycle::LifecycleError, json: bool) -> i32 {
    if json {
        println!("{}", json!({"ok": false, "error": error.to_json()}));
    } else {
        eprintln!("error: {}", error.message);
        if !error.log_tail.is_empty() {
            eprintln!("  last lines of the serve log:");
            for line in &error.log_tail {
                eprintln!("    {line}");
            }
        }
    }
    error.code.exit_code()
}

/// `roko serve status|stop|restart|link` (gap-fb1594, gap-385e79).
pub(crate) async fn cmd_serve_action(cli: &Cli, action: ServeCmd) -> Result<i32> {
    use roko_cli::serve_lifecycle as lifecycle;

    let json = cli.json;
    let all = match &action {
        ServeCmd::Status { all } | ServeCmd::Stop { all, .. } | ServeCmd::Restart { all, .. } => {
            *all
        }
        ServeCmd::Link { .. } => false,
    };
    let targets = if all {
        tokio::task::spawn_blocking(lifecycle::registry_workdirs)
            .await
            .context("read the serve registry")?
    } else {
        match lifecycle::canonical_workdir(&resolve_workdir(cli)) {
            Ok(workdir) => vec![workdir],
            Err(error) => return Ok(print_lifecycle_error(&error, json)),
        }
    };
    tokio::task::spawn_blocking(move || match action {
        ServeCmd::Status { .. } => serve_status(&targets, json),
        ServeCmd::Stop { force, timeout, .. } => {
            let outcomes: Vec<_> = targets
                .into_iter()
                .map(|workdir| {
                    let outcome = lifecycle::stop(&workdir, force, Duration::from_secs(timeout));
                    (workdir, outcome)
                })
                .collect();
            let (report, code) = lifecycle::stop_report(&outcomes, all);
            print_report(&report, json, &outcomes, describe_stop);
            code
        }
        ServeCmd::Restart { force, .. } => {
            let outcomes: Vec<_> = targets
                .into_iter()
                .map(|workdir| {
                    let outcome =
                        lifecycle::restart(&workdir, force, lifecycle::DEFAULT_DETACH_WAIT);
                    (workdir, outcome)
                })
                .collect();
            let (report, code) = lifecycle::restart_report(&outcomes, all);
            print_report(&report, json, &outcomes, describe_restart);
            code
        }
        ServeCmd::Link { open, .. } => targets
            .first()
            .map_or(EXIT_FAILURE, |workdir| serve_link(workdir, open)),
    })
    .await
    .context("join the serve command")
}

/// `roko serve link`: print the portal sign-in link of `workdir`'s serve,
/// and open it with `open`; exit 1, with one sentence, when there is none.
fn serve_link(workdir: &Path, open: bool) -> i32 {
    use roko_cli::serve_lifecycle::{ServeLink, sign_in_link};

    match sign_in_link(workdir) {
        ServeLink::Link(link) => {
            println!("{link}");
            if open && webbrowser::open(&link).is_err() {
                eprintln!("could not open a browser; open the link above");
            }
            EXIT_SUCCESS
        }
        ServeLink::NotRunning => {
            eprintln!(
                "no roko serve runs in {}; start one with `roko serve --detach`",
                workdir.display()
            );
            EXIT_FAILURE
        }
        ServeLink::NoToken => {
            eprintln!(
                "roko serve runs in {}, but its sign-in token is gone; `roko serve restart` writes a new one",
                workdir.display()
            );
            EXIT_FAILURE
        }
    }
}

/// `roko serve status` over `targets`: exit 0 when each runs, 1 when one
/// does not.
fn serve_status(targets: &[PathBuf], json: bool) -> i32 {
    use roko_cli::serve_lifecycle::{ServeState, status};

    let statuses: Vec<_> = targets.iter().map(|workdir| status(workdir)).collect();
    if json {
        let serves: Vec<Value> = statuses.iter().map(|status| status.to_json()).collect();
        println!("{}", json!({"ok": true, "serves": serves}));
    } else if statuses.is_empty() {
        println!("no roko serve runs on this machine");
    } else {
        for status in &statuses {
            println!("{}", describe_status(status));
        }
    }
    let all_running = statuses
        .iter()
        .all(|status| status.check.state == ServeState::Running);
    if all_running {
        EXIT_SUCCESS
    } else {
        EXIT_FAILURE
    }
}

/// One line of `roko serve status`.
fn describe_status(status: &roko_cli::serve_lifecycle::ServeStatus) -> String {
    use roko_cli::serve_lifecycle::ServeState;

    let workdir = status.check.workdir.display();
    let Some(served) = status.check.endpoint.as_ref() else {
        return format!("stopped       {workdir}");
    };
    match status.check.state {
        ServeState::Running => {
            let mut line = format!(
                "running       {workdir}  {}  pid {}",
                served.url, served.pid
            );
            if let Some(secs) = status.uptime_secs {
                line.push_str(&format!("  up {}", format_uptime(secs)));
            }
            match status.active_runs {
                Some(runs) => line.push_str(&format!("  runs {runs}")),
                None => line.push_str("  runs ?"),
            }
            if status.outdated == Some(true) {
                line.push_str("  outdated: its binary was replaced; `roko serve restart`");
            }
            line
        }
        ServeState::Stale if status.cleaned => format!(
            "stale         {workdir}  pid {} is gone; removed the files it left",
            served.pid
        ),
        ServeState::Stale => format!(
            "stale         {workdir}  pid {} is gone; its files stay while another process \
             holds the workspace",
            served.pid
        ),
        ServeState::Unresponsive => format!(
            "unresponsive  {workdir}  {}  pid {} holds the workspace, but /health does not answer",
            served.url, served.pid
        ),
        ServeState::Stopped => format!("stopped       {workdir}"),
    }
}

/// Print a stop or restart report as JSON, or as one line per workspace and
/// the error, if any.
fn print_report<T>(
    report: &Value,
    json: bool,
    outcomes: &[(PathBuf, T)],
    describe: fn(&Path, &T) -> String,
) {
    if json {
        println!("{report}");
        return;
    }
    for (workdir, outcome) in outcomes {
        println!("{}", describe(workdir, outcome));
    }
    if let Some(message) = report["error"]["message"].as_str() {
        eprintln!("error: {message}");
    }
}

fn describe_stop(workdir: &Path, outcome: &roko_cli::serve_lifecycle::StopOutcome) -> String {
    use roko_cli::serve_lifecycle::StopOutcome;

    let workdir = workdir.display();
    match outcome {
        StopOutcome::Stopped { pid, killed: false } => {
            format!("stopped roko serve for {workdir} (pid {pid})")
        }
        StopOutcome::Stopped { pid, killed: true } => format!(
            "killed roko serve for {workdir} (pid {pid}): it had not exited after SIGTERM within \
             the timeout"
        ),
        StopOutcome::Survived { pid } => {
            format!("roko serve for {workdir} (pid {pid}) did not exit, even after SIGKILL")
        }
        StopOutcome::NotRunning => format!("roko serve is not running for {workdir}"),
        StopOutcome::Busy {
            active_runs: Some(runs),
        } => format!("left alone: {runs} run(s) going in {workdir} (--force stops them)"),
        StopOutcome::Busy { active_runs: None } => {
            format!("left alone: roko serve for {workdir} does not say its runs (--force)")
        }
        StopOutcome::Unresponsive { pid } => {
            format!("left alone: roko serve for {workdir} (pid {pid}) does not answer")
        }
    }
}

fn describe_restart(workdir: &Path, outcome: &roko_cli::serve_lifecycle::RestartOutcome) -> String {
    use roko_cli::serve_lifecycle::RestartOutcome;

    match outcome {
        RestartOutcome::Restarted {
            detached,
            moved_from,
        } => {
            let mut line = format!(
                "restarted roko serve for {} at {} (pid {})",
                workdir.display(),
                detached.endpoint.url,
                detached.endpoint.pid
            );
            // bug-10d745: a client that pinned the old URL has to follow it.
            if let Some(old) = moved_from {
                line.push_str(&format!(
                    "\n  moved from port {old} to {}: port {old} did not come free",
                    detached.endpoint.port
                ));
            }
            line
        }
        RestartOutcome::Failed(error) => format!(
            "stopped roko serve for {}, but it did not start again: {}",
            workdir.display(),
            error.message
        ),
        RestartOutcome::NotStopped(outcome) => describe_stop(workdir, outcome),
    }
}

/// `3d 4h`, `2h 5m`, `7m 30s` or `12s`.
fn format_uptime(secs: u64) -> String {
    let (days, hours, minutes) = (secs / 86_400, secs / 3_600 % 24, secs / 60 % 60);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {}s", secs % 60)
    } else {
        format!("{secs}s")
    }
}

pub(crate) async fn cmd_daemon(cli: &Cli, cmd: DaemonCmd) -> Result<i32> {
    let workdir = resolve_workdir(cli);
    match cmd {
        DaemonCmd::Start { foreground, port } => {
            prepare_runtime_hooks(&workdir, cli.quiet);
            roko_cli::daemon::daemon_start(&workdir, foreground, port).await?;
            Ok(EXIT_SUCCESS)
        }
        DaemonCmd::Stop => {
            roko_cli::daemon::daemon_stop(&workdir).await?;
            Ok(EXIT_SUCCESS)
        }
        DaemonCmd::Status => {
            roko_cli::daemon::daemon_status(&workdir).await?;
            Ok(EXIT_SUCCESS)
        }
        DaemonCmd::Logs { follow, lines } => {
            roko_cli::daemon::daemon_logs(&workdir, follow, lines).await?;
            Ok(EXIT_SUCCESS)
        }
        DaemonCmd::Reload => {
            roko_cli::daemon::daemon_reload(&workdir).await?;
            Ok(EXIT_SUCCESS)
        }
        DaemonCmd::Restart { port } => {
            prepare_runtime_hooks(&workdir, cli.quiet);
            roko_cli::daemon::daemon_restart(&workdir, port).await?;
            Ok(EXIT_SUCCESS)
        }
        DaemonCmd::Install { port } => {
            let port = port.unwrap_or_else(|| {
                roko_core::config::loader::load_config_unified(&workdir)
                    .unwrap_or_default()
                    .server
                    .port
            });
            roko_cli::daemon::daemon_install(&workdir, port)?;
            Ok(EXIT_SUCCESS)
        }
        DaemonCmd::Uninstall => {
            roko_cli::daemon::daemon_uninstall(&workdir)?;
            Ok(EXIT_SUCCESS)
        }
    }
}

/// Print a security checklist and fail unless auth is enabled or `--unsafe-public` is set.
///
/// Does not block for `localhost`/`127.0.0.1` targets.
fn check_security_posture(
    config: &roko_core::config::schema::RokoConfig,
    unsafe_public: bool,
) -> Result<()> {
    let auth = &config.serve.auth;
    let auth_ok = auth.enabled && (!auth.api_key.is_empty() || !auth.api_keys.is_empty());
    let cors_configured = !config.server.cors_origins.is_empty();
    let checks = posture_checks(config);

    println!("  Security checklist:");
    println!(
        "  [{}] serve.auth.enabled = {}",
        if auth_ok { "x" } else { " " },
        auth.enabled
    );
    println!(
        "  [{}] serve.auth.api_key set",
        if !auth.api_key.is_empty() || !auth.api_keys.is_empty() {
            "x"
        } else {
            " "
        }
    );
    println!(
        "  [{}] server.cors_origins configured",
        if cors_configured { "x" } else { " " }
    );
    for check in &checks {
        println!("  [{}] {}", if check.ok { "x" } else { " " }, check.label);
    }
    println!();

    if !auth_ok {
        if unsafe_public {
            tracing::warn!(
                "proceeding without auth (--unsafe-public); \
                 the server will be accessible to the internet without authentication"
            );
        } else {
            anyhow::bail!(
                "deployment blocked: serve.auth is not configured.\n\
                 Add to roko.toml:\n\
                 \n  [serve.auth]\n  enabled = true\n\n\
                 and set the key in the ROKO__SERVE__AUTH__API_KEY variable, not in \
                 roko.toml: `roko config set serve.auth.api_key <secret>` stores it in \
                 .roko/.env, and the deployed server needs the variable too.\n\
                 Or bypass the check with --unsafe-public."
            );
        }
    }

    let failed: Vec<&str> = checks
        .iter()
        .filter(|check| check.blocks && !check.ok)
        .map(|check| check.label.as_str())
        .collect();
    if !failed.is_empty() {
        if unsafe_public {
            tracing::warn!(
                failed = ?failed,
                "proceeding despite the showcase posture (--unsafe-public)"
            );
        } else {
            anyhow::bail!(
                "deployment blocked: showcase mode needs every check of its posture:\n  - {}",
                failed.join("\n  - ")
            );
        }
    }

    Ok(())
}

/// One line of the deploy posture checklist beyond auth (9336).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PostureCheck {
    label: String,
    ok: bool,
    /// Whether a failure blocks the deploy (without `--unsafe-public`).
    blocks: bool,
}

/// The terminal check and S11's G0–G2 (9336). Showcase mode makes each one blocking; elsewhere
/// they are advice, since a normal deploy may want public webhooks.
fn posture_checks(config: &roko_core::config::schema::RokoConfig) -> Vec<PostureCheck> {
    let auth = &config.serve.auth;
    let showcase = config.showcase.enabled;
    let privy_limited = auth.privy_app_id.is_none()
        || !auth.privy_allowed_roles.is_empty()
        || auth.privy_workspace_id.is_some()
        || !auth.privy_allowed_users.is_empty();
    let extras: Vec<&str> = config
        .serve
        .public_routes
        .iter()
        .map(String::as_str)
        .filter(|group| !matches!(*group, "health" | "ready"))
        .collect();
    let extra = if extras.is_empty() {
        "none".to_string()
    } else {
        extras.join(", ")
    };
    let public_bind = !roko_cli::serve_runtime::is_loopback_bind(&config.server.bind);
    let mut checks = vec![
        PostureCheck {
            label: "terminal disabled (not exposed)".to_string(),
            ok: !config.serve.terminal_enabled,
            blocks: showcase,
        },
        PostureCheck {
            label: "G0: Privy off, or limited by an allow-list or the sentinel".to_string(),
            ok: privy_limited,
            blocks: showcase,
        },
        PostureCheck {
            label: format!("G1: only health and ready public on a public bind (extra: {extra})"),
            ok: !public_bind || extras.is_empty(),
            blocks: showcase,
        },
    ];
    if showcase {
        // Passphrase sessions need auth on in enforce mode, the public origin, and no Privy.
        let enforced = auth.enforcement_mode == roko_core::config::EnforcementMode::Enforce;
        let session_auth = auth.enabled
            && enforced
            && config.showcase.public_origin.is_some()
            && auth.privy_app_id.is_none();
        checks.push(PostureCheck {
            label: "G2: showcase mode behind passphrase sessions".to_string(),
            ok: session_auth,
            blocks: true,
        });
    }
    checks
}

pub(crate) async fn cmd_deploy(cli: &Cli, cmd: DeployCmd) -> Result<i32> {
    match cmd {
        DeployCmd::Railway {
            with_mirage,
            workers,
            unsafe_public,
            ..
        } => cmd_deploy_railway(cli, with_mirage, workers, unsafe_public).await,
        DeployCmd::Fly {
            unsafe_public,
            dry_run,
            app,
            region,
            fly_config,
            build_target,
            dockerfile,
            health_path,
            volume_source,
            volume_destination,
            force,
        } => {
            cmd_deploy_fly(
                cli,
                unsafe_public,
                dry_run,
                app.as_deref(),
                region.as_deref(),
                fly_config,
                build_target.as_deref(),
                &dockerfile,
                &health_path,
                &volume_source,
                &volume_destination,
                force,
            )
            .await
        }
        DeployCmd::Docker {
            registry,
            push,
            unsafe_public,
            ..
        } => cmd_deploy_docker(cli, registry, push, unsafe_public).await,
    }
}

pub(crate) async fn cmd_deploy_railway(
    cli: &Cli,
    with_mirage: bool,
    workers: Vec<String>,
    unsafe_public: bool,
) -> Result<i32> {
    use roko_serve::deploy::railway_api::{RailwayApiBackend, RailwayDeploySpec};

    let workdir = resolve_workdir(cli);
    run_release_build(&workdir).await?;

    let config = roko_core::config::loader::load_config_unified(&workdir)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Checking security posture...");
    check_security_posture(&config, unsafe_public)?;
    let deploy_webhooks = match load_resolved_config(&workdir) {
        Ok(resolved) => resolved.config.serve.deploy.webhooks,
        Err(err) => {
            warn!(
                error = %err,
                "failed to load configured deploy webhooks; skipping GitHub webhook registration"
            );
            Vec::new()
        }
    };
    let deploy_config = &config.deploy;
    let token = deploy_config
        .railway_api_token
        .as_deref()
        .ok_or_else(|| anyhow!("deploy.railway_api_token is required for Railway deployment"))?;
    let env_vars = railway_shared_env();
    // dec-648cce option (a): the serve API key goes to the control plane
    // alone. `env_vars` stays the shared base that mirage and every worker
    // below are built from, so it must never hold the key.
    let control_plane_env = railway_control_plane_env(&env_vars, &config.serve.auth.api_key);

    // Persisted project context is the fallback for config-level IDs.
    let saved_ctx = load_railway_context(&workdir);
    let project_id = deploy_config
        .project_id
        .clone()
        .or_else(|| saved_ctx.as_ref().map(|c| c.project_id.clone()));
    let environment_id = deploy_config
        .environment_id
        .clone()
        .or_else(|| saved_ctx.as_ref().map(|c| c.environment_id.clone()));
    let backend = RailwayApiBackend::new(
        token.to_string(),
        project_id.clone(),
        environment_id.clone(),
    );

    // 1. roko-serve, the control plane.
    let control_spec = RailwayDeploySpec {
        project_name: config.project.name.clone(),
        project_id,
        environment_id,
        service_name: "roko".to_string(),
        repo_slug: git_remote_slug(&workdir)?,
        branch: git_current_branch(&workdir)
            .unwrap_or_else(|_| config.project.fresh_base_branch.clone()),
        dockerfile_path: "docker/roko.Dockerfile".to_string(),
        root_directory: ".".to_string(),
        healthcheck_path: "/api/health".to_string(),
        volume_mount_path: "/workspace/.roko".to_string(),
        region: deploy_config.default_region.clone(),
        env_vars: control_plane_env,
    };
    let (deployment, railway_ctx) = backend.deploy_roko_app(&control_spec).await?;
    save_railway_context(&workdir, &railway_ctx)?;
    let control_url = deployment
        .url
        .as_deref()
        .ok_or_else(|| anyhow!("Railway deployment finished without a public URL"))?;
    println!("roko-serve: {control_url}");

    // The other services: the control plane's repository, branch and region,
    // in the project and environment its deploy made or reused.
    let in_project =
        |service_name: String,
         dockerfile: &str,
         healthcheck: &str,
         volume: &str,
         env_vars: std::collections::HashMap<String, String>| RailwayDeploySpec {
            project_id: Some(railway_ctx.project_id.clone()),
            environment_id: Some(railway_ctx.environment_id.clone()),
            service_name,
            dockerfile_path: dockerfile.to_string(),
            healthcheck_path: healthcheck.to_string(),
            volume_mount_path: volume.to_string(),
            env_vars,
            ..control_spec.clone()
        };

    // 2. mirage, when asked for.
    if with_mirage {
        let mut mirage_env = env_vars.clone();
        mirage_env.insert(
            "MIRAGE_STATE_DIR".to_string(),
            "/workspace/.roko/state".to_string(),
        );
        let spec = in_project(
            "mirage".to_string(),
            "docker/mirage.Dockerfile",
            "/relay/health",
            "/workspace/.roko",
            mirage_env,
        );
        let (mirage, _) = backend.deploy_roko_app(&spec).await?;
        if let Some(url) = mirage.url.as_deref() {
            println!("mirage: {url}");
        }
    }

    // 3. A worker for each template, which it gets base64-encoded as
    // ROKO_TEMPLATE_JSON, with a task token of its own.
    for template_name in &workers {
        let template_json = load_template_for_deploy(&workdir, template_name)?;
        let template_b64 =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &template_json);
        let callback_id = uuid::Uuid::new_v4().to_string();
        let worker_env = railway_worker_env(
            &env_vars,
            template_b64,
            control_url,
            callback_id,
            roko_serve::deploy::mint_worker_token(),
        );
        let service_name = format!("roko-worker-{template_name}");
        let spec = in_project(
            service_name.clone(),
            "docker/worker.Dockerfile",
            "/health",
            "/home/roko/.roko",
            worker_env,
        );
        let (worker, _) = backend.deploy_roko_app(&spec).await?;
        if let Some(url) = worker.url.as_deref() {
            println!(
                "{service_name}: {url} (POST /task and GET /status take the service's {} \
                 variable as a bearer token)",
                roko_serve::deploy::WORKER_TOKEN_ENV
            );
        }
    }

    register_deployment_github_webhooks(
        &deploy_webhooks,
        control_url,
        &config.webhooks.github.secret,
    )
    .await?;

    Ok(EXIT_SUCCESS)
}

/// The environment every Railway service of a deploy shares: the variables
/// roko collects for Railway, and a fresh callback token. Each worker sends
/// the token as `X-Roko-Worker-Token`, and roko-serve checks it before it
/// accepts `POST /api/deployments/:id/callback`; it stays out of roko.toml
/// and the deployment state, where it could leak.
fn railway_shared_env() -> std::collections::HashMap<String, String> {
    let mut env_vars = collect_railway_env_vars();
    let callback_token = format!(
        "rkcb_{}{}",
        uuid::Uuid::new_v4().as_simple(),
        uuid::Uuid::new_v4().as_simple()
    );
    env_vars.insert("ROKO_WORKER_CALLBACK_TOKEN".to_string(), callback_token);
    env_vars
}

pub(crate) async fn cmd_deploy_fly(
    cli: &Cli,
    unsafe_public: bool,
    dry_run: bool,
    app: Option<&str>,
    region: Option<&str>,
    fly_config: Option<PathBuf>,
    build_target: Option<&str>,
    dockerfile: &str,
    health_path: &str,
    volume_source: &str,
    volume_destination: &str,
    force: bool,
) -> Result<i32> {
    let workdir = resolve_workdir(cli);
    let config = roko_core::config::loader::load_config_unified(&workdir)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Checking security posture...");
    // A dry run still shows the plan when the posture blocks the deploy, and fails after it.
    let blocked = match check_security_posture(&config, unsafe_public) {
        Ok(()) => None,
        Err(error) if dry_run => Some(error),
        Err(error) => return Err(error),
    };

    let plan = if let Some(path) = fly_config {
        let path = if path.is_absolute() {
            path
        } else {
            workdir.join(path)
        };
        fly_plan_from_config(&path, app, region, build_target)?
    } else {
        let generated = FlyTomlConfig {
            app: app.unwrap_or(DEFAULT_FLY_APP),
            region: region.unwrap_or(DEFAULT_FLY_REGION),
            dockerfile,
            health_path,
            volume_source,
            volume_destination,
            build_target,
        };
        // A blocked deploy writes nothing.
        let path = if blocked.is_some() {
            workdir.join("fly.toml")
        } else {
            let path = write_fly_toml(&workdir, &generated, force)?;
            println!("Wrote {}", path.display());
            path
        };
        FlyPlan {
            app: generated.app.to_string(),
            region: generated.region.to_string(),
            build_target: build_target.map(str::to_string),
            config: path,
            vm: None,
            restart: None,
        }
    };
    print_fly_plan(&plan);

    if let Some(error) = blocked {
        return Err(error);
    }
    if dry_run {
        println!("Dry run: skipping flyctl deploy");
        return Ok(EXIT_SUCCESS);
    }

    let args = fly_deploy_args(&plan);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run_command_status(&workdir, "flyctl", &args)?;

    Ok(EXIT_SUCCESS)
}

/// The app `roko deploy fly` names when neither a flag nor a config file does.
const DEFAULT_FLY_APP: &str = "roko-agent";
/// The region `roko deploy fly` uses when neither a flag nor a config file names one.
const DEFAULT_FLY_REGION: &str = "iad";

/// What `roko deploy fly` deploys (9336): the app, region and build target, each from its flag
/// or else the Fly config, and the config itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FlyPlan {
    pub app: String,
    pub region: String,
    pub build_target: Option<String>,
    /// The Fly config `flyctl deploy` reads: the `--fly-config` file or the generated `fly.toml`.
    pub config: PathBuf,
    /// The config's `[[vm]]` and `[[restart]]` tables, as TOML, for the plan.
    pub vm: Option<String>,
    pub restart: Option<String>,
}

/// The plan of a deploy from the existing Fly config at `path`; each flag that is given overrides
/// the file's value.
pub(crate) fn fly_plan_from_config(
    path: &Path,
    app: Option<&str>,
    region: Option<&str>,
    build_target: Option<&str>,
) -> Result<FlyPlan> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let file: toml::Value =
        toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    let text_at =
        |value: Option<&toml::Value>| value.and_then(toml::Value::as_str).map(str::to_string);
    let app = app
        .map(str::to_string)
        .or_else(|| text_at(file.get("app")))
        .with_context(|| format!("{} names no app; pass --app", path.display()))?;
    let region = region
        .map(str::to_string)
        .or_else(|| text_at(file.get("primary_region")))
        .unwrap_or_else(|| DEFAULT_FLY_REGION.to_string());
    let file_target = file
        .get("build")
        .and_then(|build| build.get("build-target"));
    let build_target = build_target
        .map(str::to_string)
        .or_else(|| text_at(file_target));
    Ok(FlyPlan {
        app,
        region,
        build_target,
        config: path.to_path_buf(),
        vm: file.get("vm").map(toml::Value::to_string),
        restart: file.get("restart").map(toml::Value::to_string),
    })
}

/// The `flyctl` arguments that deploy `plan`, naming every value so no default slips in.
pub(crate) fn fly_deploy_args(plan: &FlyPlan) -> Vec<String> {
    let mut args = vec![
        "deploy".to_string(),
        "--remote-only".to_string(),
        "--config".to_string(),
        plan.config.display().to_string(),
        "--app".to_string(),
        plan.app.clone(),
        "--primary-region".to_string(),
        plan.region.clone(),
    ];
    if let Some(target) = &plan.build_target {
        args.push("--build-target".to_string());
        args.push(target.clone());
    }
    args
}

fn print_fly_plan(plan: &FlyPlan) {
    println!("Fly deploy plan:");
    println!("  app:          {}", plan.app);
    println!("  region:       {}", plan.region);
    let target = plan
        .build_target
        .as_deref()
        .unwrap_or("(the Dockerfile's last stage)");
    println!("  build target: {target}");
    println!("  config:       {}", plan.config.display());
    if let Some(vm) = &plan.vm {
        println!("  vm:           {vm}");
    }
    if let Some(restart) = &plan.restart {
        println!("  restart:      {restart}");
    }
}

pub(crate) async fn cmd_deploy_docker(
    cli: &Cli,
    registry: Option<String>,
    push: bool,
    unsafe_public: bool,
) -> Result<i32> {
    let workdir = resolve_workdir(cli);
    let config = roko_core::config::loader::load_config_unified(&workdir)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Checking security posture...");
    check_security_posture(&config, unsafe_public)?;
    let registry = resolve_docker_registry(&config, registry)?;
    let tagged_image = format!("{registry}/roko:latest");

    run_command_status(&workdir, "docker", &["build", "-t", "roko", "."])?;
    run_command_status(&workdir, "docker", &["tag", "roko:latest", &tagged_image])?;

    if push {
        println!("Pushing {tagged_image} ...");
        run_command_status(&workdir, "docker", &["push", &tagged_image])?;
        println!("Pushed {tagged_image}");
    } else {
        println!("Image tagged as {tagged_image} (use --push to push to registry)");
    }

    Ok(EXIT_SUCCESS)
}

/// Load persisted Railway project context from `.roko/state/railway.json`.
pub(crate) fn load_railway_context(
    workdir: &Path,
) -> Option<roko_serve::deploy::railway_api::RailwayProjectContext> {
    let path = roko_fs::RokoLayout::for_project(&workdir).railway_state_path();
    let text = std::fs::read_to_string(&path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Persist Railway project context to `.roko/state/railway.json` so that
/// subsequent deploys (including worker deploys) reuse the same project.
pub(crate) fn save_railway_context(
    workdir: &Path,
    ctx: &roko_serve::deploy::railway_api::RailwayProjectContext,
) -> Result<()> {
    let dir = roko_fs::RokoLayout::for_project(&workdir).state_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let path = dir.join("railway.json");
    let json = serde_json::to_string_pretty(ctx).context("serialize railway context")?;
    std::fs::write(&path, json).with_context(|| format!("write {}", path.display()))?;
    info!(path = %path.display(), "persisted Railway project context");
    Ok(())
}

/// Load an agent template by name and serialize it to JSON bytes for worker env.
pub(crate) fn load_template_for_deploy(workdir: &Path, name: &str) -> Result<Vec<u8>> {
    use roko_serve::templates::TemplateRegistry;

    // Try loading from the registry (disk + builtins)
    let mut registry = TemplateRegistry::new(workdir.to_path_buf());
    registry.scan_with_builtins();

    let template = registry
        .get(name)
        .ok_or_else(|| anyhow!("template '{name}' not found in registry"))?
        .clone();

    serde_json::to_vec(&template).context("serialize template for worker env")
}

/// Configuration for the generated `fly.toml`.
pub(crate) struct FlyTomlConfig<'a> {
    pub app: &'a str,
    pub region: &'a str,
    pub dockerfile: &'a str,
    pub health_path: &'a str,
    pub volume_source: &'a str,
    pub volume_destination: &'a str,
    /// The Dockerfile stage to build; `None` builds the last stage.
    pub build_target: Option<&'a str>,
}

pub(crate) fn write_fly_toml(
    workdir: &Path,
    config: &FlyTomlConfig<'_>,
    force: bool,
) -> Result<PathBuf> {
    let path = workdir.join("fly.toml");
    if path.exists() && !force {
        bail!(
            "{} already exists; use --force to overwrite",
            path.display()
        );
    }
    let build_target = config
        .build_target
        .map(|target| format!("build-target = \"{target}\"\n"))
        .unwrap_or_default();
    let content = format!(
        r#"app = "{app}"
primary_region = "{region}"

[build]
dockerfile = "{dockerfile}"
{build_target}
[http_service]
internal_port = 6677
force_https = true
auto_stop_machines = true
auto_start_machines = true
min_machines_running = 0

[[http_service.checks]]
interval = "30s"
timeout = "5s"
grace_period = "10s"
path = "{health_path}"
method = "GET"

[mounts]
source = "{volume_source}"
destination = "{volume_destination}"

# The entrypoint links /workspace/.roko to this path, so state lands on the
# mounted volume instead of the Machine's ephemeral disk.
[env]
ROKO_STATE_ROOT = "{volume_destination}"
"#,
        app = config.app,
        region = config.region,
        dockerfile = config.dockerfile,
        health_path = config.health_path,
        volume_source = config.volume_source,
        volume_destination = config.volume_destination,
    );
    std::fs::write(&path, content).with_context(|| format!("write {}", path.display()))?;
    Ok(path)
}

pub(crate) fn resolve_docker_registry(
    config: &roko_core::config::schema::RokoConfig,
    registry: Option<String>,
) -> Result<String> {
    if let Some(registry) = registry {
        let registry = registry.trim().trim_end_matches('/');
        if registry.is_empty() {
            bail!("deploy.docker.registry cannot be empty");
        }
        return Ok(registry.to_string());
    }

    let worker_image =
        config.deploy.worker_image.as_deref().ok_or_else(|| {
            anyhow!("deploy.docker.registry is required or set deploy.worker_image")
        })?;

    let registry = worker_image
        .rsplit_once('/')
        .map(|(registry, _)| registry)
        .filter(|registry| !registry.trim().is_empty())
        .ok_or_else(|| {
            anyhow!("unable to derive Docker registry from deploy.worker_image: {worker_image}")
        })?;

    Ok(registry.trim().trim_end_matches('/').to_string())
}

pub(crate) async fn run_release_build(workdir: &Path) -> Result<()> {
    let workdir = workdir.to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        std::process::Command::new("cargo")
            .args(["build", "--release", "-p", "roko-cli"])
            .current_dir(&workdir)
            .output()
    })
    .await
    .context("join cargo build task")?
    .context("run cargo build")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "cargo build --release -p roko-cli failed: {}",
            stderr.trim()
        );
    }

    Ok(())
}

pub(crate) async fn register_deployment_github_webhooks(
    webhooks: &[ServeDeployWebhookConfig],
    webhook_url: &str,
    secret: &str,
) -> Result<()> {
    if webhooks.is_empty() {
        return Ok(());
    }

    if secret.trim().is_empty() {
        warn!("github webhook secret is not configured; skipping webhook registration");
        return Ok(());
    }

    let token = match env::var("GITHUB_TOKEN").or_else(|_| env::var("GH_TOKEN")) {
        Ok(token) if !token.trim().is_empty() => token,
        _ => {
            warn!("github token is not configured; skipping webhook registration");
            return Ok(());
        }
    };

    let github = Octocrab::builder()
        .personal_token(token)
        .build()
        .context("build GitHub client")?;

    let mut registered = 0usize;
    for webhook in webhooks {
        if webhook.provider != "github" {
            warn!(
                provider = %webhook.provider,
                owner = %webhook.owner,
                repo = %webhook.repo,
                "skipping non-GitHub deploy webhook registration"
            );
            continue;
        }

        if webhook.owner.trim().is_empty() || webhook.repo.trim().is_empty() {
            warn!(
                provider = %webhook.provider,
                owner = %webhook.owner,
                repo = %webhook.repo,
                "skipping deploy webhook with empty repository coordinates"
            );
            continue;
        }

        match register_github_webhook(
            &github,
            webhook.owner.trim(),
            webhook.repo.trim(),
            webhook_url,
            secret,
        )
        .await
        {
            Ok(()) => {
                registered += 1;
            }
            Err(err) => {
                warn!(
                    owner = %webhook.owner,
                    repo = %webhook.repo,
                    error = %err,
                    "failed to register GitHub webhook"
                );
            }
        }
    }

    if registered > 0 {
        info!(count = registered, "registered GitHub webhooks");
    }

    Ok(())
}

/// The events a deployment's GitHub webhook sends: the ones serve's webhook
/// route (`roko-serve/src/routes/webhooks.rs`) turns into signals. CI
/// results come as `check_suite`, the event the route graduates CI failures
/// from; it answers a `check_run` delivery with 400.
const DEPLOYMENT_WEBHOOK_EVENTS: [WebhookEventType; 6] = [
    WebhookEventType::Push,
    WebhookEventType::PullRequest,
    WebhookEventType::Issues,
    WebhookEventType::IssueComment,
    WebhookEventType::PullRequestReview,
    WebhookEventType::CheckSuite,
];

/// The events of [`DEPLOYMENT_WEBHOOK_EVENTS`] a hook subscribed to
/// `events` does not send; none for a hook that sends every event (`*`).
fn missing_webhook_events(events: &[WebhookEventType]) -> Vec<WebhookEventType> {
    if events
        .iter()
        .any(|event| matches!(event, WebhookEventType::Unknown(name) if name == "*"))
    {
        return Vec::new();
    }
    DEPLOYMENT_WEBHOOK_EVENTS
        .iter()
        .filter(|event| !events.contains(event))
        .cloned()
        .collect()
}

pub(crate) async fn register_github_webhook(
    github: &octocrab::Octocrab,
    owner: &str,
    repo: &str,
    webhook_url: &str,
    secret: &str,
) -> Result<()> {
    let webhook_endpoint = format!("{}/webhooks/github", webhook_url.trim_end_matches('/'));

    let existing_hooks: Vec<Hook> = github
        .get(format!("/repos/{owner}/{repo}/hooks"), None::<&()>)
        .await
        .with_context(|| format!("list GitHub webhooks for {owner}/{repo}"))?;

    // An existing hook is left as it is: one registered before roko sent
    // `check_suite` keeps sending `check_run`, which serve refuses.
    if let Some(existing) = existing_hooks
        .iter()
        .find(|hook| hook.name == "web" && hook.config.url == webhook_endpoint)
    {
        let missing = missing_webhook_events(&existing.events);
        if missing.is_empty() {
            info!(owner = %owner, repo = %repo, "GitHub webhook already registered");
        } else {
            warn!(
                owner = %owner,
                repo = %repo,
                missing = ?missing,
                "GitHub webhook already registered and left as it is, but it does not send \
                 every event roko reads; add the missing ones to it in the repository's \
                 webhook settings"
            );
        }
        return Ok(());
    }

    let hook = Hook {
        name: "web".to_string(),
        active: true,
        events: DEPLOYMENT_WEBHOOK_EVENTS.to_vec(),
        config: HookConfig {
            url: webhook_endpoint,
            content_type: Some(ContentType::Json),
            insecure_ssl: None,
            secret: Some(secret.to_string()),
        },
        ..Hook::default()
    };

    github
        .repos(owner, repo)
        .create_hook(hook)
        .await
        .with_context(|| format!("create GitHub webhook for {owner}/{repo}"))?;

    Ok(())
}

pub(crate) fn git_remote_slug(workdir: &Path) -> Result<String> {
    let remote = run_command_output(workdir, "git", &["remote", "get-url", "origin"])?;
    let remote = remote.trim();
    let slug = remote
        .strip_prefix("git@github.com:")
        .or_else(|| remote.strip_prefix("https://github.com/"))
        .or_else(|| remote.strip_prefix("ssh://git@github.com/"))
        .ok_or_else(|| anyhow!("origin remote is not a GitHub URL: {remote}"))?
        .trim_end_matches(".git")
        .to_string();

    if slug.split('/').count() != 2 {
        return Err(anyhow!(
            "invalid GitHub repo slug derived from origin: {slug}"
        ));
    }

    Ok(slug)
}

pub(crate) fn git_current_branch(workdir: &Path) -> Result<String> {
    let branch = run_command_output(workdir, "git", &["branch", "--show-current"])?;
    let branch = branch.trim();
    if branch.is_empty() {
        bail!("unable to determine current git branch");
    }
    Ok(branch.to_string())
}

pub(crate) fn collect_railway_env_vars() -> std::collections::HashMap<String, String> {
    const NAMES: &[&str] = &[
        "GITHUB_TOKEN",
        "GH_TOKEN",
        "SLACK_TOKEN",
        "SLACK_BOT_TOKEN",
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "ROKO_SERVER_AUTH_TOKEN",
    ];

    let mut vars = std::collections::HashMap::new();
    for name in NAMES {
        if let Ok(value) = env::var(name)
            && !value.trim().is_empty()
        {
            vars.insert((*name).to_string(), value);
        }
    }
    vars
}

/// A worker's Railway environment: the shared variables, its template, where
/// to send its callbacks, and `task_token`, the task token that worker alone
/// holds ([`roko_serve::deploy::WORKER_TOKEN_ENV`]). Its `POST /task` and
/// `GET /status` need the token, and it does not start on Railway's public
/// address without one (SR2-01). The token is a Railway variable of that
/// service only: the deploy prints where it is, never the token.
fn railway_worker_env(
    control_plane_env: &std::collections::HashMap<String, String>,
    template_b64: String,
    control_url: &str,
    callback_id: String,
    task_token: String,
) -> std::collections::HashMap<String, String> {
    let mut worker_env = control_plane_env.clone();
    worker_env.insert("ROKO_TEMPLATE_JSON".to_string(), template_b64);
    worker_env.insert(
        "ROKO_CONTROL_PLANE_URL".to_string(),
        control_url.to_string(),
    );
    worker_env.insert("ROKO_DEPLOYMENT_ID".to_string(), callback_id);
    worker_env.insert(roko_serve::deploy::WORKER_TOKEN_ENV.to_string(), task_token);
    worker_env
}

/// The control plane's Railway environment: `shared` (the variables mirage
/// and every worker are also built from) plus serve's own API key, which
/// goes to the control plane alone (dec-648cce option (a); gap-ea9ed8).
/// `shared` itself is never mutated, so a caller that keeps using it for
/// mirage or a worker's environment never forwards the key to them.
/// `serve_api_key` is skipped when blank: an unset key forwards nothing.
fn railway_control_plane_env(
    shared: &std::collections::HashMap<String, String>,
    serve_api_key: &str,
) -> std::collections::HashMap<String, String> {
    let mut env = shared.clone();
    if !serve_api_key.trim().is_empty() {
        env.insert(
            "ROKO__SERVE__AUTH__API_KEY".to_string(),
            serve_api_key.to_string(),
        );
    }
    env
}

/// Returns `true` when `bind` is a loopback address or hostname.
///
/// Accepts numeric IP addresses (`127.x.x.x`, `::1`) and the `localhost`
/// hostname.  Conservative: unknown / parse-error → non-loopback.  A
/// non-loopback bind must never receive an ephemeral launch token.
#[cfg(test)]
mod tests {
    use super::{
        DEPLOYMENT_WEBHOOK_EVENTS, FlyTomlConfig, PostureCheck, cmd_deploy_fly, fly_deploy_args,
        fly_plan_from_config, missing_webhook_events, posture_checks, railway_control_plane_env,
        railway_worker_env, write_fly_toml,
    };
    use octocrab::models::webhook_events::WebhookEventType;
    use roko_core::config::schema::RokoConfig;
    use std::collections::HashMap;

    /// bug-f7d278: a deployment's webhook sends `check_suite`, the event the
    /// webhook route graduates CI results from, and not `check_run`, which
    /// the route answers with 400.
    #[test]
    fn the_deployment_webhook_sends_check_suite_not_check_run() {
        assert!(
            DEPLOYMENT_WEBHOOK_EVENTS.contains(&WebhookEventType::CheckSuite),
            "{DEPLOYMENT_WEBHOOK_EVENTS:?}"
        );
        assert!(
            !DEPLOYMENT_WEBHOOK_EVENTS.contains(&WebhookEventType::CheckRun),
            "{DEPLOYMENT_WEBHOOK_EVENTS:?}"
        );
    }

    /// bug-f7d278: a hook registered before is left as it is; the deploy
    /// says which of the events roko reads it does not send.
    #[test]
    fn an_existing_hook_s_missing_events_are_named() {
        let mut old = DEPLOYMENT_WEBHOOK_EVENTS.to_vec();
        old.retain(|event| *event != WebhookEventType::CheckSuite);
        old.push(WebhookEventType::CheckRun);
        assert_eq!(
            missing_webhook_events(&old),
            vec![WebhookEventType::CheckSuite]
        );
        assert!(missing_webhook_events(&DEPLOYMENT_WEBHOOK_EVENTS).is_empty());
        assert!(missing_webhook_events(&[WebhookEventType::Unknown("*".to_string())]).is_empty());
    }

    /// 9307: the entrypoint keeps state in `ROKO_STATE_ROOT`, whose default
    /// `/workspace/.roko` is on the Machine's ephemeral disk, so a Fly config
    /// must point it at the mounted volume.
    #[test]
    fn fly_toml_points_state_root_at_the_volume() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = FlyTomlConfig {
            app: "roko-test",
            region: "iad",
            dockerfile: "Dockerfile",
            health_path: "/health",
            volume_source: "roko_data",
            volume_destination: "/mnt/roko-state",
            build_target: None,
        };
        let path = write_fly_toml(dir.path(), &config, false).expect("write fly.toml");
        let text = std::fs::read_to_string(&path).expect("read fly.toml");
        let generated: toml::Value = toml::from_str(&text).expect("parse fly.toml");
        assert_eq!(
            state_root_and_mount(&generated),
            ("/mnt/roko-state", "/mnt/roko-state")
        );

        // The checked-in config must agree as well.
        let root = include_str!("../../../../fly.toml");
        let root: toml::Value = toml::from_str(root).expect("parse the root fly.toml");
        let (state_root, destination) = state_root_and_mount(&root);
        assert_eq!(state_root, destination, "root fly.toml");
    }

    /// 9336: `--fly-config` reads the app, region and build target from an existing Fly config, a
    /// flag overrides only its own value, and a dry run writes no fly.toml.
    #[tokio::test]
    async fn deploy_fly_dry_run_reads_app_and_region_from_config() {
        use clap::Parser as _;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("fly.showcase.toml");
        let showcase = include_str!("../../../../fly.showcase.toml");
        std::fs::write(&path, showcase).expect("write the Fly config");

        let plan = fly_plan_from_config(&path, None, None, None).expect("plan");
        assert_eq!(plan.app, "roko-showcase");
        assert_eq!(plan.region, "iad");
        assert_eq!(plan.build_target.as_deref(), Some("showcase-replay"));
        let vm = plan.vm.as_deref().unwrap_or_default();
        assert!(vm.contains("shared-cpu-1x"), "{vm}");
        let restart = plan.restart.as_deref().unwrap_or_default();
        assert!(restart.contains("on-failure"), "{restart}");
        let args = fly_deploy_args(&plan);
        let value_of = |flag: &str| {
            let at = args.iter().position(|arg| arg == flag)?;
            args.get(at + 1).map(String::as_str)
        };
        assert_eq!(value_of("--app"), Some("roko-showcase"));
        assert_eq!(value_of("--primary-region"), Some("iad"));
        assert_eq!(value_of("--build-target"), Some("showcase-replay"));

        let staging = fly_plan_from_config(&path, Some("roko-staging"), None, None).expect("plan");
        assert_eq!(staging.app, "roko-staging");
        assert_eq!(staging.region, "iad");

        let workdir = dir.path().to_str().expect("a UTF-8 path");
        let cli = crate::Cli::try_parse_from(["roko", "--workdir", workdir]).expect("parse");
        let code = cmd_deploy_fly(
            &cli,
            true,
            true,
            None,
            None,
            Some(path),
            None,
            "Dockerfile",
            "/health",
            "roko_data",
            "/data/.roko",
            false,
        )
        .await
        .expect("dry run");
        assert_eq!(code, crate::EXIT_SUCCESS);
        assert!(!dir.path().join("fly.toml").exists());
    }

    /// The posture line whose label starts with `prefix`.
    fn check<'a>(checks: &'a [PostureCheck], prefix: &str) -> &'a PostureCheck {
        checks
            .iter()
            .find(|check| check.label.starts_with(prefix))
            .expect(prefix)
    }

    #[test]
    fn posture_terminal_check_reads_the_config() {
        let mut config = RokoConfig::default();
        assert!(check(&posture_checks(&config), "terminal").ok);
        config.serve.terminal_enabled = true;
        let checks = posture_checks(&config);
        let terminal = check(&checks, "terminal");
        assert!(!terminal.ok);
        assert!(!terminal.blocks, "outside showcase mode it is advice");
    }

    #[test]
    fn posture_g0_privy_needs_an_allow_list() {
        let mut config = RokoConfig::default();
        assert!(check(&posture_checks(&config), "G0").ok);
        config.serve.auth.privy_app_id = Some("privy-app".to_string());
        assert!(!check(&posture_checks(&config), "G0").ok);
        let sentinel = "roko-showcase-privy-disabled-2e0c24bbd6947906d0c5ae1ec054763a";
        config.serve.auth.privy_workspace_id = Some(sentinel.to_string());
        assert!(check(&posture_checks(&config), "G0").ok);
    }

    #[test]
    fn posture_g0_accepts_a_user_id_allow_list_too() {
        // gap-47e0de: privy_allowed_users is a third, independent way to
        // limit Privy, alongside roles and workspace.
        let mut config = RokoConfig::default();
        config.serve.auth.privy_app_id = Some("privy-app".to_string());
        assert!(!check(&posture_checks(&config), "G0").ok);
        config.serve.auth.privy_allowed_users = vec!["did:privy:operator".to_string()];
        assert!(check(&posture_checks(&config), "G0").ok);
    }

    #[test]
    fn posture_g1_public_routes_on_a_public_bind() {
        let mut config = RokoConfig::default();
        config.server.bind = "127.0.0.1".to_string();
        assert!(check(&posture_checks(&config), "G1").ok);
        config.server.bind = "0.0.0.0".to_string();
        assert!(!check(&posture_checks(&config), "G1").ok);
        config.serve.public_routes = vec!["health".to_string(), "ready".to_string()];
        assert!(check(&posture_checks(&config), "G1").ok);
    }

    /// The showcase image's own config passes every posture check, so checking it (`roko --config
    /// docker/showcase.roko.toml deploy fly --fly-config fly.showcase.toml`) blocks nothing.
    #[test]
    fn posture_passes_for_the_showcase_image_config() {
        let text = include_str!("../../../../docker/showcase.roko.toml");
        let config: RokoConfig = toml::from_str(text).expect("parse the showcase config");
        let checks = posture_checks(&config);
        let failed: Vec<&PostureCheck> = checks.iter().filter(|check| !check.ok).collect();
        assert!(failed.is_empty(), "{failed:?}");
        assert!(check(&checks, "G2").blocks);
    }

    #[test]
    fn posture_g2_showcase_mode_needs_session_auth() {
        let mut config = RokoConfig::default();
        let checks = posture_checks(&config);
        assert!(checks.iter().all(|check| !check.label.starts_with("G2")));
        config.showcase.enabled = true;
        let checks = posture_checks(&config);
        assert!(!check(&checks, "G2").ok, "no public origin yet");
        assert!(checks.iter().all(|check| check.blocks));
        config.showcase.public_origin = Some("https://roko-showcase.fly.dev".to_string());
        assert!(check(&posture_checks(&config), "G2").ok);
    }

    /// `env.ROKO_STATE_ROOT` and the mount destination of a parsed `fly.toml`,
    /// whose mount may be a `[mounts]` table or a `[[mounts]]` array.
    fn state_root_and_mount(fly: &toml::Value) -> (&str, &str) {
        let state_root = fly
            .get("env")
            .and_then(|env| env.get("ROKO_STATE_ROOT"))
            .and_then(toml::Value::as_str)
            .expect("[env] sets ROKO_STATE_ROOT");
        let mounts = fly.get("mounts").expect("a [mounts] table");
        let mount = mounts
            .as_array()
            .and_then(|array| array.first())
            .unwrap_or(mounts);
        let destination = mount
            .get("destination")
            .and_then(toml::Value::as_str)
            .expect("the mount has a destination");
        (state_root, destination)
    }

    #[test]
    fn railway_worker_env_reuses_control_plane_callback_token_and_sets_callback_id() {
        let token = "shared-control-plane-token";
        let base = HashMap::from([
            ("ROKO_WORKER_CALLBACK_TOKEN".to_string(), token.to_string()),
            ("OPENAI_API_KEY".to_string(), "provider-key".to_string()),
        ]);

        let env = railway_worker_env(
            &base,
            "encoded-template".to_string(),
            "https://control.example",
            "callback-worker-1".to_string(),
            "rkwt_worker-1".to_string(),
        );

        assert_eq!(
            env.get("ROKO_WORKER_CALLBACK_TOKEN").map(String::as_str),
            Some(token),
            "worker must reuse the token configured on the control plane"
        );
        assert_eq!(
            env.get("ROKO_WORKER_TOKEN").map(String::as_str),
            Some("rkwt_worker-1"),
            "SR2-01: the worker gets its own task token"
        );
        assert_eq!(
            env.get("ROKO_DEPLOYMENT_ID").map(String::as_str),
            Some("callback-worker-1")
        );
        assert_eq!(
            env.get("ROKO_CONTROL_PLANE_URL").map(String::as_str),
            Some("https://control.example")
        );
        assert_eq!(
            env.get("ROKO_TEMPLATE_JSON").map(String::as_str),
            Some("encoded-template")
        );
        assert_eq!(
            env.get("OPENAI_API_KEY").map(String::as_str),
            Some("provider-key"),
            "existing provider environment must remain intact"
        );
    }

    /// gap-ea9ed8 / dec-648cce option (a): the serve API key that admits a
    /// caller to `/api/*` goes to the control plane alone. Mirage and every
    /// worker are built from the same shared map `collect_railway_env_vars`
    /// returns, so that map, and anything derived from it, must never carry
    /// the key. The fake values below are never real credentials.
    #[test]
    fn railway_env_forwards_the_serve_key_to_the_control_plane_only() {
        let shared = HashMap::from([
            (
                "ROKO_WORKER_CALLBACK_TOKEN".to_string(),
                "fake-callback-token".to_string(),
            ),
            (
                "ROKO_SERVER_AUTH_TOKEN".to_string(),
                "fake-ingest-token".to_string(),
            ),
        ]);

        let control_plane = railway_control_plane_env(&shared, "fake-serve-admin-key");
        assert_eq!(
            control_plane
                .get("ROKO__SERVE__AUTH__API_KEY")
                .map(String::as_str),
            Some("fake-serve-admin-key"),
            "the control plane must get the serve key"
        );
        assert_eq!(
            control_plane
                .get("ROKO_WORKER_CALLBACK_TOKEN")
                .map(String::as_str),
            Some("fake-callback-token"),
            "the control plane keeps the shared variables too"
        );

        // `shared` is what `cmd_deploy_railway` builds mirage's and every
        // worker's environment from (directly for mirage, via
        // `railway_worker_env` for a worker); it must never gain the key.
        assert!(!shared.contains_key("ROKO__SERVE__AUTH__API_KEY"));
        let mirage_env = shared.clone();
        assert!(!mirage_env.contains_key("ROKO__SERVE__AUTH__API_KEY"));
        let worker_env = railway_worker_env(
            &shared,
            "encoded-template".to_string(),
            "https://control.example",
            "callback-worker-1".to_string(),
            "rkwt_worker-1".to_string(),
        );
        assert!(
            !worker_env.contains_key("ROKO__SERVE__AUTH__API_KEY"),
            "a worker must never receive the control plane's admin key"
        );
        // SR2-01: a worker's task token is that worker's alone; neither the
        // shared map nor the control plane's environment holds one.
        assert!(!shared.contains_key("ROKO_WORKER_TOKEN"));
        assert!(!control_plane.contains_key("ROKO_WORKER_TOKEN"));
        assert_eq!(
            worker_env
                .get("ROKO_WORKER_CALLBACK_TOKEN")
                .map(String::as_str),
            Some("fake-callback-token"),
            "workers keep their own narrower credentials"
        );

        // An unset (blank) key forwards nothing: no empty variable either.
        let no_key = railway_control_plane_env(&shared, "");
        assert!(!no_key.contains_key("ROKO__SERVE__AUTH__API_KEY"));
    }
}

pub(crate) fn run_command_status(workdir: &Path, program: &str, args: &[&str]) -> Result<()> {
    let status = std::process::Command::new(program)
        .args(args)
        .current_dir(workdir)
        .status()
        .with_context(|| format!("run {program} {}", args.join(" ")))?;

    if !status.success() {
        bail!("{program} {} failed with status {status}", args.join(" "));
    }

    Ok(())
}

pub(crate) fn run_command_output(workdir: &Path, program: &str, args: &[&str]) -> Result<String> {
    let output = std::process::Command::new(program)
        .args(args)
        .current_dir(workdir)
        .output()
        .with_context(|| format!("run {program} {}", args.join(" ")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("{program} {} failed: {}", args.join(" "), stderr.trim());
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}
