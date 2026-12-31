//! `roko index`: build, rebuild, search and inspect the workspace's code index
//! ([`roko_index::WorkspaceIndex`]). Each subcommand prints its answer as
//! text, or under `--json` as one JSON document (find-595223): what a build
//! made ([`IndexContents`]), the search's hits, or what the database holds
//! ([`IndexStatsReport`]).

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
    let json = cli.json;
    let target_of = |path: Option<PathBuf>| path.unwrap_or_else(|| workdir.clone());
    match cmd {
        IndexCmd::Build { path } => index_build(&target_of(path), json),
        IndexCmd::Rebuild { path } => index_rebuild(&target_of(path), json),
        IndexCmd::Search {
            query,
            kind,
            strategy,
            file_pattern,
            limit,
            path,
        } => index_search(
            &target_of(path),
            roko_index::IndexQuery {
                strategy,
                query,
                kind: kind.as_deref().map(parse_symbol_kind).transpose()?,
                file_pattern,
                limit,
            },
            json,
        ),
        IndexCmd::Stats { path } => index_stats(&target_of(path), json),
    }
}

/// Persist `idx` to its SQLite store (atomic temp + rename), with its
/// rankings; `what` names the index in the error (`index`, `rebuilt index`).
fn persist_index(
    idx: &roko_index::WorkspaceIndex,
    what: &str,
) -> Result<(roko_index::IndexStore, usize)> {
    let file_records = index_file_records(idx);
    let rankings = index_ranking_records(idx);
    let store = roko_index::IndexStore::build_with_rankings(
        idx.root(),
        &idx.all_symbols(),
        &idx.all_edges(),
        &file_records,
        &rankings,
    )
    .with_context(|| {
        format!(
            "persist {what} to {}",
            roko_index::IndexStore::db_path_for(idx.root()).display()
        )
    })?;
    Ok((store, rankings.len()))
}

/// What a built index holds, as `build` and `rebuild` report it: its
/// database, files, symbols, edges, rankings and the files of each language.
#[derive(Debug, serde::Serialize)]
struct IndexContents {
    database: String,
    files: usize,
    symbols: usize,
    edges: usize,
    rankings: usize,
    /// Indexed files by language.
    languages: std::collections::BTreeMap<String, usize>,
}

impl IndexContents {
    fn of(
        store: &roko_index::IndexStore,
        idx: &roko_index::WorkspaceIndex,
        rankings: usize,
    ) -> Self {
        let stats = idx.stats();
        Self {
            database: store.db_path().display().to_string(),
            files: stats.indexed_files,
            symbols: stats.total_symbols,
            edges: stats.total_edges,
            rankings,
            languages: stats.languages.into_iter().collect(),
        }
    }

    /// The contents as indented lines, below the line that says what was
    /// built.
    fn print(&self) {
        println!("  DB:      {}", self.database);
        println!("  Files:   {}", self.files);
        println!("  Symbols: {}", self.symbols);
        println!("  Edges:   {}", self.edges);
        println!("  Rankings: {}", self.rankings);
        for (lang, count) in &self.languages {
            println!("  {lang}: {count} files");
        }
    }
}

/// `roko index build`: index `target` and persist it; under `--json`, what
/// it built ([`IndexContents`]) with `elapsed_secs` and `persist_secs`.
fn index_build(target: &Path, json: bool) -> Result<i32> {
    let start = Instant::now();
    let idx = roko_index::WorkspaceIndex::load(target)
        .with_context(|| format!("build index for {}", target.display()))?;
    let elapsed = start.elapsed();

    let persist_start = Instant::now();
    let (store, rankings) = persist_index(&idx, "index")?;
    let persisted = persist_start.elapsed();
    let contents = IndexContents::of(&store, &idx, rankings);
    if json {
        let mut document = serde_json::to_value(&contents)?;
        document["elapsed_secs"] = elapsed.as_secs_f64().into();
        document["persist_secs"] = persisted.as_secs_f64().into();
        println!("{}", serde_json::to_string_pretty(&document)?);
        return Ok(EXIT_SUCCESS);
    }
    println!(
        "Index built in {:.2}s (SQLite persisted in {:.2}s)",
        elapsed.as_secs_f64(),
        persisted.as_secs_f64()
    );
    contents.print();
    Ok(EXIT_SUCCESS)
}

/// `roko index rebuild`: remove `target`'s index database and its SQLite
/// sidecars with root-validated deletion (backlog #362), then build it
/// again; under `--json`, what it built with `removed` (whether there was
/// an old database) and `elapsed_secs`.
fn index_rebuild(target: &Path, json: bool) -> Result<i32> {
    let db_path = roko_index::IndexStore::db_path_for(target);
    let removed = match roko_index::IndexStore::rebuild(target) {
        Ok(()) => true,
        // Without a database, canonicalize may fail, and nothing is removed.
        Err(e) if db_path.exists() => {
            return Err(e).with_context(|| format!("remove old index at {}", db_path.display()));
        }
        Err(_) => false,
    };
    if removed && !json {
        println!("Removed old index: {}", db_path.display());
    }

    let start = Instant::now();
    let idx = roko_index::WorkspaceIndex::load(target)
        .with_context(|| format!("rebuild index for {}", target.display()))?;
    let (store, rankings) = persist_index(&idx, "rebuilt index")?;
    let contents = IndexContents::of(&store, &idx, rankings);
    if json {
        let mut document = serde_json::to_value(&contents)?;
        document["removed"] = removed.into();
        document["elapsed_secs"] = start.elapsed().as_secs_f64().into();
        println!("{}", serde_json::to_string_pretty(&document)?);
        return Ok(EXIT_SUCCESS);
    }
    println!("Index rebuilt in {:.2}s", start.elapsed().as_secs_f64());
    contents.print();
    Ok(EXIT_SUCCESS)
}

