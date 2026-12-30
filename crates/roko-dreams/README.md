# roko-dreams

Offline consolidation: a dream replays past episodes, has a model distil them into knowledge, and writes a report.

## What it is

A dream is an offline batch over the episode log. It clusters completed episodes by plan and task shape, asks a model
to review each batch, writes what the model distilled into durable knowledge (roko-neuro), and writes a JSON report,
which also holds the playbook it drafts for each reliable success cluster. It is a layer 2 library
(`[package.metadata.roko] layer = 2`) over roko-core, roko-neuro, roko-learn, roko-agent and roko-primitives.

Dependents: roko-cli, roko-serve, roko-acp and roko-compose. Dreams run only when something asks for one:

- `roko knowledge dream run` (`dispatch_knowledge_dream`, `dream_run` and `build_dream_runner` in
  `crates/roko-cli/src/commands/knowledge.rs`);
- `roko daemon start` (`daemon_start` in `crates/roko-cli/src/daemon.rs`), which runs roko-serve's idle-time loop
  (`start_dream_loop` in `crates/roko-serve/src/dreams.rs`), scheduled by the `[dreams]` config section;
- an ACP turn, when `[learning.dreams] trigger_on_acp_episodes` is on (off by default;
  `crates/roko-acp/src/bridge_events/cost.rs`).

No plan run starts a dream.

## Main types and functions

- `DreamRunner` (`src/runner.rs`): the facade callers use. `consolidate_now` and `consolidate_async` run one dream
  cycle, then `consolidate`, a pass over the knowledge store. `DreamLoopConfig`, `DreamSchedulePolicy` and
  `DreamTrigger` say when a dream is due; `DreamBudget` bounds one.
- `DreamCycle` and `DreamCycleReport` (`src/cycle.rs`): one cycle. `AgentDispatcher` is the hook that sends the
  review prompt to a model. `build_dream_review_dispatcher` builds one from a `DreamAgentConfig`: through the
  caller's `ModelCaller` when it has one, otherwise with roko-agent's `create_agent_for_model`.
- `select_replay_episodes` and `compute_replay_utility` (`src/replay.rs`): which episodes a dream replays, weighted by
  utility (Mattar and Daw), with an affect-aware variant.
- `imagine` and `counterfactual_episode` (`src/imagination.rs`): counterfactual episodes for later validation.
- `enumerate_threats` and `threat_warning_entries` (`src/threat.rs`): failure scenarios from the episodes, and
  warning entries for the severe ones.
- `StagingBuffer` (`src/staging.rs`): the hypotheses a dream generates climb `ConfidenceStage`s there; nothing
  promotes one into the knowledge store, since that takes waking validation the buffer cannot see (bug-7e0556), and
  one left `Raw` for 7 days is garbage-collected.
- `generate_routing_advice` and `load_dream_routing_advice` (`src/routing_advice.rs`): advice a dream leaves for
  routing. ACP reads it (`crates/roko-acp/src/bridge_events/provenance.rs`); plan runs do not.
- `HypnagogiaEngine` (`src/hypnagogia.rs`): the sleep-onset association stage.
- `phase2` (`src/phase2/`): what the cycle uses of the phase-2 designs: the `DreamJournal` that `DreamRunner` appends
  to and `roko knowledge dream journal` reads, and the heuristic fitness classes (`evolution`).

## Invariants and files

- A dream learns only from attempts that carry a settled learning label, and it applies the hindsight corrections
  that relabel a later-failed success.
- A dream changes the knowledge store. The entries it writes are what its review model distilled, at the Transient
  tier and the dream channel's trust in the confidence the model stated; the regressions, strategies and hypotheses it
  builds from templates stay in its report and staging buffer (bug-7e0556). Prompts keep a dream's entry out until a
  run's lesson confirms it, and a dream's entry confirms no other. Besides its entries, `DreamRunner::consolidate`
  merges similar entries, then runs the store's `decay`, a fixed balance tax (`demurrage`) and `gc_with_freeze`.
- A dream saves no playbook. The one it drafts for a cluster of more than three successes is a template of the
  cluster's ids, model and gates, so it stays in the cluster's report (`DreamClusterReport::playbook`), and the
  report's `playbooks_created` stays 0 (bug-d97983). Prompts read playbooks from `.roko/learn/playbooks/`, which
  Graph runs' verified passes write.
- Each dream's journal entry records the trigger its caller gave (`consolidate_now` and `consolidate_async` take
  one), the tokens its review calls spent and how long it and its compression took; an entry that cannot be written
  fails the dream (bug-7257cb).
- Each dream costs model calls, so nothing schedules one by default on a plan run.

Files:

| Path | Read or written |
|---|---|
| `.roko/episodes.jsonl` | read: the episodes a dream replays |
| `.roko/neuro/knowledge.jsonl` | written: distilled and merged entries, and the consolidation pass |
| `.roko/dreams/dream-<ms>.json`, `.roko/dreams/cross-episode/` | written: cycle reports |
| `.roko/dreams/counterfactuals.jsonl` | written: counterfactual episodes |
| `.roko/dreams/staging-buffer.json`, `.roko/dreams/journal.jsonl` | written: staged insights, the journal |
| `.roko/learn/dream-routing-advice.json` | written: routing advice |
| `.roko/learn/c-factor.jsonl` | read: the c-factor history a dream checks for regressions |
| `.roko/signals.jsonl` | appended: `dreams:regression` and `cfactor:regression` signals |

## Cargo features

None.

## Testing

```bash
cargo test -p roko-dreams
cargo test -p roko-dreams --test consolidation_roundtrip
```

- `tests/consolidation_roundtrip.rs`: one `DreamCycle` with a fake `AgentDispatcher` and temporary stores: episode
  ingestion, persisted knowledge, report read-back, and knowledge compression.

See [docs/ARCHITECTURE.md, "Feedback and learning"](../../docs/ARCHITECTURE.md#28-feedback-and-learning) for what
is live, in shadow and held on the learning side.

## Why it looks like this

- Dreams run on demand: a dream after every plan cost a model call that nobody read, so
  `[learning] dream_on_completion` defaults to off (bug-470de8).
- Dream work is held: on Will's decision of 2026-09-29 its open items stay open but out of the work queue, rather
  than parked (dec-e70592).
- Replay reads the settled learning label, never a provider's claim of success (gap-88c547, gap-eb82c9).
- Hindsight relabels reach dream replay too, so a success that a later verify failed replays as a failure
  (gap-b95d94).
- No dream archive and no per-phase compute budget. `.roko/dreams/archive.jsonl` had a reader (`roko knowledge dream
  archive` and the dashboard's dream view) and no writer: the knowledge store already holds what a cycle promotes. The
  budget tracker charged each phase a made-up cost per entry, and no cycle was ever given one. Both were deleted
  (gap-fadf83).
