# 32-deployment/05 -- Daemon Mode: launchd (macOS)

> launchd plist generation, lifecycle commands, IPC over Unix socket,
> log management, startup sequence, and graceful shutdown on macOS.

**Parent:** [32-DEPLOYMENT](../../32-DEPLOYMENT.md)

**Source:** `crates/roko-cli/src/daemon.rs`, `crates/roko-cli/src/daemon/launchd.rs`

---

## 1. Overview

Daemon mode transforms Roko from a CLI tool into a persistent background
service that:

- Watches repositories for changes (filesystem events, webhooks, cron)
- Triggers plan execution automatically when plans change or on schedule
- Maintains state across reboots (launchd restarts it automatically)
- Accepts commands via a Unix domain socket IPC interface
- Streams events to connected clients (TUI, web dashboard, CI hooks)

On macOS, this uses launchd, the native service manager. The
`roko daemon` subcommand handles all lifecycle operations.

---

## 2. The `roko daemon` Subcommand

```
roko daemon [COMMAND]

Commands:
  install      Install this project's login item and load it (starts on login)
  uninstall    Unload and remove this project's login item
  start        Start the daemon (if installed but not running)
  stop         Stop the daemon
  restart      Stop and start the daemon
  status       Show daemon status (PID, uptime, subscriptions)
  logs         Tail daemon logs (stdout + stderr)
  send <cmd>   Send command to the running daemon via IPC
```

---

## 3. launchd Plist

The daemon serves one workspace, the one it runs in, so `roko daemon
install` writes a login item per project (bug-6d651d):
`~/Library/LaunchAgents/dev.nunchi.roko.serve.<id>.plist`, where `<id>` is
the first 12 hex digits of the sha256 of the project's path
(`daemon::project_service_id`). It uses the user-level LaunchAgents
directory (no root required). Two projects get two items.

Key configuration choices:

| Setting | Value | Why |
|---------|-------|-----|
| `Label` | `dev.nunchi.roko.serve.<id>` | One login item per project |
| `ProgramArguments` | `roko --workdir <project> daemon start --foreground --port <port>` | The project's daemon, on its port |
| `WorkingDirectory` | the project | The workspace it serves |
| `RunAtLoad` | `true` | Start on login |
| `KeepAlive` | `true` | Start again whenever it stops |
| `StandardOutPath`, `StandardErrorPath` | the project's `.roko/logs/daemon.log`, `daemon.err` | Logs beside the workspace |
| `EnvironmentVariables` | `RUST_LOG`, `PATH` | launchd's minimal environment |

### Dynamic Generation

