# roko-layer-check

The checker behind CI's Layer Check job: no workspace crate may depend on a crate of a higher layer, and a few
architecture anti-patterns may not appear in the sources.

## What it is

A small binary and library with no roko dependency (`anyhow`, `cargo_metadata` and `serde_json`). No crate
depends on it, and it declares no layer of its own. CI's Layer Check job (`layer-check` in
`.github/workflows/ci.yml`) runs it from the repository root:

```bash
cargo run -p roko-layer-check
```

Each crate declares its layer in its `Cargo.toml`:

```toml
[package.metadata.roko]
layer = 2
```

The layers run from 0 (`roko-primitives`) through 1 (`roko-core`, `roko-runtime`) and 2 (the library crates) to
3 (`roko-gate`, `roko-conductor`, `roko-execution`, `roko-gateway`) and 4 (the surfaces: `roko-cli`, `roko-serve`,
`roko-acp`, `roko-agent-server`). CONTRIBUTING.md's "Crate layers" section says how to move code down a layer.

## Main types and functions

- `run_layer_check` (`src/lib.rs`): reads the workspace with `cargo metadata --no-deps` from the current directory,
  prints each crate's layer, reports every edge to a higher layer, then runs the pattern scans. It returns the exit
  code: 0 when nothing is found, 1 otherwise. `src/main.rs` turns that into the process's exit status.
- `LayerViolation` (`src/lib.rs`): one edge from a crate to a crate of a higher layer.
- The pattern scans, each a function in `src/lib.rs`, fail the check on:
  - a foundation type (`AffectPolicy`, `DispatchModulation`, `AffectContext`) defined outside roko-core, which
    should import it from `roko_core::foundation`;
  - debug formatting in `crates/roko-runtime/src/jsonl_logger.rs`, which should serialize
    `RuntimeEventEnvelope` with `serde_json`;
  - `Command::new("claude")` or `Command::new("codex")` under `crates/` other than a `--version` probe: agents are
    built through roko-agent (`ModelCallService`), not spawned directly;
  - `passed: true` beside stub, no-op or "always" wording in roko-gate's sources (`crates/roko-gate/src/`);
  - `agent_id: String::new()` or `model: String::new()` placeholders in roko-runtime's sources.
- A module that `crates/roko-cli/src/lib.rs` and `crates/roko-serve/src/lib.rs` both include with `#[path]` is
  reported as a warning, which does not fail the check.

## Invariants and files

- Only normal dependencies count; dev- and build-dependencies add no runtime coupling.
- A member with no `layer` is skipped at both ends of an edge. The check fails if no crate declares a layer.
- The scans read the three files named above by path. Renaming or deleting one makes the check fail with a read
  error, so move its rule along with it. The gate and roko-runtime scans walk their crate's `src/`.
- The crate-wide scans skip this crate's own directory (`OWN_CRATE_DIR`): its needles and test fixtures spell out
  every pattern.
- Keep the dependency list short: the CI job builds this crate with no Rust cache on every pull request.
- It reads no `.roko/` file.

## Cargo features

None.

## Testing

```bash
cargo test -p roko-layer-check
cargo run -p roko-layer-check
```

The tests are unit tests in `src/lib.rs`. `scans_skip_the_checkers_own_sources` runs the scans over the real
workspace, so it fails when the checker would flag its own needles.

## Why it looks like this

- It is its own crate so that the required Layer Check job builds only the checker and its few dependencies.
  The job used to build all of roko-cli and run the checker through the deprecated `roko layer-check`
  (gap-02ec9c, `ffd3a77d7`); that command was removed with the other commands past their deprecation window
  (`fa909619c`).
- The layer metadata keeps the kernel from reaching up into the surfaces: roko-graph depends only on roko-core,
  and roko-serve sits below roko-cli through its `CliRuntime` trait (docs/ARCHITECTURE.md section 3.5). The
  metadata went into every manifest in `901100ee7`.
