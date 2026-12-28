+++
id = "gap-ad42f5"
kind = "gap"
title = "roko-core's log scrubber misses fine-grained GitHub PATs, AWS key ids, PEM private keys, JWTs, Google, Perplexity and Cerebras keys and Slack user and app tokens, while roko-agent's scrubber keeps a second, different table of secret shapes"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-agent/safety/scrub"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "67a5fa439"
source = "audit safety-r2 SR2-07 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-07"
anchors = ["crates/roko-core/src/obs/scrub.rs::builtin_patterns", "crates/roko-agent/src/safety/scrub.rs::default_patterns", "crates/roko-agent/src/safety/scrub.rs::high_confidence_secret"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn every_secret_shape_is_redacted_by_the_log_scrubber' crates/roko-core/src/obs/scrub.rs && grep -q 'secret_shapes()' crates/roko-agent/src/safety/scrub.rs && cargo test -p roko-core --lib obs::scrub::tests && cargo test -p roko-agent --lib safety::scrub::tests"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T13:58:50Z"
commit = "67a5fa439"
by = "r3-secret-names (refactor round 3)"
executor = "claude-agent"
via = "manual"
model = "claude-opus-5-5"
forced = false
evidence = "67a5fa439: roko_core::obs::scrub::secret_shapes is the one table of credential formats (label and regex per shape: sk-, ghp_ and github_pat_, gho_/ghs_/ghu_/ghr_, glpat-, xoxb-/xoxp-/xapp- and the other Slack kinds, AKIA/ASIA, AIza, pplx-, csk-, JWT, PEM private keys including encrypted PKCS#8 and PGP, raw or JSON-escaped, terminated or cut off). Every vendor prefix sits at a word boundary and at its credentials length; a JWT needs two eyJ JSON segments and a signature of 16 or more characters, so a cursor or unsigned token is none. LogScrubber::new redacts each as [REDACTED:label] then its context patterns (key-, Bearer, provider-key assignments, now one regex), compiled once per process; roko-agent default patterns are the shapes plus its NAME = value rule, its own table is gone, and high_confidence_secret is holds_secret_shape. Red first on HEAD scrub.rs files: every_secret_shape_is_redacted_by_the_log_scrubber failed (an Anthropic key with an underscore kept its _ghij tail), secret_shapes_leave_ordinary_text_alone failed (mask-the-secret-values-in-logs redacted), redacts_and_blocks_on_every_shared_secret_shape failed (a fine-grained PAT neither redacted nor blocked). Green: those tests, rcargo test -p roko-core -p roko-agent -p roko-fs -p roko-std 4849 passed, 0 failed; roko-cli lib 3616 passed, 0 failed, 8 ignored; roko-serve middleware, sse, shared_runs, templates, config and runs route tests 221 passed; clippy -D warnings clean; nightly fmt."
+++

## Problem

roko has two tables of secret shapes. roko-core's `LogScrubber` (`obs/scrub.rs`: the tool audit, the log layers,
serve's event and SSE routes, shared transcripts) knows `ghp_`, `gh[pousr]_`, `sk-`, `xoxb-`, `key-`, `Bearer` and
five `<PROVIDER>_API_KEY=` forms. It misses fine-grained GitHub PATs (`github_pat_…`), AWS access key ids (`AKIA…`,
`ASIA…`), PEM private keys, JWTs, Google API keys (`AIza…`), a standalone Perplexity key (`pplx-…`; the comment says
`key-` covers it, which it does not), a standalone Cerebras key (`csk-…`), Slack user and app tokens (`xoxp-`,
`xapp-`) and GitLab PATs. roko-agent's tool-output scrubber (`safety/scrub.rs`) has its own table with AKIA, PEM, JWT
and GitLab but not the others. LogScrubber's `sk-` and `key-` heuristics have no word boundary, so `mask-the-...` and
`monkey-...` match.

## Why it matters

A credential of a missing shape reaches the logs, the tool audit and shared transcripts unredacted (a fine-grained
PAT in the cloud worker's log, SR2-01), and the two tables drift. Safety audit of round 2, SR2-07 (p3).

## Where

- `crates/roko-core/src/obs/scrub.rs::builtin_patterns` (LogScrubber's table).
- `crates/roko-agent/src/safety/scrub.rs::default_patterns` and `high_confidence_secret` (the agent's table).

## Current state

Checked against 552af8dad: both tables are as described.

## Plan

One table of credential shapes in roko-core (`obs::scrub::secret_shapes`), each with a label and a regex bounded to
keep false positives low (a word boundary before every prefix; a JWT needs two `eyJ` JSON segments and a signature).
`LogScrubber::new` redacts each as `[REDACTED:<label>]` and keeps its looser context patterns (`Bearer`, `key-`,
`<PROVIDER>_API_KEY=`); roko-agent's scrubber redacts each as `[REDACTED]` and keeps its `NAME = value` rule;
`high_confidence_secret` is a match of one of the shapes. A table test redacts every shape with
`LogScrubber::new()`.

## Done when

The verify passes: the table test in roko-core and roko-agent's scrubber tests, with roko-agent reading the shared
table.

## Notes

`high_confidence_secret` blocks an attempt whose output holds a shape (red flags), so the shapes must stay exact:
no loose heuristic (`key-…`, `Bearer …`) joins the shared table.
