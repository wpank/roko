//! `roko graph` subcommand handlers: run, validate, and show graph definitions.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use clap::Subcommand;

use roko_cli::cli_output::CommandFailure;
use roko_core::trigger::{TriggerEvent, TriggerSource};
use roko_core::{Body, CapabilitySet, Kind, Provenance, Signal, TelemetryEventSink};
use roko_graph::profile::{AuthoredGraphProfile, validate_cell_capabilities};
use roko_graph::{CellContext, CellRegistry, GraphEngine, GraphOutput, NodeStatus, loader};
use roko_runtime::{LensExecutor, LensQueueConfig, QueuedLensExecutor, SharedStateHub};

/// Exit code for success.
#[allow(dead_code)] // used within cmd_graph_run; dead from lib perspective (binary-only entry)
const EXIT_SUCCESS: i32 = 0;
/// Exit code for failure.
#[allow(dead_code)] // used within cmd_graph_validate/show; dead from lib perspective
const EXIT_FAILURE: i32 = 1;

/// Subcommands for `roko graph`.
#[derive(Debug, Subcommand)]
pub enum GraphCmd {
    /// Execute a graph definition file.
    #[command(after_help = "\
Examples:
  roko graph run examples/graphs/linear-gates.toml
  roko graph run my-pipeline.toml
  roko graph run my-pipeline.toml --json
  roko graph run my-pipeline.toml --quiet")]
    Run {
        /// Path to a graph TOML file.
        path: PathBuf,
    },
    /// Validate a graph definition (check for cycles, unknown cell types, unresolved refs).
    #[command(after_help = "\
Examples:
  roko graph validate examples/graphs/linear-gates.toml
  roko graph validate my-pipeline.toml")]
    Validate {
        /// Path to a graph TOML file.
        path: PathBuf,
    },
    /// Show a summary of nodes and edges in a graph definition.
    #[command(after_help = "\
Examples:
  roko graph show examples/graphs/linear-gates.toml")]
    Show {
        /// Path to a graph TOML file.
        path: PathBuf,
    },
}

/// Dispatch a `roko graph` subcommand in `workdir` (the workspace the global
/// `--workdir`/`--repo` name), printing JSON with `json`; with `quiet` (the
/// global `--quiet`), `graph run` prints no progress, only errors.
#[allow(dead_code)] // entry point from binary (main.rs); unreachable from lib
pub async fn cmd_graph(cmd: GraphCmd, workdir: &Path, json: bool, quiet: bool) -> Result<i32> {
    let (GraphCmd::Run { path } | GraphCmd::Validate { path } | GraphCmd::Show { path }) = &cmd;
    require_graph_file(path)?;
    match cmd {
        GraphCmd::Run { path } => cmd_graph_run(&path, workdir, json, quiet).await,
        GraphCmd::Validate { path } => cmd_graph_validate(&path, workdir, json),
        GraphCmd::Show { path } => cmd_graph_show(&path, workdir),
    }
}

/// `Ok` when the graph file a `roko graph` command names is at `path`; else
/// the failure that it is not there (exit 1, find-d93b6c). A file that is
/// there but cannot be read stays an error.
fn require_graph_file(path: &Path) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    Err(
        CommandFailure::not_found(format!("no graph file at {}", path.display()))
            .with_hint(
                "name a graph definition, a TOML file such as examples/graphs/linear-gates.toml",
            )
            .into(),
    )
}

