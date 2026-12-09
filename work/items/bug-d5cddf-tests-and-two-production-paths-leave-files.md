+++
id = "bug-d5cddf"
kind = "bug"
title = "Tests and two production paths leave files in TMPDIR that nobody removes: agent-server logs, agent-config dirs, roko-feedback and recreate-test workspaces, roko-share, roko-template-mcp, a daimon/affect.json in TMPDIR itself, and empty /tmp/roko-<uid> socket dirs"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-agent-server", "roko-cli", "roko-learn", "roko-serve"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
source = "W2's TMPDIR probe of main e440a3d02's 241 test binaries (refactor round, 2026-12-09)"
discovered_from = "agent:W2 (refactor round 2026-12-09), while fixing bug-234204"
anchors = ["crates/roko-agent-server/src/features/logs.rs", "crates/roko-learn/src/runtime_feedback/mod.rs::affect_state_path", "crates/roko-cli/src/state_hub_ipc.rs::short_socket_dir"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-234204"], supersedes = [], duplicate_of = "" }
+++

## Problem

Several tests, and two production paths, leave files in TMPDIR that nobody removes. None is a `.roko`, so none
breaks other tests the way bug-234204's `/tmp/.roko` did, but they pile up. From a run of main e440a3d02's test
binaries, each with an empty TMPDIR of its own:

- roko-agent-server lib: `roko-agent-server-tests/agent-<uuid>/log` (`features/logs.rs` writes under
  `std::env::temp_dir()`);
- roko-cli lib: `roko-agent-config-test-<pid>-<n>-<k>/roko.toml` (`agent_config.rs` tests) and an empty
  `roko-share/` (`share.rs` uses `temp_dir().join("roko-share")`);
- roko-learn lib: `daimon/affect.json` in TMPDIR itself. The runtime-feedback tests open `LearningRuntime` with
  `LearningPaths::under(tmp.path())`, a temp directory as the learn root, and `affect_state_path` takes that root's
  parent, TMPDIR, as the `.roko` directory;
- roko-serve lib: `roko-feedback-<uuid>/.roko/learn/…` (`feedback.rs` tests) and
  `roko-template-mcp/mcp-template-<uuid>.mcp.json` (`dispatch.rs` writes the template MCP config there);
- roko-serve `workspaces_persistence`: `recreate-test-<ms>/.roko/…` and `restart-test-<ms>/.roko/`.

On this machine `/tmp/roko-501/` also holds 164 empty per-workdir directories: `state_hub_ipc`'s short socket
directory for a long workdir path is created per workdir and never removed, and every test temp dir is a new one.

## Why it matters

Goal tooling. Litter in TMPDIR hides real leaks in a probe, and the `daimon/affect.json` case is a test writing
outside its own temp directory.

## Plan

1. Tests: use `tempfile::tempdir()` and keep it alive, or remove what they create; give the runtime-feedback tests
   a `<tmp>/.roko/learn` learn root.
2. Production (`roko-share`, `roko-template-mcp`, the socket directories): decide whether each should be cleaned up
   or live elsewhere.

## Done when

The binaries above, run with an empty TMPDIR, leave nothing there.
