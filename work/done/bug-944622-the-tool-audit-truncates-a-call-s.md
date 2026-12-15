+++
id = "bug-944622"
kind = "bug"
title = "The tool audit truncates a call's arguments and output before scrubbing them, so a secret straddling the 4,096-byte cut leaves its prefix in .roko/tool_audit.jsonl"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-fs/tool_audit"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "632326802"
source = "refactor round 2026-12-09 RD1 (found while writing gap-930a59's canary)"
discovered_from = "agent:refactor-2026-12-09 RD1 (core)"
anchors = ["crates/roko-fs/src/tool_audit.rs::ScrubAuditAdapter"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["gap-930a59", "bug-ae5d22"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn truncation_never_keeps_part_of_a_secret' crates/roko-fs/src/tool_audit.rs && cargo test -p roko-fs --lib tool_audit::tests::truncation_never_keeps_part_of_a_secret"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:08:44Z"
commit = "632326802"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:14Z"
forced = false
evidence = "ScrubAuditAdapter scrubs the whole serialized arguments or result text, then cuts it to MAX_ARGUMENTS_BYTES at a char boundary before any redaction marker the cut would split (scrub_and_bound, crates/roko-fs/src/tool_audit.rs). Red first: truncation_never_keeps_part_of_a_secret (a configured secret straddling byte 4,096 in a call's arguments and its result) failed on the old order and passes; rcargo test -p roko-fs --lib tool_audit: 20 passed."
+++

## Problem

`ScrubAuditAdapter::record_admit` and `record_result` (`crates/roko-fs/src/tool_audit.rs`) cut the serialized tool
arguments or result text to `MAX_ARGUMENTS_BYTES` (4,096) with `truncate_str` and then scrub the kept part. The
scrubber removes configured secrets by literal match, so a secret that starts before byte 4,096 and ends after it is
cut first: the kept prefix no longer matches the literal and lands in `.roko/tool_audit.jsonl` in clear. Built-in
patterns can miss a cut key the same way when the cut falls inside the pattern's minimum length.

## Why it matters

The tool audit is the file most likely to hold a provider key (tool arguments and outputs). A prefix of a key is
less than the key, but it is still secret material in a file roko promises to keep clean (the secret canary,
gap-930a59, checks only the whole value).

## Where

`crates/roko-fs/src/tool_audit.rs::ScrubAuditAdapter` (`record_admit`, `record_result`) and `truncate_str`.

## Current state

Found while reading the writer for gap-930a59 (refactor round 2026-12-09, RD1); not reproduced by a test yet.

## Plan

Scrub first, then truncate the scrubbed text (the redaction tags are shorter than or as long as the values they
replace, so the bound still holds), and test it: a record whose argument holds a configured secret that straddles
byte 4,096 leaves no 8-byte prefix of the secret in the line.

## Done when

The `[[verify]]` passes.

## Notes
