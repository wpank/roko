+++
id = "gap-cd31fe"
kind = "gap"
title = "No CONTRIBUTING.md and no map of the docs trees: a first-time contributor gets README's five rules and CLAUDE.md, and cannot tell which of docs/v1, v2, v2-depth and v3 is current"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["docs"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "4865f6926"
source = "audit:tmp/refactor-2026-12-09/audit/repo.md#Docs plan (items 1, 4, 5)"
discovered_from = "audit:refactor-2026-12-09 repo (REPO-15, Docs plan)"
anchors = ["README.md", "docs"]
lane = "docs"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -f CONTRIBUTING.md && test -f docs/README.md && grep -q '](CONTRIBUTING.md)' README.md && grep -q '](docs/README.md)' README.md && python3 tools/docs_integrity/check_markdown_links.py README.md CONTRIBUTING.md docs/README.md"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:30:17Z"
commit = "4865f6926"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
size = "M"
forced = false
evidence = "4865f6926 on work/refactor-contrib. New CONTRIBUTING.md: prerequisites, building (default members, parked features, embedded UIs), the three checks and what each proves, a CI-like test run (scratch HOME, TMPDIR outside repos and home), layout, crate layers and the layer check, tracking work, commit conventions from git log, test rules (Isolated, scripted provider, tempdirs, a no-API-key plan run that was run as written on the warm build and passed), where to add a provider, gate, CLI command and serve route, docs conventions, external contracts, and a CI section per workflow and job. New docs/README.md: entry points, crate READMEs, the five trees as historical references until the canonical one is picked (nothing moved), what Docs Lint checks, where new writing goes. README's Contributing section points at both; its build block names rust-toolchain.toml. The verify passes; the link checker passes on README, CONTRIBUTING, docs/README and examples; the stale-phrase grep is clean."
+++

## Problem

roko has no `CONTRIBUTING.md`. A first-time contributor gets README's five-rule "Contributing" section (which
repeats the rotting "~1.2M lines" count) and CLAUDE.md, which is written for agents. Nothing says, in one place:
which toolchains to install and why (`rust-toolchain.toml`, nightly rustfmt, MSRV 1.91, Node 22, Python 3.11+);
what `cargo build` builds by default; what each mandatory check and each CI job proves; how the crate layering is
checked; how work is tracked and committed; how tests stay off real providers and the person's `~/.roko`; how to
run a plan with no API key; where to add a provider, a gate, a CLI command or a serve route and which tests to
extend; the documentation conventions; or which external contracts must stay compatible.

`docs/` holds five trees (`v1`, `v2`, `v2-depth`, `v3`, `whitepaper`) and nothing says what each is or how current
it is: `docs/v1` says it is deprecated in favour of `docs/v2`, `docs/v2` and `docs/v3` both present themselves as
the current specification, and `docs/v3` is linked from nowhere outside `plans/`.

## Why it matters

Goal `tooling`: contributors (people and agents) waste time on wrong toolchain advice, real-provider test runs,
and stale docs trees. The refactor round of 2026-12-09 (audit `repo`, Docs plan items 1, 4 and 5; REPO-15)
asked for both documents.

## Where

- `README.md`: the "Contributing" and "Building and testing" sections.
- New: `CONTRIBUTING.md` (repo root), `docs/README.md`.
- Facts come from `rust-toolchain.toml`, `Cargo.toml` (`[workspace.package]`, `default-members`, lints),
  `.github/workflows/*.yml`, `scripts/layer_check.rs`, `work/README.md`,
  `crates/roko-cli/tests/common/mod.rs` (`Isolated`), `plans/portal-programme/_harness/`.

## Current state

No `CONTRIBUTING.md`, no `docs/README.md`. Which docs tree is canonical is undecided (Will decides; REPO-15), so
`docs/README.md` must describe the trees as they are and move nothing.

## Plan

1. Write `CONTRIBUTING.md` with a CI section (each workflow and job, trigger, limit and why).
2. Write `docs/README.md`: a map of the docs that exist, how current each tree is, which ones CI checks; the
   trees stay where they are until Will picks the canonical one.
3. Replace README's "Contributing" section with a pointer to both, and point its "Building and testing" section at
   `CONTRIBUTING.md` instead of `rustup update stable`.

## Done when

The `[[verify]]` command passes: both files exist, README links them, and the link checker passes on all three.

## Notes

No counts that rot (members, lines, routes, tests). Every command, flag and path named must exist. Leave
`CLAUDE.md` to the lead. Do not move or archive any docs tree.
