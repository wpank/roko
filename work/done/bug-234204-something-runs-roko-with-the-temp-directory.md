+++
id = "bug-234204"
kind = "bug"
title = "Something runs roko with the temp directory itself as its workspace: a stray /private/tmp/.roko (roko.log: roko plan generate with cwd /private/tmp) failed 9 tui tests for any TMPDIR under /private/tmp; the writer, likely a test, is not found yet"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-agent"]
created = 2026-11-19
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "0ad820156"
source = "round v8 lead and roko-recovery, 2026-11-19: the stray directory, moved by the lead"
discovered_from = "agent:roko-recovery (round v8, 2026-11-19)"
anchors = ["crates/roko-agent/src/immune_evidence.rs::check_immune_root", "crates/roko-agent/src/tool_immune.rs::check_tool_control", "crates/roko-agent/src/dispatcher/mod.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-0e081d", "bug-5971dc", "bug-6f70e8", "bug-d5cddf"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'fn check_immune_root' crates/roko-agent/src/immune_evidence.rs && ! grep -qF 'ToolContext::testing(\"/tmp\")' crates/roko-agent/src/dispatcher/mod.rs crates/roko-agent/src/tool_loop/mod.rs crates/roko-agent/src/openai_compat_backend.rs crates/roko-agent/src/testutil.rs && grep -rqw 'fn the_temp_directory_itself_is_refused_as_an_immune_root' crates/roko-agent/src && cargo test -p roko-agent --lib -- immune_root && cargo test -p roko-agent --test contracts --test role_tools --test safety_integration"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T16:17:08Z"
commit = "0ad820156"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-09T14:24:19Z"
forced = false
evidence = "Every writer of the stray /private/tmp/.roko found and fixed (0ad820156). A probe of main e440a3d02 ran all 241 test binaries one at a time with an empty TMPDIR and HOME each: no suite left a .roko in its TMPDIR itself; the /private/tmp writers were all roko-agent tests that dispatched a tool or ran a tool loop under a literal /tmp workspace (dispatcher, tool loop, openai_compat_backend, the tool-loop agents, one contract test, one MCP handler test, testutil, and the contracts, role_tools and safety_integration integration tests), matching the 2026-12-07 strays. Each now uses a temp dir of its own. Guard: check_immune_root in roko-agent immune_evidence.rs refuses a missing root, the filesystem root, or the system temp directory itself, and every immune ledger opens through immune_ledger_transaction; a tool call under such a root fails closed and says why. Red first: the 3 new tests failed on main code, and the guard alone failed 27 tests naming the writers. After: roko-agent 2649 tests pass, cargo test --workspace 18189 passed 0 failed, and no .roko is left in TMPDIR itself. The 2026-11-19 roko.log writer (roko plan generate in /tmp) was not in the test suite. Follow-ups filed: bug-5971dc, bug-6f70e8, bug-d5cddf."
+++

## Problem

A `.roko` workspace appeared directly in `/private/tmp`, the root of the default temp directory on macOS. Its
`roko.log` showed `roko plan generate` running with `/private/tmp` as its working directory, at 12:00:49Z on
2026-11-19. Its `.roko/immune/tool-controls.json.lock` was dated 2026-11-18 13:36, so something wrote there on two
days. The likely writer is a test that uses the temp directory itself as its workspace, instead of a temp directory of
its own.

While it was there, 9 of roko-cli's tui tests failed for any TMPDIR under `/private/tmp`. A test workspace under such a
TMPDIR found the stray `.roko` above it. The round v8 lead moved the directory on 2026-11-19. CI is not affected.

## Why it matters

Goal tooling. A test that writes outside its own temp directory leaves state that later tests, and later runs, pick
up. Here it made a correct test suite fail on one machine.

## Ruled out (2026-11-19, main c4f45d4eb)

Each suite below ran with an empty TMPDIR of its own, and only what it left behind was listed. None left a `.roko`
in TMPDIR itself:

- roko-cli's `tests/safety_funnel.rs`, whose RunConfig test uses `std::env::temp_dir()` as its workdir. It left
  nothing.
- roko-std's lib tests, whose bash-tool tests use `ToolContext::testing(std::env::temp_dir())`. They left nothing.
- roko-gate's lib tests. They left only the check environment's empty, read-only `roko-check-gh-<pid>-…` directory.
  One is made per process (`roko_core::child_env::check_gh_config_dir`) and never removed. That is by design, but it
  piles up in TMPDIR.
- roko-acp's lib tests. They left only the temp directory that bug-0e081d describes. That is a `.tmpXXXX/.roko`, not
  a `.roko` in TMPDIR itself.

## Plan

1. Run the remaining suites the same way, with an empty TMPDIR each and a check for `$TMPDIR/.roko` afterwards:
   - roko-cli's lib, bin and integration tests;
   - the other crates;
   - the Hermes plugin's pytest, which starts roko.
2. Give the test that writes it a temp directory of its own.

## Done when

No suite leaves a `.roko` in its TMPDIR. A check that fails when one does is wired into the test harness.

## Notes

2026-11-19 (roko-recovery): one writer found. The stray `/private/tmp/.roko` came back today at 19:18, holding only
`immune/tool-controls.json.lock`, during a run of roko-agent's lib tests with TMPDIR set elsewhere. Those tests run tools
under `ToolContext::testing("/tmp")`, a literal `/tmp` workspace:
- `dispatcher/mod.rs` (about ten tests);
- `openai_compat_backend.rs`;
- `dispatcher/production_safety_chain.rs`;
- `testutil.rs`.

The tool dispatch's immune check opens `<workspace>/.roko/immune/tool-controls.json` with a lock file, so it creates
`/tmp/.roko/immune/` for any TMPDIR. The fix: those tests use a temp directory of their own. The `roko plan generate`
in `roko.log` came from another writer, not found yet.

2026-12-09 (W2, refactor round): every writer found and fixed. All 241 test binaries of main e440a3d02 ran one at a
time, each with an empty TMPDIR and HOME of its own and its package dir as cwd. None left a `.roko` in its TMPDIR
itself. The `/private/tmp` writers were all roko-agent tests that dispatch a tool, or run a tool loop, under a
literal `/tmp…` workspace, through the immune check above:
- lib: the dispatcher's tests (31), the tool loop's tests and their helpers (29), `openai_compat_backend`'s (5), the
  `ToolLoopAgent` and Perplexity tool-loop agents' (7, `with_worktree_path("/tmp")`),
  `safety::contract::tests::max_tool_calls_per_turn_counts_dispatched_tools` (`/tmp/contract-tests`),
  `mcp::handler::tests::mcp_handler_resolver_routes_calls_through_dispatcher` (`/tmp/mcp-handler-resolver`), and
  `testutil`'s parity harness;
- integration: `tests/contracts.rs` (`/tmp/ux26-contracts`), `tests/role_tools.rs` (`/tmp/ux27-role-tools`) and
  `tests/safety_integration.rs` (`/tmp`, the `/private/tmp/.roko` itself).

They match the strays of the 2026-12-07 run: `/private/tmp/.roko`, `contract-tests`, `mcp-handler-resolver`,
`ux26-contracts` and `ux27-role-tools`, each holding only `.roko/immune/tool-controls.json.lock`. Many of these tests
passed whatever the immune check did, so they wrote there silently. `production_safety_chain.rs`'s and the safety
layer's `/tmp` contexts only evaluate hooks and policies, never reach the dispatcher, and write nothing.

The 2026-11-19 `roko.log` (`roko plan generate` with cwd `/private/tmp`) did not come from the Rust test suite: no
binary wrote a `roko.log` or a `.roko` into its TMPDIR, and no test runs roko with a temp cwd. It was most likely a
`roko plan generate` run by hand or by a harness from `/tmp`.

The guard: `check_immune_root` refuses an immune root that does not exist, the filesystem root, or the system temp
directory itself (`/tmp` or `$TMPDIR`), and every immune ledger opens through `immune_ledger_transaction`, which
checks it. A tool call under such a root fails closed and says why, so a test that dispatches under `/tmp` fails
instead of writing there. Found on the way and filed: bug-5971dc (tests write `.roko` into their crate directory),
bug-6f70e8 (roko-serve's and roko-cli's late writes recreate temp workspaces, bug-0e081d's class) and bug-d5cddf
(other TMPDIR litter).
