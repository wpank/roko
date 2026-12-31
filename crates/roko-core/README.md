# roko-core

The kernel: the `Signal` type, the kernel traits, the configuration schema and loader, and the types and policies
every other roko crate shares.

## What it is

roko-core is layer 1 (`[package.metadata.roko] layer = 1`). Its one roko dependency is roko-primitives (layer 0), so
it can call no other roko crate. Every crate of the default workspace depends on it except roko-primitives,
roko-mcp-stdio, roko-mcp-github, roko-layer-check and speed-test (roko-tests as a dev-dependency); the chain
workspace's mirage-rs takes it through its optional `roko` feature. Besides data types it holds async traits, the
config loader, the `.roko/` layout, atomic file writes and the environment policy for every child process roko
spawns: a helper that roko-core itself or roko-runtime needs lives here, not in roko-fs, which sits above both.

## Main types and functions

- `Signal` (`src/signal.rs`): the content-addressed datum with provenance, lineage, score and decay that Graph cells
  exchange and the signal log stores; `Signal::builder` builds one. `Engram` and `EngramBuilder` are aliases kept for
  older code. `Pulse` (`src/pulse.rs`) is the ephemeral counterpart a `Bus` carries.
- The kernel traits (`src/traits.rs`): `Store`, `ColdStore`, `Score`, `Verify`, `Compose`, `React`, `Bus` and
  `Connect`. The module doc names the implementations: roko-fs's `FileSubstrate` and `ArchiveColdSubstrate`,
  `PredictiveScorer`, roko-gate's gates, roko-compose's `PromptComposer`, roko-conductor's watchers and
  roko-runtime's `PulseBus`. `Score`, `Verify`, `Compose`, `React` and `Connect` extend `Cell` (`src/cell.rs`): an
  id, declared protocols, capabilities and cost estimates. Reach the `Score` trait as `roko_core::traits::Score`; the
  crate root's `Score` is the value struct.
- `roko_core::connector::Connect` (`src/connector.rs`) is a second trait named `Connect`: the transport contract for
  external systems, which roko-runtime's `HttpJsonConnector` implements. It does not extend `Cell`.
