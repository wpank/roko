+++
id = "bug-7257cb"
kind = "bug"
title = "Dream journal records hard-coded and fabricated fields"
status = "open"
triage = "verified"
severity = "p2"
hold = "Set aside per tldr/05 §3; Will chose hold over park on 2026-09-29 (dec-e70592). Remove this line to revive."
subsystem = ["roko-dreams/journal", "roko-serve/dream"]
created = 2026-09-28
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "local-audit-2026-09-26"
discovered_from = "audit:local-defect-review-2026-09-26 (untracked design notes)"
anchors = ["crates/roko-dreams/src/runner.rs::persist_journal_entry", "crates/roko-cli/src/commands/knowledge.rs:429"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_dream_journal_entry_records_its_trigger_and_spend' crates/roko-dreams/src && ! sed -n '/fn persist_journal_entry/,/^    }/p' crates/roko-dreams/src/runner.rs | grep -qE 'trigger: DreamTrigger::Manual|total_tokens: 0|let _ = journal.append' && cargo test -p roko-dreams --lib a_dream_journal_entry_records_its_trigger_and_spend"
+++

`persist_journal_entry` (`roko-dreams/src/runner.rs:1221`) hard-codes `trigger: DreamTrigger::Manual` (`:1228`); per a local audit it also records `total_tokens` as 0 and ignores the append result.
`GET /api/dream/journal` reads the whole file, looks for a `timestamp` key the journal never writes, and fabricates `episodes_total / 4` for a count it does not have (`routes/dream.rs`, `dream_journal`).
Fix: record the real trigger, spend and counts; have the route read the fields the journal writes, bounded.

2026-12-22 sweep: the serve route this item named went away with 009304de3 (2026-12-10, the dream routes deleted with the demo lab's routes), so only the journal writer remains: runner.rs persist_journal_entry (line 1244) still records trigger Manual, total_tokens 0, zero REM and consolidation durations and zero refuted/nightmare/diversity fields, and ignores journal.append's result. Its reader now is `roko knowledge dream journal` (crates/roko-cli/src/commands/knowledge.rs:429). The [[verify]] command cannot run: its trailing note in parentheses is part of the command and bash stops with a syntax error, and two of its clauses grep the deleted routes/dream.rs.
