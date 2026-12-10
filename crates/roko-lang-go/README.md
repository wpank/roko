# roko-lang-go

The Go `LanguageProvider`: imports and top-level symbols from Go source text.

## What it is

A small library, layer 2, that depends only on roko-core and implements its `roko_core::LanguageProvider` trait
(`crates/roko-core/src/language.rs`). Its one dependent is [roko-index](../roko-index/README.md), which parses every
`.go` file of a workspace with it.

## Main types and functions

- `GoLanguageProvider` (`src/lib.rs`): a line-based parser. It reads single and grouped `import` statements
  (aliased, dot and blank imports included). It extracts `func` (methods with receivers included), `type ... struct`,
  `type ... interface`, `const` and `var` symbols, grouped `const` and `var` blocks included, with their line numbers
  and visibility (exported when capitalised).

## Invariants and files

- A provider is a pure function of the source text: no filesystem, no network.
- `language_name` is `"go"` and `file_extensions` is `["go"]`. roko-index picks the provider by extension in its own
  table, so a change here needs one there too.

It reads and writes no files.

## Cargo features

None.

## Testing

```bash
cargo test -p roko-lang-go
```

The tests are unit tests in `src/lib.rs`.

## Why it looks like this

- The crate provides no build system. The gates detect and run builds through roko-gate's `BuildSystem` enum
  (`crates/roko-gate/src/payload.rs`), and the kernel trait the language crates implemented was deleted (find-22b431,
  `5da9dcb64`).
