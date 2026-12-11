# roko-chain

> **Parked (decision 9201).** A default `roko` build does not compile this crate: nothing on the plan path uses it.
> Build roko-cli or roko-serve with `--features chain` to bring it back (`--features alloy-backend` adds real
> JSON-RPC and implies `chain`). The release workflow (`.github/workflows/release.yml`) builds roko-cli with
> `alloy-backend`, so release binaries include it. It stays a member of the default workspace, so
> `cargo test --workspace` still builds and tests it.

Chain client traits, mock and Alloy backends, and local state machines for registries, markets, arenas and DeFi.

## What it is

roko-chain gives roko a backend-neutral way to read an EVM chain (`ChainClient`) and to sign and submit transactions
(`ChainWallet`), with in-memory mocks and an optional Alloy JSON-RPC backend. Around those traits it holds local,
deterministic state machines for the agent economy: an agent registry, reputation, a job marketplace with escrow,
a knowledge registry, arenas, DeFi products and x402 micropayments. They model the contract surface; they do not
submit transactions themselves. It is a layer 2 library (`[package.metadata.roko] layer = 2`) over roko-core.

Dependents, all optional: roko-cli and roko-serve (their `chain` feature), roko-std (its `chain` feature: the chain
tool handlers) and roko-agent-server (its `chain` feature, on by default, for ERC-8004 registration; roko-cli and
roko-serve depend on the sidecar with default features off). With `chain` on, roko-serve answers the chain-family
routes, which return a typed 501 without it.

## Main types and functions

- `ChainClient` (`src/client.rs`) and `ChainWallet` (`src/wallet.rs`): read chain state; sign, submit and poll.
- `MockChainClient`, `MockChainWallet` and `paired_mocks` (`src/mock.rs`): in-memory doubles that share one state.
- `AlloyChainClient` and `AlloyChainWallet` (`src/alloy_impl.rs`, `alloy-backend` only): any JSON-RPC HTTP endpoint,
  such as mirage-rs, anvil or a testnet.
- `AgentRegistry`, `ReputationRegistry`, `ValidationRegistry` and `KnowledgeRegistry` (`src/agent_registry.rs`,
  `src/reputation_registry.rs`, `src/validation_registry.rs`, `src/knowledge_registry.rs`): local registry state.
- `Marketplace` (`src/marketplace.rs`): the job lifecycle with escrow and three hiring models.
- `arena` and `defi` (`src/arena.rs`, `src/defi.rs`): arena lifecycles, leaderboards and prize escrow; DeFi product
  registries and pricing.
- `X402Manager` (`src/x402.rs`): HTTP 402 pay-per-request with state channels.
- `EventIndexer` (`src/indexer.rs`): a restart-safe event indexer over a `ChainClient`.
- `MevGate`, `TxSimGate` and `WalletGate` (`src/gate/`): transaction checks before submission.
- `witness_on_chain` and `verify_on_chain` (`src/witness.rs`): anchor an attestation fingerprint and check it.
- `tools` (`src/tools.rs`): the chain tool definitions; roko-std's handlers run them.
- `phase2` (`src/phase2.rs`): type shells for deferred chain surfaces, with no production logic.

## Invariants and files

- The state machines are deterministic and local: a caller persists a snapshot and projects its events, and only a
  `ChainWallet` submits.
- The default `roko` binary has no roko-chain and no Alloy provider crates in its dependency tree; CI's "Lean CLI +
  Alloy opt-in" job fails if either appears.

Files: the identity state, `.roko/state/identity.json` (`identity_state_path` in
`src/identity_economy_identity.rs`), written atomically. The indexer's checkpoint goes wherever its caller says.

## Cargo features

- `alloy-backend` (off): `AlloyChainClient`, `AlloyChainWallet` and the block watcher; pulls in alloy's provider,
  signer and consensus stacks. roko-cli's and roko-serve's parked `alloy-backend` features turn it on.

## Testing

```bash
cargo test -p roko-chain
cargo test -p roko-chain --features alloy-backend --test alloy_live   # no-ops when no endpoint answers
cargo check -p roko-cli --features chain                              # what CI runs to keep the parked code compiling
cargo test -p roko-std --features chain chain_tools_have_handlers_when_feature_enabled
```

- `tests/alloy_live.rs`: the Alloy client and wallet against the JSON-RPC endpoint `ROKO_TEST_RPC_URL` names
  (default `http://127.0.0.1:18545`, the usual dev mirage-rs port).

See [docs/ARCHITECTURE.md, "Parked features"](../../docs/ARCHITECTURE.md#36-parked-features) for every parked
feature and what it brings back.

## Why it looks like this

- Parked, not deleted: decision 9201 took `chain` out of the default features of roko-cli and roko-serve, since the
  plan path never uses it. They depend on the agent sidecar without its default `chain` feature, which would
  otherwise pull roko-chain back in (gap-425d9e, `242115dfe`).
- The chain-only binaries (roko-demo, mirage-rs, roko-chain-watcher) live in their own workspace,
  [`chain/`](../../chain/README.md), so workspace builds never compile alloy's "full" feature set or revm (find-0a8cdb).
