+++
id = "find-018585"
kind = "finding"
title = "roko daemon is a second, hand-assembled roko serve with its own lifecycle files: three serve launchers, and the dream loop the gap-4d1bff hold keeps out of serve decides the design"
status = "done"
triage = "verified"
severity = "p2"
size = "L"
subsystem = ["roko-cli/daemon"]
created = 2026-12-11
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "2f549b6b1"
source = "tmp/refactor-2026-12-09/audit/cli-misc.md#MISC-09"
anchors = ["crates/roko-cli/src/daemon.rs::daemon_start", "crates/roko-cli/src/daemon.rs::run_daemon_http_server", "crates/roko-cli/src/unified.rs::spawn_background_serve", "crates/roko-cli/src/serve_lifecycle.rs"]
links = { depends_on = [], blocks = [], related = ["bug-6d651d", "bug-96b6d9", "gap-4d1bff", "spec-13c7ba"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'new_with_daimon_strategy_and_state_hub' crates/roko-cli/src && cargo test -p roko-cli --lib daemon"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T20:22:59Z"
commit = "2f549b6b1"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "L"
claimed_at = "2026-12-16T18:24:09Z"
forced = false
evidence = "2f549b6b1 (option B, gap-4d1bff's hold kept): serve_runtime::build_server is the one way roko serve and roko daemon start build the server; the daemon adds only its scheduler, watchers, dream loop, IPC, SIGHUP reload and daemon.json; run_daemon_http_server and the hand-built AppState (new_with_daimon_strategy_and_state_hub) are gone from roko-cli; one load_repo_registry with a visible warning; Config::dream_loop_config and From<&ExecAgentConfig> for DreamAgentConfig. Verify passes (daemon lib tests). Smoke (scratch HOME, free port): serve.json with the daemon's pid/port, roko serve status --json running, roko daemon status healthy, SIGTERM exit 0 with serve.json removed."
+++

## Problem

roko has three launchers for one HTTP control plane:

- `roko serve` (`commands/util.rs::cmd_serve`, about :538-556) builds through `roko_serve::ServerBuilder`;
- the no-args background serve of `roko` (`unified.rs::spawn_background_serve`, about :205-251) builds through
  `ServerBuilder` too, but with `RepoRegistry::default()` (configured `[[repos]]` ignored);
- `roko daemon start --foreground` (`daemon.rs::daemon_start`) assembles the server by hand:
  `AppState::new_with_daimon_strategy_and_state_hub(..)` with a `"manual"` deploy backend, its own axum server
  (`run_daemon_http_server`), its own `.roko/daemon.json` and `daemon.pid`, a Unix-socket IPC server (`DaemonCmd`,
  a second type of that name beside the clap `commands/server.rs::DaemonCmd`), SIGHUP reload, and launchd/systemd
  installs. `roko --headless` is `daemon_start(.., false, DEFAULT_SERVE_PORT)`.

The daemon writes `daemon.json`, not `serve.json`, so `roko serve status`, `roko plan run` and the Hermes plugin do
not see it (bug-6d651d), and features land in one launcher and not the others. The launchers also load the repo
registry two ways, neither strict: `.unwrap_or_default()` in daemon.rs and commands/util.rs (one bad `[[repos]]`
entry silently empties the registry) and `RepoRegistry::default()` in unified.rs. `DreamAgentConfig` is mapped field
by field from `[agent]` in daemon.rs, commands/knowledge.rs, roko-serve's routes/dream.rs and roko-acp's
bridge_events/cost.rs.

## Why it matters

A reader cannot tell which "background roko" is meant; each launcher has its own bind check, PID file and health
probe, and fixes drift between them (bug-96b6d9 was the daemon's copy of the bind check running late).

## Where

- `crates/roko-cli/src/daemon.rs`: `daemon_start`, `run_daemon_http_server`, `start_ipc_server`,
  `dispatch_daemon_cmd`, `daemon_install*`, the `daemon.json` helpers.
- `crates/roko-cli/src/serve_lifecycle.rs`: `roko serve --detach|status|stop|restart|link`, the external contract the
  Hermes plugin uses (its output must not change).
- `crates/roko-cli/src/unified.rs::spawn_background_serve`, `crates/roko-cli/src/commands/util.rs::cmd_serve`.

## Current state

bug-96b6d9's part is done on branch work/refactor-misc: `daemon_start` refuses an unsafe bind before anything
starts, in both forms, and exits non-zero when its HTTP server fails later. The rest is open.

The design is blocked on a decision: the daemon is the only launcher that runs the resident dream loop
(`roko_serve::dreams::start_dream_loop`, daemon.rs) and the feedback loop, and gap-4d1bff ("roko serve never starts
its resident dream scheduler") is held by Will (dec-e70592). Making the daemon an alias of `roko serve` either moves
the dream loop into serve, which is what the hold holds, or drops it.

## Plan

Options, for Will:

- **A (lift the hold on gap-4d1bff):** add ServerBuilder options for the dream loop, the feedback loop and SIGHUP
  reload; make `roko daemon start/stop/status/restart` aliases of `roko serve --detach/stop/status/restart`,
  `daemon logs` read the serve log, `--headless` run `roko serve` in the foreground; delete the daemon's own HTTP
  server, AppState assembly, `daemon.json`/`daemon.pid` and IPC server. The one other client of a daemon socket is
  secrets.rs's `send_reload_signal_to_daemon`, which connects to `~/.roko/daemon.sock`, the socket only a daemon
  running in `$HOME` binds (as `roko daemon install` sets one up; a project's daemon binds
  `<project>/.roko/daemon.sock`): give it serve's reload path or delete it with the socket.
  About -1,200/+250 lines.
- **B (keep the hold):** keep the daemon's dream and feedback loops, but build its server through `ServerBuilder` and
  publish `serve.json` the way `roko serve` does, so status, plan runs and the plugin see one serve; delete
  `run_daemon_http_server` and the hand-built AppState. Smaller, and the daemon stays a second command.

Either way: one `serve_runtime::build_server_config(workdir, config, opts)` that loads the repo registry once, with
`?` and a visible warning; `impl From<&AgentConfig> for DreamAgentConfig` used in the four places.

## Done when

`roko daemon start`, `roko daemon status` and `roko serve status` agree on one serve (serve smoke harness);
`rg -n 'new_with_daimon_strategy_and_state_hub' crates/roko-cli` is empty.

## Notes

`roko serve --detach|status|stop|restart|link` output is an external contract (Hermes plugin). bug-6d651d (per-project
install) overlaps and could close with option A.
