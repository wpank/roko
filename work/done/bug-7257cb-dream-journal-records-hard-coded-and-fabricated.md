+++
id = "bug-7257cb"
kind = "bug"
title = "Dream journal records hard-coded and fabricated fields"
status = "done"
triage = "verified"
severity = "p2"
hold = "Set aside per tldr/05 §3; Will chose hold over park on 2026-09-29 (dec-e70592). Remove this line to revive."
subsystem = ["roko-dreams/journal", "roko-serve/dream"]
created = 2026-09-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "1fa201da0"
source = "local-audit-2026-09-26"
discovered_from = "audit:local-defect-review-2026-09-26 (untracked design notes)"
anchors = ["crates/roko-dreams/src/runner.rs::persist_journal_entry", "crates/roko-cli/src/commands/knowledge.rs:429"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_dream_journal_entry_records_its_trigger_and_spend' crates/roko-dreams/src && ! sed -n '/fn persist_journal_entry/,/^    }/p' crates/roko-dreams/src/runner.rs | grep -qE 'trigger: DreamTrigger::Manual|total_tokens: 0|let _ = journal.append' && cargo test -p roko-dreams --lib a_dream_journal_entry_records_its_trigger_and_spend"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:11:57Z"
commit = "8161d000f"
executor = "claude-agent"
forced = false
evidence = "8161d000f: consolidate_now, consolidate_async and DreamEngine::consolidate take the trigger (roko knowledge dream run passes Manual, the ACP dream EpisodeCount); the journal entry records the review calls tokens through a counting dispatcher, the compression time and the hypotheses diversity, and an append that fails fails the dream. Red first: a_dream_journal_entry_records_its_trigger_and_spend failed on the old writer (total_tokens 0 against 200) and passes. The [[verify]] (static check plus that test) passes as written. rcargo test -p roko-dreams lib 74 and consolidation_roundtrip 3, roko-cli lib 3655 and bin 424, roko-acp lib 234; clippy clean. The dec-e70592 hold lifts with this closure: round 3 lead assigned the item."
+++

`persist_journal_entry` (`roko-dreams/src/runner.rs:1221`) hard-codes `trigger: DreamTrigger::Manual` (`:1228`); per a local audit it also records `total_tokens` as 0 and ignores the append result.
`GET /api/dream/journal` reads the whole file, looks for a `timestamp` key the journal never writes, and fabricates `episodes_total / 4` for a count it does not have (`routes/dream.rs`, `dream_journal`).
Fix: record the real trigger, spend and counts; have the route read the fields the journal writes, bounded.

2026-12-22 sweep: the serve route this item named went away with 009304de3 (2026-12-10, the dream routes deleted with the demo lab's routes), so only the journal writer remains: runner.rs persist_journal_entry (line 1244) still records trigger Manual, total_tokens 0, zero REM and consolidation durations and zero refuted/nightmare/diversity fields, and ignores journal.append's result. Its reader now is `roko knowledge dream journal` (crates/roko-cli/src/commands/knowledge.rs:429). The [[verify]] command cannot run: its trailing note in parentheses is part of the command and bash stops with a syntax error, and two of its clauses grep the deleted routes/dream.rs.

2026-12-28 (round 3, work/r3-partials, 8161d000f): fixed. consolidate_now, consolidate_async and DreamEngine::consolidate take the dream's trigger (the CLI passes Manual, ACP's episode-count dream EpisodeCount); the entry records the review calls' tokens (a counting dispatcher), the compression's measured time and the strategy hypotheses' mean pairwise HDC diversity, and an append that fails fails the dream. The REM duration and the refuted and nightmare counts stay 0, as the writer's doc says: the cycle does not time REM apart from its replay, and refutes and detects nothing. The [[verify]] now needs the named test a_dream_journal_entry_records_its_trigger_and_spend beside the static check. This item carried dec-e70592's hold; round 3's lead assigned it, and closing it lifts the hold.

2026-12-29 (Will, round 3): round 3 fixed this item although it was held (the lead assigned it without seeing the hold, and the closure lifted it). Will chose to keep the fix and the closure, and to keep the dec-e70592 hold line on record, so the item stays done with its hold restored.
