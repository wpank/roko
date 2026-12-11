# roko-lang-rust

The Rust `LanguageProvider`: imports and top-level symbols from Rust source text.

## What it is

A small library, layer 2, that depends only on roko-core and implements its `roko_core::LanguageProvider` trait
(`crates/roko-core/src/language.rs`). Two crates use it:

- [roko-index](../roko-index/README.md), which parses every `.rs` file of a workspace with it;
- roko-cli's deep audit (`crates/roko-cli/src/audit/b2.rs`), which finds the Rust functions an attempt changed so it
  can mutate their bodies (decision 7125).

## Main types and functions

- `RustLanguageProvider` (`src/lib.rs`): a line-based parser, not a full Rust parser. It reads `use`, `mod` and
  `extern crate` imports, including simple brace-expanded `use` trees. It extracts `fn`, `struct`, `enum`, `trait`,
  `impl`, `const`, `type` and `mod` symbols with their line numbers and visibility.
- `TreeSitterRustProvider` (`src/tree_sitter_parser.rs`, feature `tree-sitter`): the same trait over the
  tree-sitter Rust grammar, for cases that need a real syntax tree.

## Invariants and files

- A provider is a pure function of the source text: no filesystem, no network.
- `language_name` is `"rust"` and `file_extensions` is `["rs"]`. roko-index picks the provider by extension in its
  own table, so a change here needs one there too.

It reads and writes no files.

## Cargo features

- `tree-sitter` (off by default): compiles `TreeSitterRustProvider`. No workspace crate turns it on, and no CI job
  builds it.

## Testing

```bash
cargo test -p roko-lang-rust
cargo test -p roko-lang-rust --features tree-sitter
```

Unit tests in each module; the second command is the only way the tree-sitter provider's tests run.

## Why it looks like this

- The line-based parser is the one roko uses, and the tree-sitter provider stays experimental (backlog #362).
- The crate provides no build system. The gates detect and run builds through roko-gate's `BuildSystem` enum
  (`crates/roko-gate/src/payload.rs`), and the kernel trait the language crates implemented was deleted (find-22b431,
  `5da9dcb64`).
