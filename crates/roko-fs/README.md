# roko-fs

The filesystem side of roko's state: the signal log behind the kernel `Store`, locked JSON and JSONL writes, per-run
event indexes, tool audit and trace sinks, and disk and cache housekeeping.

## What it is

A layer 2 library over roko-core, with roko-primitives only for its default `hdc` feature. Its dependents are
roko-cli, roko-serve, roko-acp, roko-agent, roko-agent-server, roko-learn, roko-neuro and roko-std, plus roko-tests
as a dev-dependency. Most of them use it for one thing: writing a shared `.roko/` file safely.

An I/O helper that roko-core itself needs lives in roko-core, because roko-fs sits above it. So the `.roko/` path
catalogue (`RokoLayout`, re-exported as `roko_fs::layout`) and the one atomic write (`atomic_write_bytes`,
re-exported by `src/atomic.rs`) are roko-core's.

## Main types and functions

- `FileSubstrate` (`src/file_substrate.rs`): the kernel `Store` over an append-only `signals.jsonl` in the directory
  it opens, with an in-memory index rebuilt from the log at open. `put` stores a signal once per content hash, and
  `compact` rewrites the log from the index through a temporary file. roko serve opens it on `.roko/`
  (`crates/roko-serve/src/state.rs`); `roko status`, `roko replay` and the TUI read it.
- `ArchiveColdSubstrate` (`src/cold_substrate.rs`): the kernel `ColdStore`, month files plus an index under the
  directory it opens. serve and `roko knowledge archive` open it on `.roko/cold/`.
- `with_locked_json_transaction` and its bounded variant (`src/atomic.rs`): read, change and atomically rewrite a
  JSON state file under a sibling lock file (`sibling_lock_path`). roko-learn's shared stores (cascade router,
  provider health, playbooks, prompt experiments) and gate thresholds write through it. `lock_sibling` takes that
  lock alone, for a file read and replaced some other way: roko-cli's `set_env_file_var` holds it on a `.env` file.
- `src/log_rotation.rs`: `append_jsonl_line_sync` appends one line under the file's append lock (`lock_jsonl`) and
  rotates the file to `<stem>.<timestamp>.jsonl` once it passes a size limit; `discover_archives` finds the rotated
  files. Episodes and efficiency rows append through it, and the knowledge store takes its lock. Retention rotates
  logs through the same locked `rotate_if_needed_sync` and deletes the archive generations `expired_generations`
  names: older than their age, the newest kept.
- `src/retention.rs`: the retention table, one entry per growing `.roko/` store with its rule, which roko serve's
  retention tick and `roko cache prune --apply` apply (`apply_retention`) and `GET /api/retention` reports
  (`retention_status`). Each window is its readers': the cost log's archives keep the 31 days `roko status` sums;
  finished runs' event histories (`events-by-run/`, `runtime-events-by-run/`) go after `[retention]
  run_history_days`, except the newest `run_history_keep`, a run whose manifest is not closed and a run a checkpoint
  names, current or set aside; and the orphan files `roko doctor` lists (`ORPHAN_FILES`) go once it has listed them
  for a release. The runs' own records in `runs/` stay: the learning readers read every run's.
- `src/run_index.rs`: `run_index_path` and `open_run_index_append` name a run's index beside a global log by the
  SHA-256 of the run id (`.roko/events.jsonl` gets `.roko/events-by-run/`). serve's run routes and roko-cli's event
  log share the rule.
- `src/jsonl_tail.rs`: `lines_newest_first` reads a JSONL log from its end, newest line first: the live file
  backwards, a 64 KB block at a time, then each rotated archive, newest first. A reader of a log's last records stops
  once it has them and never reads the rest: roko-learn's `EpisodeLogger::read_newest` and `read_since`, behind
  serve's looks at recent episodes.
- `ToolAuditLog` (`src/tool_audit.rs`) and `FsObservabilitySinks` (`src/observability.rs`): the tool-call audit log
  and the trace sink (`JsonlTraceSink`, `src/trace_sink.rs`) that roko-cli attaches to a plan run's tool dispatcher
  (`attach_tool_observability` in `crates/roko-cli/src/graph_execution/plan_runner.rs`). `RunScrubber` seeds the
  secret scrubber they share.
- `DiskMonitor` and `available_disk_mb` (`src/disk.rs`): free space for disk admission, `roko doctor` and serve's
  status routes. `scan_target_dirs` and `cleanup_workspace_caches` (`src/target_cleanup.rs`): build-cache scans for
  `roko doctor` and `roko cache`, which also lists and applies the retention table.
- `workspace_plans_dir` (`src/workspace_plans.rs`): `plans/`, or `.roko/plans/` in an older workspace that keeps its
  plans there; roko-cli and serve both ask it.

## Invariants and files

- A crash leaves at most a partial last line in a JSONL log, and readers skip it. Committed lines are never rewritten
  in place: `compact` and rotation swap in a whole new file.
- A JSON state file that several processes update goes through `with_locked_json_transaction`. A plain load and save
  would lose the other process's update, since roko serve and a plan run can share a workspace.
- A run id never appears in a path: a run index is named by its digest and opened without following a link, inside
  a `.roko` that `roko_core::roko_dir` created private.
- Retention never deletes what a reader still reads, nor through a link: a kept run's history is kept whole, and a
  checkpoint that does not read stops every run history from going.
- Audit and trace records are scrubbed of secrets before they reach disk.

Files, all at the paths their callers pass:

| Path | Writer |
|---|---|
| `.roko/signals.jsonl` | `FileSubstrate` (roko serve); a workspace with only `engrams.jsonl` is read from that |
| `.roko/cold/` | `ArchiveColdSubstrate` |
| `.roko/events-by-run/`, `.roko/runtime-events-by-run/` | `src/run_index.rs`, for the writers of the global logs |
| `.roko/tool_audit.jsonl` | `ToolAuditLog`: an admit line and a result line per tool call |
| `.roko/traces/<date>/<trace>.jsonl` | `JsonlTraceSink` |

## Cargo features

- `hdc` (default): `FileSubstrate` tags each stored signal with an HDC fingerprint (`roko-primitives`, base64).
  roko-cli and roko-serve turn it on through their own `hdc` features.

## Testing

```bash
cargo test -p roko-fs
cargo test -p roko-fs --no-default-features
```

- `tests/property_tests.rs`: proptest properties of the layout, retention policies and GC reports.
- The unit tests sit beside each module; `src/atomic.rs` and `src/log_rotation.rs` cover concurrent writers.

## Why it looks like this

- The signal log is `signals.jsonl`; `engrams.jsonl` is read only as a fallback for older workspaces (`b395e783c`).
- One atomic-write implementation, in roko-core, replaced six private copies; roko-fs re-exports it (`fd2b5966c`).
- Shared learning stores are merged under a lock because concurrent CLI runs and roko serve overwrote each other's
  router state (bug-9c88ac, bug-605a8a).
- `.roko` is created private and run indexes are opened without following links, so a run's events reach serve under
  umask 002 (bug-02f151, `6c0113045`).
- A tool call keeps no separate metrics file: its trace and its audit record say what it did (backlog 2123,
  `ec53fe3bb`).
- One scrubber per process, seeded with the secrets of the `.env` files rather than every `.env` value
  (`551a339e1`, bug-cef888).
- New plans go in `plans/`, and `.roko/plans/` stays the plans directory only for a workspace that already keeps
  plans there (`1e0073605`).
- One retention table, here rather than in roko-serve, so a workspace used only from the CLI is bounded by `roko
  cache prune` with the rules serve applies (gap-e35f2b, audit PERF-12).
