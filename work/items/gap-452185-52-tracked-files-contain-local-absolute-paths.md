+++
id = "gap-452185"
kind = "gap"
title = "52 tracked files contain local absolute paths under /Users/will, including CLAUDE.md"
status = "open"
triage = "verified"
severity = "p3"
goal = "release"
subsystem = ["workspace"]
created = 2026-09-28
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "tmp/cybernetic-harness/assessment-2026-09-28/publication-readiness.md"
discovered_from = "audit:tmp/cybernetic-harness/assessment-2026-09-28/publication-readiness.md"
anchors = ["CLAUDE.md", "crates/roko-cli/src/config.rs::parses_full_config", "crates/roko-cli/src/inline/primitives/tool_call.rs:197", "crates/roko-cli/examples/inline_demo.rs:352", "crates/roko-learn/tests/fixtures/phase_4_2_layout.txt"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test \"$(git grep -l /Users/will -- . ':!work/' | wc -l)\" -eq 0"
+++
`git grep -l /Users/will` lists 52 tracked files (271 lines), and `uniswap/bardo` appears in 10. The repo is public, so these paths expose the author's machine layout, and the docs and scripts that use them fail for anyone else. CLAUDE.md's "Absolute paths" table is the largest block.

Fix: use repo-relative paths, or environment variables for external reference trees.

Re-checked 2026-09-29: 54 tracked files now match (was 52). Three of them are work-graph files (this item, work/STATUS.md and work/parked/gap-b040f4), so the old verify command could never pass; it now excludes work/. CLAUDE.md still has 30 matching lines. Code hits are crates/roko-cli/src/config.rs:2670, crates/roko-cli/src/inline/primitives/tool_call.rs:197 and crates/roko-cli/examples/inline_demo.rs:352.

Checked 2026-10-27: 2026-10-26: count is rising (52 -> 54 -> 64), not falling.

Checked 2026-12-22 at 0fce7fe60: still open and growing: 73 tracked files outside work/ (461 lines) contain /Users/will, up from 64 on 2026-10-27; uniswap/bardo appears in 10. CLAUDE.md has 31 matching lines. Code hits are crates/roko-cli/src/config.rs:2504 (test parses_full_config), crates/roko-cli/src/inline/primitives/tool_call.rs:197, crates/roko-cli/examples/inline_demo.rs:352 and the new test fixture crates/roko-learn/tests/fixtures/phase_4_2_layout.txt (189d23bf2). Most of the rest is plans/archive/architecture-core-queue/tasks.toml, the ViabilityBench pilot records under benchmarks/viabilitybench/reports/ and tracked tmp/tui-parity2/ notes.
