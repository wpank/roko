# 21-config / 01 -- Schema Sections Reference

> Full section-by-section reference for all `RokoConfig` sections. The canonical
> source is `crates/roko-core/src/config/schema.rs`. All types derive
> `Serialize + Deserialize` and use `#[serde(default)]` so a bare config
> produces a fully-populated `RokoConfig`.

**Parent**: [21-CONFIG](../../21-CONFIG.md)

---

## Top-Level Fields

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `config_version` | u32 | 1 (serde default; loader migrates to 2) | Layout version for migration tooling |
| `schema_version` | u32 | 2 | Semantic version for the parameter set |

---

## `[project]` -- ProjectConfig

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `name` | String | `"roko-project"` | Workspace name |
| `root` | String | `"."` | Workspace root path |
| `fresh_base_branch` | String | `"main"` | Base branch for worktree operations |
| `default_domain` | Option\<String\> | None | Default task domain |

---

## `[agent]` -- AgentConfig

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `default_model` | String | `"claude-sonnet-4-6"` | Default LLM model |
| `default_backend` | String | `"claude"` | Default provider backend |
| `default_effort` | String | `"medium"` | Task effort level |
| `context_limit_k` | u32 | `200` | Context window limit (K tokens) |
| `bare_mode` | bool | `true` | Replace CLI built-in prompt with Roko's canonical prompt |
| `fallback_model` | Option\<String\> | None | Fallback when primary unavailable |
| `extensions` | Vec\<String\> | `[]` | Default extension chain |
| `domain` | Option\<String\> | None | Default domain profile |
| `mode` | AgentMode | `Ephemeral` | `ephemeral` / `persistent` / `reactive` |

### `[agent.roles.<name>]` -- per-role overrides

```toml
[agent.roles.reviewer]
model = "claude-haiku-4-5"
effort = "low"
turn_budget_usd = 0.5
```

Override fields: `model`, `backend`, `effort`, `temperament`, `context_limit_k`,
`tools`, `budget`, `thresholds`, `turn_budget_usd`.

### `[agent.data_llm]` -- DataLlmConfig

The CaMeL data-LLM boundary: untrusted tool output (MCP, plugin, web-search and network tool
results) goes to this separate, tool-less model, and the main model sees only its validated output.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `model` | String | `"claude-haiku-4-5"` | Model for data extraction: a `[models.*]` key or a builtin slug |
| `max_tokens` | u64 | 4096 | Output token limit |
| `temperature` | f64 | 0.0 | Temperature (0 = deterministic) |
| `strip_tool_calls` | bool | true | The data LLM gets no tools; `false` fails config loading |
| `output_schema` | JSON | none | Keys the data LLM's JSON output must have (`required`) |
| `sanitize_input` | bool | true | Strip known injection phrases before the call |
| `timeout_ms` | u64 | 30000 | Time limit for one data-LLM call; a slower call withholds the content |
| `max_input_bytes` | usize | 32768 | Most untrusted text one call is given; the rest is cut off |

Leaving the section out turns the boundary off. With it set, the tool loops roko runs itself send
the output of MCP, plugin, web-search, retrieval and network tools through the data LLM: those of
every agent roko builds for an API provider (Anthropic, OpenAI-compatible, Gemini, Perplexity,
Cerebras), and ACP's. The model sees only the extracted summary and facts, or a notice that they
were withheld. CLI providers run their own tool loops, so it cannot cover them. The data model
must be one roko calls over an API: if roko cannot build it, the agent fails to start, or the ACP
turn fails, rather than run without the boundary. A run a chat host starts over `/mcp` is refused
while the section is left out, unless `[serve.mcp] allow_without_data_llm = true`.

---

## `[authoring]` -- AuthoringConfig

Which model writes and revises plans. Frontier models plan and cheap models
execute, so the planner is chosen apart from the models that run tasks.

