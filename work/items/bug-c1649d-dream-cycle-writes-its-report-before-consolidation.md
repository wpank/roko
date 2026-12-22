+++
id = "bug-c1649d"
kind = "bug"
title = "Dream cycle writes its report before consolidation runs"
status = "open"
triage = "verified"
severity = "p3"
hold = "Set aside per tldr/05 §3; Will chose hold over park on 2026-09-29 (dec-e70592). Remove this line to revive."
subsystem = ["roko-dreams/cycle"]
created = 2026-09-28
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "local-audit-2026-09-26"
discovered_from = "audit:local-defect-review-2026-09-26 (untracked design notes)"
anchors = ["crates/roko-dreams/src/cycle.rs:910", "crates/roko-dreams/src/cycle.rs::write_report", "crates/roko-dreams/src/runner.rs:1211"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'self.write_report(&report)' crates/roko-dreams/src/cycle.rs && cargo test -p roko-dreams report_written_after_consolidation"
+++

`DreamCycle` calls `self.write_report(&report)` inside the cycle (`cycle.rs:879`); merge, decay and GC run afterwards in the dream runner (`runner.rs`).
The persisted report never reflects what consolidation changed, and a crash during consolidation leaves a report claiming a finished cycle.
Fix: write the report after consolidation and include its outcome.

Checked 2026-10-27: This item has no goal field set.

2026-12-22 sweep: unchanged at 0fce7fe60. The runner now appends the consolidation counts to the returned report's performance_notes and to the journal entry, but the report file DreamCycle writes at cycle.rs:910 is still written before consolidation (runner.rs:1210-1211).
