# 27.03 -- Budget Enforcement

> Depth file for [27-ACP.md](../../27-ACP.md).

---

## Overview

Each ACP session tracks the USD cost of its prompts and is held to two ceilings
from `[budget]` in `roko.toml`: `max_session_usd`, the session's own cap, and
`max_daily_usd`, the workspace's spend per UTC day. Zero leaves either off. When
one is spent, or the spend it counts is unknown, the session refuses further
prompts with error code `-32002` (`SESSION_BUDGET_EXCEEDED`). `max_plan_usd`
caps plan runs only (gap-027d52): a session whose config sets it without
`max_session_usd` lists a warning that says so at its start.

## Session Cost State

Every ACP session keeps its spend in its persisted state:

- `costBudgetUsd`: the session cap the last prompt was held to, absent when off;
- `accumulatedCostUsd`: the cost of its priced prompts;
- `unpricedPrompts`: prompts whose cost was never priced (no pricing row for
  the model). One of them leaves the session's spend unknown, which refuses the
  next prompt under a cap (bug-6e4288).

The status sent to the editor is `SessionBudgetStatus`:

```rust
pub struct SessionBudgetStatus {
    pub cost_budget_usd: Option<f64>,
    pub accumulated_cost_usd: Option<f64>,
    pub budget_remaining_usd: Option<f64>, // 0 once the spend is unknown
}
```

## Budget Configuration

```toml
[budget]
max_session_usd = 5.0   # one ACP or chat session
max_daily_usd = 20.0    # the workspace's recorded spend, per UTC day
```

## Enforcement Points

Both ceilings are roko-learn's `spend_ceilings`: the session's `SpendGuard`
holds the prompt to its `SessionCeiling` and to the workspace's `DailyCeiling`,
which reads `.roko/learn/costs.jsonl` again, with its rotated archives, before
each admission.

### Pre-Prompt Check

Before a prompt that is not a slash command dispatches anything, the guard
checks the session's spend and the day's. If either admits no more, the server
returns `SESSION_BUDGET_EXCEEDED` without calling a model.

### Per-Call Checks

During the prompt the guard is asked again before each model call: roko's tool
loops ask it as a `TurnBudget`, the plain model-call path asks before its call,
and a workflow pipeline before each step. A call it refuses ends the prompt with
the reason, which names the key that stopped it.

### Post-Prompt Accounting

After the prompt:

1. `acp_efficiency_event` prices its usage from the pricing table
2. the cost counts toward the session (or, unpriced, in `unpricedPrompts`)
3. the prompt's cost row (role `acp`) goes to `.roko/learn/costs.jsonl`, where
   the daily ceiling reads it
4. the session state is persisted to disk

Even when a post-dispatch transport or task error occurs, cost is still
recorded because the provider call may have already been billed.

```rust
// Persist even when a post-dispatch transport/task error occurs: a
// completed provider call may already have accrued billable cost.
sessions.persist_session(&session_id_for_persist);
```

## Provider Health Integration

Budget enforcement interacts with the provider health system. Providers that
consistently exhaust budgets or produce high-cost failures are factored into
routing decisions by the `ProviderHealthRegistry`:

```rust
pub struct ProviderHealthRegistry {
    // Provider health state includes cost efficiency metrics
}

impl ProviderHealthChecker for ProviderHealthRegistry {
    fn is_healthy(&self, provider: &str) -> bool;
}
```

Unhealthy providers are filtered during learned routing, which indirectly
helps budget preservation by avoiding wasteful retries on failing providers.

## Budget Status in Responses

Budget status is included, flattened, in the `session/new` result and in each
`session/list` entry while the session has a cap:

```json
{
  "sessionId": "abc-123",
  "costBudgetUsd": 5.0,
  "accumulatedCostUsd": 0.0,
  "budgetRemainingUsd": 5.0
}
```

After each prompt of a capped session the server sends the same fields as a
`_meta.roko.budget` session update, so the IDE can display the remaining budget.

## Session Persistence

Budget state is persisted as part of the session state to survive process
restarts:

```json
{
  "sessionId": "abc-123",
  "costBudgetUsd": 5.0,
  "accumulatedCostUsd": 2.35,
  "unpricedPrompts": 0
}
```

Sessions are persisted to `.roko/sessions/` as individual JSON files. The
`SessionManager` handles GC of sessions older than 7 days.

## Rate Limiting Integration

The ACP server also integrates with the provider rate limiter:

```rust
pub struct ProviderRateLimiter {
    // Per-provider rate limiting state
}
```

This prevents a single session from overwhelming a provider's rate limits,
which would cause 429 errors and wasted budget on retried requests.

## Source

- `crates/roko-acp/src/session.rs` -- Session state and budget tracking
- `crates/roko-acp/src/runner.rs` -- Pipeline runner with cost accounting
- `crates/roko-acp/src/bridge_events/prompt.rs`, `dispatch.rs` -- the prompt's guard and per-call checks
- `crates/roko-learn/src/spend_ceilings.rs` -- DailyCeiling, SessionCeiling, SpendGuard
- `crates/roko-learn/src/provider_health.rs` -- ProviderHealthRegistry