```toml
[authoring]
planner_model = "claude-opus-4-6"   # a key from [models], or a builtin slug
max_generation_usd = 2.0            # what one plan writing may spend
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `planner_model` | String | `""` (unset) | Model for every plan generate and revise path: `roko plan generate` / `regenerate`, `roko run --plan` and the plan-writing sizes of `roko run`, and the serve runtime's generate and revise |
| `max_generation_usd` | Float | `2.0` | What one plan generation's planner calls may cost together, in USD. Once they have, the generation makes no further call: a retry it needs stops it with an error that names the cap, and an improvement it would ask for (hidden runner output, missing source checks, spec quality) is skipped. `0` sets no cap; `roko plan generate --max-usd` overrides it. The cap shows in the generation's progress (`max_usd`) |

Precedence (`model_selection::resolve_planner_model`): `--model`, then
`[authoring] planner_model`, then `[agent.roles.strategist] model`, then
`[agent] model`. An empty value counts as unset. It is a string rather than an
optional value so the key survives the loader, which drops keys that the
serialized default config lacks.

---

## `[runner]` -- CoreRunnerConfig

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `sandbox_level` | RunnerSandboxLevel | `"restrict"` | Live enforcement: `none`, `observe`, `restrict`, `isolate`, or `quarantine` |
| `dangerously_skip_permissions` | bool | false | Run agents without the provider's own permission checks (Claude `--dangerously-skip-permissions`, the Codex and Gemini bypass modes). Off by default, and nothing turns it on by itself: `roko plan run`, the direct agent flows (`plan generate`, `research`, and the one-task path of `roko run`), the in-process chat session (`ChatAgentSession`: plain `roko` on a terminal, `roko "<prompt>"` and `roko agent chat --provider`), template dispatch in `roko serve` and the legacy ACP pipeline read this key, and the other spawn paths never skip. Rejected in strict/shared config |
| `worktree_per_task` | bool | true | `roko plan run` runs each task in its own git worktree and delivers finished plans into the run's batch branch, `roko/work/<slug>`, never the operator's checkout; the run ends with the `git merge` that takes the work (gap-4ec59f). A workdir that is not the top level of a git checkout with a commit runs its tasks in the shared working tree. `--worktree-per-task` and `--no-worktree-per-task` override it per run, and a server's runs follow the server's value |
| `allow_unguarded_agents_in_checkout` | bool | false | Whether a task attempt in the operator's shared checkout (no worktree of its own) may run on a Codex, Cursor or Gemini CLI agent, Hermes or an OpenClaw ACP session. roko cannot check those agents' commands before they run, so by default failover passes them over there, and an attempt no other provider can take fails with `no guarded provider for a shared-checkout attempt` (decision 1214, bug-cc24e9). An OpenClaw `infer` run runs no tool and is not passed over. Set it to accept the risk |

---

## `[providers.<name>]` -- ProviderConfig

```toml
[providers.anthropic]
kind = "anthropic_api"
api_key_env = "ANTHROPIC_API_KEY"
max_concurrent = 50
timeout_ms = 120000
ttft_timeout_ms = 30000
connect_timeout_ms = 5000
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `kind` | ProviderKind | *required* | Provider type (see below) |
| `base_url` | Option\<String\> | None | API base URL, naming the API's version path (`https://api.openai.com/v1`); OpenAI-compatible calls go to `{base_url}/chat/completions` whether or not the model calls tools |
| `api_key_env` | Option\<String\> | None | Environment variable holding the API key |
| `command` | Option\<String\> | None | CLI binary name (for CLI providers) |
| `args` | Option\<Vec\<String\>\> | None | CLI arguments |
| `timeout_ms` | Option\<u64\> | None | Request timeout |
| `ttft_timeout_ms` | Option\<u64\> | 30000 | Time-to-first-token timeout |
| `connect_timeout_ms` | Option\<u64\> | None | Connection timeout |
| `extra_headers` | Option\<HashMap\> | None | Extra HTTP headers (supports `*_file` secrets) |
| `max_concurrent` | Option\<usize\> | None | Concurrency limit |
| `limits` | Option\<ProviderLimits\> | None | Rate limits and resource constraints |
| `require_confirmation` | bool | false | Require user confirmation before dispatch |
| `stream_usage` | Option\<bool\> | None | Whether a streaming request to an OpenAI-compatible server asks it to report usage (`stream_options.include_usage`). Unset means yes; set `false` for a server that rejects the field (backlog 2101) |
| `billing` | Option\<String\> | None | CLI providers: `"subscription"` bills each attempt $0, `"metered"` bills the CLI's own cost figure; unset leaves the billed amount unknown (`cost.billed_usd`) |

Provider kinds: `anthropic_api`, `claude_cli`, `codex_cli`, `openai_compat`,
`cursor_acp`, `cursor_cli`, `perplexity_api`, `gemini_api`, `gemini_cli`,
`cerebras_api`, `hermes`, `open_claw`, `ollama`.

---

## `[models.<name>]` -- ModelProfile