- Service contracts (`src/foundation.rs`): `ModelCaller` (roko-agent's `ModelCallService`), `FeedbackSink` and
  `FeedbackEvent` (roko-cli's `runtime_feedback` sinks), `SharedGateEvaluator`, `EventConsumer`, `KnowledgeQuery`
  (roko-neuro's `KnowledgeStore`) and `AffectPolicy` (roko-daimon's `DaimonPolicy`), with the provider-neutral
  model request, response and stream types.
- `RokoConfig` (`src/config/schema.rs`): the configuration, one file per section in `src/config/`.
  `load_config_unified` (`src/config/loader.rs`) is the one loader every binary uses, and
  `removed_config_key_reason` says why a key it drops was removed. `src/config/env_registry.rs` is the variable
  registry `roko config env` prints; `src/config/fingerprint.rs` is the secret-redacted hash a run manifest records.
- `RokoLayout` (`src/layout.rs`): the catalogue of `.roko/` paths, with the layout version and its migrations.
  roko-fs re-exports it as `roko_fs::layout`. `path_component` is the one sanitizer of an id used as a file or
  directory name, and `graph_plan_dir` names a plan's Graph checkpoint for the CLI and serve alike.
- `libtest` (`src/libtest.rs`): the one reader of `cargo test`'s summaries, counts and failed tests, used below
  roko-gate (roko-std's `run_tests`, roko-learn, roko-conductor) and re-exported as `roko_gate::tool_output::libtest`.
- `atomic_write_bytes` (`src/io.rs`): roko's one atomic file replacement, with its wrappers and the JSONL append
  helpers; roko-fs re-exports them as `roko_fs::atomic`. `create_dir_all` (`src/roko_dir.rs`) creates `.roko`
  private and tightens one that others can write.
- `src/child_env.rs`: what each child process sees. `apply_check_env` for check commands, `apply_gate_env` for gate
  commands, `CredentialScrub` for provider CLIs and MCP servers, and `mark_agent_process` for the `ROKO_AGENT_ID`
  marker. It holds roko's one rule for what looks like a credential: `is_secret_env_name` for a variable's name,
  `is_secret_config_key` for a config key, `is_secret_env_value` for a value (a URL with credentials).
- `src/obs/scrub.rs`: `LogScrubber`, the process's secret scrubber, and `secret_shapes`, roko's one table of
  credential formats (vendor key prefixes, JWTs, PEM private keys), which roko-agent's tool-output scrubber redacts
  too.
- `AuditVault` (`src/audit_home.rs`): the audit vault outside every workdir (`$ROKO_AUDIT_HOME`, else
  `~/.roko/audit`).
- `stats::wilson` (`src/stats.rs`): the Wilson score interval, the one band roko puts around a pass rate (roko-gate's
  audit estimates, roko-learn's homeostasis and prompt experiments, `roko learn`), and `wilson_95`, the views' 95%
  band.
- `DashboardEvent` and `DashboardSnapshot` (`src/dashboard_snapshot.rs`): the events a run publishes and the state
  they fold into, which the run view, the TUI, serve's event stream and the portal read.
- Shared types: `ProviderKind` and `ModelSpec` (`src/agent.rs`); the tool contract `ToolDef`, `ToolCall`,
  `ToolResult`, `ToolHandler` and `ToolRegistry` (`src/tool/`); `RuntimeEvent` (`src/runtime_event.rs`); role policy
  manifests (`src/policy_manifest.rs`, built-ins in `src/builtin_roles/core_roles.toml`); dated price snapshots
  (`src/pricing_snapshot.rs`); `RokoError` and `Result` (`src/error/`).

## Invariants and files

- A signal's identity is `Signal::content_hash`: BLAKE3 over its kind, body, author, taint, lineage and tags. Score,
  decay, timestamps, attestation and the HDC fingerprint change without changing it. Changing what the hash covers
  changes the id of every stored signal.
- A trait belongs in `src/traits.rs` only when code implements it (its module doc says so).
- roko-core depends on no roko crate but roko-primitives. Crates above it re-export its helpers; they never move a
  helper roko-core needs up into their own crate.
- `DashboardEvent` and `DashboardSnapshot` are a wire contract: the portal types them by hand and folds the events in
  TypeScript, to the state `DashboardSnapshot::apply_with_ts` folds and the SPENT `DashboardSnapshot::run_spent_usd`
  counts, so a change to the hub's fold or to `classify_task_outcome` usually needs the portal's too.
  `tests/portal_wire.rs` keeps the golden files in `apps/portal/src/test/wire/`.
- An old `roko.toml` keeps loading: schema migrations run on the parsed value, and a removed key is dropped with a
  warning.
- Enums marked `#[non_exhaustive]` can grow without breaking downstream code.

Files it reads and writes:

- `load_config_unified` reads the project's `roko.toml` (found by walking up from the workdir), the file
  `ROKO_CONFIG` names, and `~/.roko/config.toml`. It never writes them.
- `RokoLayout::ensure_dirs` creates the `.roko/` tree and writes `.roko/VERSION`. `RokoLayout::create_startup_dirs`
  creates what a command makes at startup, with no version file and no migration.
- `write_crash_report` writes `.roko/crash-report.json` from roko-cli's panic hook (`crates/roko-cli/src/main.rs`).
- `AuditVault::resolve` places the vault, one `<workspace_id>/` directory per workspace, and refuses a vault inside
  the workspace. `FileJobStore` (`src/job.rs`), `RecipeStore` (`src/recipe_store.rs`) and the secrets `FileStore`
  (`src/secrets/file.rs`) write where their callers point them.

## Cargo features

- `channels` (off by default; parked, decision 9201): the channel layer's config types, `config::platforms`
  (`[[platforms]]`) and `config::channels` (`[[channels]]`). `RokoConfig` has no field for either table; only
  roko-runtime's parked `channels` feature turns this on.

## Testing

```bash
cargo test -p roko-core
cargo test -p roko-core --test portal_wire
cargo test -p roko-core --test config_loader_integration
cargo bench -p roko-core
```

- `tests/portal_wire.rs`: scripts one Graph run and compares its events and folded snapshot with the portal's golden
  files; scripts a run that stops and resumes, with the hub's SPENT after each of its events, which the portal must
  read the same; scripts two runs that end other than by passing, with what a reload reads of the hub's snapshot
  after each of their events, which the portal's live fold must equal; and writes the hub's class and counts for each
  task outcome. After a deliberate change, rewrite them with `ROKO_UPDATE_PORTAL_WIRE=1` set, then run the portal's
  `apps/portal/src/test/wire.test.ts`.
- `tests/config_loader_integration.rs`: discovery, the global merge, environment overrides and validation.
- `tests/layout_ratchet.rs`: counts the `.roko` paths each crate's production code builds by hand
  (`.join(".roko")`) and fails when a crate has more than its entry in the table allows. The table is empty: every
  crate builds its `.roko` paths through `RokoLayout` (find-77b85c).
- `tests/property_tests.rs`: proptest properties of the kernel types.
- Unit tests in `src/config/schema.rs` parse example configs from `examples/`; `src/config/fingerprint.rs` checks
  the golden vectors in `src/config/config_fingerprint_golden.json`. The benchmarks are in `benches/`.

## Why it looks like this

- `src/traits.rs` keeps a trait only while code implements it: the universal-loop helper and four traits nothing
  implemented were deleted rather than kept as design placeholders (55ad820cd).
- File helpers live here because roko-fs depends on roko-core: one atomic-write implementation replaced six private
  copies (fd2b5966c), one `.roko/` catalogue replaced hand-built paths (c6bdda246), and one function creates
  `.roko` private, so a run's events reach serve under umask 002 (6c0113045, bug-02f151).
- Check commands run code an agent wrote, so they get no provider keys and no `gh` login (bug-3c4600), never build
  into another checkout's target directory (bug-be2a53), and drop cargo-llvm-cov's rustc wrapper (bug-62b77a).
- Deleting a config key must not break a workspace whose `roko.toml` still sets it, so the loader warns instead of
  failing (f745cea90).
- The portal golden files are written from roko-core's own types, so a field change fails a Rust test, not the
  portal in a browser (dda43ec75).
- The channel config types are parked with roko-runtime's channel layer, which nothing on the plan path, in serve or
  in the CLI uses (decision 12, gap-7ebc4f).
