//! agent command handlers.

use crate::*;

pub(crate) async fn cmd_agent(cli: &Cli, cmd: AgentCmd) -> Result<i32> {
    let workdir = resolve_workdir(cli);
    prepare_runtime_hooks(&workdir, cli.quiet);

    // Managed agent lifecycle operations write manifests, process registry,
    // and runtime state. Serialize those mutations with plan/run/serve.
    let _workspace_lock = match &cmd {
        AgentCmd::Create { workdir, .. }
        | AgentCmd::Delete { workdir, .. }
        | AgentCmd::Start { workdir, .. }
        | AgentCmd::Stop { workdir, .. } => {
            let workdir = workdir.clone().unwrap_or_else(|| resolve_workdir(cli));
            Some(roko_cli::workspace_lock::acquire_workspace_lock(
                &workdir.join(".roko"),
            )?)
        }
        _ => None,
    };

    // P2-FLG-1: Propagate the global --json flag into per-subcommand json fields
    // so that `roko --json agent list` is equivalent to `roko agent list --json`.
    let cmd = if cli.json {
        match cmd {
            AgentCmd::List { workdir, name, .. } => AgentCmd::List {
                workdir,
                json: true,
                name,
            },
            AgentCmd::Status { name, workdir, .. } => AgentCmd::Status {
                name,
                workdir,
                json: true,
            },
            other => other,
        }
    } else {
        cmd
    };

    // `agent serve` and `agent chat` take the global --model when they have
    // no --model of their own.
    agent_serve::run(cmd, cli.model.clone()).await?;
    Ok(EXIT_SUCCESS)
}
