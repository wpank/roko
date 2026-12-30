//! A plan run's services: the object graph every plan of the run shares,
//! built once its setup passed ([`super::run_setup`]).
//!
//! In order: the run's spend ceiling and provider preflight, its
//! extensions, the dispatch factory with its health registry, tool
//! observability and provenance sinks, the ladder's rung probes, the learning
//! and feedback wiring (router journal, knowledge batch, section bandit,
//! self-model, M1) that every settled attempt feeds, the announcement of the
//! plan set, the TUI bridges, each plan's whole-plan check, the run's batch
//! branch and per-task worktrees, the conductor, and the task dispatcher with
//! its agent slots. [`RunServices`] holds what the plan-set driver and the
//! run's close read; the conductor's ticker is a guard it holds for the run.

use super::*;

/// What a run's services need besides its setup.
pub(super) struct ServiceInputs<'a> {
    pub(super) plans_dir: &'a Path,
    pub(super) workdir: &'a Path,
    pub(super) run_id: &'a str,
    pub(super) budget_override: Option<f64>,
    pub(super) no_budget: bool,
    pub(super) no_cascade: bool,
    pub(super) cli_model_override: Option<String>,
    pub(super) dangerously_skip_permissions: bool,
    pub(super) max_parallel_plans: Option<usize>,
    pub(super) metrics: Option<Arc<roko_core::obs::metrics::MetricRegistry>>,
    pub(super) outbound_floor: Option<roko_core::tool::OutboundPolicy>,
    pub(super) live_agent_output: crate::graph_task_dispatch::LiveAgentOutput,
    pub(super) state_hub: Option<crate::state_hub::SharedStateHub>,
    pub(super) worktree_mode: crate::graph_execution::run_params::WorktreeMode,
    pub(super) worktree_per_task: bool,
    /// `--fresh`: every plan starts over, so the run starts a batch of its
    /// own instead of continuing the one its plans' checkpoints name.
    pub(super) fresh: bool,
    pub(super) rich_topology: bool,
    pub(super) quiet: bool,
    pub(super) json: bool,
    pub(super) interrupt: &'a PlanRunInterruptHandle,
    /// The process's run, which each run it opens records as an invocation
    /// (gap-1ac9eb).
    pub(super) part: &'a Arc<crate::graph_execution::run_manifest::RunPart>,
}

/// The object graph a plan run shares (see the module docs).
pub(crate) struct RunServices {
    pub(crate) roko_config: Arc<roko_core::config::schema::RokoConfig>,
    pub(crate) max_parallel_plans: usize,
    pub(crate) graph_run_config: crate::runner::RunConfig,
    pub(crate) run_manifests: crate::graph_execution::run_manifest::RunManifests,
    pub(crate) provenance_sinks: crate::safety_provenance::ProvenanceSinks,
    pub(crate) skipped_rungs: Vec<crate::dispatch::rung_probe::SkippedRung>,
    pub(crate) graph_layout: RokoLayout,
    pub(crate) graph_learn_dir: PathBuf,
    pub(crate) cascade_journal: Option<Arc<roko_learn::model_call_feedback::ModelCallJournal>>,
    pub(crate) knowledge_batch: Option<String>,
    pub(crate) state_hub: crate::state_hub::SharedStateHub,
    pub(crate) section_outcomes: Option<Arc<crate::graph_task_dispatch::SectionOutcomes>>,
    pub(crate) self_model: Option<Arc<crate::graph_task_dispatch::self_model::SelfModelRuntime>>,
    pub(crate) homeostasis: Option<Arc<crate::runtime_feedback::HomeostasisSink>>,
    pub(crate) plan_feedback: Option<Arc<crate::runtime_feedback::FeedbackFacade>>,
    pub(crate) plan_conflicts: PlanConflicts,
    pub(crate) graph_telemetry: Arc<dyn roko_core::TelemetryEventSink>,
    pub(crate) graph_tui_bridge: crate::runner::graph_tui_bridge::GraphTuiBridge,
    pub(crate) cargo: Option<crate::graph_execution::plan_set::CargoWorkspace>,
    pub(crate) plan_checks: HashMap<String, Vec<crate::task_parser::VerifyStep>>,
    pub(crate) batch: Option<crate::graph_execution::batch::BatchIntegration>,
    pub(crate) worktrees: Option<crate::orchestrator::worktree::WorktreeManager>,
    pub(crate) cell_resources: roko_graph::cell::CellResources,
    pub(crate) graph_task_dispatcher: Arc<crate::graph_task_dispatch::GraphTaskDispatcher>,
    pub(crate) conductor_stop:
        Arc<parking_lot::Mutex<Option<crate::graph_task_dispatch::ConductorStop>>>,
    pub(crate) task_dispatcher: Arc<dyn roko_graph::cells::TaskDispatcher>,
    /// Evaluates the conductor while the run goes; stopped when it ends.
    pub(crate) _conductor_ticker: Option<crate::graph_task_dispatch::ConductorTicker>,
}

