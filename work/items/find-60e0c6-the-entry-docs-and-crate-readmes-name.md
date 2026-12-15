+++
id = "find-60e0c6"
kind = "finding"
title = "The entry docs and crate READMEs name a deleted Python guard, a roko chat command, a deleted route-permission manifest and a frontend build step Cargo no longer runs"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-15
updated = 2026-12-15
last_verified = 2026-12-15
source = "refactor round 2 (R2-N1 docs) consistency pass"
anchors = ["CONTRIBUTING.md", "docs/ARCHITECTURE.md", "crates/roko-agent/README.md", "crates/roko-std/README.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-90a7b3", "bug-47539e"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'claude_cli_guard|ROUTE_PERMISSION_MANIFEST|route_permissions[.]rs|SKIP_FRONTEND_BUILD|ROKO_BUILD_FRONTEND' CONTRIBUTING.md docs/ARCHITECTURE.md docs/README.md crates/roko-agent/README.md crates/roko-std/README.md && ! grep -q 'roko chat' docs/ARCHITECTURE.md crates/roko-acp/README.md crates/roko-agent/README.md crates/roko-compose/README.md && python3 tools/docs_integrity/check_markdown_links.py"
+++

## Problem

A sweep of the entry docs and crate READMEs (refactor round 2, worker R2-N1) found names that no longer exist:

- `crates/roko-agent/README.md` and `crates/roko-std/README.md` name the Python PreToolUse guard
  (`src/claude_cli_guard.py`), which gap-90a7b3 replaced with `roko hook pre-tool-use`.
- `CONTRIBUTING.md`'s "A serve route" step 2 names `ROUTE_PERMISSION_MANIFEST` in `routes/route_permissions.rs`;
  the table is `ROUTE_GUARDS` in `routes/route_guard.rs`, and every route needs a row.
- `CONTRIBUTING.md`'s "Embedded web UIs" says a release build runs npm in `demo/demo-app` unless
  `SKIP_FRONTEND_BUILD` is set, and that `ROKO_BUILD_FRONTEND=1` makes a debug build run npm; roko-serve's build
  script never runs npm (bug-47539e) and nothing reads either variable.
- `docs/ARCHITECTURE.md` and the roko-acp, roko-agent and roko-compose READMEs name a `roko chat` command. There is
  none: a single word is read as a subcommand, and the chat is plain `roko` in a terminal.

## Why it matters

These are the documents CLAUDE.md sends every contributor to first; a name that does not exist sends them looking
for code that is gone.

## Where

The files above; the facts are in `crates/roko-agent/src/claude_cli_agent/hook.rs`,
`crates/roko-serve/src/routes/route_guard.rs`, `crates/roko-serve/build.rs` and `crates/roko-cli/src/main.rs`
(the one-shot prompt parser and the unified chat).

## Plan

Rewrite each passage from the code, as described above.

## Done when

The verify passes, and the link check and Docs Lint still pass.
