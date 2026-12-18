//! `roko vision-loop`: refine a UI source file against a goal by
//! screenshotting it, scoring the screenshot with a vision model and
//! rewriting the file, until the score holds at the target or the
//! iterations run out. The loop is the library's `vision_loop`; this module
//! parses its options and prints how it ended.

use std::path::PathBuf;

use anyhow::Result;

use roko_cli::exit_codes::EXIT_SUCCESS;
use roko_cli::vision_loop::VisionLoopConfig;

/// `roko vision-loop`'s options, as clap parses them.
#[derive(Debug, clap::Args)]
pub(crate) struct VisionLoopArgs {
    /// Source file to iterate on (e.g. src/pages/Home.tsx).
    pub(crate) target_file: PathBuf,
    /// What the UI should look/feel like.
    #[arg(long)]
    pub(crate) goal: String,
    /// URL to screenshot (e.g. http://localhost:5173).
    #[arg(long)]
    pub(crate) url: String,
    /// Maximum iterations (default: 10).
    #[arg(long, default_value_t = 10)]
    pub(crate) max_iter: u32,
    /// Score threshold (1-10) for early stopping (default: 9.0).
    #[arg(long, default_value_t = 9.0)]
    pub(crate) target_score: f64,
    /// Consecutive target hits before stopping (default: 2).
    #[arg(long, default_value_t = 2)]
    pub(crate) consecutive_target: u32,
    /// Score drop from peak that triggers rollback (default: 3.0).
    #[arg(long, default_value_t = 3.0)]
    pub(crate) regression_threshold: f64,
    /// Vision model key from roko.toml (auto-detected if omitted).
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// Viewport width in pixels (default: 1280).
    #[arg(long, default_value_t = 1280)]
    pub(crate) viewport_width: u32,
    /// Viewport height in pixels (default: 720).
    #[arg(long, default_value_t = 720)]
    pub(crate) viewport_height: u32,
    /// Milliseconds to wait after writing (HMR settle time, default: 2000).
    #[arg(long, default_value_t = 2000)]
    pub(crate) wait_ms: u64,
}

/// Run `roko vision-loop` and print why it stopped, its best score and its
/// run id.
pub(crate) async fn cmd_vision_loop(args: VisionLoopArgs) -> Result<i32> {
    let config = VisionLoopConfig {
        target_file: args.target_file,
        goal: args.goal,
        url: args.url,
        max_iterations: args.max_iter,
        target_score: args.target_score,
        consecutive_target: args.consecutive_target,
        regression_threshold: args.regression_threshold,
        model_key: args.model,
        viewport_width: args.viewport_width,
        viewport_height: args.viewport_height,
        wait_ms: args.wait_ms,
    };
    let result = roko_cli::vision_loop::cmd_vision_loop(config).await?;
    println!("Vision loop complete: {}", result.stop_reason);
    println!(
        "  iterations: {}, best score: {:.1} (iteration {})",
        result.iterations_completed, result.best_score, result.best_iteration
    );
    println!("  run ID: {}", result.run_id);
    Ok(EXIT_SUCCESS)
}
