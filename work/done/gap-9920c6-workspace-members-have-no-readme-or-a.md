+++
id = "gap-9920c6"
kind = "gap"
title = "Workspace members have no README or a stale one, and no check notices"
status = "done"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["docs"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "e2aa7ba39"
source = "audit:refactor-2026-12-09/repo.md#REPO-18"
discovered_from = "audit:refactor-2026-12-09/repo.md#docs-plan-3-and-6"
anchors = ["docs/README.md", "tools/docs_integrity/check_markdown_links.py::DEFAULT_INPUTS", ".github/workflows/docs-lint.yml"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -f examples/README.md && python3 tools/docs_integrity/check_member_readmes.py && python3 tools/docs_integrity/check_markdown_links.py && python3 -m unittest tools.docs_integrity.test_check_member_readmes tools.docs_integrity.test_check_markdown_links"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T22:56:35Z"
commit = "e2aa7ba39"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "bbc00aaeb..e2aa7ba39 on work/refactor-readmes. Every member of the default workspace has a README in six sections (what it is and its dependents, main types with files, invariants and .roko files, features with parked ones marked, testing, why with ids): new for roko-graph, roko-execution, roko-gateway, roko-acp, roko-plugin, roko-index, the three roko-lang crates, roko-mcp-stdio, roko-mcp-github, roko-layer-check, agent-relay, roko-tests and speed-test; rewritten for roko-core, roko-runtime, roko-agent, roko-gate, roko-compose, roko-conductor, roko-neuro, roko-dreams, roko-daimon, roko-std, roko-chain (parked banner), roko-mcp-code, roko-fs, roko-primitives and roko-agent-server. chain/README.md covers the chain workspace; examples/README.md indexes the configs, graphs and walkthroughs. docs/README.md links every README. check_markdown_links.py takes globs and defaults to the READMEs and examples; check_member_readmes.py fails on a member without a README or one docs/README.md does not link; docs-lint.yml runs both and greps the READMEs for stale phrases. The verify passes: both checks exit 0 and the 21 docs_integrity unit tests pass. Every backticked name in the READMEs was resolved against the branch by script."
+++

## Problem

On 2026-12-09, 13 of the 31 crate directories under `crates/` had no README (among them the Graph engine,
`roko-graph`), and neither did `apps/agent-relay`, `tests/` (`roko-tests`) or `demo/speed-test`. Several READMEs that
did exist described deleted code: `crates/roko-core/README.md` taught six traits the kernel no longer has
("Substrate, Scorer, Gate, Router, Composer, Policy") and "No async runtime. No I/O.", `crates/roko-runtime/README.md`
was a generated stub, `crates/roko-mcp-code/README.md` listed tools the server does not have, and the April 2026
READMEs of roko-agent, roko-gate, roko-compose, roko-conductor, roko-neuro, roko-dreams, roko-daimon, roko-std and
roko-chain named modules deleted since. `examples/` had no index. Nothing checked any of this: the crate READMEs and
`examples/` were outside Docs Lint's link check and path filter, and no check noticed a member without a README.

## Why it matters

A README is where a newcomer to a crate starts. A missing one sends them to module docs that are spread over many
files; a stale one teaches a kernel that does not exist. Source: the REPO audit of 2026-12-09, REPO-18 and the
"Docs plan" items 3 (crate READMEs) and 6 (`examples/README.md`).

## Where

- `crates/*/README.md`, `apps/agent-relay/README.md`, `tests/README.md`, `demo/speed-test/README.md`, and
  `chain/README.md` for the chain workspace (roko-demo, mirage-rs, roko-chain-watcher).
- `docs/README.md`, the crate list that links each README.
- `tools/docs_integrity/check_markdown_links.py` (default inputs), a member-README check beside it, and
  `.github/workflows/docs-lint.yml`.

## Current state

READMEs are hand-written and drift from the code; the docs CI covers only the entry points and the docs trees.

## Plan

1. Write each missing README, and rewrite the stale ones, in one six-section shape: what the crate is and who
   depends on it; the main types and functions with file paths; invariants and the `.roko/` files it reads or
   writes; cargo features, parked ones marked; how to test it; why it is shaped this way, with ids. Name only live
   code, and no counts that rot.
2. Give the chain workspace one README rather than one per member.
3. Write `examples/README.md`: what each config, graph and walkthrough shows, and which tests read them.
4. Link every README from a crate list in `docs/README.md`.
5. Add the READMEs and `examples/` to the link checker's default inputs (glob inputs, so a new crate is covered),
   the stale-phrase scope and Docs Lint's path filter, and add a check that every workspace member has a README
   that `docs/README.md` links.

## Done when

`python3 tools/docs_integrity/check_member_readmes.py` and `python3 tools/docs_integrity/check_markdown_links.py`
exit 0, their unit tests pass, and `examples/README.md` exists (the `[[verify]]` below).

## Notes

Docs only, plus the Python checks and the workflow; no Rust changes.
