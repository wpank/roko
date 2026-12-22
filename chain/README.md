# The chain workspace

`chain/Cargo.toml` is a second Cargo workspace. It holds the chain-only binaries that decision 9201 parked:
roko-demo, mirage-rs and roko-chain-watcher.

## What it is and why it exists

The three members stay where they are (`crates/roko-demo`, `apps/mirage-rs`, `apps/roko-chain-watcher`) and name this
workspace with `package.workspace`; the root `Cargo.toml` lists them under `exclude`. Nothing in the default
workspace depends on them, and roko-demo compiles alloy's "full" feature set and mirage-rs compiles revm. Keeping them
out means `cargo build`, `cargo test` and `cargo clippy` with `--workspace`, CI's Test + Clippy job and the MSRV check
never compile either.

The library crate roko-chain is not part of this workspace: it is a parked member of the default workspace (see
[its README](../crates/roko-chain/README.md)).

## Building and checking

Run these from the repository root:

```bash
cargo check --manifest-path chain/Cargo.toml --workspace --all-targets --target-dir target
cargo test  --manifest-path chain/Cargo.toml --target-dir target --workspace --all-features   # what CI runs
cargo build --manifest-path chain/Cargo.toml --release -p mirage-rs --features binary,roko --target-dir target
cargo +nightly fmt --all --check --manifest-path chain/Cargo.toml
```

`--target-dir target` reuses the default workspace's build of the dependencies they share; without it they build in
`chain/target`.

## Keeping it in step

- `chain/Cargo.toml` copies the root's `[workspace.package]`, the dependency specs its members use, the rustc lints
  and the build profiles. When the root's change, change these too. `chain/Cargo.lock` pins this workspace's versions.
- mirage-rs's path dependencies on roko-core, roko-runtime and roko-primitives build from the default workspace's
  sources, so a change to those crates can break mirage-rs. Run the chain workspace's tests after one.
- CI covers it in three places: the "Lean CLI + Alloy opt-in" job runs the `cargo test` line above
  (`.github/workflows/ci.yml`), the Formatting job checks both workspaces, and cargo-deny audits both
  (`.github/workflows/deny.yml`).
- The Docker images that ship mirage-rs or roko-demo build them with `--manifest-path chain/Cargo.toml`: `Dockerfile`,
  `docker/mirage.Dockerfile`, `docker/mirage-demo.Dockerfile` and `docker/demo.Dockerfile`.

## Members

### roko-demo (`crates/roko-demo`)

The demo environment's orchestrator. It deploys the Solidity contracts in `contracts/` from their forge artifacts with
Alloy, applies a scenario's fixtures (forge scripts, JSON-RPC calls to mirage-rs, Rust handlers), runs the scenario's
scripted agents and checks post-run invariants. Its subcommands are `up` (alias `run`), `deploy`, `seed`, `verify`,
`benchmark`, `tournament`, `autonomous`, `tui`, `register-agent` and `list`. It reads `manifest.toml`, `wallets.toml`,
`scenarios/` and `prompts/` from `--demo-dir` (default `demo/demo-old`, the demo tree, read from the repository root),
and writes `deployments.json` to `--runtime-dir` (default `demo/.runtime`). The manifest's
`contracts_dir = "../contracts"` resolves against the demo tree, so from `demo/demo-old/` it names `demo/contracts`,
not `contracts/` (the Docker image copies the tree to `/app/demo`, beside `/app/contracts`); `list` works as it is,
and `deploy` and `up` need `contracts_dir` pointed at `../../contracts` first. `demo/demo-old/README.md` describes
the environment; the crate has no README of its own.

```bash
cargo run --manifest-path chain/Cargo.toml --target-dir target -p roko-demo -- list
```

### mirage-rs (`apps/mirage-rs`)

An in-process Ethereum fork simulator: lazy upstream reads, copy-on-write scenario branches and a JSON-RPC server.
Its default `chain` feature adds the HDC knowledge layer and stigmergy pheromones behind `chain_*` methods, and its
`roko` feature implements roko-core's `Verify` and `Store` traits over mirage. See
[apps/mirage-rs/README.md](../apps/mirage-rs/README.md).

### roko-chain-watcher (`apps/roko-chain-watcher`)

A long-running agent that polls a mirage-rs chain for pheromones and insights and reacts by fixed rules, with no
model. See [apps/roko-chain-watcher/README.md](../apps/roko-chain-watcher/README.md).

## Why it looks like this

- The three crates were members of the default workspace although nothing depends on them and decision 9201 parked
  the chain stack, so every workspace build and CI's test and MSRV jobs compiled alloy "full" and revm. Will approved
  moving them out on 2026-12-10 (find-0a8cdb, `e96f9562f`).
- Parked, not deleted: CI still builds this workspace with every feature on and runs its tests, so the code keeps
  compiling and can come back.