/// Build a run's services (see the module docs).
pub(super) async fn build(
    inputs: ServiceInputs<'_>,
    setup: &mut RunSetup,
) -> anyhow::Result<RunServices> {
    use roko_graph::cells::TaskDispatcher;

    let ServiceInputs {
        plans_dir,
        workdir,
        run_id,
        budget_override,
        no_budget,
        no_cascade,
        cli_model_override,
        dangerously_skip_permissions,
        max_parallel_plans,
        metrics,
        outbound_floor,
        live_agent_output,
        state_hub,
        worktree_mode,
        worktree_per_task,
        fresh,
        rich_topology,
        quiet,
        json,
        interrupt,
        part,
    } = inputs;
    let roko_config = std::mem::take(&mut setup.roko_config);
    let fast = setup.fast.as_ref();
    let run_started_ms = setup.run_started_ms;
    let plans: &[crate::runner::plan_loader::Plan] = &setup.plans;
    let held_plans: &[String] = &setup.held_plans;
    let plan_order: &PlanSetOrder = &setup.plan_order;
    // `--dangerously-skip-permissions`, or `[runner]`'s setting of the same name.
    let dangerously_skip_permissions =
        dangerously_skip_permissions || roko_config.runner.dangerously_skip_permissions;

    // How many independent plans may run at once: the per-run override, else
    // `[conductor] max_parallel_plans`. Never written back into the config,
    // which every checkpoint fingerprint includes.
    // Per-task worktrees run plans side by side too (backlog 3104): each
    // plan's attempts fork from its own branch, and the plans are delivered
    // into the run's batch branch one at a time, each merged into the tip
    // the last one left.
    let max_parallel_plans = max_parallel_plans
        .unwrap_or(roko_config.conductor.max_parallel_plans)
        .max(1);

    let (plan_budget_ceiling, budget_bypassed) = resolve_budget_ceiling(
        budget_override,
        no_budget,
        f64::from(roko_config.budget.max_plan_usd),
    );
    if !roko_config.agent.default_model.trim().is_empty() {
        preflight_provider_for_model(&roko_config, &roko_config.agent.default_model)?;
    }
    let graph_run_config = crate::runner::RunConfig::from_roko_config(
        workdir.to_path_buf(),
        plans_dir.to_path_buf(),
        roko_config.clone(),
    );
    crate::runner::extension_loader::initialize_extensions(
        graph_run_config.extension_chain.as_ref(),
    )
    .await?;

    let roko_config = Arc::new(roko_config);
    // S01 P0-2: the harness build and config fingerprint every checkpoint
    // run's manifest records.
    let mut run_manifests = crate::graph_execution::run_manifest::RunManifests::capture(
        workdir,
        &roko_config,
        Arc::clone(part),
    );
    run_manifests.set_plan_cap(plan_budget_ceiling);
    let prompt_cache = Arc::new(crate::dispatch::PromptCache::load(workdir));
    // `--no-cascade`: the router picks no model; the run's feedback still
    // trains it.
    let routing_cascade = if no_cascade {
        None
    } else {
        graph_run_config.cascade_router.clone()
    };
    let health_registry = roko_learn::provider_health::ProviderHealthRegistry::load_or_new(
        &RokoLayout::for_project(workdir)
            .learn_dir()
            .join("provider-health.json"),
    );
    // A run that serve hosts counts its provider failures on `/metrics`
    // (gap-a95898).
    if let Some(metrics) = &metrics {
        health_registry.attach_metrics(Arc::clone(metrics));
    }
    let shared_factory = crate::dispatch::SharedAgentFactory::new(
        Arc::clone(&roko_config),
        roko_config.agent.mcp_config.as_ref(),
        routing_cascade,
        Some(prompt_cache),
    )
    .await
    .with_health_registry(Arc::new(health_registry))
    .with_error_patterns_from_disk(workdir)
    .with_knowledge_routing(workdir);
    let mut shared_factory = attach_tool_observability(shared_factory, workdir).await;
    // Each plan registers its run's safety provenance sink here (gap-ff95f5).
    let provenance_sinks = crate::safety_provenance::ProvenanceSinks::default();
    shared_factory = shared_factory.with_provenance_sinks(provenance_sinks.clone());
    let plugin_catalog = crate::runner::extension_loader::resolve_plugin_tool_catalog(
        workdir,
        &roko_config.agent.extensions,
        &[],
    )?;
    if !plugin_catalog.plugin_tools().is_empty() {
        shared_factory = shared_factory.with_local_tool_runtime(plugin_catalog.local_runtime());
    }
    // Decision 1119 (3-A): give each API rung of the model ladder one
    // tool-use call at most once a day, and skip a rung that cannot do agent
    // work (backlog 1121). FAST and `--no-budget` runs never probe.
    let probe_rungs = roko_config.routing.ladder.probe && !no_budget && fast.is_none();
    // The rungs the probes skip: each plan's `rung_skipped` events name them
    // once the plan set is announced, and the run's readout lists them at its
    // end (gap-20301d).
    let mut skipped_rungs = Vec::new();
    if probe_rungs && let Some(ladder) = shared_factory.dispatcher().routing_ladder().cloned() {
        let failed = crate::dispatch::rung_probe::probe_ladder(
            &roko_config,
            &ladder,
            workdir,
            run_started_ms,
        )
        .await;
        skipped_rungs =
            crate::dispatch::rung_probe::skipped_rungs(&roko_config, &ladder, &failed, workdir);
        // A rung that passed its probe in this run shows its provider can
        // pay, so helper calls take that provider again (bug-e33b7e).
        let resolver = crate::dispatch::ProviderDispatchResolver::new(Arc::clone(&roko_config));
        let models = ladder.rung_models();
        for model in crate::dispatch::rung_probe::passed_in_run(&models, workdir, run_started_ms) {
            let provider = resolver.resolve(&model).provider_id;
            shared_factory.health_registry.record_success(&provider);
        }
        shared_factory = shared_factory.skip_failed_rungs(&failed);
    }
    // A chat host's run holds its tasks' outbound tool calls for approval
    // (decision 9107), which only roko's own tool loop can do: its ladder
    // keeps only the rungs that run there, so no task starts or climbs onto a
    // CLI agent that would be refused at dispatch (gap-cf427e).
    if outbound_floor.is_some_and(|floor| floor != roko_core::tool::OutboundPolicy::Allow) {
        shared_factory = shared_factory.keep_tool_loop_rungs();
    }
    let shared_factory = Arc::new(shared_factory);
    if dangerously_skip_permissions {
        tracing::warn!(
            "running Graph Engine with --dangerously-skip-permissions: agents will execute tools without approval"
        );
    }

    // ── Learning/feedback subsystem wiring ─────────────────────────────
    //
    // The learning sinks and stores every settled task attempt feeds; the
    // learning wiring census inspects the same object graph.
    let graph_layout = RokoLayout::for_project(workdir);
    let graph_learn_dir = graph_layout.learn_dir();
    // Routing outcomes are journaled in the learning WAL until the run saves
    // the router at its end, so a crash keeps them (bug-dfb28f).
    let cascade_journal = graph_run_config.cascade_router.as_ref().map(|_| {
        Arc::new(
            roko_learn::model_call_feedback::ModelCallJournal::for_snapshot(
                &graph_layout.cascade_router_path(),
            ),
        )
    });
    // P21 (8138): what the run adds to the knowledge store waits in the
    // run's batch until the run's end proposes it to the store's guard; an
    // unguarded or frozen run adds straight to the store.
    let guarded = roko_config.learning.guarded_commit != GuardedCommitMode::Off;
    let knowledge_batch = (guarded && !roko_config.learning.frozen).then(|| run_id.to_string());
    // Keep the full SharedStateHub alive so the TUI can subscribe to the
    // live event stream. Previously this path only extracted sender().
    // Every publisher of this run (plan set, TUI bridges, telemetry, the
    // TUI itself, the knowledge it writes) shares this one hub.
    let state_hub = state_hub.unwrap_or_else(crate::state_hub::shared_state_hub);
    let state_hub_sender = state_hub.sender();
    let mut graph_feedback = build_graph_feedback_context(
        workdir,
        &roko_config,
        graph_run_config.cascade_router.as_ref(),
        cascade_journal.as_ref(),
        shared_factory.error_pattern_store(),
        knowledge_batch.as_deref(),
        Some(state_hub_sender.clone()),
    );
    // CLI dispatch turns record with their run's provenance sink (gap-ca8022).
    graph_feedback.provenance_sinks = Some(provenance_sinks.clone());
    // What the run's attempts teach the section bandit, saved at its end.
    let section_outcomes = graph_feedback.section_outcomes.clone();
    // The self-model the run's verdicts teach, saved at its end (6129).
    let self_model = graph_feedback.self_model.clone();
    // M1's sink, whose open chains resolve and whose controller state is
    // saved at the run's end (8122).
    let homeostasis = graph_feedback.homeostasis.clone();
    // The facade the dispatcher takes hears each plan's completion too
    // (q-6b7cca option 2, gap-a960a1).
    let plan_feedback = graph_feedback.feedback_facade.clone();
    // Its runs' manifests name the θ M1 dispatches with (8123).
    run_manifests.set_params_digest(homeostasis.as_ref().map(|sink| sink.params_digest()));

    // P21 (gap-6ff99a): a knowledge batch an earlier run left unproposed, as a
    // run that crashed leaves it, goes through the guard now instead of staying
    // hidden; this process holds the runner lock, so no other run owns one.
    crate::graph_execution::learning_commit::recover_orphaned_knowledge(
        workdir,
        &roko_config,
        knowledge_batch.as_deref(),
        Some(&state_hub),
    );
    // Plans whose footprints overlap never share the working tree at the
    // same time. Only needed when more than one plan may run at once.
    let plan_conflicts = if max_parallel_plans > 1 && plans.len() > 1 {
        crate::graph_execution::plan_set::plan_set_conflicts(workdir, plans).await
    } else {
        PlanConflicts::new()
    };
    // Announce the whole selected set before any plan starts, so the TUI and
    // StateHub consumers show every plan, the whole-set task total, and one
    // run clock across plan boundaries.
    let plan_set = plan_set_entries(
        &crate::plan::plans_dir(workdir),
        plans,
        plan_order,
        &plan_conflicts,
    );
    let plan_ids: Vec<String> = plan_set.iter().map(|plan| plan.plan_id.clone()).collect();
    state_hub_sender.publish(roko_core::DashboardEvent::PlanSetLoaded { plans: plan_set });
    // Each plan's view of the ladder shows the rungs the probes skipped, and
    // until when (gap-20301d).
    for plan_id in &plan_ids {
        for rung in &skipped_rungs {
            state_hub_sender.publish(rung.event(plan_id));
        }
    }
    let state_hub_sink: Arc<dyn roko_core::TelemetryEventSink> = Arc::new(
        crate::runner::graph_tui_bridge::StateHubTelemetrySink::new(state_hub_sender.clone()),
    );

    // What the run shows on the terminal is the run view's, from the hub's
    // events (gap-2c87f0).
    let graph_telemetry = state_hub_sink;

    // Wire graph engine execution into the TUI dashboard event stream.
    // Create separate TUI bridges for the task dispatcher (agent output
    // streaming) and the graph lifecycle bridge (plan/node events).
    let dispatcher_tui_bridge = crate::runner::tui_bridge::TuiBridge::new(state_hub_sender.clone());
    // M1 shows its EVs and episode moves on the run's StateHub (8130).
    if let Some(sink) = &homeostasis {
        sink.publish_to(dispatcher_tui_bridge.clone());
    }
    // The agent slot pool logs its live resizes there too (8134).
    let slot_events = dispatcher_tui_bridge.clone();
    let graph_tui_bridge = crate::runner::graph_tui_bridge::GraphTuiBridge::new(
        crate::runner::tui_bridge::TuiBridge::new(state_hub_sender),
    );
    // A plan's time left learns from how long the workspace's past tasks took,
    // with half the attempt timeout as the guess for a task they don't cover
    // (gap-c1045f).
    let past_runs = roko_learn::telemetry::rung_stats::load_runs(
        &graph_layout.runs_dir(),
        Some(crate::runner::eta::HISTORY_RUNS),
    );
    graph_tui_bridge.use_eta_history(
        crate::runner::eta::TaskDurations::new(
            roko_learn::telemetry::rung_stats::task_times(&past_runs),
            roko_config.timeouts.agent_dispatch_secs as f64 / 2.0,
        ),
        roko_config.conductor.max_agents,
    );

    // ── T0 reflex store ───────────────────────────────────────────────
    //
    // Open the persisted reflex store so the dispatcher can check for
    // deterministic condition-action rules before invoking the LLM.
    // The store is cheap to open (reads one JSONL file); rules are
    // matched in-memory at sub-millisecond latency.
    let reflex_store_path = graph_learn_dir.join("reflexes.jsonl");
    let reflex_store = roko_learn::reflex_store::ReflexStore::open(&reflex_store_path);
    tracing::debug!(
        path = %reflex_store_path.display(),
        rules = reflex_store.len(),
        "T0 reflex store opened for graph plan run"
    );

    let mut dispatcher_builder = crate::graph_task_dispatch::GraphTaskDispatcher::new(
        Arc::clone(&shared_factory),
        Arc::clone(&roko_config),
        workdir.to_path_buf(),
    )
    .with_plan_budget(
        plan_budget_ceiling,
        f64::from(roko_config.budget.max_turn_usd),
        budget_bypassed,
    )
    // The agent slots below cap the calls in flight at `max_agents`.
    .with_concurrent_calls(roko_config.conductor.max_agents)
    .with_cli_model_override(cli_model_override)
    .with_dangerously_skip_permissions(dangerously_skip_permissions)
    // FAST lane (`./dev.sh fast`): bound each attempt (gap-4a6dcb).
    .with_fast_bounds(fast.map(|fast| fast.attempts.clone()))
    .with_feedback(graph_feedback)
    .with_reflex_store(reflex_store)
    .with_tui_bridge(dispatcher_tui_bridge)
    .with_live_agent_output(live_agent_output)
    .with_outbound_floor(outbound_floor)
    .with_metrics(metrics.clone());

    // ── Whole-plan checks (gap-60233f) ──
    // Each plan's `[meta] verify`, or the default for a Cargo workspace,
    // runs on the plan's integrated result once its tasks all passed.
    let rust_workspace = workdir.join("Cargo.toml").is_file();
    let cargo = if rust_workspace && plans.iter().any(|plan| plan.tasks.meta.verify.is_empty()) {
        crate::graph_execution::plan_set::CargoWorkspace::load(workdir).await
    } else {
        None
    };
    let plan_checks: HashMap<String, Vec<crate::task_parser::VerifyStep>> = plans
        .iter()
        .map(|plan| {
            let footprint = rust_workspace.then(|| {
                crate::graph_execution::plan_set::PlanFootprint::of(plan, workdir, cargo.as_ref())
            });
            (
                plan.id.clone(),
                crate::graph_execution::plan_verify::plan_verify_steps(plan, footprint.as_ref()),
            )
        })
        .collect();

    // ── Batch integration (spec-f830c4) ──
    // Under --worktree-per-task every plan whose tasks all passed is
    // delivered into one batch branch, and every plan's attempts start from
    // it. A run whose plans resume their checkpoints, which a run does
    // unless `--fresh` starts them over, continues the batch an earlier
    // process recorded there at the plans' start (bug-f6d1a3); a new run's
    // batch is named from its plans, `roko/work/<slug>` (gap-b67fdd).
    let batch = if worktree_per_task {
        let resumed = if fresh {
            None
        } else {
            let plan_ids: Vec<&str> = plans.iter().map(|plan| plan.id.as_str()).collect();
            crate::graph_execution::batch::resumed_batch(workdir, &plan_ids).await
        };
        let batch = match resumed {
            Some((batch_run, branch)) => {
                crate::graph_execution::batch::BatchIntegration::open(workdir, &batch_run, &branch)
                    .await
            }
            None => {
                let slug = crate::graph_execution::batch::batch_slug(plans, plans_dir, workdir);
                crate::graph_execution::batch::BatchIntegration::create(workdir, &run_id, &slug)
                    .await
            }
        }
        .map_err(|error| anyhow!("open the run's batch branch: {error}"))?;
        // The branch says which run it is for, as `git branch -v` and hosts
        // show it (gap-c2efe7).
        let titles = plans.iter().map(plan_title).collect::<Vec<_>>();
        batch.describe(&titles.join("; ")).await;
        if !quiet && !json {
            tracing::info!(
                branch = batch.branch(),
                "finished plans are delivered into the run's batch branch"
            );
        }
        Some(batch)
    } else {
        None
    };

    // ── Per-task worktree isolation (opt-in via --worktree-per-task) ──
    let mut workspace_provider: Option<Arc<dyn roko_graph::workspace::ExecutionWorkspaceProvider>> =
        None;
    // The attempt checkouts' manager, which each plan tells its run
    // (bug-056b40).
    let mut worktrees: Option<crate::orchestrator::worktree::WorktreeManager> = None;
    if worktree_per_task {
        use crate::orchestrator::worktree::{WorktreeConfig, WorktreeManager};
        let worktree_manager = WorktreeManager::new(WorktreeConfig {
            repo_root: workdir.to_path_buf(),
            base_branch: batch
                .as_ref()
                .map_or_else(|| "HEAD".to_string(), |batch| batch.branch().to_string()),
            worktrees_root: roko_fs::RokoLayout::for_project(&workdir).worktrees_dir(),
            max_live: None,
            idle_ttl: std::time::Duration::from_hours(1),
        });
        worktrees = Some(worktree_manager.clone());
        repair_worktree_state(
            &worktree_manager,
            std::time::Duration::from_secs(roko_config.resources.worktree_max_age_secs),
            run_id,
        )
        .await;
        // Each attempt reserves its worktree's disk headroom before it
        // starts, and attempts serialise under disk pressure (reg-7cf6f9).
        let counted = worktree_manager.clone();
        let disk_admission = crate::graph_execution::disk_admission::DiskAdmission::new(
            workdir,
            &roko_config.resources,
        )
        .with_worktree_count(move || counted.active_count());
        let provider = Arc::new(
            crate::graph_execution::WorktreeExecutionWorkspaceProvider::new(worktree_manager)
                .with_warm_build_dirs(roko_config.gates.warm_build_dirs.clone()),
        );
        if !quiet && !json {
            let asked_by = if worktree_mode.asked_by_flag() {
                "--worktree-per-task"
            } else {
                "[runner] worktree_per_task"
            };
            tracing::info!(asked_by, "per-task worktree isolation enabled");
        }
        dispatcher_builder = dispatcher_builder
            .with_workspace_provider(provider.clone())
            .with_disk_admission(disk_admission);
        workspace_provider = Some(provider);
    }
    // The same provider settles the worktrees the rich topology's executors
    // hand on to their gates.
    let cell_resources = plan_cell_resources(rich_topology, &roko_config.gates, workspace_provider);

    // ── Conductor supervision (spec-a0403b) ───────────────────────────
    //
    // The run's conductor watches each running attempt's live output, and
    // the ticker evaluates it every `SUPERVISION_INTERVAL`: a `Restart`
    // cancels that attempt, which retries; a `Fail` stops the run the way
    // SIGTERM does, and the run returns an error naming the watcher. With
    // `[conductor] supervise = false` (1210), or `silence_timeout_secs` and
    // `task_stall_secs` both 0, there is no conductor and no ticker.
    if let (Some(conductor), Some(ring)) = (
        graph_run_config.conductor.clone(),
        graph_run_config.conductor_ring.clone(),
    ) {
        // A run that serve hosts counts its evaluations on `/metrics`
        // (gap-a95898).
        if let Some(metrics) = &metrics {
            conductor.attach_metrics(Arc::clone(metrics));
        }
        dispatcher_builder = dispatcher_builder.with_conductor(conductor, ring);
    }
    let graph_task_dispatcher = Arc::new(dispatcher_builder);
    if !quiet && !json {
        graph_task_dispatcher.announce_call_reservation();
    }
    // `budget.max_daily_usd`: today's spend before this run, read off the
    // runtime's threads, so a run whose day is already spent starts no task
    // (bug-ae28ac); each dispatch and model call reads what was appended
    // since (bug-219ca7).
    graph_task_dispatcher.prime_daily_budget().await;
    for plan_id in held_plans {
        graph_task_dispatcher.hold_for_approval(plan_id);
    }
    // The accepted commit of a named one-task plan, such as a prompt run's,
    // takes the plan's title (gap-c2efe7).
    for plan in plans {
        if let ([_], Some(title)) = (
            plan.tasks.tasks.as_slice(),
            plan.tasks.meta.title.as_deref(),
        ) {
            graph_task_dispatcher.name_commits(&plan.id, title);
        }
    }
    let conductor_stop = Arc::new(parking_lot::Mutex::new(
        None::<crate::graph_task_dispatch::ConductorStop>,
    ));
    let conductor_ticker = graph_task_dispatcher.spawn_conductor_ticker(
        crate::graph_task_dispatch::SUPERVISION_INTERVAL,
        {
            let conductor_stop = Arc::clone(&conductor_stop);
            let interrupt = (*interrupt).clone();
            move |stop| {
                tracing::error!(%stop, "the conductor is stopping the plan run");
                *conductor_stop.lock() = Some(stop);
                interrupt.request(PlanRunInterrupt::Conductor);
            }
        },
    );
    // `[conductor] max_agents` caps concurrently executing tasks across
    // every plan of the run. With M1 on, θ's B5 knob sizes the pool within
    // that cap (8134); in shadow mode the pool stays at the cap.
    let mut agent_slots = crate::graph_execution::agent_slots::AgentSlotDispatcher::new(
        graph_task_dispatcher.clone(),
        roko_config.conductor.max_agents,
    );
    let live_limit = homeostasis
        .as_ref()
        .filter(|sink| sink.mode() == HomeostasisMode::On);
    if let Some(sink) = live_limit {
        agent_slots = agent_slots.with_live_limit(sink.handle().clone(), slot_events);
    }
    let task_dispatcher: Arc<dyn TaskDispatcher> = Arc::new(agent_slots);

    Ok(RunServices {
        roko_config,
        max_parallel_plans,
        graph_run_config,
        run_manifests,
        provenance_sinks,
        skipped_rungs,
        graph_layout,
        graph_learn_dir,
        cascade_journal,
        knowledge_batch,
        state_hub,
        section_outcomes,
        self_model,
        homeostasis,
        plan_feedback,
        plan_conflicts,
        graph_telemetry,
        graph_tui_bridge,
        cargo,
        plan_checks,
        batch,
        worktrees,
        cell_resources,
        graph_task_dispatcher,
        conductor_stop,
        task_dispatcher,
        _conductor_ticker: conductor_ticker,
    })
}
