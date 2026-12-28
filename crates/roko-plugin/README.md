# roko-plugin

Plugin manifests, the signed extension-package contract, and the event sources that turn cron ticks and file changes
into signals.

## What it is

A library crate, layer 2, that depends only on roko-core. Three crates depend on it:

- roko-cli loads plugin manifests, turns their declarative tools into agent tools, and installs and publishes signed
  extension packages (`roko config plugins`);
- roko-serve runs the cron and file-watch event sources, and registers the route scopes that plugin webhooks declare;
- agent-relay (`apps/agent-relay`) stores and serves signed extension packages.

The crate parses, validates and resolves plugins. It runs nothing itself: roko-cli executes declarative tools.

## Main types and functions

- `PluginManifestFile` (`src/manifest.rs`): the `plugin.toml` schema: a `[plugin]` table, `[[prompts]]` templates,
  `[[profiles]]` tool profiles, `[[tools]]` (`DeclarativeTool`: a shell command with a timeout and a sandbox),
  `[[triggers]]` (`TriggerDef`: cron, file watch, webhook, signal match, manual) and `[[dependencies]]`.
- `load_manifest` and `parse_manifest`: read and validate one manifest. `discover_plugins` finds `plugin.toml` in a
  directory and `*.plugin.toml` in its subdirectories.
- `resolve_plugins`: one deterministic load order. Duplicate names collapse to the highest semantic version, and
  dependencies come before their dependents.
- `PluginTier` and `PluginCapability`: the trust tiers (untrusted to kernel) and capability needs, defined in
  `crates/roko-core/src/plugin.rs` and re-exported here. `PluginManifestFile::tier` and `capabilities` infer them for
  a manifest that does not declare them. `sandbox_for_tool` picks a tool's sandbox.
- `webhook_route_scopes`: the path prefixes and scopes that a plugin's webhook triggers declare.
- `RegistryPackage`, `build_signed_package` and `validate_signed_package` (`src/registry.rs`): the signed package that
  the relay publishes and the CLI installs. Validation checks the checksum, manifest identity, capabilities,
  dependencies and the Ed25519 signature, and that a WASM module imports nothing from the host and exports the JSON
  ABI (`memory`, `roko_alloc` and its declared hooks). `ResolvedRegistryGraph` and
  `validate_resolved_registry_graph` check a package's resolved dependency graph.
- `EventSource` (`src/lib.rs`), with `CronEventSource` (built from `[scheduler]` config) and `FileWatchEventSource`
  (built from `[watcher]` config). roko serve's scheduler, file watcher and trigger runtime run them.
- `PluginBuilder` and `GitHubEventSource` are SDK types with no caller outside this crate's tests.

## Invariants and files

- A manifest with an unknown key fails to parse (`deny_unknown_fields`).
- A missing required dependency or a dependency cycle is an error. A version constraint that is not met only logs a
  warning.
- A tool with no sandbox of its own gets the plugin's default, then the restrictive schema default.
- The relay and the CLI validate packages with this one module, so their checks cannot drift apart across the wire.
  A package is bounded by `MAX_PACKAGE_BYTES` and `MAX_PACKAGE_FILES`. `build_signed_package` writes
  `REGISTRY_SCHEMA_VERSION`, and validation also accepts the version before it.

The crate reads the manifests in the directories its callers pass, and writes no `.roko/` file. The callers own the
paths. roko-cli's loader (`crates/roko-cli/src/runner/extension_loader.rs`) scans `.roko/extensions/` and `plugins/`.
Its registry installer (`crates/roko-cli/src/runner/extension_registry.rs`) writes `.roko/extensions/<name>`.

## Cargo features

None.

## Testing

```bash
cargo test -p roko-plugin
cargo test -p roko-plugin --test sdk
```

- `tests/sdk.rs`: the `EventSource` contract, with a mock implementation.
- The unit tests in `src/manifest.rs` cover parsing, tier inference and dependency resolution. Those in
  `src/registry.rs` cover package signing and validation, including WASM modules built with `wat`.
- `crates/roko-cli/tests/extension_registry_relay.rs` publishes to an in-process agent-relay and installs from it,
  dependencies included.

## Why it looks like this

- Dependency resolution lives in `resolve_plugins`. The crate has no tool registry, trigger protocol or dependency
  module of its own: those had no caller and were deleted (find-2acc74, `f1386baaf`).
- `wasm_sha256` is parsed but not enforced: installation does not set it and the loader does not check it
  (gap-f36019).
- The SDK has no feedback collectors: its trait for polling external services for the outcome of past work had no
  implementation and no runner, and a plugin can only reach roko as a `plugin.toml` or a WASM package, never as Rust
  code, so it was deleted (find-03841b).
