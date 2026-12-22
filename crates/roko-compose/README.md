# roko-compose

Prompt assembly for roko: the role system prompt every agent runs with, and the composer that fits prompt sections to
a token budget.

## What it is

The crate sits in layer 2. Its dependents are roko-cli, roko-serve and roko-acp, plus roko-runtime and roko-tests as
dev-dependencies. Three surfaces build their system prompts here, through one constructor:

- plan tasks: roko-cli's `PromptAssembler` (`crates/roko-cli/src/dispatch/prompt_builder.rs`) builds a
  `RoleSystemPromptSpec` for every try and adds what the plan path gathers (knowledge, playbooks, error patterns,
  retry feedback);
- editor sessions: roko-acp's `AcpSession::build_system_prompt` (`crates/roko-acp/src/session.rs`);
- roko's chat (plain `roko` in a terminal, and its one-shot `roko "<prompt>"`): roko-cli's chat session
  (`crates/roko-cli/src/chat_session.rs`).

roko-serve's dispatch (`crates/roko-serve/src/dispatch.rs`) uses `SystemPromptBuilder` directly. The default build
uses roko-learn's playbooks, skills and section-effectiveness registry and roko-neuro's context chunks; roko-agent,
roko-daimon and roko-dreams serve the parked cross-cut functors.

## Main types and functions

- `RoleSystemPromptSpec`, `TaskContext` (`src/role_prompts.rs`): the typed spec of a system prompt: the role, the
  surface, the task's context and files, the tool allowlist, and the learned extras. `compose_build_with_budget` and
  its variants fit the result to a token budget. The module also loads the built-in role policies from the bundled
  manifest (`builtin_role_profile_for`, `builtin_role_policy_from_manifest`).
- `SystemPromptBuilder` (`src/system_prompt_builder.rs`): builds the prompt layer by layer, each layer in a cache
  tier: role identity, conventions and tool instructions (system); domain context and active signals (session);
  task context, techniques and anti-patterns (task); gate feedback and affect guidance (dynamic). `build` emits the
  layers in tier order and normalizes whitespace (`normalize_for_caching`).
- `role_identity_for`, `surface_identity_for`, `PromptSurface` (`src/role_identity.rs`): the identity text that
  opens every system prompt: the plan roles' identities (a role without one gets a one-line identity naming it),
  the editor identities (`EDITOR_PLAN`, `EDITOR_RESEARCH`, `EDITOR_CODE`) and `CHAT`.
- `PromptComposer`, `PromptSection`, `SectionPriority`, `Placement`, `CacheLayer`, `PromptBuild`
  (`src/prompt.rs`): fit labeled, priority-tagged sections to a token budget. `PromptComposer` implements the kernel
  `Compose` trait, and `CompositionManifest` records what was kept and what was dropped, without the prompt text.
  `estimate_tokens` counts four bytes per token, rounded up.
- `SectionScorer`, `GoalDirectedHeuristicScorer` (`src/scorer.rs`): rank sections under budget pressure.
- `budget_for`, `adaptive_budget_for` (`src/budget.rs`): each role's section caps, scaled to the model's context
  window.
- `dynamic_placement` (`src/attention.rs`): orders sections for the model's attention curve.
- `MultiPatchForager`, `SourceForagingProfile` (`src/foraging.rs`): the predictive-foraging helpers the plan path's
  context retrieval uses.
- `BudgetPredictor` (`src/budget_predictor.rs`): predicts a task's token budget from its features and efficiency
  history.
- `detect_conventions`, `ProjectConventions` (`src/conventions.rs`) and `TokenCounter` (`src/token_counter.rs`):
  project conventions and model-aware token counts, which roko's chat uses.

