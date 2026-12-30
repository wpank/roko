# 32-deployment/06 -- Daemon Mode: systemd (Linux)

> systemd user unit file, restart policies, journal integration,
> security hardening, lingering, and differences from macOS.

**Parent:** [32-DEPLOYMENT](../../32-DEPLOYMENT.md)

**Source:** `crates/roko-cli/src/daemon.rs`, `crates/roko-cli/src/daemon/systemd.rs`

---

## 1. Overview

The Linux daemon mode mirrors the macOS launchd path with identical
functionality: repository watching, automatic plan execution, IPC over
Unix socket, and event streaming. The difference is the service manager
-- systemd instead of launchd.

The `roko daemon` subcommand detects the platform at runtime:

```rust
pub fn daemon_install(workdir: &Path, port: u16) -> Result<()> {
    let project = workdir.canonicalize()?;
    #[cfg(target_os = "macos")]
    return daemon_install_launchd(&project, port);
    #[cfg(target_os = "linux")]
    return systemd::install_systemd(&project, port);
    // other hosts: an error
}
```

---

## 2. systemd Unit File

The daemon serves one workspace, so the unit is per project (bug-6d651d):
`~/.config/systemd/user/roko-serve-<id>.service`, where `<id>` is the first
12 hex digits of the sha256 of the project's path
(`daemon::project_service_id`). It uses the user-level systemd instance (no
root required).

```ini
[Unit]
Description=roko daemon for /home/USER/work/my-project
Documentation=https://github.com/nunchi/roko
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart=/home/USER/.cargo/bin/roko --workdir /home/USER/work/my-project daemon start --foreground --port 6677
WorkingDirectory=/home/USER/work/my-project

Restart=on-failure
RestartSec=10
RestartMaxDelaySec=300
RestartSteps=5

Environment=RUST_LOG=info
Environment=HOME=/home/USER
EnvironmentFile=-/home/USER/.roko/daemon.env

LimitNOFILE=4096

NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=read-only
ReadWritePaths=/home/USER/work/my-project /home/USER/.roko /home/USER/.local/state/roko
PrivateTmp=true

[Install]
WantedBy=default.target
```

A project path with a space is quoted on `ExecStart` and `ReadWritePaths`.

---

## 3. Key Configuration Choices

| Directive | Value | Why |
|-----------|-------|-----|
| `Type=simple` | Main process is the daemon | Fast startup (<1s) |
| `Restart=on-failure` | Restart on non-zero exit only | Matches launchd KeepAlive |
| `RestartSec=10` | Initial backoff delay | Prevents restart storms |
| `RestartMaxDelaySec=300` | 5-minute cap on backoff | Bounded recovery time |
| `RestartSteps=5` | 5 steps from 10s to 300s | Exponential backoff |
| `EnvironmentFile=-` | `-` prefix = ignore if missing | Optional daemon.env |
| (no `WatchdogSec`) | The daemon sends no `sd_notify` pings | A watchdog nobody feeds kills the service every interval |

### Security Hardening

- `NoNewPrivileges=true` -- prevents privilege escalation
- `ProtectSystem=strict` -- mounts entire filesystem read-only except
  explicitly allowed paths
- `ProtectHome=read-only` -- read-only home directory
- `ReadWritePaths=...` -- write access only to the project and Roko's state directories
- `PrivateTmp=true` -- private /tmp namespace

### Unit File Generation

```rust
fn generate_systemd_unit(config: &DaemonConfig) -> String {
    let binary_path = std::env::current_exe()
        .unwrap_or_else(|_| PathBuf::from("roko"));
    let home = std::env::var("HOME")
        .unwrap_or_else(|_| String::from("/tmp"));
    format!(r#"[Unit]
Description=Roko cognitive agent daemon
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart={binary} daemon run --socket %t/roko-daemon.sock
Restart=on-failure
RestartSec=10
...
"#, binary = binary_path.display())
}
```

---

## 4. Environment and Secrets

The `EnvironmentFile` directive loads secrets from
`~/.config/roko/daemon.env`:

```bash
# ~/.config/roko/daemon.env
ANTHROPIC_API_KEY=sk-ant-...
OPENAI_API_KEY=sk-...
```

This file can contain API keys and other variables that should not be in
the unit file. The `-` prefix means systemd continues silently if the
file does not exist.

---

## 5. Lifecycle Commands

### Install and Enable

```bash
$ cd ~/work/my-project
$ roko daemon install            # or: roko daemon install --port 6680
```

Writes the project's unit, then runs `systemctl --user daemon-reload`,
`enable` and `restart` on it, so installing again picks up the new unit.

### Uninstall

