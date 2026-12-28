+++
id = "gap-027d52"
kind = "gap"
title = "budget.max_plan_usd means four limits: the plan ceiling, roko run's daily guard, ACP's session cap and serve dispatch's in-memory session cap"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-core/config"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "c7cf40b8a"
source = "audit spend-limits SL-05 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-05"
anchors = ["crates/roko-core/src/config/budget.rs::BudgetConfig", "crates/roko-acp/src/session.rs::AcpSession::new_with_config", "crates/roko-serve/src/dispatch.rs::run_anomaly_preflight"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rn 'max_plan_usd' crates/roko-acp/src crates/roko-cli/src/run.rs && ! grep -n 'effective_config.budget.max_plan_usd\\|roko_config.budget.max_plan_usd' crates/roko-serve/src/dispatch.rs && grep -rqw 'fn an_acp_session_stops_at_its_session_cap' crates/roko-acp/tests && grep -rqw 'fn a_chat_session_stops_at_its_session_cap' crates/roko-cli/src && cargo test -p roko-acp --test spend_ceilings && cargo test -p roko-cli --lib a_chat_session_stops_at_its_session_cap"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T19:29:13Z"
commit = "c7cf40b8a"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "[budget] max_session_usd (default 0) caps an ACP or chat session (SessionCeiling, ChatSpend, the ACP SpendGuard); max_plan_usd caps plans only; serve dispatch is held to the day and its anomaly budget is deleted; the v1 migration no longer renames max_session_usd. an_acp_session_stops_at_its_session_cap and a_chat_session_stops_at_its_session_cap were red on 6cc95ee07 and pass; the verify passes through rcargo."
+++

## Problem

`budget.max_plan_usd` meant four limits: the plan ceiling, `roko run "<prompt>"`'s daily guard
(`check_budget_admission`), ACP's per-session ceiling (`configured_session_budget`), and roko serve's subscription
dispatch's in-memory "session" ceiling (`AnomalyDetector::check_budget`, reset by a restart). Nothing capped a chat
session.

## Why it matters

A user who sets `max_plan_usd = 2` to cap each plan also capped every ACP session at $2 in total, made `roko run`
refuse once the workspace spent $2 today, and capped serve's dispatch per process. Audit SL-05 (p2); Will's decision
2026-12-28: `max_plan_usd` caps plans only; add `[budget] max_session_usd` (default 0) for ACP and chat sessions;
warn once, in one sentence, where an old config relied on the plan ceiling as a session or daily cap.

## Where

`crates/roko-core/src/config/budget.rs::BudgetConfig::max_session_usd`; `crates/roko-acp/src/session.rs`
(`configured_session_budget`, `spend_guard`, `record_prompt_cost`); `crates/roko-cli/src/chat_session.rs::ChatSpend`;
`crates/roko-serve/src/dispatch.rs::run_anomaly_preflight`; `crates/roko-learn/src/spend_ceilings.rs`
(`SessionCeiling`, `plan_cap_scope_note`, `warn_plan_cap_scope_once`).

## Current state

Fixed on `work/r3-spend-ceilings`. `max_session_usd` caps an ACP session and a chat session (shared by the copies a
chat turn runs on), checked before each model call. Serve's subscription dispatch is not a session: its process
lifetime is an arbitrary window a restart resets, so it is held to `max_daily_usd`, and the anomaly detector's
`check_budget`, `Anomaly::BudgetExhausted` and `session_cost_usd` are deleted. `roko_learn::budget`
(`BudgetGuardrail`), which only ACP's old check used, is deleted. The v1 -> v2 config migration no longer renames
`budget.max_session_usd` to `max_plan_usd`: a file without `schema_version` loads as v1, so the rename would turn a
session cap into a plan cap; `roko config set budget.max_session_usd` writes that key. The one-sentence warning is
logged once per process, and an ACP session also lists it in its `warnings`.

## Plan

Done as above.

## Done when

`max_plan_usd` appears nowhere in ACP, serve's dispatch or `run.rs`; an ACP and a chat session stop at
`max_session_usd`; the `[[verify]]` passes.

## Notes

A genuine schema-v1 file's `max_session_usd` now caps sessions, not plans (the lead should know). Docs: the
`[budget]` table in `docs/v3/depth/21-config/01-schema-sections.md`, `docs/v3/23-PAYMENTS-ECONOMY.md`,
`docs/v3/27-ACP.md` §6, the v1 migration lists.
