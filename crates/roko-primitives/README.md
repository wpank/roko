# roko-primitives

Dependency-free compute primitives: a 10,240-bit hyperdimensional computing vector, the PAD affect vector, and the
inference tier type.

## What it is

The only layer 0 crate: it depends on no roko crate, and on nothing but `serde`, `serde_json` and `uuid`, so any
crate can take it without pulling in the platform. roko-core, roko-runtime, roko-learn, roko-index and roko-dreams
depend on it; roko-fs, roko-neuro, roko-compose and roko-serve take it through their `hdc` features, and the chain
workspace's mirage-rs through its `chain` feature. roko-core re-exports `PadVector` from its affect module.

## Main types and functions

- `HdcVector` (`src/hdc.rs`): 10,240 bits (`HDC_BITS`) in `[u64; 160]`, `Copy` and stack-allocated. `bind` is XOR
  and undoes itself; `bundle` is a bitwise majority vote, ties going to 0; `permute` rotates the bits to encode a
  position; `similarity` is one minus the normalized Hamming distance, so unrelated vectors score about 0.5.
  `random`, `zeros` and `from_seed` construct one; `to_bytes` and `from_bytes` convert to the 1,280-byte
  little-endian form (`HDC_BYTES`) that serde also uses.
- `BundleAccumulator` and `DecayingBundleAccumulator` (`src/hdc.rs`): majority votes built up one vector at a time,
  weighted or decaying. `ItemMemory`: named vectors with `top_k` and `nearest` lookup.
- `hdc::fingerprint` and `hdc::text_fingerprint`: `from_seed` over a value's JSON or over raw text.
- `PadVector` (`src/pad.rs`): pleasure, arousal and dominance, each an `f64` in `[-1.0, 1.0]`, the one affect
  vector roko-daimon, roko-neuro, roko-dreams and roko-runtime share.
- `InferenceTier` (`src/tier.rs`): `T0` (no model call), `T1` (a light model) and `T2` (a full model), with `u8`
  conversions that reject other values (`TierError`). roko-core's operating frequency and roko-runtime's event bus
  and parked heartbeat use it. `TierRouter` maps a tier and a vitality score to a built-in Claude model name, or to
  configured candidates (`select_model_with`, `TierModelCandidates`); no crate outside this one calls it.

```rust
use roko_primitives::HdcVector;

let role = HdcVector::from_seed(b"role:function");
let name = HdcVector::random();
let bound = role.bind(&name);
assert!((bound.bind(&name).similarity(&role) - 1.0).abs() < 1e-6);
let both = HdcVector::bundle(&[&role, &name]);
```

## Invariants and files

- `from_seed` is FNV-1a over the seed, expanded with splitmix64: deterministic, and the same on every platform. It
  identifies exact inputs. Two seeds that differ in one byte give unrelated vectors, so similarity means something
  only between vectors built from shared parts with `bind` and `bundle`, as roko-index's code fingerprints are
  (`crates/roko-index/src/hdc.rs`).
- The byte form is stable: stored fingerprints (roko-fs's signal tags, roko-neuro's entries, roko-index's database)
  stay readable only while `to_bytes` and `from_bytes` keep their layout.
- `#![deny(unsafe_code)]`, and no I/O: it reads and writes no files.

## Cargo features

None.

## Testing

```bash
cargo test -p roko-primitives
cargo bench -p roko-primitives
```

- `tests/property_tests.rs`: proptest properties of `HdcVector`: bind undoes itself, similarity bounds, byte round
  trips.
- `benches/hdc_bench.rs`: criterion benchmarks of bind, bundle, similarity and `from_seed`.

## Why it looks like this

- The crate keeps only what the workspace uses. Nine modules nothing called (geometry, sheaves, tropical algebra,
  persistence diagrams, robust statistics, the HNSW and LSH indexes, the codebook and an HDC migration framework)
  were deleted (find-b02607, `a867eb828`).
- `PadVector` is `f64` so that decay and moving averages chained across many updates do not lose precision; a
  module that wants compact storage converts at its boundary (`src/pad.rs`).