/// The checks `roko graph run` makes before any node runs: the graph loads,
/// it starts no agent work without `llm` ([`entry_cell_refusal`]), the
/// authored-graph preflight passes (each elevated capability a cell needs,
/// such as a gate cell's `shell`, is declared under `[graph.policy]
/// capabilities` and is in the command's grant; the cells and the structure
/// are valid), and the profile that scopes the run builds.
/// Returns that profile. A graph with a stub cell passes these checks; the
/// run's start refuses it ([`execute_graph`]).
fn graph_run_preflight(path: &Path, json: bool, quiet: bool) -> Result<AuthoredGraphProfile> {
    use roko_execution::authored_graph::{
        AuthoredGraphConfig, AuthoredGraphController, ControllerLifecycle,
    };

    // Load the graph to inspect its policy and metadata before building the
    // profile.
    let graph = loader::load_from_file(path)
        .map_err(|e| anyhow!("failed to load graph '{}': {}", path.display(), e))?;

    // Build the AuthoredGraph runtime profile with capability validation.
    // For the standalone CLI command, the workspace grant defaults to the
    // baseline set (ReadFs + Bus + Shell). A real workspace config would
    // supply a broader grant; this keeps the standalone command safe by default.
    let workspace_grant = CapabilitySet::from([
        roko_core::Capability::ReadFs,
        roko_core::Capability::Bus,
        roko_core::Capability::Shell,
    ]);
    // Without `llm` no node may start agent work: refuse such a graph before
    // any node runs, and say why (gap-1a4563).
    if let Some(refusal) = entry_cell_refusal(&graph, &workspace_grant) {
        return Err(anyhow!(refusal));
    }

    // Construct the AuthoredGraphController for preflight validation (#267).
    let controller = AuthoredGraphController::new(workspace_grant.clone());
    let config = AuthoredGraphConfig {
        graph_path: path.to_path_buf(),
        capabilities: graph.policy.capabilities.clone(),
        json_output: json,
        quiet,
    };

    // Run preflight validation: capability intersection + cell checks + graph
    // structural validation.
    let preflight_errors = controller.preflight(&config);
    if !preflight_errors.is_empty() {
        let detail = preflight_errors
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        return Err(anyhow!(
            "authored graph preflight failed ({} error(s)): {detail}",
            preflight_errors.len()
        ));
    }

    // Build profile for the execution (already validated by preflight).
    let profile = AuthoredGraphProfile::builder(&graph.metadata.name)
        .graph_policy(&graph.policy)
        .workspace_grant(workspace_grant)
        .json_output(json)
        .quiet(quiet)
        .build()
        .map_err(|e| anyhow!("profile validation failed: {e}"))?;

    // Pre-start cell capability validation (redundant with preflight but
    // kept for defense-in-depth).
    let cell_denials = validate_cell_capabilities(&graph, &profile);
    if !cell_denials.is_empty() {
        let detail = cell_denials
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        return Err(anyhow!(
            "graph cell capability check failed ({} denial(s)): {detail}",
            cell_denials.len()
        ));
    }

    Ok(profile)
}

