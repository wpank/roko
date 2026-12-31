//! `roko replay <hash>`: walk the signal DAG rooted at a signal and print it.

use crate::*;
use roko_cli::cli_output::CommandFailure;

/// `roko replay`'s options, as clap parses them.
#[derive(Debug, clap::Args)]
pub(crate) struct ReplayArgs {
    /// Signal hash (64 hex chars) to walk.
    pub(crate) hash: String,
    /// Show forensic detail: timestamps, full hashes, metadata.
    #[arg(long)]
    pub(crate) forensic: bool,
    /// Include only events at or after this traversal index (1-based, inclusive).
    #[arg(long)]
    pub(crate) from_event: Option<String>,
    /// Output format: tree (default) or json.
    #[arg(long)]
    pub(crate) format: Option<String>,
}

pub(crate) async fn cmd_replay(cli: &Cli, args: ReplayArgs) -> Result<i32> {
    use roko_cli::replay::{self, REPLAY_EXIT_SUCCESS, ReplayFormat, ReplayResult};
    let ReplayArgs {
        hash,
        forensic,
        from_event,
        format,
    } = args;

    // Resolve workdir: subcommand --workdir takes precedence over global --repo.
    let workdir = resolve_workdir(cli);

    let event_filter = replay::parse_event_filter(from_event.as_deref());

    // Resolve output format: global --json and --format must agree.
    let output_format =
        ReplayFormat::resolve(format.as_deref(), cli.json).map_err(|msg| anyhow!("{msg}"))?;
    // `--format json` asks for JSON as `--json` does, and `main` knows only
    // `--json`: a failure is reported as JSON here then.
    let fail = |failure: CommandFailure| -> Result<i32> {
        let failure = anyhow::Error::from(failure);
        if matches!(output_format, ReplayFormat::Json) && !cli.json {
            return Ok(roko_cli::cli_output::report_error(&failure, true));
        }
        Err(failure)
    };

    // A hash that cannot name a signal is looked up like one the log does
    // not hold: the answer is that it is not there (exit 1, find-d93b6c).
    let Some(start) = ContentHash::from_hex(&hash) else {
        return fail(
            CommandFailure::new(format!("invalid hash (expected 64 hex chars): {hash}"))
                .with_hint("a signal's hash is the 64 hex characters `.roko/signals.jsonl` records")
                .with_code("replay_invalid_hash"),
        );
    };

    // Open the substrate and load all signals into memory for traversal.
    let substrate = FileSubstrate::open(
        roko_fs::RokoLayout::for_project(&workdir)
            .root()
            .to_path_buf(),
    )
    .await
    .map_err(|e| anyhow!("open substrate: {e}"))?;

    // Build the lookup map by querying for the root and traversing.
    // We need the full in-memory index; collect all reachable signals.
    let mut lookup = std::collections::HashMap::new();
    let mut visit_queue = std::collections::VecDeque::new();
    let mut seen = std::collections::HashSet::new();
    visit_queue.push_back(start);

    while let Some(id) = visit_queue.pop_front() {
        if !seen.insert(id) {
            continue;
        }
        if let Some(sig) = substrate.get(&id).await.map_err(|e| anyhow!("get: {e}"))? {
            for parent in &sig.lineage {
                visit_queue.push_back(*parent);
            }
            lookup.insert(sig.id, sig);
        }
    }

    // Run the pure traversal.
    let result = replay::traverse_dag(&start, &lookup, event_filter);

    match result {
        ReplayResult::Ok(records) => {
            if records.is_empty() && event_filter > 0 {
                // All records were filtered out; still a success.
                return Ok(REPLAY_EXIT_SUCCESS);
            }
            // Render output.
            let lines = match (output_format, forensic) {
                (ReplayFormat::Json, _) => replay::render_json(&records),
                (ReplayFormat::Tree, true) => replay::render_forensic_text(&records),
                (ReplayFormat::Tree, false) => replay::render_tree_text(&records),
            };
            for line in &lines {
                println!("{line}");
            }
            Ok(REPLAY_EXIT_SUCCESS)
        }
        ReplayResult::Err(err) => fail(CommandFailure::from(err)),
    }
}
