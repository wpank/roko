# speed-test

A trivial crate that a roko plan wrote, kept as a workspace member so `cargo test -p speed-test` keeps working.

## What it is

`speed-test` has one function, `add` (`src/lib.rs`), and one test, `test_add` (`tests/basic.rs`). It has no
dependencies, no dependents and no layer, and its edition is 2021 rather than the workspace's. It is the output of
the archived plan `plans/archive/speed-benchmark/`, a speed benchmark of three small tasks: create the crate, add
the test, and run `cargo test -p speed-test`, writing the output to `RESULT.md`.

## Testing

```bash
cargo test -p speed-test
```

## Why it looks like this

- The plan's last task runs `cargo test -p speed-test` from the workspace root, which needs the crate to be a
  workspace member (`plans/archive/speed-benchmark/tasks.toml`).
- It takes the workspace licence so cargo-deny accepts it: it was the only unlicensed member (`641a030ff`).
