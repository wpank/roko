# Event Sources

> Depth file for [19-TOOLS-PLUGINS](../../19-TOOLS-PLUGINS.md) -- how external
> signals (cron, file watch, webhooks) trigger agent execution via the
> declarative trigger runtime (E31).

---

## 1. Overview

Event sources convert external signals into internal events that the dispatch
loop routes to agent templates via subscription matching. The declarative trigger
runtime (E31 8/8) provides seven source types with root-Cell payload Signals,
Space/capability enforcement, shared Pulse delivery, durable history, IANA/DST
cron, and CA-verified mTLS.

Event sources operate at Layer 0 (Runtime) -- they produce events that flow
upward through the architecture.

---

## 2. Seven Source Types

| Source | Implementation | Configuration |
|---|---|---|
| **Cron** | A trigger binding's cron source (`cron` crate, IANA/DST aware) | `[kind] type = "cron"` in `.roko/triggers/` |
| **File watch** | A trigger binding's `notify::RecommendedWatcher` | `[kind] type = "file_watch"` in `.roko/triggers/` |
| **GitHub webhook** | `POST /webhooks/github` on `roko serve` | A subscription with `trigger = "github:*"` |
| **Slack event** | `POST /webhooks/slack` on `roko serve` | A subscription with `trigger = "slack:*"` |
| **Generic webhook** | `POST /webhooks/generic` (authenticated) | A subscription with `trigger = "webhook:generic"` |
| **Chain event** | Watcher-to-raw-EVM ABI/finality/reorg | Feature-gated |
| **Trigger binding** | Declarative Cell-composed triggers | `roko trigger create` |

Cron and file watches are trigger bindings ([15-TRIGGERS](../../15-TRIGGERS.md)); the
webhooks become signals that subscriptions match.

---

## 3. Subscription Configuration

Subscriptions are declared in `roko.toml` (`[[subscriptions]]`) or in files under
`.roko/subscriptions/`. `SubscriptionConfig` (`crates/roko-core/src/config/subscriptions.rs`)
takes no other keys:

```toml
[[subscriptions]]
template = "doc-lifecycle"
trigger = "github:push"
concurrency_limit = 1
cooldown_secs = 300
enabled = true

[subscriptions.filter]
branch = ["^main$"]
path = ["notes/**"]
```

| Key | Default |
|---|---|
| `template` | required: the agent template to run |
| `trigger` | required: a glob over the signal kind, where `*` crosses `:` |
| `trigger_config` | none |
| `concurrency_limit` | 1 |
| `cooldown_secs` | 0 |
| `debounce_ms` | 0 |
| `enabled` | true |

### 3.1 Filter Matching

`[subscriptions.filter]` narrows a match with AND logic: every key given must match. Each
takes a string or a list, and a list matches when any entry does:

- `repo` -- globs over the payload's repository names
- `branch` -- unanchored regular expressions over the payload's branch and ref fields;
  anchor them (`^main$`), because the candidates include the repository's default branch
- `path` -- globs over the changed file paths
- `label`, `author` -- exact names

### 3.2 Concurrency and Cooldown

- `concurrency_limit` -- maximum simultaneous agent instances from this subscription
- `cooldown_secs` -- minimum seconds between dispatches
- `debounce_ms` -- events within this window after the first are coalesced into one dispatch

---

## 4. Dispatch Loop

The dispatch loop connects event sources to agent templates. It is
source-agnostic -- all events flow through the same routing logic regardless
of origin:

1. Event arrives from any source
2. Match the signal's kind against the subscription's `trigger` glob
3. Apply the `[subscriptions.filter]` conditions (AND logic)
4. Check concurrency limits
5. Check cooldown timer
6. Spawn agent with matched template

---

## 5. Cron Scheduling

A cron source is a trigger binding: a file under `.roko/triggers/` whose `[kind]` is
`cron`, with a six-field expression (seconds first) and an IANA timezone:

```toml
# .roko/triggers/weekday-health.toml
name = "weekday-health"
graph = "plans/pm-health.toml"
enabled = true

[kind]
type = "cron"
expression = "0 0 9 * * MON-FRI"
timezone = "Europe/Berlin"

[concurrency]
kind = "skip"
```

The scheduler is DST-aware: transitions are handled correctly without skipping
or duplicating ticks. [15-TRIGGERS section 3.1](../../15-TRIGGERS.md#31-cron) has the
details.

---

## 6. File System Watching

File watchers use `notify::RecommendedWatcher` with debouncing to collapse
rapid changes. A file-watch source is a trigger binding too:

```toml
# .roko/triggers/docs-changed.toml
name = "docs-changed"
graph = "plans/doc-lifecycle.toml"
enabled = true

[kind]
type = "file_watch"
path = "docs/"
events = ["modified", "created"]
glob = "*.md"

[concurrency]
kind = "skip"
```

[15-TRIGGERS section 3.3](../../15-TRIGGERS.md#33-filewatch) has the details.

The TUI also uses `notify` for live filesystem watching in
`crates/roko-cli/src/tui/fs_watch.rs`.

---

## 7. GitHub Webhook Events

`POST /webhooks/github` turns a verified delivery into a signal whose kind is one of
`crates/roko-core/src/signal_kinds.rs`'s `github:*` kinds:

| Signal Kind | GitHub Event | Typical Agent |
|---|---|---|
| `github:push` | Push to branch | doc-lifecycle |
| `github:pull_request:opened`, `:merged`, `:closed` | PR opened, merged or closed | pr-review, triage |
| `github:pull_request_review` | Review submitted | review-response |
| `github:issues:opened`, `:closed`, `:reopened`, `:labeled`, `:assigned` | Issue opened, closed, reopened, labeled or assigned | triage |

[GitHub Integration section 6](github-integration.md#6-webhooks) lists every kind, the
deliveries the route refuses, and the plan signals `roko serve` graduates from them.

---

## 8. Plugin Event Sources

The `roko-plugin` manifest supports trigger declarations:

```toml
[[triggers]]
kind = "cron"
expression = "0 */5 * * * *"
description = "Run every 5 minutes"

[[triggers]]
kind = "file_watch"
paths = ["src/", "tests/"]
include = ["*.rs"]
```

roko-plugin parses these declarations (`TriggerDef` in `crates/roko-plugin/src/manifest.rs`:
`cron`, `file_watch`, `webhook`, `signal_match` and `manual`), `roko config plugins` lists
them, and `roko serve` registers the API scope of each webhook trigger's route.

---

## 9. CLI Commands

```bash
roko trigger list          # List all trigger bindings
roko trigger show <id>     # Show trigger details
roko trigger create        # Create a trigger binding
roko trigger fire <id>     # Manually fire a trigger
roko config events         # List configured event sources
roko config subscriptions list/add/remove  # Manage subscriptions
```

---

## 10. Source Locations

| Component | Path |
|---|---|
| TUI file watcher | `crates/roko-cli/src/tui/fs_watch.rs` |
| TUI git watcher | `crates/roko-cli/src/tui/git_watch.rs` |
| Plugin trigger declarations | `crates/roko-plugin/src/manifest.rs` |
| Subscription config | `crates/roko-core/src/config/subscriptions.rs` |
| Webhook routes | `crates/roko-serve/src/routes/webhooks.rs` |
| Trigger binding runtime | `crates/roko-serve/src/trigger_runtime.rs` |
| Serve runtime | `crates/roko-cli/src/serve_runtime.rs` |
| Graph trigger Cells | `crates/roko-graph/src/` |

---

*Derived from: v1/18-tools/15-event-sources.md. Chain block event source added
per E31 completion. Declarative trigger runtime details from E31 8/8 manifest.*
