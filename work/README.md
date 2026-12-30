# work/ — roko's task tracker

Every piece of open work on roko (bugs, gaps, regressions, findings, specs, decisions) is one markdown
file in `work/items/`. Each file says what is wrong, why it matters, where the code is, and how to prove it
is fixed. Any agent or person can start here with no other context, pick a task, do it, and close it.
Several agents can do this at the same time.

This folder replaces `tmp/backlog/` and `.roko/GAPS.md`, which are frozen. Their history is in `work/history/`.
The tool is `python3 tools/work.py` (run it from the repo root; `--help` lists every command).

## For agents: picking up and doing a task

1. **Get the big picture.** `work/goals.toml` lists the active goals, most important first. `work/NOW.md`
   shows the top open items of each goal. `work/DRIFT.md` lists items whose recorded state may be out of date.
2. **Pick.** Run `python3 tools/work.py next`. It returns the highest-priority open item that nobody has
   claimed, that is not on hold, whose dependencies are closed, and whose files do not overlap work already
   in progress. `next --n 4` returns four items that can run side by side; `--goal core` limits it to one goal;
   `--max-size M` skips large items.
3. **Claim it** before touching code:
   `python3 tools/work.py claim <id> --by "<who you are>" --branch work/<id>`.
   A claim is a small file in the main checkout's `.roko/work-claims/`. It is shared by every worktree and never
   committed. `claim` takes a lock and refuses an item whose files overlap a live claim (one on the same branch
   excepted) or a file another worktree is changing, or whose dependencies are still open; `--force` claims it anyway
   and says what it overrode. A claim expires by the size it was claimed at, counted from its last renewal: S after
   8 hours, M 24, L 72 (24 when the item has no size). Renew one you hold with
   `python3 tools/work.py claim <id> --renew --by "<who you are>"`. `tools/work.py claims` lists the claims and changes
   nothing; `claims --prune` drops the claims of closed items. The work skills also pass `--executor`, `--via` and
   `--size`; `close` copies them into `[closed]`.
