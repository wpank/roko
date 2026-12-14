+++
id = "bug-2e0001"
kind = "bug"
title = "agents.json is rewritten without a lock or an atomic write, so concurrent sidecars drop each other and a corrupt file wipes the registry"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/agent"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "353800087"
source = "tmp/refactor-2026-12-09/audit/cli-misc.md#MISC-12"
anchors = ["crates/roko-cli/src/agents_registry.rs::update", "crates/roko-cli/src/agent_serve.rs::upsert_agent_entry", "crates/roko-cli/src/chat.rs::lookup_sidecar"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'fn (load|save)_agent_entries' crates/roko-cli/src && grep -qw 'fn concurrent_updates_keep_every_entry' crates/roko-cli/src/agents_registry.rs && grep -qw 'fn concurrent_registrations_keep_every_agent' crates/roko-cli/src/agent_serve.rs && cargo test -p roko-cli --lib --bin roko -- agents_registry concurrent_registrations_keep_every_agent corrupt_registry_is_kept_aside"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T01:03:16Z"
commit = "353800087"
forced = false
evidence = "353800087: crates/roko-cli/src/agents_registry.rs owns .roko/runtime/agents.json: update takes an exclusive fs2 lock on agents.json.lock, reads strictly, moves an unparsable file aside to agents.json.corrupt-<ms> and fails naming it, writes atomically and only when the list changed; roko agent start/stop/list/delete, the sidecar registration and shutdown and chat lookup_sidecar go through it. Red first: concurrent_registrations_keep_every_agent ended with zero entries and corrupt_registry_is_kept_aside found the file overwritten; both pass now, with the module tests (47 passed in --lib --bin roko filtered; agent_lifecycle, agent_serve and process_registry integration tests pass)."
+++

## Problem

`.roko/runtime/agents.json` lists the `roko agent` sidecars running in a workspace. Every writer did a bare
read-modify-write: `load_agent_entries` read the file with `serde_json::from_str(..).unwrap_or_default()`, the caller
changed the list, and `save_agent_entries` wrote it back with `std::fs::write` (truncate, then write). With no lock:

- two sidecars registering at once (`roko agent start a & roko agent start b`, or a sidecar's own registration racing
  the `roko agent start` that spawned it) both read, both write, and the last writer drops the other's entry;
- a reader that catches the file mid-write (truncated, half-written) parses nothing, gets `[]`, and its next write
  replaces every other agent with its one entry: a corrupt file silently wipes the registry;
- `roko agent list` read the file, printed, and then wrote back the live entries from that old read, dropping a sidecar
  that registered in between; it also created the file on every run.

Sixteen concurrent registrations through `upsert_agent_entry` ended with **zero** entries in the red test, and a
corrupt file was overwritten with the new entry. chat.rs parsed the same file with its own `AgentEntry` and a
hand-built path.

## Why it matters

`roko agent stop/status/list` and `roko agent chat` lose track of running sidecars: orphaned processes, "agent not
running" for an agent that runs, and a stop that cannot find the PID to signal.

## Where

- `crates/roko-cli/src/agents_registry.rs`: the one owner of the file (path, `AgentEntry`, `read`, `update`).
- `crates/roko-cli/src/agent_serve.rs`: `roko agent start/stop/status/list/delete` and the sidecar's own
  `upsert_agent_entry` / `remove_agent_entry`.
- `crates/roko-cli/src/chat.rs::lookup_sidecar`: `roko agent chat`'s sidecar lookup.

## Current state

Fixed by this item's commit: `agents_registry::update` takes an exclusive `fs2` lock on the sibling
`agents.json.lock`, reads strictly (a file that does not parse is moved aside to `agents.json.corrupt-<unix ms>` and
the change fails, naming it), writes through `roko_core::io::atomic_write_json` and writes nothing when the list is
unchanged. `roko agent start` checks "already running", spawns and records under one lock; `stop` signals and waits
without the lock and then removes the entry by name and PID; a stopping sidecar removes only its own entry; the
sidecar's registration keeps the domain `start` recorded instead of resetting it to `general`. The file format is
unchanged. `tui/dashboard.rs::merge_runtime_agents` still parses the file itself (read-only, tolerant of errors).

## Plan

Done as described above.

## Done when

The concurrency and corruption tests in `agents_registry.rs` and `agent_serve.rs` pass (they failed before the fix);
`rg -n 'fn load_agent_entries|fn save_agent_entries' crates/roko-cli/src` is empty.

## Notes

The TUI's reader (`tui/dashboard.rs`) is outside this item's refactor scope; switching it to
`agents_registry::read` is a one-line follow-up.
