+++
id = "bug-6d651d"
kind = "bug"
title = "roko daemon install is not per project (runs in $HOME on 6677), writes no serve.json, 401s its own health probe, sets a systemd watchdog nothing feeds, and duplicates the plugin's --launchd login item"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-cli/daemon"]
created = 2026-10-19
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "fd79f3a99"
source = "roko-autostart round research, 2026-10-19 (roko 3b34aed92)"
anchors = ["crates/roko-cli/src/daemon.rs::daemon_install", "crates/roko-cli/src/daemon/launchd.rs::generate_plist", "crates/roko-cli/src/daemon/systemd.rs"]
parent = "spec-13c7ba"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "{ ! grep -q '^WatchdogSec=' crates/roko-cli/src/daemon/systemd.rs || grep -rqE 'sd_notify|NOTIFY_SOCKET' crates/roko-cli/src; } && grep -rqw 'fn generated_plist_serves_the_project_workdir' crates/roko-cli/src/daemon && cargo test -p roko-cli generated_plist_serves_the_project_workdir"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:38:41Z"
commit = "fd79f3a99"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-30T13:40:14Z"
forced = false
evidence = "roko daemon install [--port] installs per project for the workspace it runs in: launchd label dev.nunchi.roko.serve.<id> (12 hex of the sha256 of the project path), roko --workdir <project> daemon start --foreground --port <port> with the project as working directory and logs in its .roko/logs, loaded with launchctl bootstrap and unloaded with bootout (daemon/launchd.rs, daemon.rs daemon_install); the systemd unit is roko-serve-<id>.service in the project with no WatchdogSec, since nothing sends sd_notify (daemon/systemd.rs). The daemon builds roko serve server, so it writes serve.json and the launch token. A port another project login item uses is refused. generated_plist_serves_the_project_workdir passes (roko-cli suite 4433 passed); the Linux-only systemd module tests ran on macOS by compiling its own file in a scratch crate (3 passed). Nothing installed on this machine. Plugin --launchd item (plan step 4): gap-77c7fb."
+++

## Problem

`roko daemon install` (`crates/roko-cli/src/daemon.rs` `daemon_install` → `daemon/launchd.rs::generate_plist`) writes one login item per user with a fixed label `dev.nunchi.roko`, `WorkingDirectory=$HOME`, port 6677 and no `--workdir`. So it serves the home folder, not a project. It has four further problems:

- **No `serve.json`.** The daemon writes `.roko/daemon.json`, not `serve.json`, so `roko plan run` and the Hermes plugin cannot find it, and a plan run then hits the workspace lock.
- **No launch token.** Under default auth its own `/api/health` probe (`daemon.rs` ~211) gets 401.
- **Linux kill loop.** The systemd unit (`daemon/systemd.rs` ~29-73) sets `WatchdogSec=60`, but nothing sends `sd_notify`, so systemd would kill it every 60 s.
- **Duplication.** The Hermes plugin's `hermes roko init --launchd` writes a second, per-project login item of its own (label `dev.roko.serve.<slug>`).

## Why it matters

There should be one per-project service install, owned by roko. The roko-autostart round (2026-10-19, see the parent spec) chose "Hermes starts roko" with no login item by default. A login item remains an opt-in for people who want roko always on.

## Where

- `crates/roko-cli/src/daemon.rs`: `daemon_install`, `daemon_install_launchd`, `daemon_start` and `run_daemon_http_server`
- `crates/roko-cli/src/daemon/launchd.rs`
- `crates/roko-cli/src/daemon/systemd.rs`

## Plan

After the serve lifecycle gap lands:

1. Make install per project: `roko serve install` or `roko daemon install --workdir`. It should:
   - use the label `dev.nunchi.roko.serve.<hash>`;
   - set `WorkingDirectory=<project>`;
   - capture PATH;
   - load and unload with `launchctl bootstrap`/`bootout`.
2. Have it run `roko serve` (which writes `serve.json` and the launch token), not the daemon's own HTTP server.
3. Remove or implement the systemd watchdog.
4. Have the plugin's `--launchd` call it instead of writing its own plist.

## Done when

A verify you write passes: a test that the generated plist names the project's workdir and runs `serve`, plus the systemd unit without an unsatisfied watchdog.

## Notes

Not part of the 2026-10-19 round.

2026-12-16 (R2-12, work/r2-chat, find-018585): two of the four problems are gone. The daemon builds roko serve's
server through `serve_runtime::build_server`, so it writes `serve.json` (and the launch token when auth is on), and
`roko serve status` and plan runs find it; its health probe asks the public `/health`, which answers without the
token. Still open: the per-user install in `$HOME` on 6677 (plan step 1), the systemd watchdog nothing feeds, and the
plugin's second login item.

2026-12-22 sweep (main 0fce7fe60): as the 2026-12-16 note says, serve.json and the health probe are fixed (2f549b6b1). Still open: daemon_install (daemon.rs:597) writes one per-user item, label dev.nunchi.roko (launchd.rs:5), WorkingDirectory = home, generate_plist takes only a port (launchd.rs:57); systemd.rs:64 still sets WatchdogSec=60 and nothing sends sd_notify; the plugin's own --launchd item (hermes-plugin-roko) is unchanged as far as this repo shows.

2026-12-30 (work/r4-resume-time): `roko daemon install [--port]` installs per project, for the workspace it runs in
(`--workdir`): launchd label `dev.nunchi.roko.serve.<id>` (`<id>`: the first 12 hex digits of the sha256 of the
project's path), `roko --workdir <project> daemon start --foreground --port <port>` with the project as its working
directory, logs in the project's `.roko/logs/`, the installing shell's PATH, loaded with `launchctl bootstrap
gui/<uid>` and unloaded with `bootout`; the systemd unit is `roko-serve-<id>.service`, in the project, with the project
writable. The port defaults to the project's `[server] port`, and a port another project's roko login item uses is
refused. The daemon builds roko serve's own server, so it writes serve.json and the launch token. `WatchdogSec=60` is
dropped: nothing sends `sd_notify`. The plugin's own `--launchd` item (plan step 4) is in the plugin repo: gap-77c7fb.
The systemd module compiles only on Linux; its tests were run on macOS by compiling the module's own file in a scratch
crate (3 passed). Nothing was installed on this machine.
