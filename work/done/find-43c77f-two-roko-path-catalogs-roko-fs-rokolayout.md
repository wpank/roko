+++
id = "find-43c77f"
kind = "finding"
title = "Two .roko/ path catalogs (roko-fs RokoLayout and the deprecated roko_core::Workspace) beside 550 hand-built .join(\".roko\") paths in production code"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-core/workspace"]
created = 2026-12-10
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "8215076a9"
source = "audit core CORE-08 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD1 (core)"
anchors = ["crates/roko-fs/src/layout.rs::RokoLayout", "crates/roko-core/src/workspace.rs::Workspace", "crates/roko-core/src/dashboard_snapshot.rs::load_from_workdir_with_runner_projection", "crates/roko-cli/src/dispatch/prompt_builder.rs::collect_playbooks"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -e crates/roko-core/src/layout.rs && test ! -e crates/roko-core/src/workspace.rs && grep -rqw 'fn roko_dir_joins_do_not_grow' crates/roko-core/ && cargo test -p roko-core --test layout_ratchet roko_dir_joins_do_not_grow"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:44:45Z"
commit = "8215076a9"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "L"
claimed_at = "2026-12-16T18:24:28Z"
forced = false
evidence = "the ratchet crates/roko-core/tests/layout_ratchet.rs (roko_dir_joins_do_not_grow) is in place and passes; thirteen crates migrated to RokoLayout accessors (zero hand-built .roko joins), roko-cli 234 to 101 and roko-serve 66 to 39, with an accessor added for each file that had none; the 172 left (roko-cli, roko-serve, roko-acp, roko-learn, roko-compose, in files other workers were changing) are the ALLOWED table and find-77b85c"
+++

## Problem

`.roko/` has two path catalogs, each naming the other as "the boundary": `roko_fs::layout::RokoLayout`
(`crates/roko-fs/src/layout.rs`, 65 accessors, owns `LayoutVersion` and the V1-to-E02 migration, persisted in
`.roko/VERSION`) and the deprecated `roko_core::Workspace` (`crates/roko-core/src/workspace.rs`, about 35 accessors,
three production users: `dashboard_snapshot.rs::load_from_workdir_with_runner_projection`, roko-cli
`main.rs::bootstrap_observability_dirs` and `dispatch/prompt_builder.rs::collect_playbooks`). Beside them, production
code builds 550 `.roko` paths by hand (`rg` for `.join(".roko")` before each file's test module, 2026-12-10):
roko-cli 314, roko-serve 100, roko-acp 52, roko-core 22, roko-learn 16, roko-execution 8, roko-fs 8, roko-dreams 7,
roko-neuro 6, the rest 1 to 3 each. The commonest children joined on: `learn` (57), `plans` (21), `episodes.jsonl`
(17), `state` (16), `runtime` (15), `neuro` (13), `agents`, `dreams`, `jobs` (9 each), `research`, `bench` (8).

## Why it matters

The layout already moved once (V1 to the converged E02 layout, `memory/` to `learn/`). Renaming or moving a file
means finding every spelling; a missed one makes one subsystem read a file another stopped writing, which is the
"hidden coupling through files on disk" risk. `ROKO_STATE_ROOT` and the per-project serve registry add roots the
hand-built paths ignore.

## Where

`crates/roko-fs/src/layout.rs`, `crates/roko-core/src/workspace.rs`, and the per-crate counts above.

## Current state

Plan steps 1 and 2 are done (2026-12-10, refactor round RD1, see the commit that names this item): `layout.rs`
moved to `crates/roko-core/src/layout.rs` (roko-core re-exports `RokoLayout` and `LayoutVersion`; roko-fs re-exports
the module as `roko_fs::layout`, so its callers are unchanged), its module doc says what the catalog is for, and
`roko_core::Workspace` is deleted. Its three users now call `RokoLayout`: `dashboard_snapshot.rs` derives its paths
from `RokoLayout::for_project`, `collect_playbooks` reads `playbooks_dir()`, and `bootstrap_observability_dirs` calls
the new `RokoLayout::create_startup_dirs`, which makes the same directories `Workspace::create` made (no VERSION file,
no migration, unlike `ensure_dirs`). Same paths as before; Workspace::open's legacy `memory/` warning went with it.

Left: step 3 (the ratchet test; not added in that round because workers were merging branches with their own
`.roko` joins the same day, so a fixed table would have broken on merge) and steps 4 and 5 (the per-crate migration).

## Plan

1. One catalog in the lowest crate: `git mv crates/roko-fs/src/layout.rs crates/roko-core/src/layout.rs` (it uses
   only `std`), `pub mod layout;` plus `pub use layout::{LayoutVersion, RokoLayout};` in roko-core, and
   `pub use roko_core::layout;` in roko-fs's lib.rs, so the 94 files that name `roko_fs::layout::…` or
   `roko_fs::RokoLayout` compile unchanged. Fix the module doc (it points at `roko_core::Workspace`) and CLAUDE.md's
   "path logic in crates/roko-fs/src/layout.rs".
2. Delete `roko_core::Workspace`: give `RokoLayout` an `open` (`.roko/` must exist; the legacy `memory/`-without-`learn/`
   warning) and an `ensure_dirs` that creates `top_level_dirs()` through `roko_core::roko_dir::create_dir_all` (private
   dirs), then port its three users. Check the dirs `Workspace::create` made (`state`, `plans`, `runtime`, `memory`,
   `runs`, `config`, `cache`, `learn`, `research`) against `top_level_dirs()` so `roko init` makes the same tree.
3. A ratchet test (roko-core `tests/`): count `.join(".roko")` in each crate's `src/` before its `#[cfg(test)] mod`,
   excluding `layout.rs`, and fail when a crate's count rises above a checked-in table; lower the table as crates
   migrate.
4. Migrate crate by crate, smallest first, one commit per crate. The recipe for each site:
   - `X.join(".roko")` where `X` is a project root becomes `RokoLayout::for_project(X).root()`; a further
     `.join("learn")` becomes `.learn_dir()`, `.join("episodes.jsonl")` `.episodes_path()` (it resolves the E02
     root-level log), `.join("state")` `.state_dir()`, `.join("runtime")` `.runtime_dir()`, `.join("plans")`
     `.plans_dir()`, `.join("neuro")` `.neuro_dir()`, `.join("research")` `.research_dir()`, `.join("jobs")`
     `.jobs_dir()`, `learn/cascade-router.json` `.cascade_router_path()`, `signals.jsonl` `.signals_path()`,
     `events.jsonl` `.events_jsonl_path()`;
   - a child with no accessor gets one in `layout.rs` (named for the file, with a doc line saying who writes it and
     who reads it), not a new hand-built join;
   - each migrated site must produce the identical path: keep or add a unit test that compares the old expression
     with the new one for the touched accessors.
5. Lower the ratchet table in the same commit as each crate's migration.

## Done when

The `[[verify]]` passes: one catalog (`roko_core::layout`), no `roko_core::Workspace`, and the ratchet test in place;
the per-crate migrations then run under the ratchet until the table reads zero.

## Notes

On-disk paths must not change (binaries of other versions read `.roko/`); this changes code, not paths. Leave
`crates/roko-core/src/roko_dir.rs` (directory security) and `child_env.rs` alone beyond call sites.
