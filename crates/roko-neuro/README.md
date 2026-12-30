# roko-neuro

The durable knowledge store: the lessons runs learn, and how they are admitted, ranked, promoted and retired.

## What it is

roko-neuro keeps what roko has learned as `KnowledgeEntry` rows in an append-only JSONL file. It decides which
lessons get in, how they rank in retrieval, how they move between tiers, and when a run's lessons become visible to
other runs. It is a layer 2 library (`[package.metadata.roko] layer = 2`) over roko-core, roko-fs, roko-agent and
roko-learn.

Dependents: roko-cli, roko-serve, roko-acp, roko-agent-server, roko-compose and roko-dreams. On a plan run,
roko-cli's `VerifiedKnowledgeSink` (`crates/roko-cli/src/runtime_feedback/verified_knowledge.rs`) feeds each verified
attempt to `RuntimeKnowledgeLifecycle`, and the prompt builder (`crates/roko-cli/src/dispatch/prompt_builder.rs`)
reads entries back into prompts. `roko knowledge` (`crates/roko-cli/src/commands/knowledge.rs`) is the operator's
view: query, stats, gc, retire, backup and restore, export and import, sync.

## Main types and functions

- `KnowledgeEntry`, `KnowledgeKind`, `KnowledgeTier` (`src/lib.rs`): an entry's content, kind (`Insight`,
  `Heuristic`, `AntiKnowledge`, `Warning`, `CausalLink`, `StrategyFragment`), confidence, half-life, balance and
  tier. Each kind's default half-life is a constant beside them (`INSIGHT_HALF_LIFE_DAYS` and its siblings). A kind
  or tier name this binary does not know, such as a newer binary's, reads as `Unknown(name)` and is written back
  unchanged.
- `NeuroStore` (`src/lib.rs`): the backend trait (`init`, `query`, `ingest`); `KnowledgeStore` implements it.
- `KnowledgeStore` (`src/knowledge_store/mod.rs`): the file-backed store. `for_workdir` and `for_layout` open it;
  `query` and `query_hits` rank entries (`src/knowledge_store/query.rs`) over a snapshot that a process parses once
  per version of the store's files (`src/knowledge_store/snapshot.rs`); `ingest`, `add` and `reinforce` write
  (`src/knowledge_store/crud.rs`); `decay`, `gc` and `compact` maintain (`src/knowledge_store/gc.rs`); `export` and
  `import` move entries with a Merkle root (`src/knowledge_store/backup.rs`).
- Guarded commit (`src/knowledge_store/commit.rs`): `KnowledgeStore::with_commit_batch` tags a run's entries with
  its batch, and `propose_batch` commits or rolls the batch back through roko-learn's `GuardedStore` under
  `KnowledgeChecks`. `recover_orphaned_batches` settles the batch of a run that ended before deciding it.
- `KnowledgeStore::retire` (`src/knowledge_store/retire.rs`): a person's retirement of one entry, kept in a ledger.
  `src/knowledge_store/pending.rs` holds a guarded run's confirmations until its batch settles.
- `RuntimeKnowledgeLifecycle` (`src/lifecycle.rs`): one entry point for runtime episodes and gate observations. It
  admits or confirms a lesson, reinforces the entries a prompt surfaced, promotes tiers and writes a receipt.
- `KnowledgeAdmissionStore` and `evaluate_admission` (`src/admission.rs`): candidates wait in a log until their
  evidence meets the admission thresholds.
- `PromotionRule` and `HeuristicStore` (`src/tier_progression.rs`): the one rule that moves an entry up a tier as
  confirmations arrive (`PromotionRule::from_config` reads `[learning.knowledge]`), and the heuristics store.
- `Distiller` and `spawn_episode_distillation` (`src/distiller.rs`, `src/episode_completion.rs`): a background
  model call that turns a gate-passed episode into entries. serve, ACP and roko-cli's capture paths start it.
- `send_sync` and `receive_sync` (`src/sync_protocol.rs`): versioned, checksummed envelopes for
  `roko knowledge sync <peer>`, carried as files.

## Invariants and files

- Every store of a file in one process shares that file's write gate (`write_gate_for`), and processes take a lock,
  so read-modify-write cycles never interleave. `decay` and `gc` rewrite the file atomically through a temporary
  sibling.
- A line of `knowledge.jsonl` that does not parse (a torn line, a newer binary's entry in a shape this one does not
  know, bytes that are not UTF-8) is skipped by reads, with a warning, and kept byte for byte by every rewrite, after
  the entries: no rewrite deletes what it did not understand. Imports and exports refuse such a store. An append
  after a torn last line starts on a new line, so the rows it adds read; the confirmations, held confirmations and
  retirement logs append the same way.
- A guarded run's entries are invisible to other runs until its batch commits. The batch commits only when the run
  delivered every plan it set out to (`Delivery`); a rollback deletes the entries.
- A retired entry stays retired whatever writes it back (a restore, an import, a sync, a rollback): every read applies
  the retirement ledger. Retrieval skips retired entries, and other runs' uncommitted ones.
