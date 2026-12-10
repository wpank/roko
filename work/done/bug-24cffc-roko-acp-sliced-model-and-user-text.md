+++
id = "bug-24cffc"
kind = "bug"
title = "roko-acp sliced model and user text at fixed byte offsets (bash tool title, web_fetch body, retrieve's episode lines, the workflow pipeline's commit message), which panicked inside a multibyte character"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "9634539ed"
source = "audit compose-acp COMP-11 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-acp/src/builtin_tools.rs::format_tool_title", "crates/roko-acp/src/builtin_tools.rs::cap_fetched_body", "crates/roko-acp/src/builtin_tools.rs::exec_retrieve", "crates/roko-acp/src/runner.rs::commit_message"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["bug-2d3249"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn commit_message_keeps_whole_characters' crates/roko-acp/src && grep -rqw 'fn fetched_body_cap_keeps_whole_characters' crates/roko-acp/src && ! grep -rqE '\\[\\.\\.(60|69|400|MAX_BYTES)\\]' crates/roko-acp/src && cargo test -p roko-acp --lib keeps_whole_characters"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T19:45:37Z"
commit = "9634539ed"
forced = false
evidence = "9634539ed on work/refactor-compose. format_tool_title (bash title), cap_fetched_body (web_fetch), exec_retrieve (episode preview) and commit_message (the workflow pipeline commit) cut at str::floor_char_boundary; the hand-written boundary walks in bridge_events helpers.rs, cost.rs and context.rs use it too. Red first: bash_title_keeps_whole_characters, fetched_body_cap_keeps_whole_characters, retrieve_episode_preview_keeps_whole_characters and commit_message_keeps_whole_characters panicked with end byte index N is not a char boundary; they pass now, with cargo test -p roko-acp (lib 243, protocol_conformance 11, provider_failover 3, telemetry_integration 5)."
+++

## Problem

roko-acp cut model and user text at fixed byte offsets with no character-boundary check, guarded only by
`.len()` (bytes). Slicing a `str` inside a multibyte character panics ("byte index N is not a char boundary"):

- `builtin_tools.rs::format_tool_title`: the `bash` tool-call title, `&cmd[..60]`. A model's command with a
  non-ASCII character around byte 60 (a path, an `echo "café"`) panicked the tool-call notification.
- `builtin_tools.rs::exec_web_fetch`: the body cap, `&body[..MAX_BYTES]` (100,000). Any non-English page over
  100 KB whose byte 100,000 falls inside a character panicked `web_fetch`.
- `builtin_tools.rs::exec_retrieve`: the episode-line preview, `&line[..400]`, on `.roko/episodes.jsonl` lines
  that hold prompts and outputs.
- `runner.rs::run_commit`: the workflow pipeline's commit message, `&original_prompt[..69]` for a prompt over 72
  bytes. It runs after every phase of the pipeline has finished, so an em dash near byte 69 of the prompt threw
  the whole run's work away at commit time.

Three other places in the crate (`helpers.rs::append_assistant_text`, `cost.rs::truncate_to_title` and
`truncate_assistant_history`, `context.rs::truncate_with_limit`) walked back to a boundary by hand, correctly.

## Why it matters

A crash on ordinary editor input or model output in `roko acp`. Audit finding COMP-11
(tmp/refactor-2026-12-09/audit/compose-acp.md). bug-2d3249 is the same defect class in the parked ChatBridge
adapters.

## Where

The four sites above. `str::floor_char_boundary` (stable since Rust 1.91, the workspace's `rust-version`, and
already used in seven places) is the shared cut; no roko helper is needed.

## Current state

Fixed: each site cuts at `floor_char_boundary(limit)`, and the three hand-written walks use it too, as does the
unique MCP tool name fallback in `bridge_events/tools.rs` (its input is sanitized ASCII, so it could not panic, but
it now reads like the rest). ASCII text gives byte-identical output. A sweep of roko-acp and roko-compose for other
byte-offset slices of user or model text found none that can panic: the rest cut at offsets returned by `find`,
after ASCII delimiters, or after a hand-written boundary walk.

## Plan

Done as above: `cap_fetched_body` and `commit_message` were split out of their async callers (no behaviour change)
so the cut can be tested without HTTP or git.

## Done when

`bash_title_keeps_whole_characters`, `fetched_body_cap_keeps_whole_characters`,
`retrieve_episode_preview_keeps_whole_characters` and `commit_message_keeps_whole_characters` pass (each panicked
before the fix), and the verify passes.

## Notes

None.
