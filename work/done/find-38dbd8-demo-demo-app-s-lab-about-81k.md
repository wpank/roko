+++
id = "find-38dbd8"
kind = "finding"
title = "demo/demo-app's /lab (about 81k lines of legacy pages, decision 9301) is deleted; the showcase and its passphrase login are all the demo app holds"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "L"
subsystem = ["demo-app"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "d1650d37e"
source = "tmp/refactor-2026-12-09/audit/portal.md PORT-16 (portal audit, refactor round 2026-12-09); Will's decision of 2026-12-10"
discovered_from = "agent:audit-portal (refactor round 2026-12-09)"
anchors = ["demo/demo-app/src/main.tsx", "demo/demo-app/src/components/TopNav.tsx", "demo/demo-app/src/components/AppShell.tsx"]
links = { depends_on = [], blocks = [], related = ["find-83dd18"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e demo/demo-app/src/pages/Landing.tsx && test ! -e demo/demo-app/src/lib/workflow-api.ts && test ! -e demo/demo-app/src/components/PrdPipelinePanel.tsx && test ! -e demo/demo-app/src/app/bootstrap.ts && ! grep -rqE '/lab([^a-z]|$)' demo/demo-app/src && test -f demo/demo-app/e2e/showcase/navigation.spec.ts && cd demo/demo-app && npm ci --no-audit --no-fund && npm run build"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T19:30:16Z"
commit = "d1650d37e"
forced = false
evidence = "d1650d37e deletes the lab: 462 unreached src files, the legacy e2e specs and Playwright project, bootstrapTransport, the lab nav, three/motion/xterm. main.tsx routes only the showcase and /login, with a catch-all to the overview. Checked: npm ci and npm run build pass; playwright --project=showcase-fixture 69 passed (navigation.spec.ts included); an ad hoc VITE_SHOWCASE_SOURCE=api run sends a logged-out visit to /login?next=%2F and the passphrase POST back to the overview. Reverses decision 9301 (D23) for the lab, by Will on 2026-12-10."
+++

## Problem

demo/demo-app held two things: the public showcase (S10 §4.2: `/`, `/p1/head-to-head`, `/p2/audits`, `/replays`,
`/replay/:id`, `/login`) and about 81,000 lines of legacy pages, local only, under `/lab` (decision 9301, D23): a
PRD pipeline panel run from sample data (`roko prd` was removed on 2026-10-02), dashboards for parked features
(relay, feeds, chain panels; `/api/chain/*` answers 501 in a default build), the Demo scenario player, a terminal,
a builder, an explorer, settings and the bench pages. Nobody is pointed at them, CI built them, the legacy
Playwright project tested them, and they kept roko-serve routes alive that nothing else calls
(`/api/workspaces`, `/api/managed-agents`, the gate-threshold, c-factor and bench routes; PORT-16 in
`tmp/refactor-2026-12-09/audit/portal.md`).

## Why it matters

About 81k lines of TS/CSS and a set of serve routes maintained for pages nobody uses. Every route they keep alive is
auth/RBAC and OpenAPI surface (find-83dd18).

## Where

`demo/demo-app/src/main.tsx` (the `/lab` routes, `LAB_PATHS`/`ToLab`, `bootstrapTransport()`),
`src/components/AppShell.tsx` (the scenario player keep-alive, lab shortcuts), `src/components/TopNav.tsx` (the LAB
link, the lab row, the lab-only server status pill), `src/pages/` other than `showcase/`, the lab's components,
hooks, `lib/` modules (`workflow-api.ts`, `prd-pipeline-*.ts`, scenario runners, terminal, chain, relay, feeds),
`src/app/` (DataHub), `src/data/`, `src/transport/{sse,ws,types,index}.ts` and the legacy e2e specs in
`e2e/*.spec.ts`.

## Current state

Will decided on 2026-12-10 to delete the lab (PORT-16), reversing decision 9301 (D23, 2026-10-02:
"legacy pages under /demo/lab/"); the rest of 9301 (the showcase as the `/demo/` home, the bundle builder,
redacted downloads, refused illustrative numbers) stands. The decision's record is
`tmp/backlog/2026-10-02-complete-and-wire/9301-confirm-the-showcase-design-defaults-d23.md` (frozen); this item is
where the reversal is recorded.

## Plan

1. Keep only what the showcase reaches: compute the import closure of `src/main.tsx` without the lab routes (plus
   the showcase specs) and delete every other file under `src/`.
2. The shell keeps the showcase nav (four links); a path with no page (an old lab bookmark) opens the overview.
3. Drop `bootstrapTransport` (the lab's `/api/events` and `/api/bench/events` streams, health poll and config
   fetch); the showcase's own REST client still sends a logged-out visitor to the passphrase login on a 401.
4. Delete the legacy Playwright project and its specs; move the showcase nav checks to
   `e2e/showcase/navigation.spec.ts`; drop the `SseAdapter` tests (no caller left).
5. Drop the npm packages only the lab used (three, motion, xterm) and the lab's Vite proxies and chunks.
6. roko-serve's side (the showcase-mode `/demo/lab` rule, the routes whose only caller was the lab) is a separate
   item.

## Done when

`/lab` and its files are gone, `grep -rE '/lab([^a-z]|$)' demo/demo-app/src` finds nothing (`</label>` is not a
lab path), `npm run build` and the
`showcase-fixture` Playwright project pass, and the passphrase login still sends a logged-out visitor to
`/login?next=…`.

## Notes

Audit finding PORT-16 (refactor round 2026-12-09); Will's decision of 2026-12-10 reverses decision 9301 for the
lab only.
