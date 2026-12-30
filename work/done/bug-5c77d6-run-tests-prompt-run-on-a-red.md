+++
id = "bug-5c77d6"
kind = "bug"
title = "run::tests::prompt_run_on_a_red_base_judges_only_new_failures fails under load in the full roko-cli lib suite (a red base's own failure is judged Unverified, as if the attempt touched no test) and passes alone"
status = "done"
triage = "verified"
severity = "p3"
goal = "golden-path"
size = "S"
subsystem = ["roko-cli/baseline-verify", "roko-std/checkout-tree"]
created = 2026-10-20
updated = 2026-12-31
last_verified = 2026-12-31
last_verified_rev = "107929b96"
source = "round-v7-roko-planner#flake"
discovered_from = "agent:roko-planner (round v7, bug-daa54e full suite)"
anchors = ["crates/roko-std/src/tool/builtin/checkout_tree.rs::snapshot_tree", "crates/roko-cli/src/graph_task_dispatch/diff_snapshot.rs::attempt_diff", "crates/roko-cli/src/run.rs::prompt_run_on_a_red_base_judges_only_new_failures", "crates/roko-cli/src/graph_task_dispatch/baseline_verify.rs::judge"]
links = { depends_on = [], blocks = [], related = ["bug-118d35"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_snapshot_leaves_roko_state_out' crates/roko-std/src/tool/builtin/checkout_tree.rs && grep -qF ':(exclude,glob)[.]roko/**' crates/roko-std/src/tool/builtin/checkout_tree.rs && cargo test -p roko-std --lib a_snapshot_leaves_roko_state_out && cargo test -p roko-cli --lib run::tests::prompt_run_on_a_red_base_judges_only_new_failures"

[closed]
at = 2026-12-31
at_ts = "2026-12-30T23:57:14Z"
commit = "107929b96"
forced = false
evidence = "Cause: checkout_tree::snapshot_tree (roko-std) hashed .roko/ wherever .gitignore lets it in, and git add died (fatal: unable to stat) on staging files of roko own atomic writes renamed away mid-add, so the screen diff and the changed files were lost under load and case 2 was judged Unverified; a production defect for any workspace not ignoring .roko/. Fix: the add leaves .roko/ out with the pathspec :(exclude,glob)[.]roko/** (a literal exclude makes git add exit 1 where .gitignore ignores .roko/) and keeps pathspec magic on. Evidence: a probe on main logged 33 snapshot failures, all on .roko/learn/provider-health.json.tmp.* or .roko/state/status.json.tmp.*; 12 copies x 4 rounds of the test failed 9 of 48 on main (twice) and passed 48 of 48 fixed (twice), load 18-32; a_snapshot_leaves_roko_state_out forces the failing order, red on main, green now. Verify passes (rcargo); roko-std all pass; roko-cli --tests 4418 passed 0 failed; full lib suite main vs fixed side by side, two rounds at load 44-75, 0 failed on both; clippy -D warnings and nightly fmt clean."
+++

## Problem

`run::tests::prompt_run_on_a_red_base_judges_only_new_failures` failed once in a full `cargo test -p roko-cli --lib`
run and passed when run alone straight after.

- The full run: branch work/bug-daa54e (5de243ec8 plus a planner change that touches neither `run.rs` nor
  `graph_task_dispatch/baseline_verify.rs`), through heavy.sh (`RUST_TEST_THREADS=4`), machine load about 100. Result:
  3895 passed, 1 failed, in 270 s.
- Alone, on the same build: 1 passed in 9.1 s.

Case 2 failed. The fake agent writes a syntax error into `synth/env.py`, and the test expects the settlement "failed
before this run too, but this task's to fix: test_env". Instead the step's output ends with:

```
[roko] 4 tests already failed before the change, and no other test ran and passed, so nothing verifies the change: add or edit a test that exercises it
```

So `judge` (baseline_verify.rs) returned `Judgement::Unverified`: `task_owns("test_env")` was false. Ownership comes
from `concerns_task(test, &text, &task.files)` or from `touched`, the test files among the attempt's changed files
(`self.changed_files(attempt_key)`). Under load, one of those was probably empty, but that hasn't been proven.

## Cause (2026-12-30)

The attempt's changed files were empty because a tree snapshot failed. `checkout_tree::snapshot_tree` (roko-std),
which the screen's diff takes before the agent runs (`record_diff_base`) and after it (`attempt_diff`), ran
`git add --all -- .` over the whole work tree, roko's own `.roko/` included: the test's workspace, like any workspace
that never ran `roko init`, does not ignore it. roko writes its state there throughout a run by atomic replacement
(`<file>.tmp.<pid>.<seq>`, synced, then renamed), and `git add` dies (`fatal: unable to stat`) on a file it listed
that is renamed away before it stats it. A failed snapshot leaves no base or no diff, `changed_files` empty, no
touched test, and case 2's own failure judged `Unverified`. Cases 0 and 1 settle the same with or without changed
files, so only case 2 failed. The busier the machine, the longer git and each staging file's sync take, and the more
often they overlap.

This is a production defect too, not only the test's: a real run in a workspace whose `.gitignore` lets `.roko/` in
loses the screen's diff checks, its changed files (a red base's own failure read as `Unverified`), the hand-back's
changed-nothing count, the audit's trees and best-try restores whenever a snapshot meets one of roko's own writes,
and every snapshot also copied roko's logs into the repository's object store.

## Why it matters

A red flake in the roko-cli lib suite costs every agent a rerun and a doubt. The judgement it covers matters too: if
the attempt's changed files can be missed under load, a real run on a red base could read "Unverified" instead of
"this task's to fix".

## Where

- `crates/roko-std/src/tool/builtin/checkout_tree.rs::snapshot_tree`: the snapshot every caller shares (the screen's
  diff, best try, the self-check reuse, the task checks' recorded tree).
- `crates/roko-cli/src/graph_task_dispatch/diff_snapshot.rs`: `record_diff_base`, `attempt_diff`, `changed_files`.
- `crates/roko-cli/src/graph_task_dispatch/baseline_verify.rs`: `judge`, `concerns_task`, `touched_tests`.
- `crates/roko-cli/src/run.rs`: the test (case 2).

## Plan

1. Reproduce: run `run::tests` with `--test-threads 8` (or the whole suite) a few times, and log `changed` and `touched`
   for case 2.
2. If the changed files come from git, check whether another test changes the process's cwd or env (GIT_DIR,
   GIT_WORK_TREE) at the same time.
3. Fix the cause. If it's the test's own isolation, fix that.

## Done when

A snapshot leaves roko's own state out, so nothing roko writes there can fail it: the `[[verify]]`, whose roko-std
test forces the failing order (a staging file git can list but not stat) and fails deterministically while the
snapshot still hashes `.roko/`, passes; and the test passes in the full roko-cli lib suite under load, before and
after compared.

## Notes

- Evidence: `tmp/hermes-roko-v7/roko-planner/flake-prompt-run-red-base.log` (the panic, the step output and the passing
  rerun).
- Found by roko-planner (round v7) while testing bug-daa54e; filed at the lead's request. No round-v7 agent owns
  baseline_verify.
- 2026-10-26 (roko-learnguard, the full lib suite of bug-cdd885 on main c39ddd6fb, heavy.sh, `RUST_TEST_THREADS=4`):
  - **It failed again, at another assertion.** `run.rs:1618`, "the prompt names the old failures": the fake agent's
    recorded prompt lacked the base-check note.
  - **The run:** 4044 passed, 1 failed.
  - **The same test binary, alone, passed** in 4.6 s.
  - **The log** is `tmp/hermes-roko-v7/roko-learnguard/logs/cdd885-chain.log`.
  - **So two different assertions fail under load.** That points at the test's shared state or its timing more than
    at `judge`.
  - **Correction (2026-12-30):** at c39ddd6fb, `run.rs:1618` is the settlement assertion
    (`assert!(output.contains(settlement), …)`), not the prompt one, which ends at :1615. It is the same failure as
    the others, not a second one.
- 2026-10-26 (roko-speed, chain49: gap-dc24dd's full lib suites on main f5045c0e6, heavy.sh, `RUST_TEST_THREADS=4`):
  - **It failed again, as first reported.** Case 2 ended `Unverified` ("4 tests already failed before the change,
    and no other test ran and passed") instead of "this task's to fix: test_env".
  - **The run:** 4044 passed, 1 failed. The change under test adds only a `cold_verify: false` field to a
    `TaskMeta` literal in `run.rs` and leaves `baseline_verify.rs` alone.
  - **The same build, alone, passed twice** (4.5 s and 4.2 s; `tmp/hermes-roko-v7/roko-speed/logs/chain49b.log`).
  - **The log** is `tmp/hermes-roko-v7/roko-speed/logs/chain49.log.tests`.

2026-12-22 sweep (main 0fce7fe60): unchanged. The test is at run.rs:1385; judge is at baseline_verify.rs:440, the changed-files read at :804, touched_tests at :1258. The only baseline_verify.rs change since filing (432310ce7) stops reading ROKO_FAST_MODE from the environment in judge_against_baseline and prompt_base_checks; no test set that variable, so it does not explain the flake. Settling it still needs the full lib suite three times under heavy.sh.

2026-12-30 (round 4 wave 3, work/r4-flake-logs, on main 9d6877e56): found and fixed; the cause is above.

- **Reproduced.** Twelve copies of the test at once, four rounds, on main's code: 9 of 48 failed, every one case 2
  with this item's settlement (load 18 to 31; twice). A temporary probe (not committed) logged each failed snapshot
  git command: 33 of them, every one `git add --all -- .` dying with
  `fatal: unable to stat '.roko/learn/provider-health.json.tmp.<pid>.<seq>'` (25) or
  `'.roko/state/status.json.tmp.<pid>.<seq>'` (8): roko's provider-health and run-status writes, staged beside
  their target and renamed away while git read the tree.
- **Forced, without timing.** A staging file git can list but not stat (its directory readable, not searchable) fails
  `git add --all` every time with that `fatal: unable to stat`; a shell loop of atomic writes into an untracked
  `.roko/` failed 93 of 300 such adds.
- **Fixed** in `snapshot_tree` (roko-std `checkout_tree.rs`): the add leaves `.roko/` out with the pathspec
  `:(exclude,glob)[.]roko/**`, and the snapshot's git keeps pathspec magic on whatever `GIT_LITERAL_PATHSPECS` says.
  The glob's `[.]` matters: a literal `:(exclude).roko` makes `git add` exit 1 where `.gitignore` already ignores
  `.roko/` ("The following paths are ignored by one of your .gitignore files"), which failed every snapshot of an
  initialized workspace; the full lib suite caught that in a first version
  (`a_green_run_tests_on_the_final_tree_is_not_run_again`, `a_hand_back_that_changes_nothing_…`).
- **After.** The same stress: 48 of 48 passed (twice, load 17 to 32). roko-std's `a_snapshot_leaves_roko_state_out`
  is red on main (the snapshot is `None`) and green with the fix, in a workspace that ignores `.roko/` and in one that
  does not.
- **Follow-up.** Another writer's file vanishing mid-snapshot, as a sibling task's `sed -i` in a shared tree, still
  fails a snapshot: bug-282b00.