- A query reads the store's snapshot, the entries as a read gives them, which a process reuses while
  `knowledge.jsonl` and the retirement ledger keep their stamps (device, inode, length, modification time). A
  snapshot is kept only when both files were last written at least 3 seconds before the read, so that no later
  write can leave a stamp as it was, and the store's own writes drop it. Write paths read the file under the write
  lock.
- An entry lists the newest 32 contexts that confirmed it (`RECENT_CONTEXTS`, `distinct_contexts`) and counts them
  all (`distinct_context_count`, read through `context_count`); promotion reads the count. A line written before the
  count was kept lists every context and reads with their number as its count; the store's next rewrite keeps the
  newest 32.
- Only an episode that passed a gate is distilled, unless `[learning] distill_ungated`; a frozen workspace distils none.
- An entry enters the store at the tier it arrives with, from any source (a run-time lesson enters Transient); only
  `PromotionRule` moves it up, whatever raised its confidence (a confirmation, usage, a falsifier's immunity). Low
  confidence demotes it to Transient. Its kind sets its half-life (`KnowledgeKind::default_half_life_days`), not
  its tier.

Files:

| Path | Written by |
|---|---|
| `.roko/neuro/knowledge.jsonl` | `KnowledgeStore` |
| `.roko/neuro/knowledge-confirmations.jsonl` | `KnowledgeStore` |
| `.roko/neuro/knowledge-pending-confirmations.jsonl` | `src/knowledge_store/pending.rs` |
| `.roko/neuro/knowledge-retired.jsonl` | `src/knowledge_store/retire.rs` |
| `.roko/neuro/knowledge-candidates.jsonl` | `KnowledgeAdmissionStore` |
| `.roko/neuro/knowledge-admission-decisions.jsonl` | `KnowledgeAdmissionStore` |
| `.roko/neuro/knowledge-lifecycle.jsonl` | `RuntimeKnowledgeLifecycle`'s receipts |
| `.roko/neuro/heuristics.jsonl` | `HeuristicStore` |
| `.roko/neuro/heuristic-observations.jsonl`, `.roko/neuro/heuristic-demotions.jsonl` | `HeuristicStore` |
| `.roko/learn/commits/knowledge/` | `propose_batch` (the guarded store's versions and log) |
| `.roko/policy/anchors.toml` | read only: the `[[knowledge]]` queries a batch must keep in their top `k` |
| `.roko/mesh/outbox/`, `.roko/mesh/inbox/`, `.roko/mesh/archive/` | `send_sync`, `receive_sync` |

## Cargo features

- `hdc` (off in this crate; roko-compose's default `hdc` feature turns it on, so a default `roko` build has it):
  HDC fingerprints on entries, `MemoryIndex`, `ResonancePair` and `CrossDomainTransfer`.

## Testing

```bash
cargo test -p roko-neuro
cargo test -p roko-neuro --features hdc                 # the HDC paths a default roko build compiles
cargo test -p roko-cli --test learning_wiring_census    # a verified pass reinforces the entry its prompt included
```

- `tests/knowledge_workflows.rs`: write, query, duplicates, export and import, GC and tier boundaries through the
  public `KnowledgeStore` API.
- `tests/property_tests.rs`: property tests over tiers and entries.

See [docs/ARCHITECTURE.md, "Feedback and learning"](../../docs/ARCHITECTURE.md#28-feedback-and-learning) for where
knowledge sits among the other learning sinks.

## Why it looks like this

- A run's lessons commit only when the run delivered: a check that passed on a try the run then failed to deliver,
  or a gamed check, is no evidence for a lesson (bug-2ad4fa, decision 8137).
- A guarded run's confirmations wait for its delivery as well (gap-1220c5).
- One write gate per file and a lock among processes, because concurrent stores lost each other's updates
  (bug-c4f0ed, bug-d81257).
- The distiller writes through the guard as a batch of its own, and only for gate-passed episodes (bug-f8655e).
- One promotion rule, the memory spec's, replaced two that disagreed (bug-fce0a7).
- Ingest keeps an entry's arriving tier, whatever its kind: the memory spec starts knowledge Transient, and a tier
  inferred from the kind made every run-time lesson Working on its own pass, with five times the half-life the spec
  gives it (find-d03fcd, Will's decision of 2026-12-11).
- A confidence rise promotes only through `PromotionRule`: a burst of usage, or a falsifier surviving its checks,
  is no confirmation from another context, and made a lesson Consolidated at confidence 0.9 (q-2f6253, Will's
  decision of 2026-12-15). The demotion on low confidence stays, beside decay, which Will holds.
- serve's periodic demurrage is parked behind roko-serve's `knowledge-decay` feature: it lowered every entry's
  confidence and balance whether or not the entry was used (gap-8752ce; the held bugs bug-dd5dca and bug-429315).
- Queries share a snapshot because every one of them ranked the whole store, parsing `knowledge.jsonl` anew: MCP
  `recall` on each chat turn of a Hermes host, `/api/knowledge`, the compose functors (PERF-07). Prompt assembly had
  already stopped querying per task (bug-86117a).
- The context list is bounded because it grew by a string per confirming context, forever: entries surfaced in
  hundreds of passes made it nearly half of the store's bytes, which every read and rewrite paid for, while only
  its length was read (PERF-08). It still stops one pass from confirming an entry twice, which happens moments apart.
