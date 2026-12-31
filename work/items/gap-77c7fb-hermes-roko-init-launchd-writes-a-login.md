+++
id = "gap-77c7fb"
kind = "gap"
title = "hermes roko init --launchd writes a login item of its own (dev.roko.serve.<slug>) beside the per-project one roko daemon install now writes: two items start a serve for one project"
status = "open"
triage = "verified"
severity = "p3"
goal = "hermes"
size = "S"
subsystem = ["nous/plugin"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "work/r4-resume-time (round 4, 2026-12-30): bug-6d651d's plan step 4, in the plugin repo"
anchors = ["crates/roko-cli/src/daemon.rs::daemon_install"]
parent = "spec-13c7ba"
links = { depends_on = [], blocks = [], related = ["bug-6d651d"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "git -C ../hermes-plugin-roko rev-parse --verify -q main >/dev/null && ! git -C ../hermes-plugin-roko grep -q 'dev.roko.serve.' main -- hermes_plugin_roko/onboard.py"
+++

## Problem

`hermes roko init --launchd` writes a login item of its own for a project's roko serve
(`hermes_plugin_roko/onboard.py::launchd`, label `dev.roko.serve.<slug>`). roko's `roko daemon install` now writes a
per-project login item too (bug-6d651d, roko `work/r4-resume-time`, 2026-12-30): label
`dev.nunchi.roko.serve.<sha256 of the project path, 12 hex>`, `roko --workdir <project> daemon start --foreground
--port <port>` in the project, logs in the project's `.roko/logs/`. The daemon builds roko serve's own server, so it
writes `serve.json` and the launch token as `roko serve` does.

So a project can have two login items that each start a roko serve for it, and they race for its port.

## Why it matters

There should be one per-project service install, owned by roko (spec-13c7ba). bug-6d651d's plan step 4 asked for it;
that step is in the plugin repo, which roko's change could not touch.

## Where

- `../hermes-plugin-roko/hermes_plugin_roko/onboard.py::launchd`
- `crates/roko-cli/src/daemon.rs::daemon_install` (roko's side, done)

## Plan

1. Have `--launchd` run `roko --workdir <project> daemon install [--port <port>]` instead of writing its own plist.
2. Offer to remove an item the plugin wrote before (`dev.roko.serve.<slug>`), with `launchctl bootout`.
3. A plugin test that `--launchd` calls roko and writes no plist of its own.

## Done when

The `[[verify]]` passes: the plugin writes no `dev.roko.serve.` plist of its own.
