//! `roko demo`: prepare a workspace for the demo (`setup`) and warm the
//! demo's response cache (`warm`). The work is the library's `demo_cmd`;
//! this module parses the subcommand and runs it in the workspace the
//! global `--workdir`/`--repo` names.

use anyhow::Result;
use clap::Subcommand;

use crate::{Cli, resolve_workdir};
use roko_cli::exit_codes::EXIT_SUCCESS;

/// The `roko demo` subcommands.
#[derive(Debug, Subcommand)]
pub(crate) enum DemoCmd {
    /// Build release binary and prepare workspace for demos.
    Setup,
    /// Pre-warm the LLM response cache with demo prompts.
    Warm,
}

/// Run `roko demo <cmd>`.
pub(crate) async fn cmd_demo(cli: &Cli, cmd: DemoCmd) -> Result<i32> {
    let workdir = resolve_workdir(cli);
    match cmd {
        DemoCmd::Setup => roko_cli::demo_cmd::cmd_demo_setup(&workdir)?,
        DemoCmd::Warm => roko_cli::demo_cmd::cmd_demo_warm(&workdir).await?,
    }
    Ok(EXIT_SUCCESS)
}
