+++
id = "find-595223"
kind = "finding"
title = "Commands with no JSON form accept the global --json and print text: whoami, index stats and search, run --dry-run and others (CLI-13 remainder)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "c8bfd5b9f"
source = "audit cli-consistency CLI-13 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-13"
anchors = ["crates/roko-cli/src/commands/auth.rs::cmd_whoami", "crates/roko-cli/src/commands/index.rs", "crates/roko-cli/src/commands/run_cmd.rs::print_run_preview"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["find-76241c", "find-b32ae0"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "cargo build -p roko-cli --bin roko && HOME=$(mktemp -d) target/debug/roko --json whoami 2>/dev/null | python3 -c 'import json, sys; json.load(sys.stdin)'"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T22:41:27Z"
commit = "c8bfd5b9f"
forced = false
evidence = "Chosen rule: a JSON form where a script reads the answer, one shared refusal where the output is a guide for a person. JSON forms: whoami ({logged_in: false} or the credential with an API key status), logout ({removed, path}), login --api-key --check ({authenticated, server}), index build/rebuild/search/stats (IndexContents, {query, results, total}, IndexStatsReport; text unchanged), run --dry-run (RunPreview, ran false; text unchanged, unit test). Refused through CommandFailure::json_unsupported (exit 1, code json_unsupported, one message): setup, init, dashboard, demo, and a login that asks for a key or opens the browser; no caller in the repo or the Hermes plugin passes --json to them. tests/cli_failures.rs json_is_a_document_or_a_refusal; the item verify passes and fails on main 9d6877e56. A probe of 79 read-only commands under --json found 13 more views that print text, filed as find-016fe2."
+++

## Problem

`--json` is a global flag, so every command accepts it, but several commands have no JSON form and print their text
anyway, without a word: `roko whoami` (`commands/auth.rs::cmd_whoami`), `roko index stats` and `index search`
(`commands/index.rs`), `roko run --dry-run` (`commands/run_cmd.rs::print_run_preview`), and the handlers in
`commands/setup.rs`, `commands/init_cmd.rs` and `commands/demo.rs`, which never read `cli.json`. A script that asks
for JSON gets text it cannot parse, and exit 0.

## Why it matters

The `--json` contract (CLI-07, `docs/v3/28-CLI.md` "Exit codes") promises a JSON answer or the JSON error
document; a command that silently ignores the flag breaks it for every caller that trusts it.

## Where

The handlers above; `crates/roko-cli/src/cli_output.rs` holds `CommandFailure`, the way a command refuses.

## Current state

The CLI-13 change (branch `work/r4-cli-errors`) brought the validators onto one report and exit code. It did not
touch the commands that have no JSON form: outside the validators the lead scoped CLI-13 to, and `run_cmd.rs` is the
file of another round-4 worker (r4-cli-consent) in the same wave.

## Plan

For each command, either give it a JSON form (a serialized view, as `roko status` has) or refuse the flag at the top
of its handler: `return Err(CommandFailure::new("`roko whoami` has no JSON output").with_code("json_unsupported")
.into())`, through one helper so the message reads the same everywhere. Prefer a JSON form where a script would want
one (`whoami`, `index stats`, `run --dry-run`).

## Done when

The `[[verify]]` passes: no command listed above prints text on stdout under `--json` and exits 0.

## Notes

Audit: `tmp/refactor-2026-12-09/r4/audit/cli-consistency.md` CLI-13 ("for commands that have no JSON form, refuse
`--json` with a one-line error instead of ignoring it").
