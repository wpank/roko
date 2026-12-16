+++
id = "bug-d5cddf"
kind = "bug"
title = "Tests and two production paths leave files in TMPDIR that nobody removes: agent-server logs, agent-config dirs, roko-feedback and recreate-test workspaces, roko-share, roko-template-mcp, a daimon/affect.json in TMPDIR itself, and empty /tmp/roko-<uid> socket dirs"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-agent-server", "roko-cli", "roko-learn", "roko-serve"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "5e723f2f6"
source = "W2's TMPDIR probe of main e440a3d02's 241 test binaries (refactor round, 2026-12-09)"
discovered_from = "agent:W2 (refactor round 2026-12-09), while fixing bug-234204"
anchors = ["crates/roko-agent-server/src/features/logs.rs", "crates/roko-learn/src/runtime_feedback/mod.rs::affect_state_path", "crates/roko-cli/src/state_hub_ipc.rs::short_socket_dir"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-234204"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_recorder_keeps_its_affect_state_inside_its_root' crates/roko-learn/src && grep -q 'fn remove_bound_socket' crates/roko-cli/src/state_hub_ipc.rs && grep -q 'struct TemplateMcpConfig' crates/roko-serve/src/dispatch.rs && cargo test -p roko-learn --lib a_recorder_keeps_its_affect_state_inside_its_root && cargo test -p roko-cli --lib daemon_socket_binds_under_a_deep_workdir && cargo test -p roko-serve --lib template_mcp_config_filters_requested_servers && cargo test -p roko-agent-server --lib features::logs && d=$(mktemp -d) && TMPDIR=$d cargo test -p roko-agent-server --lib features::logs && [ -z \"$(ls -A \"$d\")\" ]"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T17:54:41Z"
commit = "5e723f2f6"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T15:15:48Z"
forced = false
evidence = "6f7d414f6, bb60ad15e, 5e723f2f6. Production: a template dispatch writes its filtered MCP config to serve .roko/runtime/template-mcp, 0600, and a TemplateMcpConfig guard removes it after the run (was temp_dir()/roko-template-mcp, never removed); a deep workspace short socket directory /tmp/roko-<uid>/<hash> is removed with its last socket (state_hub_ipc::remove_bound_socket, used by the StateHub, daemon and inject sockets; a bind remakes it if needed). Tests: affect_state_path keeps a non-project root affect state inside the root (was daimon/affect.json in TMPDIR itself); agent-server logs tests and serve feedback tests use tempdirs. Red first on 7af3bd6a6: a_recorder_keeps_its_affect_state_inside_its_root and the daemon and inject deep-checkout tests failed. After: a probe of all 226 test binaries, each with an empty TMPDIR, finds none of these files; roko-cli agent-config and roko-share writers and the workspaces_persistence test were already gone; the per-process roko-check-gh dir stays by design (bug-234204)."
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

## Notes

2026-12-16 (R2-8, refactor round 2): fixed, checked with the TMPDIR probe of every test binary (empty TMPDIR each):

- roko-agent-server: `features::logs` tests logged under `temp_dir()/roko-agent-server-tests`; they now log to a
  `tempdir()` each.
- roko-learn: `affect_state_path` took the parent of any learning root as the `.roko` directory, so a recorder opened
  on a root of its own (`LearningRuntime::open_under`, the tests') wrote `daimon/affect.json` beside it, into TMPDIR
  itself. A project's root (`.roko/learn`) keeps `.roko/daimon/affect.json`; any other root keeps it inside
  (`a_recorder_keeps_its_affect_state_inside_its_root`, red on 7af3bd6a6).
- roko-serve: `feedback::tests` use `tempdir()`. The template MCP config (production) was written to
  `temp_dir()/roko-template-mcp/` and never removed; it is now written to serve's `.roko/runtime/template-mcp/`,
  0600 (an MCP server's entry can carry credentials), and removed once the agent's run is over
  (`TemplateMcpConfig`).
- The short socket directories `/tmp/roko-<uid>/<hash>` (production): the StateHub, daemon and inject sockets'
  cleanup now removes the directory with its last socket (`state_hub_ipc::remove_bound_socket`), and a bind that
  finds it removed by another process of the workspace makes it again (red on 7af3bd6a6: the daemon and inject
  deep-checkout tests found the directory left).
- Already gone at 7af3bd6a6: roko-cli's `roko-agent-config-test-*` and `roko-share/`, and roko-serve's
  `workspaces_persistence` test.

Left by design: the per-process `roko-check-gh-<pid>-…` directory (`roko_core::child_env::check_gh_config_dir`).
