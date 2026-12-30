//! `roko acp`: the Agent Client Protocol server an editor starts, which
//! speaks JSON-RPC on stdio.
//!
//! stdout is the protocol channel, so nothing else may write there: `main`
//! runs the server through [`run_and_exit`] before it installs the tracing
//! subscriber, in a Tokio runtime of its own, and exits with its code.
//! [`cmd_acp`] is the same server as a dispatch arm, for completeness of the
//! command match. A build without the `acp` feature says it leaves the
//! server out, either way.

use std::path::PathBuf;

use anyhow::Result;

use crate::Cli;
use roko_cli::exit_codes::EXIT_FAILURE;
#[cfg(feature = "acp")]
use roko_cli::exit_codes::EXIT_SUCCESS;

/// `roko acp`'s options, as clap parses them.
#[derive(Debug, Clone, clap::Args)]
pub(crate) struct AcpArgs {
    /// Configuration profile.
    #[arg(long, default_value = "default")]
    pub(crate) profile: String,
    /// Path to roko.toml config file.
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
    /// Path to a global roko.toml merged with the workspace/editor config.
    #[arg(long)]
    pub(crate) global_config: Option<PathBuf>,
    /// Log file path (stdout is the protocol channel).
    #[arg(long, default_value = ".roko/acp.log")]
    pub(crate) log_file: PathBuf,
}

/// The workspace an ACP server serves: `--workdir` as given, else the
/// current directory, as the editor started it (`--repo` is not read).
pub(crate) fn acp_workdir(cli: &Cli) -> PathBuf {
    cli.workdir.clone().unwrap_or_else(|| PathBuf::from("."))
}

/// The server's configuration: `args`, in the workspace [`acp_workdir`]
/// names.
#[cfg(feature = "acp")]
fn acp_config(cli: &Cli, args: AcpArgs) -> roko_acp::AcpConfig {
    roko_acp::AcpConfig {
        workdir: acp_workdir(cli),
        profile: args.profile,
        config_path: args.config,
        global_config_path: args.global_config,
        log_file: args.log_file,
    }
}

/// Run the ACP server in a Tokio runtime of its own and exit the process
/// with its code (0 once it stops cleanly, 1 on an error, which goes to
/// stderr). `main` calls this before anything is written to stdout.
pub(crate) fn run_and_exit(cli: &Cli, args: &AcpArgs) -> ! {
    #[cfg(feature = "acp")]
    {
        let acp_config = acp_config(cli, args.clone());
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                // No tracing subscriber is installed yet: stderr is the only
                // place this can be seen.
                eprintln!("error: build the Tokio runtime for ACP: {e}");
                std::process::exit(EXIT_FAILURE);
            }
        };
        let code = runtime.block_on(async {
            match roko_acp::run_acp_server(acp_config).await {
                Ok(()) => EXIT_SUCCESS,
                Err(e) => {
                    eprintln!("error: {e:#}");
                    EXIT_FAILURE
                }
            }
        });
        std::process::exit(code);
    }
    #[cfg(not(feature = "acp"))]
    {
        let _ = (cli, args);
        eprintln!(
            "error: ACP support is not included in this build; rebuild roko with `--features acp`"
        );
        std::process::exit(EXIT_FAILURE);
    }
}

/// `roko acp` as a dispatch arm: the same server, in the caller's runtime.
pub(crate) async fn cmd_acp(cli: &Cli, args: AcpArgs) -> Result<i32> {
    #[cfg(feature = "acp")]
    {
        roko_acp::run_acp_server(acp_config(cli, args)).await?;
        Ok(EXIT_SUCCESS)
    }
    #[cfg(not(feature = "acp"))]
    {
        let _ = (cli, args);
        anyhow::bail!(
            "ACP support is not included in this build; rebuild roko with `--features acp`"
        )
    }
}