```rust
use roko_compose::{Placement, PromptComposer, PromptSection, SectionPriority};
use roko_core::{Budget, Compose, Context};
use roko_std::NoOpScorer;

let role = PromptSection::new("role", "You are a Rust engineer.")
    .with_priority(SectionPriority::Critical)
    .with_placement(Placement::Start)
    .into_signal()?;
let task = PromptSection::new("task", user_request)
    .with_priority(SectionPriority::Critical)
    .with_placement(Placement::End)
    .into_signal()?;
let prompt = PromptComposer::new().compose(&[role, task], &Budget::tokens(8000), &NoOpScorer, &Context::now())?;
```

## Invariants and files

- Composers do not read files. The caller reads them and passes their contents in as sections, so composition is a
  pure function of its inputs (`src/lib.rs`).
- The role tier of a system prompt (identity, conventions, tool policy) is byte-identical for every task of a role,
  so a provider's prompt cache holds across tasks. Editing an identity string invalidates every cached prompt of that
  role.
- Under budget pressure sections drop lowest priority first. A `Critical` section is never dropped: if one alone
  exceeds the budget, `PromptComposer` returns an error.
- Files: `budget_predictor::load_or_calibrate` reads `budget-predictor.json` in the learn directory it is given, or
  calibrates from that directory's `efficiency.jsonl`. roko-cli's `check_budget_admission`
  (`crates/roko-cli/src/run.rs`) passes `.roko/learn/`. The crate reads and writes no other `.roko/` file.

## Cargo features

- `hdc` (default): turns on roko-neuro's `hdc` feature, and compiles `PromptComposer::with_hdc_dedup`, an opt-in
  filter of duplicate sections that no caller in the workspace turns on.
- `cross-cut-functors` (off by default; parked, decision 9201): the cross-cut functors (`cross_cut`,
  `memory_functor`, `daimon_functor`, `dreams_functor`, `safety_functor`, `natural_transforms`) and
  `CrossCutArbitrator`. Nothing outside the crate calls them (decision 9223).

## Testing

```bash
cargo test -p roko-compose
cargo test -p roko-compose --test system_prompt_snapshot
cargo test -p roko-compose --features cross-cut-functors
```

- `tests/system_prompt_snapshot.rs`: an insta snapshot of each role's system prompt (`tests/snapshots/`). A prompt
  change shows up as a snapshot diff; review it with `cargo insta review`.
- `tests/cache_stability.rs`: tasks of one role share the role tier byte for byte, whatever their task, files or
  domain.
- `tests/property_tests.rs`: `normalize_for_caching`, `SystemPromptBuilder::build`, `estimate_tokens` and the
  `SectionPriority` order.

## Why it looks like this

- **One constructor for every system prompt.** Plan tasks, roko's chat and editor sessions built their prompts three
  ways, and the editor's prompt lost its working directory (find-abe4be).
- **Only the identities of the role templates survive.** The template bodies rendered prompts no run sent; their
  identity strings live in `src/role_identity.rs` (find-d23ce7).
- **One retrieval design.** An uncalled second design (a bidding context provider, its Graph cells and a retrieval
  bidder) was deleted; the plan path's prompt builder is the one that runs (find-a403de).
- **No plan enrichment, context mesh or history compaction here.** A 12-step pipeline that would have written plan
  artifacts (briefs, decompositions, research memos, verify scripts) with a model per step, an `AGENTS.md` parser, a
  cross-agent context mesh and a conversation compactor sat in this crate with no caller, and were deleted
  (find-74e0d3). A plan comes from `roko plan generate` and `roko research enhance-plan`; roko-agent's tool loop
  compacts a long conversation itself (`tool_loop/compaction.rs`).
- **Budgets allocate density-greedy.** The VCG auction and its learning bidders were retired because no run ever
  registered a bidder; the strategy names still parse (backlog 4218).
- **A task's declared files get a section of their own**, under the role's file budget, so a long spec cannot crowd
  out the structured context (bug-a8a787).
- **Review and fix roles keep their verify commands and gate feedback** despite their small context budget
  (gap-c8bfc8).
- **The conventions layer carries no layout of roko's own repository.** A fixed stanza once sent every agent,
  whatever its project, to `.roko/plans/` files that only roko's repository has (bug-7ecea3).