4. **Work in your own worktree and branch**, never in the main checkout:
   `git worktree add ../roko-work-<id> -b work/<id>` (from the current working branch). If you were started in
   a worktree already, `git switch -c work/<id>` there. Rust: give this worktree its own `target/`. Never
   export a `CARGO_TARGET_DIR` that points at another checkout's: cargo names a workspace crate's build alike
   in every checkout, and treats a cached build as fresh for any checkout whose sources are all older than it —
   even one that never produced it. A shared target dir can therefore let a check pass code that does not
   compile; that is bug-be2a53 (fixed on the gate side for roko's own checks, `work/done/`), and it still applies
   in full to a worker's own manual `cargo` commands, which no gate stands between. To start warm instead of
   cold, clone a recent build with an APFS copy-on-write copy — `cp -c -R <recent>/target ./target`, after
   checking there is enough free disk — and delete the clone once the work is done; a safe, automatic version of
   this is gap-7c3e13 (still open). Run cargo through the shared limiter when the round has one set up
   (`tmp/hermes-roko-v5/tooling/heavy.sh cargo cargo <command…>`), and either way run at most 4-5 Rust workers at
   once: with separate target dirs this bounds machine load, not cargo's lock on one shared dir.
   Portal (`apps/portal`): symlink `node_modules` from the main checkout instead of installing.
5. **Read the item fully.** If its body lacks the sections of the template below, or is too thin to act on,
   rewrite it first from the code and the documents named in `source` / `discovered_from`, keeping the old
   text under a final `## Original notes` heading. A clear item is part of the work.
6. **Do the work.** Keep to the item. If you find another problem, file it as a new item
   (`tools/work.py new …`) instead of fixing it on the side.
7. **Done means the item's `[[verify]]` command passes.** If the item has none, write one first: it must fail
   before your change and pass after it (see "Verify commands").
8. **Commit on your branch** with `Closes: <id>` as the last line of the message. Then record the closure and
   commit the item file:
   `python3 tools/work.py close <id> --commit HEAD --evidence "what changed, where, and which check proves it"`.
   Do not run `render` or commit the generated views (`NOW.md`, `STATUS.md`, `EPICS.md`, …) on your branch:
   every branch would conflict on them. They are regenerated in the main checkout after merging. Your claim stays
   until the closed item is merged.
9. **Merge.** In batch mode the orchestrator merges your branch (below). Working alone, merge it yourself the
   same way.

## Parallel work

- **Batch:** one session runs `/work-batch N` (a Claude Code skill in `.claude/skills/`). It picks `next --n N`,
  claims the items, gives each to an agent in its own worktree, and merges the branches that pass.
- **Independent sessions:** any number of sessions run `/work-next`. Each claims one item and does steps 3-9.
- **One writer at a time per checkout:** every command that changes items or the views (`new`, `close`, `sync`,
  `park`, `unpark`, `tidy`, `retire-verify`, `apply-verdicts`, `render`) holds the checkout's item lock
  (`.roko/work.lock`) from its first read to its last write, so the commit hook's `sync` and a worker's `close` never
  overwrite each other. Every file is replaced whole, and a move renames the item, so it is never in two folders.
- **No collisions:** `next` never hands out an item that is claimed, never two items whose anchors point at
  the same file, and never an item anchored on a file that another worktree is changing (committed on its branch
  since it forked, or uncommitted; `work/` and build output excepted). The skip reasons name that worktree;
  `--ignore-worktrees` turns the scan off. Items with no file anchors have an unknown footprint, so `next` flags them.
- **Git rules for workers and the orchestrator** (decided by Will, 2026-09-29):
  - Workers commit only on their own branch `work/<id>`, in their own worktree.
  - The orchestrator merges passing branches into the current working branch of the main checkout with
    `git merge --no-ff work/<id>`, without asking each time. It never merges into `main` and never pushes.
  - Several sessions merge and commit in the main checkout, so every merge or commit there runs under the shared
    lock, after checking that no merge is in progress, and stages explicit paths only (never `git add -A` or
    `git add work/`):
    `lockf -k -t 900 "$(git rev-parse --git-common-dir)/roko-merge.lock" bash -c 'test ! -e "$(git rev-parse --git-path MERGE_HEAD)" && git merge --no-ff work/<id> -m "…"'`
    (macOS `lockf`; on Linux use `flock -w 900` with the same lock file). Workers committing in their own
    worktree do not need the lock.
  - After each merge, re-run the item's `[[verify]]` on the merged tree. If it fails, stop merging and report.
  - The main checkout may have other sessions' uncommitted changes. Never stash, reset, restore, force or check
    out anything there. If git refuses a merge because of local changes or a conflict, run `git merge --abort`
    (only for a conflict you caused) and report the branch as not merged.
  - Do not delete worktrees or branches after merging. Will removes them.
- **Checks:** a worker's branch counts as done when the item's `[[verify]]` passes (Will's choice, 2026-09-29).
  The full `cargo fmt` / `clippy` / `cargo test --workspace` suite from CLAUDE.md is still required before
  anything is pushed.

## Big picture and priority

- `work/goals.toml` (hand-edited): the active goals, highest priority first. An item joins a goal with
  `goal = "<key>"`; items without a goal are "later".
- Within a goal, items are ordered by `rank` (optional, lower first), then severity (p0 first).
- `hold = "reason"` takes an item out of `next` and NOW.md until someone removes the line. Use it for
  "not now" decisions.
- `size = "S" | "M" | "L"` (optional): S is under an hour, M about a day, L several days.
  Batches prefer items that fit.
- `lane = "<key>"` (optional): what can run side by side, from `work/lanes.toml` (hand-edited; Will sets the caps).
  Each lane lists the paths its items touch, how many agents it takes at once (`max`) and an optional shared `pool`
  (such as the four Rust builders on the cargo lock). `next --lane L` picks one lane; `next --mix "rust-hot=1,paper=2"`
  fills a quota per lane. Both stop at a lane's `max` and its pool's cap, counting live claims. Items without a lane
  are in the uncapped lane `none`. `check --lint` lists items whose anchors fall outside their lane's paths.
- `parent = "<spec id>"` (optional): the epic the item belongs to; it must be a `kind = "spec"` item.
- `milestone = "MS0" … "ME"` (optional): one of `lanes.toml`'s milestones; within a goal, `next` takes earlier
  milestones first, then `rank`, then severity.
- Decisions and questions (`kind = "decision" | "question"`) need Will. `next` skips them; they are listed in
  `DECISIONS.md`.

## Layout

```
work/
  README.md                 this file
  goals.toml                hand-edited: active goals, highest priority first
  lanes.toml                hand-edited: lanes (paths, agents at once, pools) and milestones
  items/<id>-<slug>.md      one file per open item (tracked, public): status open, in_progress or blocked
  done/<id>-<slug>.md       finished items (status done), with their [closed] evidence
  closed/<id>-<slug>.md     items closed without being done (status wontfix or superseded)
  parked/<id>-<slug>.md     parked items: not planned, kept for search (see "Parking")
  NOW.md                    GENERATED — what to work on next: the top items of each goal
  STATUS.md                 GENERATED — open items by subsystem, recently closed
  DRIFT.md                  GENERATED — open items whose recorded state may be out of date
  CLAUDE-OPEN.md            GENERATED — p0/p1 open items
  DECISIONS.md              GENERATED — open decisions and questions
  EPICS.md                  GENERATED — per epic, its children closed out of total, open ones by lane, the next one
  TRIAGE.md                 GENERATED — imported items not yet verified against current code
  history/                  frozen records (old GAPS.md sections, migration summary)
  telemetry/                the development record: events, harvest, metric definitions, rollup and manifests
                            (not for workers; see telemetry/README.md)
  ci-failures.jsonl         append-only: every CI test failure and failed job, kept after GitHub drops the logs
                            (tools/ci_failures.py; see rule 8 below)
.roko/work-local/items/     same format, untracked: private/local items (e.g. application-specific work)
.roko/work-claims/          untracked: who is working on what right now
```

Regenerate the views with `python3 tools/work.py render` after changing items, and validate with
`python3 tools/work.py check` (`check --lint` also lists weak verify commands). To look without changing anything:
`list [--goal G] [--lane L] [--kind K] [--status S] [--parent ID]` prints one line per item, `show <id>` an item with
its children, dependents, claim and verify commands, and `status` the open, claimed and done counts by goal, lane and
epic; each takes `--json`.

## Item format

Markdown with TOML front matter between `+++` lines.
`python3 tools/work.py new --kind bug --title "…" --source "…" --anchor path::symbol --verify "cargo test -p … name"`
creates one with the body template filled in. A gap, bug or regression needs at least one `--anchor` and one
`--verify` (or `--no-verify-yet`); `--dry-run` prints the item without writing it.

```toml
+++
id = "gap-7f3a2c"                 # <prefix>-<6 hex>; see "IDs"
kind = "gap"                      # gap | bug | regression | finding | decision | spec | question
title = "Job cancellation returns 500"
status = "open"                   # open | in_progress | blocked | done | wontfix | superseded | parked
triage = "verified"               # verified (checked against code on last_verified) | unverified (imported, not yet checked)
severity = "p2"                   # p0 (broken core loop / security) … p3 (polish)
goal = "core"                     # optional: a key from goals.toml; open items without a goal are "later"
rank = 1                          # optional: pin the order within a goal (lower first)
size = "M"                        # optional: S | M | L
lane = "rust-cold"                # optional: a lane from lanes.toml
parent = "spec-e9d7ec"            # optional: the epic (a spec item) this item belongs to
milestone = "MS1"                 # optional: one of lanes.toml's milestones
hold = "Waiting for the auth redesign"   # optional: keeps the item out of `next` and NOW.md
subsystem = ["roko-serve/jobs"]   # crate or crate/area; used to group STATUS.md
created = 2026-09-26
updated = 2026-09-28
last_verified = 2026-09-28        # omit if never verified
last_verified_rev = "d9e79e9d8"   # optional: the commit it was checked against (drift is measured from here)
source = "gaps-md#gap-2026-09-26" # where this item came from (provenance)
discovered_from = "plan:portal-programme/01-backend-plan-service#T09"   # optional: what surfaced it
anchors = ["crates/roko-serve/src/routes/jobs.rs::cancel_job_endpoint"] # path::symbol preferred; path:line allowed
doc = ""                          # kind = spec/decision: path to a long-form document
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[repro]]                         # optional: fails while the problem exists
command = "cargo test -p roko-serve --test job_lifecycle -- --include-ignored test_cancel_from_assigned_state"

[[verify]]                        # required to close as done: fails now, passes once fixed
command = "grep -rqw 'fn cancel_from_assigned_state' crates/roko-serve/ && cargo test -p roko-serve --test job_lifecycle cancel_from_assigned_state"
# superseded = "2026-10-16: …"    # done items only, set by `work.py retire-verify`: see "Retired verify commands"
# superseded_by = "7898493f2"     # the commit or item id that made the check obsolete

[closed]                          # filled when status leaves open: evidence of the transition
# at = 2026-10-02, commit = "abc1234", run_id = "graph-…", by = "plan:…#T03", evidence = "…"
# optional, from the claim (gap-0b9056): at_ts = "2026-10-02T09:15:00Z", executor = "claude-agent",
# via = "work-batch", size = "S", claimed_at = "…Z", model = "…", assist = "…", forced = false
+++
```

The anchors matter beyond navigation: `next` uses them to keep parallel workers apart, and `DRIFT.md` uses them
to notice when the code an item describes has changed.

### Body template

A worker with no other context must be able to act on the body alone. Use these sections, briefly for small
items:

- `## Problem`: what is wrong or missing, as observed: the symptom, how to see it, actual vs expected.
- `## Why it matters`: the goal it serves and what it unblocks or puts at risk; related item IDs.
- `## Where`: the code involved (the anchors, explained) and the entry point that reaches it.
- `## Current state`: what exists today, what is already partly fixed (with commits), what is known about the cause.
- `## Plan`: the suggested approach, step by step; if there is a real design choice, the options and trade-off.
- `## Done when`: observable acceptance criteria, including the `[[verify]]` command.
- `## Notes`: constraints (files not to touch, decisions already made, risky areas) and anything else to know first.

### Verify commands

A `[[verify]]` command must **fail while the problem exists and pass once it is fixed**. Common mistakes that
make it pass while the bug is still there:

- a pipeline ending in `| head`, which exits 0 whatever grep found;
- `cargo test -p <crate>` with no filter, which passes while the bug is present;
- a cargo test filter naming a test that does not exist yet: cargo exits 0 when nothing matches. Guard it with a grep
  for that test's own name: `grep -rqw 'fn <test_name>' crates/<crate>/ && cargo test -p <crate> <test_name>`;
- a filter for a test that the selected target does not compile (`--bin roko` for a test in roko-cli's lib), `--exact`
  with a bare name (it matches a test's whole path, `module::tests::name`), or a test built only on another OS;
- `! grep` over a file that does not exist: grep exits 2, and `!` turns that into success;
- grepping for the problem pattern instead of for the fix.

Mistakes that make it fail whatever is fixed: a command that `bash -n` refuses, a grep over a directory without `-r`,
a `--test` target that does not exist and that no `test -f` guard says the fix adds.

Prefer a named test that the fix adds, guarded as above, plus a static check where one is distinctive.
`python3 tools/work.py check --lint` flags all of these but the last of the first list, and `new` refuses them.

A cargo test step that runs no test passes, so `work.py verify` counts them. A whole run fails a `cargo test` (or
`cargo nextest run`) step whose test binaries report that no test ran, whatever cargo's exit code, and any run fails a
step that names a test, `--test` target or package that the source no longer has (read statically, without building).
A `--no-run` step (a compile check) and a `--doc` step (doc tests, which a crate may have none of) are exempt, and a
step whose output is piped or redirected away cannot be counted. `close` and `sync` refuse to close an item whose verify
names a test that does not exist, and `check` reports a done item's live verify that does, with `retire-verify` as the
fix.

A verify's static part is everything before its first heavy step: `cargo`, `npm`/`npx`/`pnpm`/`node`, `roko` or
`target/…`, `curl`/`gh`, `docker`/`podman`/`make`, a `deploy/*.sh` script, or a command run with the built binary
named in its environment (`VB_REQUIRE_REAL_ROKO=1`, `ROKO_BIN=…`). The step counts wherever the shell runs it: in a
loop, a subshell or `$(…)`, or behind `VAR=value`, `env -i`, `timeout -k 5 60`, `nice -n 10` or `xargs -n 1`.
`close`, `sync` and every `--static-only` run execute only the static part, so put the cheap checks first.

### Retired verify commands

A done item's `[[verify]]` records what proved the fix when it closed. A later change can delete or replace what it
checks (a feature removed, a document rewritten), and then the command fails although nothing regressed. Do not
delete or edit the command, and do not reopen the item: retire the verify.

```bash
python3 tools/work.py retire-verify <id> --index N --reason "why it can no longer pass" --by <commit or item id>
```

- `--index` counts the item's `[[verify]]` tables from 1, in file order (`show <id>` numbers them).
- It refuses unless the item is `done` and that verify fails now. A failing static part settles it, and so does a
  cargo test step that names a test, `--test` target or package that no longer exists; otherwise the whole command
  runs, and a cargo test step in it that runs no test fails it (`--static-only` refuses instead of running a cargo, npm
  or network step). A verify that reads untracked files (`tmp/`) gives its real answer only in the main checkout.
- It adds two keys to that table and changes nothing else but `updated`: `superseded = "<date>: <reason>"` (the day it
  was retired) and `superseded_by`, the commit (default: HEAD) or the item whose work made the check obsolete.
- `verify` prints `RETIRED <id>` for that entry instead of running it and does not count it as a failure. It lists
  apart the items whose every verify is retired, because nothing checks them any more.
- `check` requires both keys, well formed, on a retired entry, and refuses a retired entry on an item that is not
  closed: an open item's verify always runs.

When code only moved, retire the stale verify and add a new `[[verify]]` table that checks the new place, so the item
keeps a live check. When the fix itself broke, the verify is not stale: that is a regression (see the closure rules).

### IDs

`<prefix>-<first 6 hex of sha256("<kind>|<title>|<created>|<source>")>`; on collision use 8 hex.
Prefixes: `gap`, `bug`, `reg` (regression), `find` (finding), `dec` (decision), `spec`, `q` (question).
Hash IDs never collide across parallel agents or worktrees, unlike counters. File name: `<id>-<short-slug>.md`.

### Status and closure rules

- `open` → `done` requires evidence: the `[[verify]]` commands pass at a recorded commit, **or** a plan task
  declaring `closes = ["<id>"]` succeeded (record `run_id`). `tools/work.py close` fills `[closed]` and refuses
  if the static part of the verify command fails.
- `wontfix` / `superseded` require a reason in `[closed].evidence` (and `links.duplicate_of` or a pointer).
- A `done` item whose verify command later fails is reopened as `kind = "regression"` linking the old item, unless
  the check broke rather than the fix: when a later change removed or replaced what the verify checks, retire it
  instead (see "Retired verify commands"). `work.py verify --closed-since <date>` is the regression sweep.
- `triage = "unverified"` items (bulk imports) are listed in `TRIAGE.md` until someone checks them against the
  code and sets `triage = "verified"` and `last_verified`.
- Moving or renaming files is never closure: the `status` field is. The file follows its status: `close` moves a done item to `done/` and a won't-fix or superseded one to `closed/`, `park` and `unpark` move it to and from `parked/`, and `work.py tidy` moves any item that sits in the wrong folder (for example one closed by an older `work.py` on a branch). `check` reports a misplaced item.

## Keeping the graph current

Items go stale when work lands without anyone closing them: a big commit fixes three bugs and nobody updates
their files. Three layers prevent that.

1. **Close at the source.** When work finishes, the item is closed in the same flow:
   - workers close their item as step 8 above;
   - any commit with a trailer line `Closes: <id>` (or `Fixes:` / `Resolves:`), or whose subject starts with a
     closing keyword (`close <id>, …`, also behind a type prefix: `work: close <id>`), is picked up by
     `python3 tools/work.py sync`, which closes the item with that commit as evidence. A mention anywhere else
     in the message, such as "fixed <id>'s Tools line" or "this does not close <id>" in the body, closes nothing
     (bug-586260); `touched` and `drift` still report it;
   - a plan task with `closes = ["<id>"]` that passes its gates is picked up by `sync` from the Graph checkpoint
     (`.roko/state/graph/<plan>/checkpoint.json`), with the `run_id` as evidence.
   `sync` will not close an item whose verify command fails; it reports a conflict instead. The orchestrator
   runs `sync` after every batch.
2. **Drift is visible.** `render` writes `DRIFT.md` and a one-line summary at the top of `NOW.md`:
   - items a commit or passed plan task claims to close;
   - items whose anchored code no longer exists;
   - items whose anchored files changed since `last_verified_rev` / `last_verified`;
   - items mentioned in commits since then;
   - items not checked for 21 days.
   After merging someone else's branch, `python3 tools/work.py touched --rev <base>..HEAD` lists the open items
   it touched.
3. **Sweep what is left.** After each batch of merges or programme, and at least weekly, run `/work-sweep`.
   It re-checks the drifted items against the code with agents, one verdict per item, and applies the verdicts
   (`tools/work.py apply-verdicts`). Closed items keep their evidence; partly fixed items get a dated note that
   says exactly what remains.

## Parking

`parked` means "not planned": nobody has decided to act on the item, so it is not work. It is the
default for bulk imports and for audit findings nobody has picked up. Parked items live in
`work/parked/` with a `[parked]` table (`at`, `from_status`, `reason`). The views only count them.
They stay searchable with grep.

- Park: `tools/work.py park <id>… --reason "…"`. Revive: `tools/work.py unpark <id>…` restores the previous
  status and moves the file back to `items/`.
- Parking is not closure: a parked defect may still be real. Revive it, and verify it first, when it
  matters again.

## Rules for agents and humans

1. New gap / bug / finding → new item file (not prose in another document). Include at least one anchor,
   a body that follows the template, and a `[[verify]]` command whenever one can be written.
2. Audits and research stay as dated documents; each finding they contain becomes an item with
   `discovered_from` pointing at the document.
3. Plans reference items: `closes = ["gap-…"]` on the task that fixes them.
4. Code markers carry IDs: `TODO(gap-…)`, `#[ignore = "gap-…: reason"]`.
5. Commits that finish an item say `Closes: <id>`.
6. Never hand-edit the generated views: `NOW.md`, `STATUS.md`, `DRIFT.md`, `CLAUDE-OPEN.md`, `DECISIONS.md`,
   `TRIAGE.md`.
7. Status claims about roko do not go in CLAUDE.md or README — they come from here.
8. A test that fails in CI and then passes with no change to it gets a `bug-` item the same day, naming the test and
   citing the run id. After a red CI run, `python3 tools/ci_failures.py` records the failures in
   `work/ci-failures.jsonl` and lists the flake candidates, marking those that no item tracks yet
   (`CONTRIBUTING.md`, "CI").
