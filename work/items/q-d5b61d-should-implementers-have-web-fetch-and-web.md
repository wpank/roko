+++
id = "q-d5b61d"
kind = "question"
title = "Should implementers have web_fetch and web_search? Their contract forbids them, their roko-std tool profile allows them"
status = "open"
triage = "verified"
last_verified = 2026-12-09
severity = "p3"
subsystem = ["roko-agent/safety"]
created = 2026-12-09
updated = 2026-12-09
source = "work/refactor-safety (RB2), audit SAFE-11"
anchors = ["crates/roko-agent/src/safety/contracts/implementer.yaml", "crates/roko-std/src/roles.rs::IMPLEMENTER_TOOL_PROFILE"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'asset.role == \"implementer\"' crates/roko-agent/src/safety/contract.rs && grep -rqw 'fn an_implementer_s_claude_menu_leaves_out_the_web_tools' crates/roko-agent/src && cargo test -p roko-agent --lib -- role_contracts_forbid_what_role_profiles_deny an_implementer_s_claude_menu_leaves_out_the_web_tools"
+++

## Problem

The implementer's bundled contract (`crates/roko-agent/src/safety/contracts/implementer.yaml`, enforced by
`SafetyLayer` for in-process tool loops) forbids `web_fetch` and `web_search`; roko-std's implementer profile
(`IMPLEMENTER_TOOL_PROFILE`, applied by the task parser, graph dispatch and the Claude CLI tool menu) denies nothing.
So a Claude CLI implementer may search the web and an API-provider implementer may not.

## Why it matters

The other bundled roles were brought into agreement on 2026-12-09 (audit SAFE-11, branch work/refactor-safety);
roko-agent's `role_contracts_forbid_what_role_profiles_deny` test lists the implementer as the one known difference.

## Where

`crates/roko-agent/src/safety/contracts/implementer.yaml`, `crates/roko-std/src/roles.rs::IMPLEMENTER_TOOL_PROFILE`.

## Current state

Open: a decision for Will. Note gap-da31f2: in-process loops grant no network capability today, so the contract rule
changes nothing in practice until that gap is fixed.

## Plan

Option A: implementers keep web tools (drop them from implementer.yaml). Option B: implementers lose them everywhere
(add them to the profile's denied tools; the Claude CLI menu loses WebFetch/WebSearch for implementers). Either way,
remove the exception from `role_contracts_forbid_what_role_profiles_deny`.

## Done when

The parity test has no exception.

## Notes

2026-12-11: Will decided option B: implementers lose web_fetch and web_search on every path; the researcher keeps
them.
