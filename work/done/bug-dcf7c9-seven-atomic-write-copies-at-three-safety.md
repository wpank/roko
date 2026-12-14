+++
id = "bug-dcf7c9"
kind = "bug"
title = "Seven atomic-write copies at three safety levels; the secrets file's copy reused a fixed staging name, so two writers of secrets.toml could publish a mixed file or fail"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-fs"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "fd2b5966c"
source = "audit xcut XCUT-06 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD1 (core)"
anchors = ["crates/roko-core/src/io.rs::atomic_write_bytes", "crates/roko-core/src/io.rs::atomic_write_owner_only", "crates/roko-fs/src/atomic.rs", "crates/roko-core/src/secrets/file.rs::FileStore"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn concurrent_stores_never_publish_a_mixed_secrets_file' crates/roko-core/src/secrets/file.rs && ! grep -rqE 'fn (write_atomic_restricted|atomic_replace_json_sync)' crates/roko-core/src crates/roko-cli/src crates/roko-serve/src && test -z \"$(grep -rlE 'fn atomic_write(_str|_async)?\\(' crates/roko-core/src crates/roko-cli/src crates/roko-serve/src crates/roko-fs/src)\" && cargo test -p roko-core --lib secrets::file::tests::concurrent_stores_never_publish_a_mixed_secrets_file"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:41:38Z"
commit = "fd2b5966c"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "fd2b5966c on work/refactor-core. roko-fs's atomic_write_bytes (unique create_new staging, file and parent-dir fsync) moved into roko_core::io with atomic_write_owner_only (0600 staging), atomic_write_json and atomic_write_bytes_async; roko_fs::atomic re-exports it. Deleted the private copies: roko_core::io::atomic_write and its _str/_async variants, write_atomic_restricted in roko-core secrets/file.rs and roko-cli config_cmd.rs, roko-serve auth.rs atomic_replace_json_sync, runner/status_file.rs and runner/persist.rs atomic_write. Red first: concurrent_stores_never_publish_a_mixed_secrets_file failed on the old fixed staging name (NotFound on rename) and passes now; roko-core io/secrets tests (27) and roko-fs atomic tests (6) pass. roko-runtime run_registry.rs's copy is left to XCUT-04 (that module is deleted there)."
+++

## Problem

roko replaced files atomically with several private copies of write-tmp-rename at three safety levels:

| copy | staging file | fsync |
|---|---|---|
| `roko_fs::atomic::atomic_write_bytes` / `atomic_write_json` | unique, `create_new` | file and parent dir |
| `roko_core::io::atomic_write` (+ `_async`, `_str`, `_str_async`) | `<path>.tmp.<pid>.<seq>` | none |
| `roko_core::secrets::file::write_atomic_restricted` (0600) | fixed `.<name>.tmp`, `create(true)` + truncate | file only |
| `roko_cli::config_cmd::write_atomic_restricted` (0600) | `.<name>.<nanos>.tmp`, `create_new` | file only |
| `roko_serve::routes::auth::atomic_replace_json_sync` | uuid, `create_new` | file only |
| `roko_cli::runner::status_file::atomic_write` | fixed `<name>.json.tmp` | none |
| `roko_cli::runner::persist::atomic_write` | wrapper over roko-fs | — |

The secrets file's copy reused one fixed staging name: two writers of `secrets.toml` at once (two
`roko config set-secret`s, or a CLI beside a serve) truncate and write the same staging file, so one can rename the
other's half-written file into place or write into the file the other just published, and the slower one's rename
fails. The roko-cli copy had been fixed to a unique name; the fix never reached the roko-core copy. The copies with
no fsync can leave an empty or truncated state file after a power loss.

## Why it matters

A torn secrets or state file breaks the next load; readers cannot tell which guarantee a call site has; a fix to one
copy does not reach the others.

## Where

- `crates/roko-core/src/io.rs`: the one implementation now (`atomic_write_bytes`, `atomic_write_owner_only`,
  `atomic_write_json`, `atomic_write_bytes_async`).
- `crates/roko-fs/src/atomic.rs`: re-exports them (`roko_fs::atomic_write_bytes` keeps its ~70 call sites) beside the
  locked JSON transactions.
- Former copies: `crates/roko-core/src/secrets/file.rs`, `crates/roko-cli/src/config_cmd.rs`,
  `crates/roko-serve/src/routes/auth.rs`, `crates/roko-cli/src/runner/status_file.rs`,
  `crates/roko-cli/src/runner/persist.rs`.

## Current state

roko-fs's `atomic_write_bytes` (unique `create_new` staging, file sync, rename, parent-dir sync) moved into
`roko_core::io`, since roko-core's own writers need it and roko-fs depends on roko-core; roko-fs re-exports it. An
owner-only variant creates the staging file `0600`. The private copies are deleted and their callers use the shared
functions. roko-runtime's `run_registry.rs` copy is left to XCUT-04, which deletes that whole module.

## Plan

As above.

## Done when

The `[[verify]]` passes: two stores writing one secrets file at once never fail and never publish a mixed file, and
only `roko_core::io` defines an atomic-write function.

## Notes

fsync on every write adds latency; the writers changed here (status file, gate thresholds, retry feedback, plan
files, group state, recipes) write at most about once a second.
