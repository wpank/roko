+++
id = "bug-e6382e"
kind = "bug"
title = "roko run-index repair --apply writes the indexes it rebuilds and the maintenance locks it creates with the umask's mode: under umask 002 they are 0664, so the secure opens refuse them and serve finds none of the repaired runs, and the runtime event log cannot take its writer lease"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-cli/run_index"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "1cadf1195"
source = "worker W1 while fixing bug-02f151 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 W1 (bug-02f151)"
anchors = ["crates/roko-cli/src/commands/run_index.rs::create_staged_file", "crates/roko-cli/src/commands/run_index.rs::RepairLocks"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["bug-02f151"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn repaired_indexes_and_locks_are_private_under_umask_002' crates/roko-cli/src/commands/run_index.rs && cargo test -p roko-cli --bin roko commands::run_index::tests::repaired_indexes_and_locks_are_private_under_umask_002"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T17:53:23Z"
commit = "1cadf1195"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:49Z"
forced = false
evidence = "1cadf1195: run_index.rs creates its staging files (the rebuilt per-run indexes) and the maintenance locks it creates through private_file_options(), mode 0600 on Unix. Red first: repaired_indexes_and_locks_are_private_under_umask_002 (a child process under umask 002) failed on 7af3bd6a6 with the index at mode 0664. After: the index and the five locks are 0600, the index reads through roko_fs::run_index::open_existing_run_index and a roko_runtime JsonlLogger write takes its lease; roko-cli bin tests 448 passed. The verify ran --lib, which matched no test since commands::run_index is in the roko binary; it now runs --bin roko."
+++

## Problem

`roko run-index repair --apply` rebuilds a workspace's per-run event indexes. It writes each rebuilt index as a
staging file and renames it into place, and it creates the maintenance locks it takes. All of these are opened with
`std::fs::OpenOptions` and no mode, so they get 0666 masked by the umask:

- `StagingSet::create_staged_file`: the staging file, renamed to `.roko/events-by-run/<digest>.jsonl` (or the
  runtime one);
- `RepairLocks::acquire`: `.roko/runtime/*.lock`, `.roko/events.jsonl.lock` and `.roko/runtime-events.jsonl.lock`
  when they are missing.

Under umask 002, Ubuntu's default for a user with their own group, they are 0664. roko's secure opens
(`roko_core::roko_dir::check_file`, used by `roko_fs::run_index` and `roko_runtime::JsonlLogger`) refuse a file that
its group can write:

- serve finds none of the repaired runs: their indexes read as missing (404s, empty run lists);
- `.roko/runtime-events.jsonl.lock` is `JsonlLogger`'s writer lease, so the runtime event log cannot open after a
  repair that created it.

Under umask 022 they are 0644 and pass. Found while fixing bug-02f151 (the same umask problem for directories); not
reproduced end to end yet.

## Why it matters

Goal core. The repair command exists to make serve's run views whole again; under a common Linux umask it leaves them
emptier than before.

## Where

- `crates/roko-cli/src/commands/run_index.rs::create_staged_file`: `OpenOptions::new().create_new(true).write(true)`.
- `crates/roko-cli/src/commands/run_index.rs::RepairLocks::acquire`: `OpenOptions::new().create(apply)...`.

## Plan

1. Create the staging files and the locks owner-only (`OpenOptionsExt::mode(0o600)`), as roko's own writers create
   theirs, whatever the umask.
2. A test runs a repair under umask 002 (a child process, as the umask is process-wide; see
   `routes::runs::tests::a_run_s_events_reach_its_route_under_umask_002` in roko-serve) and opens the rebuilt index with
   `roko_fs::run_index::open_existing_run_index`.

## Done when

A repair under umask 002 leaves indexes and locks at 0600 and serve reads the repaired runs; the `[[verify]]` passes.

## Notes

The directories the repair creates go through `roko_core::roko_dir::create_dir_all` since bug-02f151.

2026-12-16 (R2-8): the verify named `--lib`, but `commands::run_index` is in the `roko` binary's own `commands`
module, not the library's, so `cargo test -p roko-cli --lib <filter>` matched no test and passed whatever the code
did. It now runs `--bin roko`.
