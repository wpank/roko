//! `roko index`: build, rebuild, search and inspect the workspace's code index
//! ([`roko_index::WorkspaceIndex`]).

use crate::*;

#[derive(Debug, Subcommand)]
pub(crate) enum IndexCmd {
    /// Build a code index for the workspace (or specified directory).
    Build {
        /// Directory to index (default: cwd / --repo).
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Drop existing index data and rebuild from source files.
    Rebuild {
        /// Directory to index (default: cwd / --repo).
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Search the code index.
    Search {
        /// Search query text (symbol name/pattern, never a file path).
        query: String,
        /// Restrict to a symbol kind (function, struct, enum, trait, const, type, module, impl).
        #[arg(long)]
        kind: Option<String>,
        /// Search strategy: keyword, structural, hybrid.
        #[arg(long, default_value = "keyword")]
        strategy: String,
        /// Glob filter on file paths (independent of query text).
        #[arg(long)]
        file_pattern: Option<String>,
        /// Maximum number of results (must be > 0).
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Directory to index (default: cwd / --repo).
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Show index statistics.
    Stats {
        /// Directory to index (default: cwd / --repo).
        #[arg(long)]
        path: Option<PathBuf>,
    },
}

pub(crate) fn cmd_index(cli: &Cli, cmd: IndexCmd) -> Result<i32> {
    let workdir = resolve_workdir(cli);
    match cmd {
        IndexCmd::Build { path } => {
            let target = path.unwrap_or_else(|| workdir.clone());
            let start = Instant::now();
            let idx = roko_index::WorkspaceIndex::load(&target)
                .with_context(|| format!("build index for {}", target.display()))?;
            let elapsed = start.elapsed();
            let stats = idx.stats();

            // Persist to SQLite via IndexStore (atomic temp + rename).
            let persist_start = Instant::now();
            let file_records = index_file_records(&idx);
            let rankings = index_ranking_records(&idx);
            let store = roko_index::IndexStore::build_with_rankings(
                idx.root(),
                &idx.all_symbols(),
                &idx.all_edges(),
                &file_records,
                &rankings,
            )
            .with_context(|| {
                format!(
                    "persist index to {}",
                    roko_index::IndexStore::db_path_for(idx.root()).display()
                )
            })?;
            let persist_elapsed = persist_start.elapsed();

            println!(
                "Index built in {:.2}s (SQLite persisted in {:.2}s)",
                elapsed.as_secs_f64(),
                persist_elapsed.as_secs_f64()
            );
            println!("  DB:      {}", store.db_path().display());
            println!("  Files:   {}", stats.indexed_files);
            println!("  Symbols: {}", stats.total_symbols);
            println!("  Edges:   {}", stats.total_edges);
            println!("  Rankings: {}", rankings.len());
            for (lang, count) in &stats.languages {
                println!("  {lang}: {count} files");
            }
            Ok(EXIT_SUCCESS)
        }
        IndexCmd::Rebuild { path } => {
            let target = path.unwrap_or_else(|| workdir.clone());
            // Safely remove the existing index database and its SQLite
            // sidecars using root-validated deletion (backlog #362).
            match roko_index::IndexStore::rebuild(&target) {
                Ok(()) => {
                    println!(
                        "Removed old index: {}",
                        roko_index::IndexStore::db_path_for(&target).display()
                    );
                }
                Err(e) => {
                    // If the DB does not exist, canonicalize may fail. That
                    // is fine — there is nothing to remove.
                    let db_path = roko_index::IndexStore::db_path_for(&target);
                    if db_path.exists() {
                        return Err(e)
                            .with_context(|| format!("remove old index at {}", db_path.display()));
                    }
                }
            }

            // Rebuild from scratch.
            let start = Instant::now();
            let idx = roko_index::WorkspaceIndex::load(&target)
                .with_context(|| format!("rebuild index for {}", target.display()))?;

            // Persist the rebuilt index.
            let file_records = index_file_records(&idx);
            let rankings = index_ranking_records(&idx);
            let store = roko_index::IndexStore::build_with_rankings(
                idx.root(),
                &idx.all_symbols(),
                &idx.all_edges(),
                &file_records,
                &rankings,
            )
            .with_context(|| {
                format!(
                    "persist rebuilt index to {}",
                    roko_index::IndexStore::db_path_for(idx.root()).display()
                )
            })?;

            let elapsed = start.elapsed();
            let stats = idx.stats();
            println!("Index rebuilt in {:.2}s", elapsed.as_secs_f64());
            println!("  DB:      {}", store.db_path().display());
            println!("  Files:   {}", stats.indexed_files);
            println!("  Symbols: {}", stats.total_symbols);
            println!("  Edges:   {}", stats.total_edges);
            println!("  Rankings: {}", rankings.len());
            for (lang, count) in &stats.languages {
                println!("  {lang}: {count} files");
            }
            Ok(EXIT_SUCCESS)
        }
        IndexCmd::Search {
            query,
            kind,
            strategy,
            file_pattern,
            limit,
            path,
        } => {
            let target = path.unwrap_or_else(|| workdir.clone());

            // Try to reuse an existing persistent index first.
            let idx = match index_load_or_build(&target) {
                Ok(idx) => idx,
                Err(e) => {
                    return Err(e)
                        .with_context(|| format!("load or build index for {}", target.display()));
                }
            };

            let sym_kind = if let Some(ref k) = kind {
                Some(parse_symbol_kind(k)?)
            } else {
                None
            };

            let index_query = roko_index::IndexQuery {
                strategy,
                query: query.clone(),
                kind: sym_kind,
                file_pattern,
                limit,
            };

            let results = index_query.execute(&idx)?;
            if results.is_empty() {
                println!("No results found for \"{query}\"");
            } else {
                println!("{:<50} {:<10} {:<6} {:<8}", "NAME", "KIND", "LINE", "SCORE");
                println!("{}", "-".repeat(76));
                for r in &results {
                    println!(
                        "{:<50} {:<10} {:<6} {:.4}",
                        r.symbol.id.symbol_name,
                        format!("{:?}", r.symbol.id.kind),
                        r.symbol.line,
                        r.score,
                    );
                }
                println!("\n{} result(s)", results.len());
            }
            Ok(EXIT_SUCCESS)
        }
        IndexCmd::Stats { path } => {
            let target = path.unwrap_or_else(|| workdir.clone());

            // Read stats from the persistent DB only — never trigger a full
            // in-memory build here, which would walk the entire workspace
            // (potentially millions of lines) and hang indefinitely on large
            // repos.  If no DB exists, tell the user how to build one.
            let db_path = roko_index::IndexStore::db_path_for(&target);
            if !db_path.exists() {
                eprintln!(
                    "No index database found at {}.\n\
                    Run `roko index build` to build the index first.",
                    db_path.display()
                );
                return Ok(EXIT_SUCCESS);
            }

            match roko_index::IndexStore::open_readonly(&target) {
                Ok(store) => {
                    println!("=== Index Statistics ===\n");
                    println!("Database:        {}", db_path.display());

                    if let Ok(meta) = store.meta() {
                        println!("Schema version:  {}", meta.schema_version);
                        println!("Index version:   {}", meta.index_version);
                        println!("Features:        {}", meta.feature_fingerprint);
                    }

                    if let Ok(count) = store.inner().symbol_count() {
                        println!("Total symbols:   {count}");
                    }
                    if let Ok(count) = store.inner().edge_count() {
                        println!("Total edges:     {count}");
                    }
                    if let Ok(count) = store.inner().ranking_count() {
                        println!("Rankings:        {count}");
                    }
                }
                Err(roko_index::IndexStoreError::VersionMismatch { stored, expected }) => {
                    eprintln!(
                        "Index schema version mismatch (stored {stored}, expected {expected}).\n\
                        Run `roko index rebuild` to update the index."
                    );
                }
                Err(roko_index::IndexStoreError::RootMismatch { stored, requested }) => {
                    eprintln!(
                        "Index root mismatch (stored {stored}, requested {requested}).\n\
                        Run `roko index rebuild` to update the index."
                    );
                }
                Err(roko_index::IndexStoreError::Corrupt(msg)) => {
                    eprintln!(
                        "Index database is corrupt: {msg}\n\
                        Run `roko index rebuild` to recreate it."
                    );
                }
                Err(roko_index::IndexStoreError::Locked(msg)) => {
                    anyhow::bail!("index database locked: {msg}");
                }
                Err(roko_index::IndexStoreError::Other(e)) => {
                    return Err(e).context("open index database");
                }
            }

            Ok(EXIT_SUCCESS)
        }
    }
}

/// Convert the in-memory workspace index into [`roko_index::FileRecord`]s for
/// SQLite persistence.
fn index_file_records(idx: &roko_index::WorkspaceIndex) -> Vec<roko_index::FileRecord> {
    idx.all_source_files()
        .iter()
        .map(|sf| roko_index::FileRecord {
            path: sf.path.clone(),
            content: sf.content.clone(),
        })
        .collect()
}

/// Convert the in-memory PageRank scores into [`roko_index::RankingRecord`]s
/// for SQLite persistence.
fn index_ranking_records(idx: &roko_index::WorkspaceIndex) -> Vec<roko_index::RankingRecord> {
    idx.all_pagerank_scores()
        .iter()
        .map(|(id, &score)| roko_index::RankingRecord {
            id: id.clone(),
            score,
        })
        .collect()
}

/// Try to open a compatible persistent index read-only. On version/root
/// mismatch or corruption, print a rebuild hint and fall back to a full
/// in-memory build. On lock contention, return an error immediately rather
/// than silently falling back.
fn index_load_or_build(target: &std::path::Path) -> Result<roko_index::WorkspaceIndex> {
    let db_path = roko_index::IndexStore::db_path_for(target);
    if db_path.exists() {
        match roko_index::IndexStore::open_readonly(target) {
            Ok(_store) => {
                // The persistent DB is compatible — the in-memory index still
                // needs to be built for full query support (PageRank, HDC, etc.)
                // but the DB's existence confirms unchanged files can be
                // skipped in future incremental updates.
                tracing::debug!("persistent index is compatible: {}", db_path.display());
            }
            Err(roko_index::IndexStoreError::VersionMismatch { stored, expected }) => {
                tracing::warn!(
                    stored,
                    expected,
                    "index: schema version mismatch; rebuild with `roko index rebuild`"
                );
            }
            Err(roko_index::IndexStoreError::RootMismatch { stored, requested }) => {
                tracing::warn!(
                    stored = %stored,
                    requested = %requested,
                    "index: root mismatch; rebuild with `roko index rebuild`"
                );
            }
            Err(roko_index::IndexStoreError::Corrupt(msg)) => {
                tracing::error!(
                    msg,
                    "index: database corrupt; rebuild with `roko index rebuild`"
                );
            }
            Err(roko_index::IndexStoreError::Locked(msg)) => {
                anyhow::bail!("index database locked: {msg}");
            }
            Err(roko_index::IndexStoreError::Other(e)) => {
                tracing::warn!(error = %e, "index error; falling back to full build");
            }
        }
    }

    roko_index::WorkspaceIndex::load(target)
        .with_context(|| format!("build index for {}", target.display()))
}

pub(crate) fn parse_symbol_kind(s: &str) -> Result<roko_core::language::SymbolKind> {
    use roko_core::language::SymbolKind;
    match s.to_lowercase().as_str() {
        "function" | "fn" => Ok(SymbolKind::Function),
        "struct" => Ok(SymbolKind::Struct),
        "enum" => Ok(SymbolKind::Enum),
        "trait" => Ok(SymbolKind::Trait),
        "const" => Ok(SymbolKind::Const),
        "type" => Ok(SymbolKind::Type),
        "module" | "mod" => Ok(SymbolKind::Module),
        "impl" => Ok(SymbolKind::Impl),
        other => bail!(
            "unknown symbol kind: {other} (expected function, struct, enum, trait, const, type, module, impl)"
        ),
    }
}
