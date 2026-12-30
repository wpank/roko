+++
id = "bug-09d0f7"
kind = "bug"
title = "GET /health on a loopback serve tells any Host, a DNS-rebinding page included, the serve's pid, workdir and git sha"
status = "open"
triage = "unverified"
severity = "p3"
goal = "release"
size = "S"
subsystem = ["roko-serve/routes"]
created = 2026-12-30
updated = 2026-12-30
source = "r4-portal-guard while adding the browser guard (PORTAL-09, refactor round 4, 2026-12-30)"
discovered_from = "bug-8f82f7"
anchors = ["crates/roko-serve/src/routes/mod.rs::top_level_health", "crates/roko-serve/src/routes/browser.rs::BrowserGuard"]
links = { depends_on = [], blocks = [], related = ["bug-8f82f7"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn health_hides_identity_from_other_names' crates/roko-serve/src && cargo test -p roko-serve --lib health_hides_identity_from_other_names"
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