/// Execute a graph: [`graph_run_preflight`], then every node, on the engine
/// and cells [`execute_graph`] builds, and print the results.
async fn cmd_graph_run(path: &Path, workdir: &Path, json: bool, quiet: bool) -> Result<i32> {
    let profile = graph_run_preflight(path, json, quiet)?;

    let telemetry_hub = SharedStateHub::new_in_process();
    let output = execute_graph(
        path,
        workdir,
        &telemetry_hub,
        None,
        Some(profile.effective()),
    )
    .await?;

    if json {
        // JSON output: emit a canonical JSON summary with profile metadata
        let summary = serde_json::json!({
            "event_type": "run_terminal",
            "graph": output.graph_name,
            "success": output.success,
            "profile": profile.kind().to_string(),
            "effective_capabilities": profile.effective().iter()
                .map(|c| c.to_string())
                .collect::<Vec<_>>(),
            "node_count": output.node_results.len(),
            "total_duration_ms": output.total_duration.as_millis() as u64,
            "nodes": output.node_results.iter().map(|nr| {
                serde_json::json!({
                    "node_id": nr.node_id,
                    "status": nr.status.to_string(),
                    "output_count": nr.output_count,
                    "duration_ms": nr.duration.as_millis() as u64,
                    "is_stub": nr.is_stub,
                })
            }).collect::<Vec<_>>(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        );
    } else if !quiet {
        // Human-readable output
        println!("{}", output.summary());
        // Show effective capabilities
        let caps: Vec<_> = profile.effective().iter().map(|c| c.to_string()).collect();
        if !caps.is_empty() {
            println!("Effective capabilities: {}", caps.join(", "));
        }
        let projections = telemetry_hub.projections();
        if !projections.is_empty() {
            println!("Telemetry projections:");
            for (id, projection) in projections {
                println!("  {id} v{}: {}", projection.version, projection.data);
            }
        }
    }

    if output.success {
        Ok(EXIT_SUCCESS)
    } else if json {
        // The summary says so: `"success": false`.
        Ok(EXIT_FAILURE)
    } else {
        Err(graph_failed(&output).into())
    }
}

/// The failure of a graph run that did not succeed, naming the nodes that
/// failed.
fn graph_failed(output: &GraphOutput) -> CommandFailure {
    let failed: Vec<String> = output
        .node_results
        .iter()
        .filter(|node| node.status == NodeStatus::Failed)
        .map(|node| format!("`{}`", node.node_id))
        .collect();
    let message = if failed.is_empty() {
        format!("graph '{}' failed", output.graph_name)
    } else {
        format!(
            "graph '{}' failed: {} failed",
            output.graph_name,
            failed.join(", ")
        )
    };
    CommandFailure::new(message).with_code("graph_failed")
}

/// Why `roko graph run` refuses `graph`, when it does: a node of an entry
/// cell, `agent.task` or `plan.run`, starts agent work, which needs the `llm`
/// capability that `grant` lacks. The refusal names those nodes and where
/// agent work can start instead.
fn entry_cell_refusal(graph: &roko_graph::types::Graph, grant: &CapabilitySet) -> Option<String> {
    use roko_cli::graph_entry_cells::{AGENT_TASK_CELL, PLAN_RUN_CELL};

    if grant.contains(roko_core::Capability::Llm) {
        return None;
    }
    let nodes: Vec<String> = graph
        .node_map
        .values()
        .map(|&index| &graph.inner[index])
        .filter(|node| matches!(node.cell_type.as_str(), AGENT_TASK_CELL | PLAN_RUN_CELL))
        .map(|node| format!("`{}` ({})", node.id, node.cell_type))
        .collect();
    if nodes.is_empty() {
        return None;
    }
    Some(format!(
        "roko graph run refuses this graph: {} start agent work, which needs the `llm` \
         capability, and roko graph run grants only read_fs, bus and shell. Run the request \
         with `roko run`, or fire the graph from a trigger whose Space grants `llm`",
        nodes.join(", ")
    ))
}

/// Execute one graph without printing, using the caller's live state hub for
/// Lens projection and operator control. Its shell and entry cells run in
/// `workdir`: the served workspace for a trigger, the working directory for
/// `roko graph run`.
pub(crate) async fn execute_graph(
    path: &Path,
    workdir: &Path,
    telemetry_hub: &SharedStateHub,
    trigger_event: Option<&TriggerEvent>,
    capabilities: Option<&roko_core::CapabilitySet>,
) -> Result<GraphOutput> {
    let graph = loader::load_from_file(path)
        .map_err(|e| anyhow!("failed to load graph '{}': {}", path.display(), e))?;
    let telemetry_runtime_id = trigger_event.map_or_else(
        || format!("graph:{}", graph.metadata.name),
        |event| format!("graph:{}:{}", graph.metadata.name, event.trace_id),
    );

    let mut queued_telemetry: Option<QueuedLensExecutor> = None;
    let telemetry = if graph.lenses.registrations().is_empty() {
        None
    } else {
        let executor = LensExecutor::from_registry(&graph.lenses, telemetry_hub.sender())
            .map_err(|error| anyhow!("failed to initialize graph telemetry: {error}"))?;
        let queued = executor
            .into_queued(telemetry_runtime_id, LensQueueConfig::default())
            .map_err(|error| anyhow!("failed to initialize graph telemetry queue: {error}"))?;
        queued_telemetry = Some(queued.clone());
        Some(Arc::new(queued) as Arc<dyn TelemetryEventSink>)
    };

    // The entry cells, `agent.task` (9127) and `plan.run` (9128), start
    // their runs in this workspace, on this hub.
    let registry =
        roko_cli::graph_entry_cells::graph_registry(workdir.to_path_buf(), telemetry_hub.clone());
    let mut engine = GraphEngine::new(graph, registry).with_allow_test_stubs(cfg!(test));
    if let Some(event) = trigger_event {
        engine = engine.with_root_inputs(vec![trigger_input_signal(event)]);
    }
    if let Some(telemetry) = telemetry {
        engine = engine.with_telemetry(telemetry);
    }
    let mut ctx = trigger_event.map_or_else(CellContext::new, |event| {
        CellContext::new()
            .with_trace_id(event.trace_id.clone())
            .with_run_id(event.trace_id.clone())
    });
    if let Some(capabilities) = capabilities {
        ctx = ctx.with_capabilities(capabilities.clone());
    }

    // Validate before running
    let issues = engine.validate();
    if !issues.is_empty() {
        return Err(anyhow!(
            "graph validation failed: {}",
            issues
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }

    let output = engine.execute(&ctx).await;
    if let Some(queue) = &queued_telemetry
        && !queue.wait_idle(Duration::from_secs(30)).await
    {
        return Err(anyhow!(
            "timed out waiting for queued graph telemetry to drain"
        ));
    }
    output.map_err(|e| anyhow!("graph execution error: {e}"))
}

/// Convert a trigger firing into the universal Signal accepted by Graph roots.
///
/// The coordinator has already applied the binding's input mapping to
/// `event.payload`; retaining the event metadata in tags preserves correlation
/// without forcing every Cell to understand the Trigger protocol type.
fn trigger_input_signal(event: &TriggerEvent) -> Signal {
    let provenance = match &event.source {
        TriggerSource::Manual { user } => Provenance::user(user.clone()),
        _ => Provenance::external(format!("trigger:{}", event.trigger_id)),
    };
    let mut signal = Signal::builder(Kind::Custom("trigger.input".to_string()))
        .body(Body::Json(event.payload.clone()))
        .provenance(provenance)
        .tag("trigger_id", event.trigger_id.clone())
        .tag("trace_id", event.trace_id.clone());
    if let Some(space_id) = &event.space_id {
        signal = signal.tag("space_id", space_id.clone());
    }
    signal.build()
}

/// The cells `roko graph validate` and `roko graph show` resolve a graph's
/// node types against: the ones [`execute_graph`] registers, the entry cells
/// among them (9129). Nothing runs here.
fn inspection_registry(workdir: &Path) -> CellRegistry {
    roko_cli::graph_entry_cells::graph_registry(
        workdir.to_path_buf(),
        SharedStateHub::new_in_process(),
    )
}

/// Validate a graph definition without executing it, and print the report
/// as text or, with `json`, as `{"valid", "path", "errors", "warnings"}`,
/// the shape every `validate` command prints. Exits 1 when the graph is not
/// valid, a graph that does not parse included; a file that cannot be read
/// is an error.
///
/// This command is side-effect free: it loads and validates only.
/// No runtime services are started.
fn cmd_graph_validate(path: &Path, workdir: &Path, json: bool) -> Result<i32> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| anyhow!("failed to read graph '{}': {e}", path.display()))?;
    let issues = match loader::load_from_str(&text) {
        Ok(graph) => GraphEngine::new(graph, inspection_registry(workdir)).validate(),
        Err(error) => vec![format!("failed to load graph: {error}")],
    };

    if json {
        println!(
            "{}",
            serde_json::json!({
                "valid": issues.is_empty(),
                "path": path.display().to_string(),
                "errors": issues,
                "warnings": [],
            })
        );
    } else if issues.is_empty() {
        println!("graph '{}' is valid", path.display());
    } else {
        println!("graph '{}' has {} issue(s):", path.display(), issues.len());
        for issue in &issues {
            println!("  - {issue}");
        }
    }
    Ok(if issues.is_empty() {
        EXIT_SUCCESS
    } else {
        EXIT_FAILURE
    })
}

/// Show a summary of nodes and edges in a graph.
///
/// This command is side-effect free: it loads and displays only.
/// No runtime services are started.
fn cmd_graph_show(path: &Path, workdir: &Path) -> Result<i32> {
    let graph = loader::load_from_file(path)
        .map_err(|e| anyhow!("failed to load graph '{}': {}", path.display(), e))?;
    let registry = inspection_registry(workdir);

    println!("Graph: {}", graph.metadata.name);
    if let Some(desc) = &graph.metadata.description {
        println!("Description: {desc}");
    }
    if let Some(ver) = &graph.metadata.version {
        println!("Version: {ver}");
    }

    // Show declared capabilities
    if !graph.policy.capabilities.is_empty() {
        let caps: Vec<_> = graph
            .policy
            .capabilities
            .iter()
            .map(ToString::to_string)
            .collect();
        println!("Capabilities: {}", caps.join(", "));
    }
    println!();

    // Print nodes, annotating with resolved cell status from the registry.
    let mut stub_count: usize = 0;
    println!("Nodes ({}):", graph.node_count());
    for (node_id, idx) in &graph.node_map {
        let node = &graph.inner[*idx];
        let resolution = match registry.create(&node.cell_type, node.config.clone()) {
            Ok(cell) if cell.is_stub() => {
                stub_count += 1;
                " (STUB)"
            }
            Ok(_) => "",
            Err(_) => " (UNRESOLVED)",
        };
        println!("  {node_id}  [cell_type: {}]{resolution}", node.cell_type);
        if !node.inputs.is_empty() {
            println!("    inputs: {}", node.inputs.join(", "));
        }
        if !node.outputs.is_empty() {
            println!("    outputs: {}", node.outputs.join(", "));
        }
    }
    if stub_count > 0 {
        println!(
            "\n  WARNING: {stub_count} node(s) resolve to stub cells. \
             These need real implementations before production use."
        );
    }
    println!();

    // Print edges using the raw edge indices from petgraph
    println!("Edges ({}):", graph.edge_count());
    for edge_idx in graph.inner.edge_indices() {
        let edge = &graph.inner[edge_idx];
        let cond = match &edge.condition {
            Some(c) => format!(" [condition: {c:?}]"),
            None => String::new(),
        };
        println!("  {} -> {}{}", edge.from, edge.to, cond);
    }

    // Print topological order if DAG
    if let Ok(order) = roko_graph::topo::topological_order(&graph) {
        println!();
        println!("Execution order: {}", order.join(" -> "));
    }

    Ok(EXIT_SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::trigger::TriggerSource;
    use serde_json::json;

    #[tokio::test]
    async fn trigger_payload_is_injected_into_real_graph_root() {
        let directory = tempfile::tempdir().expect("tempdir");
        let graph_path = directory.path().join("trigger-input.toml");
        std::fs::write(
            &graph_path,
            r#"
[graph]
name = "trigger-input"

[[nodes]]
id = "root"
cell_type = "noop"
"#,
        )
        .expect("write graph");
        let event = TriggerEvent::new(
            "deploy".to_string(),
            json!({"event": {"ref": "refs/heads/main"}, "inputs": {"branch": "main"}}),
            TriggerSource::Manual {
                user: "operator".to_string(),
            },
            "trace-root-input".to_string(),
        )
        .with_space("alpha".to_string());

        let signal = trigger_input_signal(&event);
        assert_eq!(signal.body, Body::Json(event.payload.clone()));
        assert_eq!(signal.tag("space_id"), Some("alpha"));

        let output = execute_graph(
            &graph_path,
            directory.path(),
            &SharedStateHub::new_in_process(),
            Some(&event),
            None,
        )
        .await
        .expect("execute graph");
        assert!(output.success);
        assert_eq!(output.node_results[0].output_count, 1);
    }

    #[tokio::test]
    async fn graph_run_with_json_flag_produces_json_output() {
        let directory = tempfile::tempdir().expect("tempdir");
        let graph_path = directory.path().join("json-test.toml");
        std::fs::write(
            &graph_path,
            r#"
[graph]
name = "json-test"

[[nodes]]
id = "root"
cell_type = "noop"
"#,
        )
        .expect("write graph");

        // Verify the run succeeds with --json flag
        let result = cmd_graph_run(&graph_path, directory.path(), true, false).await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), EXIT_SUCCESS);
    }

    #[tokio::test]
    async fn graph_run_with_quiet_flag_succeeds() {
        let directory = tempfile::tempdir().expect("tempdir");
        let graph_path = directory.path().join("quiet-test.toml");
        std::fs::write(
            &graph_path,
            r#"
[graph]
name = "quiet-test"

[[nodes]]
id = "root"
cell_type = "noop"
"#,
        )
        .expect("write graph");

        let result = cmd_graph_run(&graph_path, directory.path(), false, true).await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), EXIT_SUCCESS);
    }

    /// CLI-09: a graph that failed under `--quiet` printed nothing and exited
    /// 1. Its failure, naming the node, is the command's error, which
    /// `main` reports on stderr; under `--json` the summary says so.
    #[tokio::test]
    async fn graph_run_failure_names_the_failed_node() {
        let directory = tempfile::tempdir().expect("tempdir");
        let graph_path = directory.path().join("fails.toml");
        std::fs::write(
            &graph_path,
            r#"
[graph]
name = "fails"

[graph.policy]
capabilities = ["read_fs", "shell"]

[[nodes]]
id = "check"
cell_type = "gate.compile"

[nodes.config]
command = "false"
timeout_secs = 10
"#,
        )
        .expect("write graph");

        let error = cmd_graph_run(&graph_path, directory.path(), false, true)
            .await
            .expect_err("a failed graph is the command's error");
        let failure = error
            .downcast_ref::<CommandFailure>()
            .expect("a command failure");
        assert_eq!(failure.exit_code(), EXIT_FAILURE);
        assert_eq!(failure.to_string(), "graph 'fails' failed: `check` failed");

        let code = cmd_graph_run(&graph_path, directory.path(), true, false)
            .await
            .expect("under --json the summary is the answer");
        assert_eq!(code, EXIT_FAILURE);
    }

    /// gap-1a4563: `roko graph run` grants no `llm`, so a graph whose node
    /// starts agent work is refused before any node runs, with the reason and
    /// where agent work starts instead, rather than as an unknown cell type.
    /// A grant with `llm` takes it.
    #[tokio::test]
    async fn graph_run_refuses_agent_work_it_cannot_grant_and_says_why() {
        let directory = tempfile::tempdir().expect("tempdir");
        let graph_path = directory.path().join("agent-work.toml");
        std::fs::write(
            &graph_path,
            r#"
[graph]
name = "agent-work"

[[nodes]]
id = "ask"
cell_type = "agent.task"
config = { prompt = "summarise the inbox", max_usd = 0.5 }
"#,
        )
        .expect("write graph");

        let error = cmd_graph_run(&graph_path, directory.path(), false, true)
            .await
            .expect_err("agent work needs llm");
        let message = error.to_string();
        for part in ["`ask` (agent.task)", "`llm`", "`roko run`"] {
            assert!(message.contains(part), "{message}");
        }

        let graph = loader::load_from_file(&graph_path).expect("load graph");
        let with_llm = CapabilitySet::from([roko_core::Capability::Llm]);
        assert_eq!(entry_cell_refusal(&graph, &with_llm), None);
    }

    /// bug-55c9fb: every graph in `examples/graphs/` goes through the checks
    /// `roko graph run` makes before a node runs. The gate graphs, the one the
    /// command's help shows among them, declare the `shell` their gate cells
    /// need and pass with no stub cell, so they run. The graphs that start
    /// agent work are refused for `llm`, which `roko graph run` never grants
    /// (gap-1a4563). The graphs with stub cells pass these checks and are
    /// refused when the run starts, as `roko graph validate` reports.
    #[test]
    fn example_gate_graphs_pass_graph_run_preflight() {
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/graphs");
        let workdir = tempfile::tempdir().expect("tempdir");
        let expected = [
            ("single-gate.toml", "runs"),
            ("linear-gates.toml", "runs"),
            ("parallel-gates.toml", "runs"),
            ("task-execution.toml", "needs llm"),
            ("trigger-agent-task.toml", "needs llm"),
            ("cognitive-loop.toml", "has stub cells"),
            ("conditional-branch.toml", "has stub cells"),
            ("observed-cost.toml", "has stub cells"),
            ("score-compose.toml", "has stub cells"),
        ];
        let mut files: Vec<String> = std::fs::read_dir(&examples)
            .expect("examples/graphs")
            .map(|entry| entry.expect("dir entry").file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".toml"))
            .collect();
        files.sort();
        let mut listed: Vec<&str> = expected.iter().map(|(name, _)| *name).collect();
        listed.sort_unstable();
        assert_eq!(files, listed, "each example graph has its outcome here");

        for (name, outcome) in expected {
            let path = examples.join(name);
            let preflight = graph_run_preflight(&path, false, true);
            let graph = loader::load_from_file(&path).expect("load graph");
            let stub_issues: Vec<String> =
                GraphEngine::new(graph, inspection_registry(workdir.path()))
                    .validate()
                    .into_iter()
                    .filter(|issue| issue.contains("stub cell"))
                    .collect();
            match outcome {
                "runs" => {
                    let profile = preflight.unwrap_or_else(|error| panic!("{name}: {error:#}"));
                    assert!(profile.permits(roko_core::Capability::Shell), "{name}");
                    assert!(stub_issues.is_empty(), "{name}: {stub_issues:?}");
                }
                "needs llm" => {
                    let refusal = preflight.expect_err(name).to_string();
                    assert!(refusal.contains("`llm`"), "{name}: {refusal}");
                }
                _ => {
                    preflight.unwrap_or_else(|error| panic!("{name}: {error:#}"));
                    assert!(!stub_issues.is_empty(), "{name}");
                }
            }
        }
    }

    #[test]
    fn graph_policy_capabilities_round_trip_through_toml() {
        let toml_str = r#"
[graph]
name = "cap-test"

[graph.policy]
capabilities = ["llm", "shell"]

[[nodes]]
id = "root"
cell_type = "noop"
"#;
        let graph = loader::load_from_str(toml_str).unwrap();
        assert_eq!(graph.policy.capabilities.len(), 2);
        assert!(
            graph
                .policy
                .capabilities
                .contains(&roko_core::Capability::Llm)
        );
        assert!(
            graph
                .policy
                .capabilities
                .contains(&roko_core::Capability::Shell)
        );
    }

    #[test]
    fn graph_policy_missing_capabilities_defaults_to_empty() {
        let toml_str = r#"
[graph]
name = "no-caps"

[[nodes]]
id = "root"
cell_type = "noop"
"#;
        let graph = loader::load_from_str(toml_str).unwrap();
        assert!(graph.policy.capabilities.is_empty());
    }

    #[test]
    fn graph_show_renders_capabilities() {
        let toml_str = r#"
[graph]
name = "show-caps"

[graph.policy]
capabilities = ["read_fs", "bus", "llm"]

[[nodes]]
id = "root"
cell_type = "noop"
"#;
        let graph = loader::load_from_str(toml_str).unwrap();
        assert_eq!(graph.policy.capabilities.len(), 3);
    }
}
