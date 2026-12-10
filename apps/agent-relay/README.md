# agent-relay

A standalone relay between agents: WebSocket presence, agent cards, message forwarding, topic pub/sub, and an
optional signed extension registry.

## What it is

A library and the `agent-relay` binary. It depends on roko-core and roko-plugin. It declares no
`[package.metadata.roko] layer`, so the layer check skips it. Two crates depend on it:

- roko-agent-server, whose relay client (`crates/roko-agent-server/src/features/relay_client.rs`) speaks the relay's
  frame types from `src/protocol.rs`;
- roko-cli, only as a dev-dependency: `crates/roko-cli/tests/agent_serve.rs` and
  `crates/roko-cli/tests/extension_registry_relay.rs` run a relay in process.

roko serve's client side of the relay (workspace registration, the subscription and feed bridge, the `/relay` proxy)
is behind roko-serve's parked `relay` feature, which roko-cli's `relay` feature turns on. roko-cli's extension
installer reaches the registry routes over HTTP, whatever features are built.

## Main types and functions

- `app` (`src/lib.rs`): the axum router. Under `/relay/` it serves agent presence (agents connect to
  `/relay/agents/ws` and say hello), the cards agents push, message forwarding (`POST /relay/messages` returns the
  agent's reply), an event stream, topics, feeds, and a workspace directory that dashboards read. The
  `/registry/extensions` routes exist only when the registry is configured.
- `RelayState` (`src/state.rs`): connected agents, cards, workspaces and the topic bus, all in memory.
- `TopicBus` and `TopicBusConfig` (`src/bus.rs`): topic pub/sub with a bounded replay ring and bounded per-consumer
  delivery queues.
- `RegistryStore` (`src/registry.rs`): a file-backed, immutable extension registry with a publisher allowlist. It
  validates packages with roko-plugin's `validate_signed_package`.
- `start_chain_watcher` (`src/chain_watcher.rs`): with `--rpc-ws-url`, polls a chain for new blocks and publishes
  each one on the `chain:{chain_id}` topic.
- `src/main.rs`: the binary's flags. It binds `127.0.0.1:9011` by default (`--bind`, `ROKO_AGENT_RELAY_BIND`); the
  registry takes `--registry-dir` and `--registry-publishers-file`.

## Invariants and files

- Presence, cards, topics and workspaces live only in memory and are gone when the relay stops.
- The registry stores only packages signed by a configured publisher. Its read and publish routes stay absent until
  a publishers file names at least one publisher (token SHA-256 digests and Ed25519 public keys).
- Replay and delivery are bounded in entries and bytes (`--ring-entries`, `--ring-bytes`, `--delivery-entries`,
  `--delivery-bytes`), and the flags are validated before the listener starts.

It reads and writes no `.roko/` file. The registry writes only under `--registry-dir`.

## Cargo features

None.

## Testing

```bash
cargo test -p agent-relay
cargo test -p roko-cli --test extension_registry_relay
cargo test -p roko-cli --test agent_serve
```

- `tests/integration.rs`: health, hello and presence, cards, message forwarding, topic subscribe and unsubscribe,
  replay, and subscription cursors, against a relay on a local port.
- `src/bus.rs` has most of the unit tests: ring bounds, backpressure and replay.
- The two roko-cli tests run the relay in process: signed publish and verified install, and the agent sidecar's
  relay connection.

## Why it looks like this

- serve's relay client is parked because no workspace sets a relay URL (decision 9220, under decision 9201). The
  relay and the sidecar's client still compile in a default build.
- The workspace directory lets a dashboard find running workspaces (`f481002aa`).