Stops the project's service, disables it, removes its unit file, and runs
`daemon-reload`. Other projects' units stay.

### Status

```bash
$ roko daemon status

Roko Daemon Status
  State:          active (running) since Mon 2026-04-10 09:15:00
  PID:            12345
  Memory:         45.2M
  CPU:            0.3%
  Socket:         /run/user/1000/roko-daemon.sock
  Config:         ~/.config/roko/config.toml

Subscriptions:
  ~/dev/project-a    cron: */30 * * * *    last: 2h ago (success)
  ~/dev/project-b    watch: plans/         last: 15m ago (running)
```

---

## 6. Log Management via journald

systemd's journald captures all stdout/stderr. No separate log files
needed -- the journal handles rotation, compression, and retention.

```bash
roko daemon logs                       # journalctl --user-unit 'roko-serve-*' -f
roko daemon logs --lines 100           # -n 100
roko daemon logs --boot                # -b (since last boot)
journalctl --user-unit 'roko-serve-*' -o json    # Machine-parseable output
journalctl --user-unit 'roko-serve-*' --since "2026-04-10" --until "2026-04-11"
```

### Structured Logging

The daemon uses `tracing` with `tracing-journald` for structured entries:

```rust
info!(repo = %repo_path.display(), plan = %plan_name, "Plan execution started");
warn!(subscription = %sub_id, error = %err, "Subscription check failed");
```

Structured fields are queryable via journalctl:

```bash
journalctl --user-unit 'roko-serve-*' REPO=/home/user/dev/project-a
```

---

## 7. Watchdog Integration

The unit sets no `WatchdogSec` (bug-6d651d). A watchdog needs the daemon to
send `WATCHDOG=1` over `$NOTIFY_SOCKET` within each interval, and roko sends
no `sd_notify` messages, so systemd would kill and restart a healthy daemon
every interval. `Restart=on-failure` brings back a daemon that exits with an
error; a hung one is found by `roko daemon status`, whose `/health` probe
fails.

---

## 8. Lingering: Daemon Without Login

By default, systemd user services only run while the user has an active
login session. For headless servers or CI machines:

```bash
loginctl enable-linger $USER
```

With lingering enabled, the user's systemd instance starts at boot and
persists after logout. The install command checks and prints a note if
lingering is not enabled:

```
Note: systemd user services only run while you're logged in.
For persistent daemon operation on a server, run:
  sudo loginctl enable-linger $USER
```

---

## 9. Socket Path Differences

| Platform | Socket Path | Why |
|----------|-------------|-----|
| macOS | `/tmp/roko-daemon.sock` | No per-user runtime dir |
| Linux | `/run/user/$UID/roko-daemon.sock` | XDG_RUNTIME_DIR, tmpfs |

The CLI auto-detects:

```rust
fn default_socket_path() -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        return PathBuf::from(dir).join("roko-daemon.sock");
    }
    PathBuf::from("/tmp/roko-daemon.sock")
}
```

The `%t` specifier in the unit file expands to `$XDG_RUNTIME_DIR`,
typically `/run/user/1000` for UID 1000. This directory is per-user,
tmpfs-backed, and cleaned up on logout.

---

## 10. Comparison: launchd vs systemd

| Feature | launchd (macOS) | systemd (Linux) |
|---------|-----------------|-----------------|
| Unit location | `~/Library/LaunchAgents/` | `~/.config/systemd/user/` |
| Start on login | `RunAtLoad = true` | `WantedBy=default.target` + enable |
| Restart | `KeepAlive = true` (whenever it stops) | `Restart=on-failure` |
| Restart backoff | Flat `ThrottleInterval` | Exponential `RestartSec` |
| Logs | Custom log files | journald (built-in rotation) |
| Socket path | `/tmp/roko-daemon.sock` | `/run/user/$UID/roko-daemon.sock` |
| Security | Sandbox profiles (limited) | Namespaces, capabilities |
| One per project | `dev.nunchi.roko.serve.<id>` | `roko-serve-<id>.service` |
| Watchdog | None | None (no `sd_notify` pings) |
| Without login | Always for user agents | Requires `enable-linger` |

The daemon provides identical functionality on both platforms. The
`roko daemon` CLI abstracts the differences.

---

## 11. Implementation Status

> **Implementation status:** The systemd integration is at Tier 3H
> priority, same as launchd. Unit file generation is designed but not
> implemented. The IPC protocol, subscription system, and event streaming
> are shared between both platforms. Implementation depends on the daemon
> event loop being wired. The `sd-notify` crate is not yet a workspace
> dependency; the `tracing-journald` subscriber is designed but not
> integrated.
