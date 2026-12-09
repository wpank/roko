+++
id = "gap-d2abae"
kind = "gap"
title = "demo/ keeps the committed outputs of archived plan runs (speed-*-output.txt and seven *-check/ marker dirs) and the root has an abandoned standalone hello-world crate, all unreferenced"
status = "done"
triage = "verified"
severity = "p3"
goal = "release"
size = "S"
subsystem = ["repo"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "8987ace7b"
source = "refactor round 2026-12-09, worker NB1 (repo audit REPO-14)"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-14"
anchors = ["demo/", "hello-world/"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -z \"$(git ls-files demo/speed-zai-output.txt demo/speed-openai-output.txt demo/speed-moonshot-output.txt demo/speed-minimal-output.txt demo/speed-cerebras-output.txt demo/foundation-check demo/xl-check demo/safety-check demo/resilience-check demo/quality-check demo/dispatch-check demo/role-check hello-world)\" && test -n \"$(git ls-files demo/demo-app/package.json)\" && test -n \"$(git ls-files demo/e2e-test)\" && test -n \"$(git ls-files demo/demo-web)\" && test -n \"$(git ls-files demo/speed-test/Cargo.toml)\""

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:20:22Z"
commit = "8987ace7b"
forced = false
evidence = "8987ace7b: git rm of demo/speed-{cerebras,minimal,moonshot,openai,zai}-output.txt (plans/archive/speed-* outputs), the 21 *-ok.txt markers in demo/{dispatch,foundation,quality,resilience,role,safety,xl}-check/ (plans/archive/validate-* outputs) and the root hello-world/ crate (9c6ec420c), 29 files; rg -F finds no reference outside plans/archive, tmp, work. Kept demo/e2e-test (written by the live plan plans/e2e-smoke-test) and demo/demo-research (authored research docs), which the audit had also listed, plus everything a plan, Dockerfile, roko demo setup or the workspace uses. The verify fails at f042f6fac and passes at 8987ace7b."
+++

## Problem

`demo/` mixes the embedded dashboard app (`demo/demo-app`, built by CI and release builds) with the
committed outputs of plan runs whose plans are archived, and the root has an abandoned standalone
crate:

- `demo/speed-{cerebras,minimal,moonshot,openai,zai}-output.txt`: one-line outputs of the
  `plans/archive/speed-*` runs.
- `demo/{dispatch,foundation,quality,resilience,role,safety,xl}-check/`: 21 `*-ok.txt` marker files,
  the artifacts of `plans/archive/validate-{dispatch,foundation,quality,resilience,roles,safety,xl}`.
- `hello-world/` (`Cargo.toml` with its own `[workspace]`, `Cargo.lock`, `src/main.rs`), from the bulk
  commit `9c6ec420c` ("land pending work"); not a workspace member.

On 2026-12-09, `rg -F` for each name outside `plans/archive/`, `tmp/`, `work/` and the path itself
found no reference (the `demo-hello-world` plan writes `demo/hello-world/main.rs`, a different path;
`docs/whitepaper` cites none of the speed outputs).

## Why it matters

About 30 files of generated output look like maintained demos and make it hard to see which parts of
`demo/` matter. Archived plans are reference-only (`plans/archive/README.md`), so their outputs need
not be live.

## Where

`demo/` and `hello-world/` at the repository root.

## Current state

Deleted on branch `work/refactor-ci` (refactor round 2026-12-09, worker NB1).

## Plan

`git rm` the paths above. Keep what something uses: `demo/demo-app` (CI, release builds, roko-serve's
`/demo`), `demo/demo-resources`, `demo/demo-old` (`docker/demo.Dockerfile`), `demo/demo-web`
(`roko demo setup` looks for it, `crates/roko-cli/src/demo_cmd.rs`), `demo/speed-test` (a workspace
member), and what live plans write: `demo/e2e-test` (`plans/e2e-smoke-test`),
`demo/roko-plan-smoke-output.md` (`plans/demos/demo-hello`), `demo/hello-color`,
`demo/incident-tabletop`, `demo/multistage-plan`, `demo/parallel-integration`.

## Done when

The listed paths are no longer tracked, the kept ones are, and the verify command passes.

## Notes

- The audit (REPO-14) also listed `demo/e2e-test/` and `demo/demo-research/`. Both stay:
  `demo/e2e-test` is written by the live plan `plans/e2e-smoke-test` (not an archived one), and
  `demo/demo-research/` is nine authored research documents (`fccd2ae07`, "docs: add demo research
  artifacts"), not run output; whether to keep them is a docs question.
