# roko-lang-typescript

The TypeScript and JavaScript `LanguageProvider`: imports and top-level symbols from TS and JS source text.

## What it is

A small library, layer 2, that depends only on roko-core and implements its `roko_core::LanguageProvider` trait
(`crates/roko-core/src/language.rs`). Its one dependent is [roko-index](../roko-index/README.md), which parses every
`.ts`, `.tsx`, `.js` and `.jsx` file of a workspace with it.

## Main types and functions

- `TypeScriptLanguageProvider` (`src/lib.rs`): a line-based parser. It reads ES module imports (`import ... from`,
  side-effect `import '...'`, `import type`) and CommonJS `require('...')` calls. It extracts `function`, `class`,
  `interface`, `type`, `const`, `enum` and `export default` symbols, default-exported classes and functions
  included, with their line numbers and visibility.

## Invariants and files

- A provider is a pure function of the source text: no filesystem, no network.
- `language_name` is `"typescript"` and `file_extensions` is `["ts", "tsx", "js", "jsx"]`. roko-index picks the
  provider by extension in its own table, so a change here needs one there too.

It reads and writes no files.

## Cargo features

None.

## Testing

```bash
cargo test -p roko-lang-typescript
```

The tests are unit tests in `src/lib.rs`.

## Why it looks like this

- The crate provides no build system. The gates detect and run builds through roko-gate's `BuildSystem` enum
  (`crates/roko-gate/src/payload.rs`; a Node project is its `Npm` variant). The kernel trait the language crates
  implemented was deleted, with this crate's npm, pnpm and yarn impls (find-22b431, `5da9dcb64`).
