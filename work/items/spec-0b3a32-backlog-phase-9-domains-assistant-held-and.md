+++
id = "spec-0b3a32"
kind = "spec"
title = "Backlog Phase 9 — domains, assistant, held and parked work, cleanup, showcase and deploy"
status = "open"
triage = "verified"
severity = "p2"
goal = "tooling"
subsystem = ["unknown"]
created = 2026-10-02
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "tmp/backlog/2026-10-02-complete-and-wire/PACKAGES.md"
anchors = []
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "python3 tools/work.py list --parent spec-0b3a32 --status open | grep -qx '0 items'"
+++

## Problem

Phase 9: domains, assistant, held and parked work, cleanup, showcase and deploy: 22 work packages from the backlog `tmp/backlog/2026-10-02-complete-and-wire/` (its `README.md`, `00-INDEX.md` and `PACKAGES.md`).

## Why it matters

The backlog's order is safe runs, then honest measurement, then the golden-path proof, then the cybernetic loops (S02, M2, M3, M4, M1), then domains, cleanup and deploy, with the papers alongside.

## Where

- PK73: Domains and assistant: The runner's FeedRegistry is built empty and never read (+7 more)
- PK74: Domains and assistant: /mcp run tools: run_prompt, plan_generate, plan_run and run_cancel, annotated so the… (+6 more)
- PK75: Domains and assistant: The citations rung: resolve every DOI, arXiv id and URL in the artefact (+5 more)
- PK76: Domains and assistant: A plan.run cell: a trigger can run a plan (+7 more)
- PK77: Domains and assistant: Accept a scratch_dir attempt: copy changed files back, and refuse when the base moved (+2 more)
- PK78: Park and clean up: Five next-step hints tell users to run the removed `roko develop` (+11 more)
- PK79: Park and clean up: Park the chain-family HTTP routes behind the `chain` feature, with one typed 501… (+7 more)
- PK80: Park and clean up: Park the cognitive clock: `CorticalState`, the scheduler types and the theta/delta… (+6 more)
- PK81: Showcase and deploy: `roko init --cloud` and the example config register deploy webhooks on another… (+7 more)
- PK82: Showcase and deploy: Showcase bundle builder and verifier (Python, in ViabilityBench) (+7 more)
- PK83: Showcase and deploy: Browser sessions carry a scope, absolute and idle TTLs, and a passphrase generation (+5 more)
- PK84: M3 self-model: Serve the economics report and the calibration stream for the showcase
- PK85: Showcase and deploy: Any write-scoped caller can mint a permanent public share link, also on a public bind (+8 more)
- PK86: Showcase and deploy: `deploy/showcase/preflight.sh`: checks P1–P14, with a `--local` mode that boots a… (+1 more)
- PK87: Showcase and deploy: Deploy the replay-only showcase to Fly and pass the F1 acceptance checks (author-run) (+1 more)
- PK88: Showcase and deploy: Apply the owner decision to the image registry, worker image default, commit identity…
- PK89: M4 deep audits: Serve: GET /api/audit/estimates and /api/audit/incidents, and audit events on SSE (S05…
- PK90: Showcase and deploy: `ShowcaseLedger`: reserve, settle and freeze against global caps, with admin freeze… (+1 more)
- PK91: M1 controller: Admin demo disturbance route: allowlisted kinds, showcase-owned runs, budget reserved…
- PK92: Showcase and deploy: Bundle builder and verifier: the R2 views (routing, specs, homeostat, loops,… (+3 more)
- PK93: Showcase and deploy: M1 homeostat view: essential variables, recovery episodes and second-order actions… (+7 more)
- PK94: Showcase and deploy: LA3 spec duel: two cheap attempts on a vague and a precise spec, capped at $0.20 (+1 more)

## Current state

Filed 2026-10-02 by the coordinator.

## Plan

Work the packages through `/work-batch`, following `BUILD-RULES.md`.

## Done when

Every package of this phase is done.

## Notes

- Held tasks and deferred decisions are not filed; see the backlog folder.

Checked 2026-10-27: 2026-10-26 sweep: 16 of 23 child packages done (PK73-PK86, PK88). 7 remain open: PK87 (gap-00e882), PK89 (gap-93c748), PK90 (gap-fbd580, on hold), PK91 (gap-799698), PK92 (gap-ba9965), PK93 (gap-05c4c0), PK94 (gap-31e1b0).

Checked 2026-12-22 at 0fce7fe60: unchanged since 2026-10-27. 16 of 23 packages are closed; PK87 (gap-00e882), PK89 (gap-93c748), PK90 (gap-fbd580), PK91 (gap-799698), PK92 (gap-ba9965), PK93 (gap-05c4c0) and PK94 (gap-31e1b0) remain open, all held on Will's deferred decisions 3346, 7101, 9302 or 9303. The verify can never pass: work.py list always prints an "N items" line, so its output is never empty; it should test for "0 items" instead.
