# roko-compose

`Composer` implementations for Roko — assemble signals into structured outputs under a resource budget.

## Install

```toml
[dependencies]
roko-compose = { path = "../roko-compose" }
roko-core = { path = "../roko-core" }
```

## How a role's system prompt is built

A plan task's agent (`roko run`, Graph plan runs) gets its system prompt from one constructor:

1. roko-cli's `dispatch::prompt_builder::PromptAssembler::assemble` builds a `RoleSystemPromptSpec`
   (`src/role_prompts.rs`) from the task's role, its `TaskContext` (task text, plan, workspace, context and files) and
   its tool allowlist, plus what the plan path gathered: knowledge from the roko-neuro store, playbooks, skills, group
   pheromones and a retry's gate feedback.
2. The spec drives `SystemPromptBuilder` (`src/system_prompt_builder.rs`) layer by layer: the role identity
   (`src/role_identity.rs`), conventions, tool policy, anti-patterns, domain, context, files, task, gate feedback and
   the learned extras. Each layer has a cache tier, and `build` normalizes whitespace so the prefix stays byte-stable
   for provider prompt caching.
3. `PromptComposer` (`src/prompt.rs`) fits the sections to the token budget (per-role caps in `src/budget.rs`), and
   `dynamic_placement` (`src/attention.rs`) orders them for the model's attention curve.

## What's inside

| Type | Purpose |
| --- | --- |
| `RoleSystemPromptSpec` | The typed spec of a role's system prompt (see above) |
| `SystemPromptBuilder` | The layered, cache-tiered system prompt builder the spec drives |
| `PromptSection` | One labeled, priority-tagged, placement-tagged prompt fragment |
| `PromptComposer` | Assembles sections into a final `Prompt` signal under a token budget |
| `SectionScorer` | Ranks sections by priority × recency × relevance |
| `PromptBuild` | Return struct carrying the assembled prompt + dropped-section bookkeeping |
| `ContextStrategy` | Knobs: U-shape placement, priority-based dropping, cache-friendly ordering |
| `CacheLayer` | Stable prefix for prompt-caching across runs |

## Example

```rust
use roko_compose::{Placement, PromptComposer, PromptSection, SectionPriority};
use roko_core::{Budget, Composer, Context};
use roko_std::NoOpScorer;

let role = PromptSection::new("role", "You are a Rust engineer.")
    .with_priority(SectionPriority::Critical)
    .with_placement(Placement::Start)
    .into_signal()?;
let task = PromptSection::new("task", user_request)
    .with_priority(SectionPriority::Critical)
    .with_placement(Placement::End)
    .into_signal()?;

let prompt = PromptComposer::new()
    .compose(&[role, task], &Budget::tokens(8000), &NoOpScorer, &Context::now())?;
```

## Design principle

**Composers do not read files.** The app layer reads files, wraps their contents in `Signal<PromptSection>`s, and passes them to the composer. This enforces the strict I/O boundary — composers are pure functions of their inputs.

## Token estimation

`estimate_tokens(text)` uses a 4-bytes-per-token heuristic. Swap in a real tokenizer (tiktoken/huggingface) upstream if you need precision; the composer only cares that the function is monotonic.

## U-shape placement

`PromptComposer` honors `Placement::Start`, `Placement::End`, and `Placement::Body`. Under budget pressure, `Body`-placed sections get dropped first (lowest priority), preserving the U-shape attention pattern (critical info at start and end of the prompt).
