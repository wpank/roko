+++
id = "bug-173d28"
kind = "bug"
title = "roko --workdir <dir> init and roko --repo <dir> init initialize the current directory, not <dir>: cmd_init reads only its positional path"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/commands"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "56b24048c"
source = "worker R2-N2 (refactor round 2, 2026-12-15), found checking dev.sh's roko calls for bug-bf2574"
discovered_from = "agent:r2-repo (bug-bf2574)"
anchors = ["crates/roko-cli/src/commands/util.rs::cmd_init", "crates/roko-cli/src/main.rs"]
links = { depends_on = [], blocks = [], related = ["bug-bf2574", "find-7c58e4"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn init_initializes_the_global_workdir' crates/roko-cli/ && cargo test -p roko-cli init_initializes_the_global_workdir"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T15:39:06Z"
commit = "56b24048c"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:20Z"
forced = false
evidence = "56b24048c: the Init arm resolves its target with init_target (positional path, else --workdir/--repo, else .; a disagreeing positional path is refused). Red on 69f2bf28c: --workdir B init and --repo C init from A wrote .gitignore, .roko and roko.toml into A. Green: cli_fallback init_initializes_the_global_workdir passes (cli_fallback 27 passed)."
+++

## Problem

`roko --repo <dir> init` and `roko --workdir <dir> init` initialize the current directory, not `<dir>`:
`roko.toml`, `.roko/` and `.gitignore` are written to the shell's cwd, and `<dir>` gets only the `.roko/`
that roko's own log creates. Seen on 69f2bf28c with a scratch HOME:

```
cd A && roko --no-serve --workdir B init   # A: .gitignore .roko roko.toml   B: .roko
cd A && roko --no-serve init B             # A: .roko                        B: .gitignore .roko roko.toml
```

`cmd_init` (`crates/roko-cli/src/commands/util.rs`) takes only its positional `path`, defaulting to `.`, and
main.rs's `Command::Init` arm never passes `resolve_workdir(cli)`. That contradicts main.rs's module doc
("no subcommand declares its own copy, so no command can read one differently or ignore it") and CLAUDE.md
("Every command takes the global `--workdir <dir>`, which wins over `--repo`").

## Why it matters

A script that names its workspace with the global flag, as `dev.sh`'s pipelines did (bug-bf2574), initializes
whatever directory it runs from instead; from a checkout that has no `roko.toml` yet, that writes a
`roko.toml` and `.gitignore` into it. find-7c58e4 fixed five commands that ignored `--repo` and missed this
one.

## Where

- `crates/roko-cli/src/commands/util.rs::cmd_init`: `let target = path.unwrap_or_else(|| PathBuf::from("."))`.
- `crates/roko-cli/src/main.rs`: the `Command::Init` arm of the dispatch.

## Current state

dev.sh now passes the workspace both ways (`roko --repo "$ws" init "$ws"`, bug-bf2574), so nothing in the
repository depends on the fix.

## Plan

In the `Command::Init` arm, default `path` to `resolve_workdir(cli)` when `--workdir` or `--repo` was given
(keep `.` otherwise, and let an explicit positional path win, or refuse a positional path that disagrees
with `--workdir`). Add a test that runs `roko --workdir <dir> init` from another cwd and finds `<dir>/roko.toml`
and nothing new in the cwd.

## Done when

`roko --workdir <dir> init` and `roko --repo <dir> init` initialize `<dir>`, and the verify passes.

## Notes

Found by worker R2-N2 while checking dev.sh's roko calls (refactor round 2, 2026-12-15).