```toml
[models.sonnet]
provider = "anthropic"
slug = "claude-sonnet-4-6"
context_window = 200000
supports_tools = true
tool_format = "anthropic"
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `provider` | String | *required* | Must reference a key in `[providers]` |
| `slug` | String | `""` | Provider-facing model identifier |
| `context_window` | u32 | 200000 | Context window size (tokens) |
| `supports_tools` | bool | false | Whether the model supports tool use |
| `tool_format` | String | `""` | Tool format: `anthropic`, `openai_json`, etc. |

---

## `[profiles.<name>]` -- DomainProfile

See [05-presets-and-profiles.md](05-presets-and-profiles.md) for inheritance
semantics and built-in profiles.

---

## `[gates]` -- GatesConfig

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `clippy_enabled` | bool | true | Enable clippy gate |
| `skip_tests` | bool | false | Skip test gate |
| `max_iterations` | u32 | 3 | Global gate retry ceiling |
| `hand_off_continues` | u32 | 2 | How many times a plan task's implementer that hands back while its task's verify steps still fail, with turns left, is sent back to them within the same try, told what they say, before the try settles on its checks (bug-cbbaa8). Only for a provider whose tool loop roko runs, never in FAST mode; `0` turns it off. The verdict records `continues` |
| `rungs` | array of tables (`name`, `kind`, `command`, `timeout_secs`, `required`, `parallel_with`, `artefacts`, `schema`, `rubric`, `advisory`) | none | Declared gate rungs, the `code` verifier pack. The `required` `command` ones are `roko run`'s verify steps, and every `roko plan run` task with no domain, or of the `code` domain when `packs` declares no `code` pack, runs them after its own, skipping a rung whose command one of its steps already runs. A plan opts out with `[meta] workspace_rungs = false` |
| `packs` | table of tables (`[gates.packs.<domain>] rungs = [...]`) | none | Verifier packs by task domain label (`code`, `chain`, `research`, `docs` or a custom label). A plan task faces its domain's pack in place of `rungs`; a task of a domain other than `code` with no pack runs only its own verify steps, so it ends unverified rather than run the code ladder |

A rung's `kind` says what it checks. `command`, the default, runs `command` under `sh -c`.
`citations` runs once the task's verify steps pass: it looks up every DOI (Crossref, then
DataCite), arXiv id (DataCite) and http(s) URL (`HEAD`, then `GET`) that the files its `artefacts`
match cite. One that does not resolve fails the task and is named in the retry feedback; one that
cannot be looked up (no network, a timeout, a server error, or a URL roko's network policy refuses)
leaves the task unverified, never passed. Every lookup is listed in the rung's gate output. `judge`
runs then too: a helper model, from another model family than the attempt's when one is configured,
scores the files its `artefacts` match against each line of `rubric` (or the task's acceptance
criteria), with the attempt's diff as context. A score counts only when the judge quotes an artefact
word for word; a criterion without such a quote is `no_evidence`, and a rung with no counted score
is skipped. The gate output names the judge model and `cross_family`. `schema` checks JSON and JSONL
artefacts against `schema` as a JSON Schema (the draft 2020-12 keywords data contracts use: `type`,
`enum`, `const`, `properties`, `required`, `additionalProperties`, `items`, length, count and range
bounds, `pattern`, `allOf`, `anyOf`, `oneOf`, `not` and local `$ref`s), and CSV artefacts against it
as a table schema (`fields` with `name`, a `type` among `string`, `integer`, `number`, `boolean` and
`date`, and `constraints.required`; `primaryKey`). It reads `schema` from the main workspace, lists
the first 20 violations by JSON pointer or CSV row, and is skipped when the schema uses a keyword it
does not check. `confirm` (9137) asks the person the work is for to confirm the outcome: it writes
the task's review hold with its question and a summary of its `artefacts` (which it does not need)
and waits up to `timeout_secs` for an answer in the review log; a yes passes it as
`confirmed_by_user`, a no fails it, and no answer skips it. `receipt` checks an applied outbound
effect (9132) and is not built as a task rung: a plan task that must pass one fails before its agent
runs, and an advisory or optional one is skipped. Loading
fails when a rung lacks what its kind needs: a `command` rung a command, a
`schema` rung `schema` (a file relative to the task's workspace), and a `citations`, `judge` or
`schema` rung `artefacts` (globs relative to the task's workspace). `rubric` is a `judge` rung's
rubric, or a `confirm` rung's question, as text or a file path. A rung with `advisory = true` only advises: its verdict is recorded
and never fails the task, so no verify step runs it. A `judge` rung advises unless it sets
`advisory = false`; then a counted score below `[gates] llm_judge_min_score` fails the task.

---

## `[routing]` -- RoutingConfig

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `fast_task_model` | String | MODEL_FAST | Model for fast/simple tasks |
| `standard_task_model` | String | MODEL_FOCUSED | Model for standard tasks |
| `complex_task_model` | String | MODEL_DEEP | Model for complex tasks |
| `explore_epsilon` | f64 | 0.05 | Share of the routes the cascade router decides that run an eligible model drawn uniformly instead of its argmax (S02.P1-3, decision 2203), so each eligible model's logged propensity is at least ε/k. Capped at 0.10; 0 turns exploration off. A `--model` pin, a model hint or a ladder rung is never explored |

---

## `[budget]` -- BudgetConfig

Every ceiling is in USD, and `0` turns it off. A negative, NaN or infinite value is malformed: the session and
daily ceilings then refuse every call. Defaults come from `BudgetConfig` (`crates/roko-core/src/config/budget.rs`).

| Field | Type | Default | What it caps |
|-------|------|---------|--------------|
| `max_plan_usd` | f32 | 0.0 | One plan run, and nothing else. `roko plan run --budget-override` replaces it for one run |
| `max_task_usd` | f32 | 0.0 | One task of a plan run, scaled by `tier_multipliers` |
| `max_task_retry_usd` | f32 | 5.0 | One task of a plan run, across all its attempts and inside each: no attempt starts once the task's spend reaches it, and roko's tool loop makes no further model call once that spend, or it and one more call like the attempt's last, would pass it. A Claude CLI attempt gets what is left, or the plan's or the day's remainder when smaller, as its own `--max-budget-usd`. With the defaults it is the only cap a workspace has |
| `max_turn_usd` | f32 | 0.0 | One model call of a plan run. A Claude CLI chat turn gets the smallest of it and what the session and the day have left as its `--max-budget-usd`; with none of the three set, no flag |
| `max_session_usd` | f32 | 0.0 | One ACP or chat session, across its prompts or turns, checked before each model call. A call that ran and reported no usage leaves the session's spend unknown, which refuses the next call |
| `max_daily_usd` | f32 | 0.0 | One UTC day of the workspace, across the runs and commands that record to the costs log: plan runs, chat, ACP, research, plan generation, the vision loop, roko serve's dispatch and MCP tools, the per-agent sidecar, dream cycles, distillation. The day's spend is read again from `.roko/learn/costs.jsonl`, rotated archives included, before every model call; a sidecar turn is refused (`402`), and a dream cycle and a distillation are skipped quietly, once the day is spent. A row whose cost is unknown (`priced = false`), or a costs log that cannot be read, leaves the day's spend unknown, which refuses the next call. `--no-budget` lifts it for a plan run |
| `alert_at_percent` | [u8] | [50, 80] | Percentages of a plan's ceiling at which a plan run raises a budget alert |
| `prompt_token_budget` | usize | 10000 | Token budget for prompt composition |
| `tier_multipliers` | table | 0.2 / 1.0 / 3.0 / 5.0 | Multipliers of `max_task_usd` for mechanical, standard, complex and expert tasks |
| `max_agent_lifetime_usd` | f32 | 0.0 | Not enforced: no code reads it |

A plan run, plan writing and research count a call on a model roko has no rate for (no price-snapshot row, no
`[models.*]` rates, no built-in rate) at the rates of the priciest model the price snapshot knows, so that every cap
they keep binds on it: an estimate, which the call's cost row marks with `priced_as` (bug-8793bc). A plan or daily
cap still refuses such a model before its first call (gap-8548e3), except on the Claude CLI, which reports its own
cost; a run whose only cap is its tasks' ceiling calls it and counts the estimate. Chat's API turns, ACP and
distillation price through `ModelCallService`, which still counts such a call as unknown (gap-b8291a).

The session and daily ceilings are one helper, roko-learn's `spend_ceilings` (`DailyCeiling`, `SessionCeiling`,
`SpendGuard`), which the paths the `max_daily_usd` row names ask before a model call. Serve's provider probe
(`POST /api/providers/{id}/test`) writes its cost row, so the day counts it, but a spent day does not refuse it
(gap-48fca4). `max_plan_usd` used to cap more than plans; a config
that sets it is told once, in one sentence, where it would have: an ACP session or roko serve's dispatch while
`max_session_usd` is unset, `roko run "<prompt>"` while `max_daily_usd` is unset.

---

## `[pricing]` -- PricingConfig

The dated price snapshot behind API-equivalent costs (decision 2113; S04 §4.8, S08 §5.6). A
snapshot is a TOML file, `config/prices/<date>.toml`, with the schema `roko.price_snapshot/1` and
the id `prices-<date>`: one row of rates per model, in USD per 1M tokens. Snapshots are
immutable -- a rate change means a new dated file with a new id. Defaults come from
`PricingConfig` (`crates/roko-core/src/pricing_snapshot.rs`).

```toml
[pricing]
snapshot = "prices-2026-09-28"   # config/prices/2026-09-28.toml
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `snapshot` | String | `""` (unset) | Snapshot id, `prices-<date>`. Empty means unset |

