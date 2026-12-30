+++
id = "bug-4f4f2d"
kind = "bug"
title = "roko research list and research search --no-save write files: every research command rebuilt plans/INDEX.md, the research index and the master index"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/research"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "d83e1c70a"
source = "round 4 CLI audit, finding CLI-08 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-08"
anchors = ["crates/roko-cli/src/main.rs::dispatch_subcommand", "crates/roko-cli/src/commands/research.rs::ResearchCmd", "crates/roko-cli/src/research.rs::list_research"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'finish_with_index_rebuild(result, &workdir, true)' crates/roko-cli/src/main.rs && grep -rqw 'fn research_list_writes_no_index' crates/roko-cli/src && grep -rqw 'fn research_rebuilds_only_the_indexes_it_changed' crates/roko-cli/src && cargo test -p roko-cli --bin roko research_"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:59:15Z"
commit = "2aad9da2b"
forced = false
evidence = "2aad9da2b: ResearchCmd::writes() decides what main rebuilds after a research command succeeds: nothing after list and search --no-save, the research and master indexes after topic, analyze and a saving search, every index after enhance-plan and enhance-tasks (they rewrite the plan); a command that writes nothing creates no directory, nor does list_research. research_list_writes_no_index was red before (wrote plans/INDEX.md) and passes; research_rebuilds_only_the_indexes_it_changed passes; roko-cli lib 3648 and bin 432 passed."
+++

## Problem

Every `roko research` command rebuilt the generated indexes after it succeeded: `main.rs`'s research arm called
`finish_with_index_rebuild(result, &workdir, true)`, a literal `true`, so `roko research list` and
`roko research search --no-save` (whose help says "Do not save search results to disk") wrote `plans/INDEX.md`
(tracked, checked in CI by `roko plan index --check`), `.roko/research/INDEX.md` and `.roko/INDEX.md`. `research
list` also created `.roko/research/` (`ensure_dirs`, in `cmd_research` and again in `list_research`).

## Why it matters

A read must not write: a listing dirtied the checkout (the class of bug-399240 and bug-7dc3ef). `PlanCmd` already
exempts its read-only commands (`should_rebuild_indexes`); research did not.

## Where

`crates/roko-cli/src/main.rs` (`Command::Research` arm), `crates/roko-cli/src/commands/research.rs` (`ResearchCmd`,
`cmd_research`), `crates/roko-cli/src/research.rs` (`list_research`), `crates/roko-cli/src/index.rs`
(`rebuild_all`, `rebuild_research_index`, `rebuild_master_index`).

## Plan

Say per research command what it writes (nothing; a research artifact; a plan) and rebuild only the indexes that
leaves stale: none after `list` and `search --no-save`; the research and master indexes after `topic`, `analyze`
and a saving `search`; all of them after `enhance-plan` and `enhance-tasks`, which rewrite a plan. A read creates no
directory either.

## Done when

`research list` leaves the workspace's indexes and `.roko/research/` uncreated
(`research_list_writes_no_index`), and the per-command table holds (`research_rebuilds_only_the_indexes_it_changed`).

## Notes

Found by the round 4 CLI audit, finding CLI-08 (`tmp/refactor-2026-12-09/r4/audit/cli-consistency.md`). The audit
said a research command never changes a plan; `enhance-plan` and `enhance-tasks` do ("Update the files in place"),
so they keep the full rebuild.