/// `roko index search`: run `query` on `target`'s index, built first when
/// there is none; under `--json`, `{"query", "results", "total"}`, each
/// result a [`roko_index::SearchResult`].
fn index_search(target: &Path, query: roko_index::IndexQuery, json: bool) -> Result<i32> {
    let idx = index_load_or_build(target)
        .with_context(|| format!("load or build index for {}", target.display()))?;
    let results = query.execute(&idx)?;
    if json {
        let document = serde_json::json!({
            "query": query.query,
            "results": results,
            "total": results.len(),
        });
        println!("{}", serde_json::to_string_pretty(&document)?);
        return Ok(EXIT_SUCCESS);
    }
    if results.is_empty() {
        println!("No results found for \"{}\"", query.query);
        return Ok(EXIT_SUCCESS);
    }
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
    Ok(EXIT_SUCCESS)
}

/// What `roko index stats` finds in `target`'s index database: as text, or
/// under `--json` this document. A database that is not there, or that this
/// roko cannot read as it is, is an answer too (exit 0): `built` and
/// `problem` say so, and `next` is the command that builds or rebuilds it.
#[derive(Debug, Default, serde::Serialize)]
struct IndexStatsReport {
    database: String,
    /// Whether the database exists.
    built: bool,
    schema_version: Option<i64>,
    index_version: Option<String>,
    features: Option<String>,
    symbols: Option<usize>,
    edges: Option<usize>,
    rankings: Option<usize>,
    /// Why the database cannot be read as it is.
    problem: Option<String>,
    next: Option<&'static str>,
    /// What `next` does about `problem`, as the text says it.
    #[serde(skip)]
    fix: &'static str,
}

impl IndexStatsReport {
    /// The report as text: the statistics on stdout, or what is missing or
    /// wrong, and what fixes it, on stderr.
    fn print(&self) {
        if !self.built {
            eprintln!(
                "No index database found at {}.\n\
                Run `roko index build` to build the index first.",
                self.database
            );
            return;
        }
        if let Some(problem) = &self.problem {
            eprintln!("{problem}\nRun `roko index rebuild` to {}.", self.fix);
            return;
        }
        println!("=== Index Statistics ===\n");
        println!("Database:        {}", self.database);
        if let (Some(schema), Some(version), Some(features)) =
            (self.schema_version, &self.index_version, &self.features)
        {
            println!("Schema version:  {schema}");
            println!("Index version:   {version}");
            println!("Features:        {features}");
        }
        if let Some(count) = self.symbols {
            println!("Total symbols:   {count}");
        }
        if let Some(count) = self.edges {
            println!("Total edges:     {count}");
        }
        if let Some(count) = self.rankings {
            println!("Rankings:        {count}");
        }
    }
}

/// `roko index stats`: what `target`'s index database holds. It reads the
/// database only and never builds an index in memory, which would walk the
/// whole workspace and can hang on a large repository; without a database
/// it says how to build one.
fn index_stats(target: &Path, json: bool) -> Result<i32> {
    let report = index_stats_report(target)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        report.print();
    }
    Ok(EXIT_SUCCESS)
}

/// What [`index_stats`] reports of `target`'s database. A lock another
/// process holds, or another error opening it, is an error.
fn index_stats_report(target: &Path) -> Result<IndexStatsReport> {
    let db_path = roko_index::IndexStore::db_path_for(target);
    let mut report = IndexStatsReport {
        database: db_path.display().to_string(),
        built: db_path.exists(),
        ..IndexStatsReport::default()
    };
    if !report.built {
        report.next = Some("roko index build");
        return Ok(report);
    }
    let (problem, fix) = match roko_index::IndexStore::open_readonly(target) {
        Ok(store) => {
            if let Ok(meta) = store.meta() {
                report.schema_version = Some(meta.schema_version);
                report.index_version = Some(meta.index_version);
                report.features = Some(meta.feature_fingerprint);
            }
            report.symbols = store.inner().symbol_count().ok();
            report.edges = store.inner().edge_count().ok();
            report.rankings = store.inner().ranking_count().ok();
            return Ok(report);
        }
        Err(roko_index::IndexStoreError::VersionMismatch { stored, expected }) => (
            format!("Index schema version mismatch (stored {stored}, expected {expected})."),
            "update the index",
        ),
        Err(roko_index::IndexStoreError::RootMismatch { stored, requested }) => (
            format!("Index root mismatch (stored {stored}, requested {requested})."),
            "update the index",
        ),
        Err(roko_index::IndexStoreError::Corrupt(msg)) => {
            (format!("Index database is corrupt: {msg}"), "recreate it")
        }
        Err(roko_index::IndexStoreError::Locked(msg)) => {
            anyhow::bail!("index database locked: {msg}");
        }
        Err(roko_index::IndexStoreError::Other(e)) => {
            return Err(e).context("open index database");
        }
    };
    report.problem = Some(problem);
    report.next = Some("roko index rebuild");
    report.fix = fix;
    Ok(report)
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