Resolution order (`PriceSnapshot::for_workspace`): the id `[pricing] snapshot` names, else the
newest file in the workspace's `config/prices/`, else the copy built into the binary
(`BUILTIN_SNAPSHOT_ID`, the newest file in this repository's `config/prices/` when the binary was
built). `PriceSnapshot::price` returns `None` for a model the snapshot has no row for -- its cost
is unknown, never another model's rate. `snapshot` is a string rather than an `Option` so the key
survives the loader, which drops keys the serialized default config lacks.

---

## `[conductor]` -- ConductorConfig

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `max_agents` | usize | 8 | Maximum concurrent agents |
| `max_parallel_plans` | usize | 2 | Maximum parallel plan executions |
| `plan_failure_policy` | `skip_failed` or `fail_fast` | `skip_failed` | When a plan task fails: skip only its dependants and run the rest, or start no further task. A plan's `[meta] failure_policy` overrides it |
| `parallel_enabled` | bool | false | Enable parallel execution |
| `express_mode` | bool | false | Skip non-essential steps |
| `max_auto_fix_attempts` | u32 | 3 | Auto-fix retry limit |

---

## `[learning]` -- LearningConfig

Defaults come from `LearningConfig` (`crates/roko-core/src/config/learning.rs`), whose serde
defaults and `Default` impl agree. Checked at `7c556bc0a` (2026-09-29), most of these keys
change nothing: "No effect" marks a key that only the config tooling reads (loading,
`roko config set`, presets and config views). "No effect on Graph runs" marks a key that
`roko plan run`, and the plans that `roko run` and `roko serve` start, never read. The replan
keys `replan_on_gate_failure`, `replan_max_per_plan` and `replan_gate_attempts` were removed (see
[Removed keys](#removed-keys)).

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `auto_playbook_refresh` | bool | true | Refresh playbook rules after successful tasks. No effect |
| `knowledge_file_intel` | bool | true | Inject file difficulty profiles into agent context. No effect |
| `knowledge_warnings` | bool | true | Inject knowledge-store warnings into agent context. No effect |
| `knowledge_error_patterns` | bool | true | Match error signatures against known patterns. No effect |
| `learning_min_occurrences` | usize | 2 | Occurrences before a learned rule is promoted. No effect |
| `dream_on_completion` | bool | false | Opt in to dream consolidation on plan completion; otherwise dreams run on demand via `roko knowledge dream run`. No effect on Graph runs: nothing emits the plan-completion event (q-6b7cca) |
| `use_lookahead_router` | bool | false | Pass the cascade router's pick through `LookaheadRouter`, which may choose a cheaper tier. No effect |
| `lookahead_threshold` | f64 | 0.7 | Success probability at which the lookahead router accepts a cheaper tier. No effect |
| `override_learning_dampening` | Option\<f64\> | None | Weight of a manual model override's outcome in router learning. No effect: the router always uses 0.5 (`OVERRIDE_LEARNING_RATE`) |
| `gate_threshold_flush_interval` | u64 | 10 | Gate observations (a count, not seconds) between writes of `.roko/learn/gate-thresholds.json`; 0 is read as 1. Graph runs write the thresholds once this many observations have built up, before a plan's retry budgets are read, and when the run ends (reg-c7ecf6) |
| `t0_reflexes` | bool | false | Run the T0 reflex path in Graph task dispatch. Off by default until reflex rules are credited after verify (bug-94151f) |
| `episode_hdc_fingerprint` | bool | false | Write `hdc_fingerprint` (a hash of the prompt and outcome expanded into an HDC vector) on each persisted episode. Off by default (9226): it identifies exact inputs, measures no similarity, only the TUI context view reads it, and it was most of each `.roko/episodes.jsonl` row. Rows already written keep it |
| `frozen` | bool | false | Hold learned state fixed (decision 2218): a frozen run reads learned state and writes none, while telemetry stays on. A frozen Graph run registers no learning sinks, sets no playbook-outcome or prompt-experiment path and saves no router state at its end, and its attempts write no affect, T0 reflex or knowledge-access state. It has no loop-audit tick either: attempt open draws arms from the auditor's ledger, so the ledger and its census stay as they were, and the next live run's tick folds the frozen run's rows (gap-addf2a). Gate settlement still updates the adaptive thresholds (backlog 2222). `roko plan run --frozen-learning` freezes one run. The run's manifest records `experiment.ablation_flags = ["learning_frozen"]`, and the config fingerprint differs from a live run's. A roko binary older than this key fails to load a config that sets it, since `[learning]` denies unknown fields |
| `distill_ungated` | bool | false | Distil an episode that ran no gate into knowledge, as roko did before bug-f8655e. Off, the episode distiller (`roko_neuro::spawn_episode_distillation`, which the CLI's captures, `roko serve`'s webhook dispatches and ACP start) distils only an episode that succeeded and passed at least one gate, failing none, so plan writes, research, direct agent calls and ACP turns make no distillation call. Under `guarded_commit` `observe` or `enforce` each distillation goes through the knowledge store's guard as the batch `distill:<episode>`, proposed at once and listed by `roko learn commits`, and it commits only when the episode succeeded and failed no gate; `off` writes it straight to the store. A frozen workspace distils nothing |

The `dreams` and `knowledge` fields are the two sub-tables below.

### `[learning.dreams]` -- DreamsConfig

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `trigger_on_plan_complete` | bool | true | Plan-completion dream trigger; fires only when `learning.dream_on_completion` is also true. No effect on Graph runs: nothing emits the plan-completion event (q-6b7cca) |
| `max_concurrent` | usize | 1 | Most dream consolidations that ACP sessions run at once in one process; an ACP turn that finds this many running starts none (0 is treated as 1). The plan-completion trigger keeps its own limit of one |
| `trigger_on_acp_episodes` | bool | false | Opt in to a dream consolidation from ACP sessions once `acp_episode_threshold` episodes accumulate since the last dream report; independent of the plan-completion switches |
| `acp_episode_threshold` | usize | 10 | Episodes since the last dream report before an ACP session starts a dream (0 is treated as 1) |

### `[learning.knowledge]` -- KnowledgeProgressionConfig

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `transient_confirmations` | u32 | 2 | Confirmations for Transient -> Working promotion, with confidence at least 0.5. A Graph run re-tiers the entries it confirms by it, from a pass that surfaced an entry or a lesson that repeats it (`roko_neuro::PromotionRule`) |
| `working_contexts` | u32 | 3 | Distinct contexts for Working -> Consolidated promotion, with confidence at least 0.6; read as `transient_confirmations` is |

---

## `[experiments]` -- ExperimentsConfig

How a run randomises its learning loops on real work (S02 §4.1, decision 4115). Graph dispatch
draws each task chain's arm set at attempt open: whether the chain's prompts get knowledge,
playbooks, the sections a bandit may drop, a prompt variant, and the placebo's arm. This table
turns that off for must-succeed runs, or pins arms. Defaults come from `ExperimentsConfig`
(`crates/roko-core/src/config/experiments.rs`).

```toml
[experiments]
maximize = true
force_arms = { knowledge = "default" }
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `maximize` | bool | `false` | Maximize mode, for runs that must succeed: every holdout rate and the routing exploration rate are 0, so no loop is withheld and no route explores. Decisions are still logged. `roko plan run --no-holdout` turns it on for one run |
| `force_arms` | BTreeMap\<String, String\> | `{}` | Layers pinned to an arm, by layer name (`knowledge`) or loop id (`L-know`): `learned`, `default` or `global_off`. Estimates leave the chains of such a run out |

---

## `[sections]` -- SectionsConfig

The prompt sections the section bandit (S02 L9, loop `L-sec`) never leaves out, on top of the
built-in pinned ones: the role's identity, the task spec, the verify instructions, the tool policy
and the safety rules. On the learned arm of its chain, a Graph attempt's prompt may leave a
droppable section out, at most 20% of the time over the section's first 100 opportunities and 50%
after, so that the section's effect on verified passes can be measured. Defaults come from
`SectionsConfig` (`crates/roko-core/src/config/sections.rs`).

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `pinned` | Vec\<String\> | `[]` | Canonical section names (`conventions`, `domain_context`, ...) the section bandit never leaves out of a prompt |

```toml
[sections]
pinned = ["conventions"]
```

---

## `[pipeline]` -- PipelineConfig

Four complexity bands with per-band retry overrides:

```toml
[pipeline.mechanical]
max_iterations = 1

[pipeline.focused]
max_iterations = 2

[pipeline.integrative]
max_iterations = 3

[pipeline.architectural]
max_iterations = 5
```

---

## `[serve]` -- ServeConfig

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `auto_orchestrate` | bool | true | Auto-start orchestration on plan execution |
| `terminal_enabled` | bool | false | Expose the PTY terminal routes |
| `terminal_commands` | Vec\<String\> | `[]` | Command lines a terminal session may run instead of the login shell; any other `command` is refused |
| `terminal_max_sessions` | usize | 8 | Most PTY sessions open at once; `0` lifts the cap |
| `terminal_session_ttl_secs` | u64 | 28800 | Seconds a PTY session may live, attached or not; `0` lifts the limit |
| `revision_max_retries` | u32 | 1 | Times `POST /api/plans/{id}/revise` asks the planning agent again, with the validation diagnostics, after a revision that fails validation; `0` makes one attempt only |

### `[serve.auth]` -- ServeAuthConfig

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `enabled` | bool | false | Enable authentication middleware |
| `api_key` | String | `""` | Legacy single API key |
| `api_keys` | Vec\<ApiKeyEntry\> | `[]` | Named scoped API keys |

### `[serve.mcp]` -- ServeMcpConfig

Runs a chat host starts through the `/mcp` endpoint's `run_prompt` and `plan_run` tools
(`docs/v3/26-HTTP-API.md` 8.41). Runs started any other way are not affected.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `max_run_usd` | f64 | 5.0 | Most a run may spend; each call names its own `max_usd`, at most this, which becomes the run's budget ceiling |
| `allow_without_data_llm` | bool | false | Let such a run start without the data-model boundary (`[agent.data_llm]`); by default it is refused |

---

## `[server]` -- ServerConfig

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `bind` | String | `"127.0.0.1"` | Bind address |
| `port` | u16 | 6677 | The port `roko serve` listens on, and the one config key for it: `--port`, then the `PORT` variable, then this key (`ServerConfig::listen_port`) |
| `cors_origins` | Vec\<String\> | `[]` | Allowed CORS origins |
| `allowed_hosts` | Vec\<String\> | `[]` | Names, besides `localhost` and IP addresses, that `roko serve` is reached by (a reverse proxy's or platform's domain, a machine name on a non-loopback bind). `/api`, `/mcp` and the sockets refuse any other `Host` with 403, auth on or off (DNS rebinding); a page on a listed name may also write. Names only; showcase mode ignores it ([26-HTTP-API](../../26-HTTP-API.md) §5.2) |

---

## Removed keys

These keys were removed because nothing read them, or another key does their job. Loading an
old `roko.toml` that sets one still works: the key is dropped with a warning that says why.
`roko config validate` reports the key as removed, so delete the line, and
`roko config set` refuses it with the same reason.
The list is `REMOVED_CONFIG_KEYS` in `crates/roko-core/src/config/loader.rs`.

| Key | Why it went |
|-----|-------------|
| `runner.max_concurrent_plans` | No plan run read it. `conductor.max_parallel_plans` (or `roko plan run --max-parallel-plans`) sets how many plans run at once (gap-6bc156) |
| `gates.domain_gates` | No gate ran its commands. Give the plan tasks of that domain their own verify commands (gap-7a3527) |
| `learning.replan_max_per_plan` | No plan run revises a plan on gate failure, so it limited nothing (gap-7a3527) |
| `learning.replan_gate_attempts` | As for `replan_max_per_plan` (gap-7a3527) |
| `learning.replan_on_gate_failure` | No plan run revises a plan on gate failure: a failed task is retried up to its `max_retries`. The post-gate LLM reflection it also turned on was retired, since no retry prompt read it (backlog 4109, 4110) |
| `[prd]` (the whole section) | The PRD pipeline was removed, `auto_plan` with it: plans come straight from a prompt (`roko run --plan`, `roko plan generate`), so nothing reads the PRD lifecycle settings |
| `[executor]` (the whole section) | The CLI-only parallel executor it configured never ran in a plan run. `conductor.max_parallel_plans` sets how many plans run at once, and `runner.worktree_per_task` (on by default) runs each task in its own git worktree (gap-666ab3, gap-4ec59f) |
| `[tools]` (the whole section) | No tool call read its `allow`, `deny` or `[tools.profiles.<name>]` lists, nor the v1 `prefer_mcp`, `global_denied` and `mcp_timeout_secs`. `[agent.roles.<role>] tools` narrows what a role's agent may run (gap-0ea248, bug-d5051e) |
| `prompt.token_budget` | v1 key that nothing read from roko.toml; `budget.prompt_token_budget` is the current key (bug-d5051e) |
| `prompt.role` | v1 key that nothing read from roko.toml; `--role` chooses the agent role (bug-d5051e) |
| `prompt.files`, `prompt.budgets`, `prompt.context_budgets` | v1 keys that nothing read (bug-d5051e) |
| `serve.port` | `[server].port` sets the same port, and `roko serve` counted only one of the two; set the port in `[server].port` (bug-76085e) |
| `timeouts.hard_run_secs`, `task_attempt_secs`, `gate_effect_secs`, `agent_silence_secs`, `scheduler_no_progress_secs`, `dream_consolidation_secs`, `workspace_lock_secs`, `post_run_cleanup_secs`, `acp_request_ms`, `graph_node_secs`, `lost_effect_secs` | Only Runner-v2 read them, or nothing did. `[timeouts] plan_total_secs` caps a plan run, `agent_dispatch_secs` (or a task's `timeout_secs`) a task attempt, the three gate-step keys the gates, `tool_execution_ms` an agent's tool call (an ACP tool call has a fixed two minutes), and `[conductor] task_stall_secs` ends an attempt that falls silent (find-8208c3) |
| `learning.knowledge.consolidated_age_days`, `learning.knowledge.demotion_balance_threshold` | Nothing read them: no knowledge entry is promoted past Consolidated, and nothing demotes by balance (find-bc8c2f) |
| `[conductor.watchers.context_window_pressure]`, `cost_overrun`, `review_loop`, `spec_drift`, `stuck_pattern`, `time_overrun`, `worktree_count`, and `conductor.context_window_small_tokens`, `context_window_opus_tokens`, `context_pressure_lookback` | Their conductor watchers were removed because no Graph run could feed them (find-06bbc6, find-a2f66a); the four watchers a Graph run feeds keep their sections (find-bc8c2f) |

---

## Other Sections

| Section | Struct | Purpose |
|---------|--------|---------|
| `[graduation]` | `GraduationConfig` | Bus-to-Store promotion policies |
| `[watcher]` | `WatcherConfig` | Filesystem watcher settings |
| `[tui]` | `TuiConfig` | TUI display preferences |
| `[timeouts]` | `TimeoutConfig` | Global timeout defaults |
| `[statehub]` | `StateHubConfig` | StateHub projection history retention |
| `[scheduler]` | `SchedulerConfig` | Cron scheduling |
| `[webhooks]` | `WebhooksConfig` | Webhook configuration |
| `[github]` | `GitHubConfig` | GitHub repository identity and workflow settings |
| `[subscriptions]` | `Vec<SubscriptionConfig>` | Event subscriptions |
| `[deploy]` | `DeployConfig` | Cloud deployment settings |
| `[perplexity]` | `PerplexityConfig` | Perplexity API settings |
| `[gemini]` | `GeminiConfig` | Gemini API settings |
| `[chain]` | `ChainConfig` | Chain client config (deprecated) |
| `[relay]` | `RelayConfig` | Relay transport config (to be relocated) |
| `[feed_agents]` | `FeedAgentsConfig` | Feed agent configuration |
| `[validation]` | `ValidationConfig` | Validation strictness settings |
| `[cold_storage]` | `ColdStorageConfig` | Cold-storage archival settings |
| `[retention]` | `RetentionConfig` | How long finished runs' event histories are kept: `run_history_days` (30; 0 keeps every run's) and `run_history_keep` (the newest 128 whatever their age), under the retention `roko serve` and `roko cache prune` apply |
| `[prompt]` | `PromptConfig` | Prompt composition knobs |
| `[resources]` | `ResourcesConfig` | Disk budget and GC policy |
| `[dreams]` | `DreamScheduleConfig` | Dream cycle scheduling |
| `[daimon]` | `DaimonConfig` | Affect engine configuration |
| `[[agents]]` | `Vec<AgentDefinition>` | Named agent definitions |
| `[[groups]]` | `Vec<GroupDefinition>` | Persistent group definitions |
| `[[repos]]` | `Vec<RepoConfig>` | Per-repository configuration blocks |