`crates/roko-cli/src/daemon/launchd.rs::generate_plist(project, port)`
writes the plist with this binary's path, the project's path, the port
(`--port`, default the project's `[server] port`) and the installing
shell's `PATH` after `~/.cargo/bin`.

### Plist Structure

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>dev.nunchi.roko.serve.3f2a9c1e07b4</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Users/USERNAME/.cargo/bin/roko</string>
    <string>--workdir</string>
    <string>/Users/USERNAME/work/my-project</string>
    <string>daemon</string>
    <string>start</string>
    <string>--foreground</string>
    <string>--port</string>
    <string>6677</string>
  </array>
  <key>KeepAlive</key>
  <true/>
  <key>RunAtLoad</key>
  <true/>
  <key>WorkingDirectory</key>
  <string>/Users/USERNAME/work/my-project</string>
  <key>StandardOutPath</key>
  <string>/Users/USERNAME/work/my-project/.roko/logs/daemon.log</string>
  <key>StandardErrorPath</key>
  <string>/Users/USERNAME/work/my-project/.roko/logs/daemon.err</string>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>/Users/USERNAME/.cargo/bin:/usr/bin:/bin</string>
    <key>RUST_LOG</key>
    <string>info</string>
  </dict>
</dict>
</plist>
```

---

## 4. Lifecycle Commands

### Install

```bash
$ cd ~/work/my-project
$ roko daemon install            # or: roko daemon install --port 6680
```

Writes the project's plist and loads it with `launchctl bootstrap
gui/<uid> <plist>`, after `launchctl bootout gui/<uid>/<label>`, so
installing again replaces the project's item. It refuses a port another
project's roko login item uses: two daemons on one port would fail to bind,
and launchd would start the loser again and again.

### Uninstall

`launchctl bootout gui/<uid>/<label>` stops the project's item and removes
it from startup, then the plist file is deleted. Other projects' items stay.

### Status

```bash
$ roko daemon status

Roko Daemon Status
  State:          running
  PID:            12345
  Uptime:         3d 14h 22m
  Socket:         /tmp/roko-daemon.sock
  Config:         ~/.config/roko/config.toml
  Log (stdout):   ~/.local/state/roko/daemon.stdout.log
  Log (stderr):   ~/.local/state/roko/daemon.stderr.log

Subscriptions:
  ~/dev/project-a    cron: */30 * * * *    last: 2h ago (success)
  ~/dev/project-b    watch: plans/         last: 15m ago (running)
  ~/dev/project-c    webhook: POST /hook   last: never
```

---

## 5. IPC: Unix Domain Socket

The daemon exposes a Unix socket at `/tmp/roko-daemon.sock` for
command-and-control from the CLI, TUI, or other local processes. The
protocol is newline-delimited JSON.

### Commands

| Command | What it does |
|---------|-------------|
| `Status` | Get daemon status |
| `RunPlan { repo_path, plan_dir }` | Trigger a plan run |
| `Subscribe { repo_path, schedule }` | Add a subscription |
| `Unsubscribe { repo_path }` | Remove a subscription |
| `ListSubscriptions` | List all subscriptions |
| `StreamEvents { filter }` | Stream events until disconnect |
| `Shutdown` | Graceful shutdown |

### CLI Client

```bash
roko daemon send status
roko daemon send run-plan --repo ~/dev/my-project
roko daemon send subscribe --repo ~/dev/project --cron "*/30 * * * *"
```

---

## 6. Log Management

Daemon logs go to XDG state directory:

- stdout: `~/.local/state/roko/daemon.stdout.log`
- stderr: `~/.local/state/roko/daemon.stderr.log`

```bash
roko daemon logs                # Tail stdout
roko daemon logs --stderr       # Tail stderr
roko daemon logs --lines 100    # Last 100 lines
```

### Log Rotation

launchd does not provide built-in rotation. The daemon implements its own:

- Maximum log file size: 10MB
- Rename to `.log.1`, `.log.2`, `.log.3` on rotation
- Keep at most 3 rotated files (~40MB total)

On macOS 13+, `os_log` integration with Console.app and the unified
logging system is an alternative.

---

## 7. Startup Sequence

When the daemon starts, it follows 13 initialization steps:

1. Parse CLI args and resolve config paths
2. Load global config (`~/.config/roko/config.toml`)
3. Initialize logging (file + optional stderr)
4. Create or connect to Unix domain socket
5. Load subscription list from config
6. For each subscription:
   a. Validate repo path exists
   b. Load repo-local config (`.roko/config.toml`)
   c. Initialize file watcher (if watch mode)
   d. Initialize cron scheduler (if cron mode)
   e. Initialize webhook listener (if webhook mode)
7. Start IPC server (accept commands on socket)
8. Start event bus (internal pub/sub for daemon events)
9. Start health check loop (periodic self-assessment)
10. Start adaptive clock (Gamma/Theta/Delta frequencies)
11. Log startup complete with PID and socket path
12. Enter main event loop (process subscriptions, IPC commands, events)
13. On SIGTERM/SIGINT: graceful shutdown

---

## 8. Graceful Shutdown

On SIGTERM (from `launchctl bootout` or `roko daemon stop`):

1. **Stop accepting**: Mark all subscriptions as paused
2. **Drain**: Wait up to 30 seconds for in-progress plan runs
3. **Save state**: Write subscription states and pending events to disk
4. **Close IPC**: Clean up the socket file
5. **Exit cleanly**: Exit code 0

`KeepAlive = true` starts the item again after any exit, so `roko daemon
uninstall` (`launchctl bootout`) is how to keep it stopped. Force-kills
happen if tasks do not complete within the 30-second drain period.

---

## 9. Environment Variables

launchd runs daemons in a minimal environment -- no `~/.zshrc` or
`~/.bashrc` sourcing. The plist keeps two variables of the installing
shell:

- `RUST_LOG` -- always included (default: `info`)
- `PATH` -- always included, after `~/.cargo/bin`

It holds no API keys: the daemon reads them as any roko process does
(`~/.roko/.env`, the project's config). See `secret-management.md`.

---

## 10. Implementation Status

> **Implementation status:** The `roko daemon` subcommand structure is
> defined in the CLI. Plist generation is implemented but not tested
> end-to-end. File watching uses the `notify` crate (workspace dependency)
> but is not connected to the daemon event loop. Cron scheduling uses the
> `cron` crate but is not integrated. The IPC protocol and subscription
> system are designed but not wired. Daemon mode depends on the
> subscription configuration system being completed. Daemon mode is at
> Tier 3H priority.
