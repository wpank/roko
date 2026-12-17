# roko-index

Code intelligence: parse a workspace's source files into symbols, link them into a graph, rank them with PageRank,
and fingerprint them for similarity search.

## What it is

A library crate, layer 2. It depends on roko-core, roko-primitives (for HDC vectors) and the three language
providers: [roko-lang-rust](../roko-lang-rust/README.md), [roko-lang-typescript](../roko-lang-typescript/README.md)
and [roko-lang-go](../roko-lang-go/README.md). Two crates depend on it:

- roko-cli, with the `sqlite` feature on: `roko index build`, `rebuild`, `search` and `stats`
  (`crates/roko-cli/src/commands/index.rs`) keep a persistent index. roko-cli's focused verification
  (`crates/roko-cli/src/runner/impact_analysis.rs`) loads a `WorkspaceIndex` to find which changed public symbols
  other crates use.
- roko-mcp-code, which serves `WorkspaceIndex` queries to agents as MCP tools, from memory.

## Main types and functions

- `parse_source` and `SourceFile` (`src/parser.rs`): one file's imports and symbols, extracted by a
  `roko_core::LanguageProvider`.
- `SymbolId` and `SymbolRef` (`src/symbol.rs`): a symbol's unique key and a usage site; `find_symbol` looks one up.
- `SymbolGraph`, `build_graph`, and `pagerank` with its `personalized_pagerank` and `weighted_pagerank` variants
  (`src/graph.rs`): the dependency graph (imports, calls, containment) and importance scores for ranking context.
- `HdcFingerprint`, `fingerprint_file`, `fingerprint_symbol` and `similarity` (`src/hdc.rs`): 10,240-bit
  fingerprints over `roko_primitives::HdcVector`, compared by Hamming distance.
- `WorkspaceIndex` (`src/workspace.rs`): the in-memory index of a repository. `WorkspaceIndex::load` walks the root,
  and the `CodeIndex` trait is its query surface: symbol lookup, search (`SearchStrategy`: keyword, structural,
  fingerprint, hybrid), call graphs, references, implementations and assembled context.
- `IndexStore` (`src/sqlite.rs`, feature `sqlite`): the persistent index at `<root>/.roko/index.db`, with schema
  versioning, a canonical-root check, read-only opening for search and stats, incremental updates and rebuilds.
  `SqliteIndex` is the table layer underneath it.

## Invariants and files

- A file's language is chosen by its extension in `provider_for_path` (`src/workspace.rs`): `rs`, `ts`, `tsx`, `js`,
  `jsx` and `go`. Each provider also lists its extensions (`file_extensions`). A new language goes in both places.
- The walk skips `.git`, `.roko`, `target`, `node_modules` and other build and cache directories (`should_skip_dir`).
- Providers are pure functions of the source text, with no filesystem or network access; only the walk reads files.
- `IndexStore` builds into a temporary file, syncs it and renames it over `index.db`, so a failed build keeps the
  previous index. `open_readonly` refuses a database with another schema version or another root
  (`IndexStoreError::VersionMismatch`, `IndexStoreError::RootMismatch`). A rebuild touches only `index.db`.

Files: with `sqlite`, `IndexStore` reads and writes `.roko/index.db` under the indexed root. Without it the crate
writes nothing.

## Cargo features

- `sqlite` (off by default; roko-cli turns it on): the `sqlite` module, backed by rusqlite and BLAKE3.

The Rust provider's own `tree-sitter` feature is not used here; the index always uses the line-based providers.

## Testing

```bash
cargo test -p roko-index
cargo test -p roko-index --features sqlite
```

The tests are unit tests in each module. The `sqlite` module and its tests compile only with the feature, so run the
second command after changing `src/sqlite.rs`.

## Why it looks like this

- SQLite is the CLI's one persistence backend for the index; the tree-sitter provider stays off (backlog #362).
- The `rankings` table persists PageRank scores, which is schema version 2 (#362).
- HDC search is a library feature: `roko index search` offers keyword, structural and hybrid search, and
  roko-mcp-code serves fingerprint search (backlog #335).
