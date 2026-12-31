+++
id = "bug-66b90f"
kind = "bug"
title = "The portal never read its plan list, tasks, source or validation again after changes outside it (a terminal, Hermes, an editor, a git pull, a reset ring), and its editor saved over a file changed on disk"
status = "done"
triage = "verified"
severity = "p2"
goal = "visibility"
size = "M"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "15b693de9"
source = "audit portal PORTAL-06 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-06"
anchors = ["apps/portal/src/hooks/useStateHubSSE.ts", "apps/portal/src/api/queries.ts::invalidatePlanFiles", "apps/portal/src/components/stage/SourceEditor.tsx", "apps/portal/src/api/queryClient.ts"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'export function invalidatePlanFiles' apps/portal/src/api/queries.ts && test -f apps/portal/src/hooks/useStateHubSSE.test.tsx && grep -q 'changed-on-disk' apps/portal/src/components/stage/SourceEditor.tsx && cd apps/portal && npx vitest run src/hooks/useStateHubSSE.test.tsx src/components/stage/SourceEditor.test.tsx"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:22:55Z"
commit = "3d575cd33"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "queries.ts invalidatePlanFiles marks the plan list and each plan tasks, source and validation stale; useStateHubSSE calls it for a plan write, plan_set_loaded, run_completed and every snapshot after the first (gap frames, reset rings); the four reads refetch on window focus; SourceEditor keeps the text its edits started from, follows the file when there are no edits, shows a changed-on-disk notice (Load the file, Save anyway) under unsaved edits, and reads the file again before a save, which goes ahead only while the file still says that text. Red first: on the old hook useStateHubSSE.test.tsx failed 3 of 6 (run end, plan-set load, gap snapshot; plan writes already invalidated) and the 5 new SourceEditor on-disk tests failed on the old editor; all pass. At 3d575cd33 (exported tree): tsc clean, 87 test files 808 tests pass; at the branch tip npm run lint is clean and the item verify passes in full."
+++

## Problem

The portal's reads of the plans' files (the plan list, a plan's tasks, source and validation) were never read
again because of anything that happened outside the portal. The query client defaults said `staleTime: 30_000`
("SSE keeps it current") and `refetchOnWindowFocus: false` ("SSE makes polling unnecessary"), but the event stream
feeds the run state, not these caches: the only event-driven invalidation was for plan writes (`isWriteEvent` in
`useStateHubSSE`). PlanList is always mounted, so staleness never triggered a read. A plan written in a terminal or a
`git pull`, a `tasks.toml` edited in an editor, a plan deleted, a run that ended, or a gap snapshot / reset ring
(the run state replaced) left the plan list, tasks, source and validation as they were until a full reload.

The editor made it worse: it seeded its text once and marked itself dirty against the latest source read, and its
save wrote the editor's text with no look at the file, so a save replaced whatever had changed on disk since the
editor opened.

## Why it matters

Goal visibility: the portal must show the plans as they are. Saving over a change made elsewhere loses work
silently.

## Where

- `apps/portal/src/hooks/useStateHubSSE.ts` (the stream's `apply` and `replace`).
- `apps/portal/src/api/queries.ts` (`invalidatePlanFiles`, `planFilesChangedBy`, `readPlanSource`, the plan reads'
  `refetchOnWindowFocus`), `apps/portal/src/api/queryClient.ts` (the comment).
- `apps/portal/src/components/stage/SourceEditor.tsx` (the editor's base text, the changed-on-disk notice, the
  save-time check).

## Current state

Re-checked at c95f4bfc7: as described. Serve publishes no event for file changes and does not tail CLI runs, so
events reach the portal only from serve's own runs and writes.

## Plan

1. `invalidatePlanFiles` marks the plan list and every plan's tasks, source and validation stale (other plan reads
   are keyed by run stamps and are read again when runs start and end). `useStateHubSSE` calls it for a plan write,
   `plan_set_loaded` and `run_completed`, and for every snapshot after the page's own first one (a gap, a reset
   ring, a restarted serve).
2. The four plan-file reads refetch on window focus (`'always'`): plans come and go on disk while the portal sits in
   another window.
3. The editor keeps the file's text its edits started from. With no edits it follows the file; under unsaved edits
   a changed file shows a notice (path, "changed on disk since you opened it") with Load the file / Save anyway. A
   save reads the file again first (`readPlanSource`) and goes ahead only while it still says what the edits started
   from.
4. Also in SourceEditor, agreed with the r4-portal-guard worker (PORTAL-12): the save-side "older server" 404/405
   branch and its notice are gone; the load-side one stays for PORTAL-12.

## Done when

- `src/hooks/useStateHubSSE.test.tsx` (a run ending, a run loading its plans, a plan write and a gap snapshot read
  the plan list and the open plan's tasks again; the first snapshot and in-plan events read nothing) and the
  "SourceEditor and the file on disk" tests in `SourceEditor.test.tsx` pass; both failed before the change.
- The `[[verify]]` passes; the portal's typecheck and full test suite pass.

## Notes

- Source: `tmp/refactor-2026-12-09/r4/audit/portal.md` PORTAL-06 (refactor round 4, 2026-12-30).
- A serve-side file watcher for `plans/` (the TUI has one, `crates/roko-cli/src/tui/fs_watch.rs`) would catch
  on-disk changes while the portal is focused; focus refetch and the run events cover the common paths without it.
- The save-time check is client side: a write that lands between its read and the save's PUT is not caught.
