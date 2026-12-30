//! `roko vision-loop`: refine a UI source file against a goal by
//! screenshotting it, scoring the screenshot with a vision model and
//! rewriting the file, until the score holds at the target or the
//! iterations run out. The loop is the library's `vision_loop`; this module
//! parses its options and runs it with the global flags: the model is the
//! global `--model`, and a workspace named by `--workdir` or `--repo` keeps
//! its checkpoints and holds a relative target file (without one, the
//! project the target file is in does). It prints how the loop ended, as
//! JSON with `--json`, and exits 0 only when the score held at the target.

use std::path::PathBuf;

use anyhow::Result;

use crate::{Cli, resolve_workdir};
use roko_cli::exit_codes::{EXIT_FAILURE, EXIT_SUCCESS, EXIT_SYSTEM_ERROR};
use roko_cli::vision_loop::{StopReason, VisionLoopConfig};

/// `roko vision-loop`'s options, as clap parses them. The vision model is
/// the global `--model` (a key from `roko.toml`; auto-detected without it).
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
/// run id (the whole result as JSON with `--json`); the exit code says
/// whether the score held at the target ([`exit_code`]).
pub(crate) async fn cmd_vision_loop(cli: &Cli, args: VisionLoopArgs) -> Result<i32> {
    let workspace = (cli.workdir.is_some() || cli.repo.is_some()).then(|| resolve_workdir(cli));
    let target_file = match &workspace {
        Some(workspace) if args.target_file.is_relative() => workspace.join(&args.target_file),
        _ => args.target_file,
    };
    let config = VisionLoopConfig {
        target_file,
        goal: args.goal,
        url: args.url,
        max_iterations: args.max_iter,
        target_score: args.target_score,
        consecutive_target: args.consecutive_target,
        regression_threshold: args.regression_threshold,
        model_key: cli.model.clone(),
        viewport_width: args.viewport_width,
        viewport_height: args.viewport_height,
        wait_ms: args.wait_ms,
        workspace,
    };
    let result = roko_cli::vision_loop::cmd_vision_loop(config).await?;
    let code = exit_code(&result.stop_reason);
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(code);
    }
    let ended = if code == EXIT_SUCCESS {
        "complete"
    } else {
        "stopped"
    };
    println!("Vision loop {ended}: {}", result.stop_reason);
    println!(
        "  iterations: {}, best score: {:.1} (iteration {})",
        result.iterations_completed, result.best_score, result.best_iteration
    );
    println!("  run ID: {}", result.run_id);
    Ok(code)
}

/// The exit code of a loop that stopped for `stop`: 0 only when the score
/// held at the target; 1 when it stopped short of it (the iterations spent,
/// a regression rolled back, cancelled, the day's budget spent); 2 for an
/// error, as for any command that fails.
fn exit_code(stop: &StopReason) -> i32 {
    match stop {
        StopReason::TargetReached => EXIT_SUCCESS,
        StopReason::MaxIterations
        | StopReason::RegressionRollback
        | StopReason::UserCancel
        | StopReason::BudgetExhausted { .. } => EXIT_FAILURE,
        StopReason::Error { .. } => EXIT_SYSTEM_ERROR,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CLI-03: a script or a verify step can tell how the loop ended: only
    /// a score held at the target exits 0.
    #[test]
    fn exit_code_follows_the_stop_reason() {
        assert_eq!(exit_code(&StopReason::TargetReached), EXIT_SUCCESS);
        for short in [
            StopReason::MaxIterations,
            StopReason::RegressionRollback,
            StopReason::UserCancel,
            StopReason::BudgetExhausted {
                detail: "the day's spend reached max_daily_usd".into(),
            },
        ] {
            assert_eq!(exit_code(&short), EXIT_FAILURE, "{short}");
        }
        let error = StopReason::Error {
            message: "screenshot failed".into(),
        };
        assert_eq!(exit_code(&error), EXIT_SYSTEM_ERROR);
    }
}
