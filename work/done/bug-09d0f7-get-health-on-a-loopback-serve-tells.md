+++
id = "bug-09d0f7"
kind = "bug"
title = "GET /health on a loopback serve tells any Host, a DNS-rebinding page included, the serve's pid, workdir and git sha"
status = "done"
triage = "verified"
severity = "p3"
goal = "release"
size = "S"
subsystem = ["roko-serve/routes"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "b35d032bb"
source = "r4-portal-guard while adding the browser guard (PORTAL-09, refactor round 4, 2026-12-30)"
discovered_from = "bug-8f82f7"
anchors = ["crates/roko-serve/src/routes/mod.rs::top_level_health", "crates/roko-serve/src/routes/browser.rs::BrowserGuard"]
links = { depends_on = [], blocks = [], related = ["bug-8f82f7"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn health_hides_identity_from_other_names' crates/roko-serve/src && cargo test -p roko-serve --lib health_hides_identity_from_other_names"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T22:13:57Z"
commit = "0be81def3"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "0be81def3: GET /health adds pid, workdir, instance_id, git_sha, git_dirty, started_at and idle_exit_secs (loopback binds only, as before) only when the request Host passes the browser guard Host rule: BrowserGuard::names_this_server in routes/browser.rs, which shares request_host with the guard and is built in showcase mode too; routes/mod.rs top_level_health takes it as an Extension. Any other name gets the bare status, still 200, so platform health checks are unchanged. Readers checked: roko serve --detach, status, stop, restart, link and doctor ask at the serve.json URL, always an IP address; the Hermes plugin (hermes-plugin-roko serve.py _health) at the serve.json loopback URL or a loopback url setting; deploy health checks run on non-loopback binds, which never had the fields. Red first: health_hides_identity_from_other_names saw the pid told to evil.test:6677; it passes now. Against a real roko serve built from the branch (serve --detach, scratch HOME, fenced): the fields went to 127.0.0.1, localhost and [::1] and none to evil.test, 127.0.0.1.evil.test and localhost.evil.test; roko serve status --json read it as running; the plugin check (serve._health, _same_identity, _identity, imported read-only) matched serve.json. rcargo test -p roko-serve and clippy -p roko-serve pass."
+++

## Problem

On a loopback bind, `GET /health` adds who the server is (gap-fb1594): `pid`, `workdir`, `instance_id`, `git_sha`,
`git_dirty`, `started_at`, `idle_exit_secs`. It answers any `Host`, since platform health checks send their own, and
the browser guard (PORTAL-09) covers `/api`, `/mcp` and the sockets only. So a DNS-rebinding page (`evil.example`
re-pointed at 127.0.0.1) can read the project's path and the process id of a local serve.

## Why it matters

A small information leak about the machine, to any web page the person visits, on the default (loopback) bind.
Found by r4-portal-guard while adding the guard (PORTAL-09).

## Where

`crates/roko-serve/src/routes/mod.rs::top_level_health`; the rule to reuse is
`crates/roko-serve/src/routes/browser.rs::BrowserGuard` (its `Host` check).

## Current state

Open. `/health`'s bare status stays public by design.

## Plan

Add the identity fields only when the request's `Host` passes the guard's `Host` rule (localhost, an IP address,
the bind address, `[server] allowed_hosts`); every other name gets the bare status. The Hermes plugin reads them
from `serve.json`'s `127.0.0.1` address, which passes. Test `health_hides_identity_from_other_names`.

## Done when

`GET /health` with `Host: evil.test:6677` has no `pid` or `workdir`, with `Host: 127.0.0.1:6677` has both, and the
plugin's identity check (`hermes-plugin-roko`, `serve.py` `_identity`) still matches.

## Notes

The plugin and `roko serve status` read these fields to tell this project's serve from another on the same port.
