//! agent command handlers.

use crate::*;

pub(crate) async fn cmd_agent(cli: &Cli, cmd: AgentCmd) -> Result<i32> {
    let workdir = resolve_workdir(cli);
    prepare_runtime_hooks(&workdir, cli.quiet);

    // Managed agent lifecycle operations write manifests, process registry,
    // and runtime state. Serialize those mutations with plan/run/serve.
    let _workspace_lock = match &cmd {
        AgentCmd::Create { .. }
        | AgentCmd::Delete { .. }
        | AgentCmd::Start { .. }
        | AgentCmd::Stop { .. } => Some(roko_cli::workspace_lock::acquire_workspace_lock(
            roko_fs::RokoLayout::for_project(&workdir).root(),
        )?),
        _ => None,
    };

    // `agent serve` and `agent chat` take the global --model when they have
    // no --model of their own.
    agent_serve::run(cmd, &workdir, cli.model.clone(), cli.json).await?;
    Ok(EXIT_SUCCESS)
}
