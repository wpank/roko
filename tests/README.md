# roko-tests

Cross-crate integration tests for roko's library crates, and smoke scripts that drive a built `roko` binary.

## What it is

`tests/` is the `roko-tests` package (`publish = false`), a member of the default workspace with no layer and no
dependents. Its library, `src/lib.rs`, only satisfies the crate-root requirement. The tests are cargo integration
tests in the package's own `tests/` directory (`tests/tests/` from the repository root), built against roko-core,
roko-std, roko-fs, roko-gate, roko-compose and roko-agent (all dev-dependencies). CI runs them in the Test + Clippy
job's `cargo test --workspace`. Paths below are relative to the package.

The scripts beside them run against a built binary. CI runs none of them.

Tests that need the `roko` binary or a fake provider live with the crate they exercise, mostly in
`crates/roko-cli/tests/`; this package covers the library crates working together.

## Test targets

- `tests/end_to_end.rs`: the kernel pieces in one flow. A `FileSubstrate` in a temporary directory holds prompt
  sections; `PromptComposer` assembles them under a budget; a `MockAgent` (or an `ExecAgent`) answers; a
  `CompileGate` builds a scaffolded cargo project; a `React` policy turns gate verdicts into episode signals; the
  test walks the lineage back through the store. It needs cargo on `PATH`.
- `tests/tool_equivalence.rs`: the built-in tool registry. Every shipped tool is in roko-std's
  `StaticToolRegistry`, names are unique, and every schema is a JSON object with a description.
- `tests/tool_replay.rs`: recorded tool calls (`ReplayEntry`, one JSON object per line) replayed against roko-std's
  `MockToolDispatcher`.

## Scripts

- `endpoint_smoke.py`: starts `roko serve` in a temporary workspace, sends one `POST /api/run`, then checks the read
  routes a dashboard uses (health, plans, executor state, signals, gate summary, episodes, knowledge, the StateHub
  snapshot) and the `GET /api/events` stream. `--roko-bin` uses a prebuilt binary (the default is
  `cargo run -p roko-cli`), and `--base-url` checks a serve that is already running. Its gate-history check asks for
  `GET /api/gates/history`, a route serve does not have (serve has `/api/gates/{gate_name}/history`), so that check
  fails.
- `security-smoke.sh`: needs `target/debug/roko` (or `ROKO_BIN`) and a free port 6677; it stops if the port is in
  use. It checks that serve binds to loopback by default, refuses to create a terminal unless one is enabled, rejects
  an arbitrary CORS origin, and refuses a public bind without auth.
- `proof/mori-diffs/prove-runtime-end-to-end.sh`: a live run against real provider CLIs that spends money. It still
  checks for Runner-v2 state files that Graph runs do not write, so it fails at its resume step.
- `integration_test.rs`, at the package root, is not a cargo target: cargo builds only the files in `tests/`.

## Running them

From the repository root:

```bash
cargo test -p roko-tests
cargo test -p roko-tests --test end_to_end
python3 tests/endpoint_smoke.py --roko-bin target/debug/roko
ROKO_BIN=target/debug/roko bash tests/security-smoke.sh
```

## Why it looks like this

- The package dates from roko's first commit (`52819df9c`), when the kernel primitives were the whole stack:
  `tests/end_to_end.rs` proves they work together. Plan-path behaviour is tested in `crates/roko-cli/tests/`,
  where the scripted provider and the `roko` binary are available.
