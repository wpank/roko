+++
id = "dec-8f8537"
kind = "decision"
title = "Should the portal's sign-in link carry a single-use, short-lived link code instead of serve's lifetime admin launch token? It changes what roko serve link and serve's start line give Hermes"
status = "open"
triage = "unverified"
severity = "p2"
goal = "release"
size = "M"
subsystem = ["roko-cli/serve"]
created = 2026-12-30
updated = 2026-12-30
source = "audit portal PORTAL-04 part 2 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-04"
anchors = ["crates/roko-cli/src/serve_lifecycle.rs::sign_in_link", "crates/roko-serve/src/routes/auth_session.rs::create_session", "crates/roko-serve/src/state.rs::LocalAccess"]
links = { depends_on = [], blocks = [], related = ["bug-384c61"], supersedes = [], duplicate_of = "" }
+++

## Problem

The portal's sign-in link is `<serve url>/#token=<launch token>`: `roko serve link` (`sign_in_link` in
`crates/roko-cli/src/serve_lifecycle.rs`) and serve's own start line print it, and serve's foreground mode prints it
to stdout (`portal: <url>/#token=<token>`, `crates/roko-cli/src/commands/server.rs`). The launch token is matched
by hash on every call and never consumed (`LocalAccess::launch_token_matches` in `crates/roko-serve/src/state.rs`):
`POST /api/auth/session` exchanges it for an `admin` session as often as
anyone likes (`routes/auth_session.rs::create_session`), and the same token is a Bearer credential on the API
(`routes/middleware.rs`). So the link is an admin credential for serve's whole life, and its copies survive in
terminal scrollback, `serve.log`, screen shares, the browser's global history and sync (recorded before the page
can rewrite the address), and anything that logs URLs.

## Why it matters

Audit finding PORTAL-04 (p2), part (2). Part (1), dropping the fragment before the exchange and timing the exchange
out, is done (r4-portal-guard). Part (2) changes an external contract, so it needs Will's decision.

## Where

`crates/roko-cli/src/serve_lifecycle.rs::sign_in_link`, `crates/roko-serve/src/routes/auth_session.rs::create_session`,
`crates/roko-serve/src/state.rs::LocalAccess`, `crates/roko-cli/src/commands/server.rs` (the start line).

## Current state

Unchanged: the link carries the launch token. The portal drops it from the address bar before the exchange and
gives the exchange 10 s.

## Plan

The audit's proposal: `roko serve link` (and serve's start line) mint a random, single-use, short-lived link code
(stored hashed in `LocalAccess`, about a 5-minute TTL, removed on its first exchange), through the workspace-local
IPC or a `serve.link-code` file; `POST /api/auth/session` accepts the code, and keeps accepting the launch token in a
header for non-browser clients. The Bearer use of `serve.token` (the Hermes plugin, `roko login`) is unchanged.
Keep the output shape `<url>/#token=<code>`, so the plugin parses it unchanged. About 120 lines with tests.

Options for Will:

1. Keep the launch token in the link (today), with part (1)'s mitigation only.
2. Link codes, as above. Risk: `roko serve link` and serve's start line are what Hermes gets the portal link from,
   and Hermes may reopen the portal from `serve.log`'s link: a code is single-use and expires, so a link read back
   from the log later, or opened twice, no longer signs in, and Hermes (or the person) has to ask `roko serve link`
   again. The plugin (`../hermes-plugin-roko`) already redacts `#token=` from the log lines it shows.

## Done when

Will has chosen. For option 2: an auth_session test where a code works once, a second exchange is 401 and an
expired code is 401; `roko serve link` prints a code URL; the Hermes plugin's flows still open the portal.

## Notes

Not built in round 4 on purpose (the lead's instruction): it touches the `roko serve link` contract the brief lists.
