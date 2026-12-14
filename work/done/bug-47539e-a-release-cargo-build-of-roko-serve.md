+++
id = "bug-47539e"
kind = "bug"
title = "A release cargo build of roko-serve ran npm install and npm run build in demo/demo-app from its build script, fetching packages and possibly rewriting package-lock.json"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-serve/build"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "072a1399e"
source = "refactor round 2026-12-09, audit finding PORT-15 (tmp/refactor-2026-12-09/audit/portal.md)"
discovered_from = "agent:audit-portal (refactor round 2026-12-09)"
anchors = ["crates/roko-serve/build.rs::main", "crates/roko-serve/src/embedded.rs::EmbeddedDemoAssets"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'Command::new' crates/roko-serve/build.rs && ! grep -rq 'SKIP_FRONTEND_BUILD\\|ROKO_BUILD_FRONTEND\\|roko_frontend_fallback' crates/ dev.sh .github/workflows --include='*.rs' --include='*.sh' --include='*.yml' && cargo build -p roko-serve"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T19:49:56Z"
commit = "072a1399e"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "072a1399e on work/refactor-serve. crates/roko-serve/build.rs runs no command: a missing demo dist embeds the fallback page (release warning; fails under ROKO_REQUIRE_EMBEDDED_UI), as a missing portal export does; the npm branch, ROKO_BUILD_FRONTEND and SKIP_FRONTEND_BUILD are gone (env registry, FAST gate env, dev.sh, ci.yml); roko_frontend_fallback is roko_demo_fallback; build.rs watches dist/index.html; the serve README documents both UI builds. Clippy (CI form) clean on roko-core, roko-serve, roko-cli; roko-core env_registry 29, roko-serve lib 1094, roko-cli gate_dispatch 51 pass; ci.yml parses."
+++

## Problem

roko-serve's build script ran npm for the demo app: when `demo/demo-app/dist/index.html` was missing and the
build was a release one (or `ROKO_BUILD_FRONTEND=1`), it ran `npm install` (not `npm ci`) if `node_modules`
was missing, then `npm run build`, unless `SKIP_FRONTEND_BUILD` was set. Its own message told people to run
`npm ci && npm run build`. The portal embed next to it never runs npm.

## Why it matters

Any local `cargo build --release` (or `cargo install`) of roko-cli fetched packages from the network inside a
build script, could rewrite `package-lock.json` (npm install resolves ranges) and made release builds
non-reproducible. Two embeds had two policies, and the cfg names (`roko_frontend_fallback` for the demo beside
`roko_portal_fallback`) no longer said which was which.

## Where

`crates/roko-serve/build.rs::main`, `crates/roko-serve/src/embedded.rs` (`EmbeddedDemoAssets`), the env
registry (`crates/roko-core/src/config/env_registry.rs`), FAST mode's gate env
(`crates/roko-cli/src/runner/gate_dispatch.rs`), `dev.sh`, `.github/workflows/ci.yml`.

## Current state

Fixed on branch work/refactor-serve (refactor round 2026-12-09, audit finding PORT-15).

## Plan

- The demo app gets the portal's policy: build.rs never runs npm; a missing dist embeds the fallback page with a
  release-build warning, and fails the build under `ROKO_REQUIRE_EMBEDDED_UI` (the release workflow and the
  Dockerfiles set it and build both UIs first, so they are unaffected).
- Delete the npm branch, `ROKO_BUILD_FRONTEND` and `SKIP_FRONTEND_BUILD` (registry entries, FAST mode's gate
  env, `dev.sh`, the CI steps' env); rename `roko_frontend_fallback` to `roko_demo_fallback`; watch
  `dist/index.html` instead of the demo app's sources.
- Document both build steps in crates/roko-serve/README.md.

## Done when

`crates/roko-serve/build.rs` runs no command, and `SKIP_FRONTEND_BUILD` / `ROKO_BUILD_FRONTEND` appear in no
code, script or workflow; roko-serve builds with and without the demo dist.

## Notes

Someone who relied on `cargo build --release` to build the demo SPA now runs `npm ci && npm run build` in
demo/demo-app first (the README says so). Historical mentions stay: docs/v2/29-FAST-DEVELOPMENT.md,
benchmarks/dev-audit/manifest.json, and spec-c89168's notes on build.rs.
