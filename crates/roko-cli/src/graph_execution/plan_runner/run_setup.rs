//! A plan run's setup: everything it checks and prepares before it builds
//! its services ([`super::run_services`]), in the order the run does it.
//!
//! The run reads FAST mode once ([`crate::graph_execution::fast_lane`]),
//! loads and filters its plans, pins planner-written acceptance tests, orders
//! the plan set, loads its config with the run's switches, arms its time
//! limit, sets the limits and environment every check gets, refuses a nearly
//! full disk, starts its live view, and runs the ladder pre-check and the
//! plan-load spec gate, whose checks on the base can take minutes. Each step
//! can end the run before any task is dispatched: an error, or an exit code
//! ([`Prepared::Exit`]) when the spec gate refuses the plans or a signal
//! stops its checks. What it prepared lives as long as the run: the time
//! limit and the check environment are guards [`RunSetup`] holds.

use super::*;

/// What a run's setup needs from its parameters.
pub(super) struct SetupInputs<'a> {
    pub(super) plans_dir: &'a Path,
    pub(super) workdir: &'a Path,
    pub(super) only_plans: Option<Vec<String>>,
    pub(super) worktree_per_task: bool,
    pub(super) rich_topology: bool,
    pub(super) effort: Option<String>,
    pub(super) switches: crate::graph_execution::run_params::RunSwitches,
    pub(super) interrupt: &'a PlanRunInterruptHandle,
    pub(super) force_disk_check: bool,
    pub(super) tui: bool,
    pub(super) quiet: bool,
    pub(super) json: bool,
    pub(super) state_hub: Option<&'a crate::state_hub::SharedStateHub>,
    pub(super) budget_override: Option<f64>,
    pub(super) max_tasks: usize,
    pub(super) no_budget: bool,
    pub(super) cli_model_override: Option<&'a str>,
}

/// How a run's setup ended: ready to build its services, or with the run's
/// exit code.
pub(super) enum Prepared {
    /// The run goes on.
    Ready(Box<RunSetup>),
    /// The run ends here, before any task is dispatched.
    Exit(RunExit),
}

/// What a run's setup prepared for the rest of the run.
pub(crate) struct RunSetup {
    /// FAST mode, read once.
    pub(crate) fast: Option<crate::graph_execution::fast_lane::FastMode>,
    /// When the run started.
    pub(crate) run_start: Instant,
    /// When the run started, in Unix milliseconds: the rung probes trust a
    /// billing failure only from this run (bug-374384).
    pub(crate) run_started_ms: i64,
    /// The plans the run executes.
    pub(crate) plans: Vec<crate::runner::plan_loader::Plan>,
    /// The plans that hold each verified task for a person's approval.
    pub(crate) held_plans: Vec<String>,
    /// The plan set's order and dependencies.
    pub(crate) plan_order: PlanSetOrder,
    /// The plans in the order they run.
    pub(crate) plan_execution_order: Vec<String>,
    /// The run's config, its switches applied.
    pub(crate) roko_config: roko_core::config::schema::RokoConfig,
    /// Whether the dashboard TUI takes the terminal.
    pub(crate) launch_tui: bool,
    /// The run's live view, when it shows one.
    pub(crate) run_view: Option<crate::graph_execution::run_view::RunView>,
    /// The plan-load spec gate's decisions, which each plan's run records.
    pub(crate) spec_gate: crate::spec_gate::SpecGateReport,
    /// The run's time limit, disarmed when the run ends.
    pub(crate) _time_limit: Option<crate::graph_execution::time_limit::RunTimeLimit>,
    /// The environment every check of the run gets, restored when it ends.
    pub(crate) _check_run: roko_core::child_env::CheckRun,
}

/// Prepare a plan run (see the module docs).
pub(super) async fn prepare(inputs: SetupInputs<'_>) -> anyhow::Result<Prepared> {
    let SetupInputs {
        plans_dir,
        workdir,
        only_plans,
        worktree_per_task,
        rich_topology,
        effort,
        switches,
        interrupt,
        force_disk_check,
        tui,
        quiet,
        json,
        state_hub,
        budget_override,
        max_tasks,
        no_budget,
        cli_model_override,
    } = inputs;
    // FAST mode (`./dev.sh fast`), read once: the run's deadline, its rung
    // probes and its dispatcher's attempt bounds all see this one value.
    let fast = crate::graph_execution::fast_lane::FastMode::from_env(workdir);
    // Each task's plan gate judges the worktree its attempt ran in, never the
    // shared working tree (bug-50caf2), so the rich topology needs them.
    if rich_topology && !worktree_per_task {
        anyhow::bail!(
            "--rich-topology needs --worktree-per-task: each task's plan gate judges the \
             worktree its attempt ran in, never the shared working tree"
        );
    }

    let run_start = std::time::Instant::now();
    // The rung probes trust a billing failure only from this run, so a
    // recharged provider is probed again on resume (bug-374384).
    let run_started_ms = chrono::Utc::now().timestamp_millis();
    let plans = crate::runner::plan_loader::load_plans(plans_dir)?;
    // Apply only_plans filter: keep exactly the named ids, in name order, and
    // fail immediately if any listed id does not exist in the directory.
    let mut plans = filter_only_plans(plans, only_plans.as_deref(), plans_dir)?;
    // Pin planner-written acceptance tests outside the working tree and run
    // them first, before anything is dispatched (gap-d14a43).
    crate::task_accept::pin_plans(&mut plans, workdir)?;
    // A plan that holds each verified task for a person's approval
    // (gap-0d64d5) needs per-task worktrees: the hold sits between a task's
    // verified attempt and its acceptance onto the plan branch. The rich
    // topology's plan gate accepts on its own, so it cannot hold.
    let held_plans: Vec<String> = plans
        .iter()
        .filter(|plan| plan.tasks.meta.holds_each_task_for_approval())
        .map(|plan| plan.id.clone())
        .collect();
    if !held_plans.is_empty() && (!worktree_per_task || rich_topology) {
        anyhow::bail!(
            "plan(s) {} hold each task for approval ([meta] approval = \"per_task\"), which \
             needs --worktree-per-task and the default topology",
            held_plans.join(", ")
        );
    }
    // Validate the complete selected set before initializing extensions or
    // launching a provider. This makes missing, incomplete, and cyclic
    // cross-plan dependencies fail closed without partially executing the
    // batch. `compute_plan_run_set` selects and orders the plans as the lines
    // from `load_plans` to here do, before a run starts (serve's member
    // list, `run.started`): keep them in step.
    let plan_order = crate::graph_execution::plan_set::plan_set_order(workdir, plans_dir, &plans)?;
    let plan_execution_order = plan_order.order.clone();

    // The run's provider, config and extension foundation: every task of
    // every plan shares its rate limits, health state, prompt context,
    // MCP/plugin handlers and safety contracts.
    let mut roko_config = roko_core::config::loader::load_config_validated(workdir)
        .map_err(|error| anyhow!("load Graph runtime config: {error}"))?
        .into_config();
    // `--effort` sets this run's reasoning effort (gap-9980c6).
    if let Some(effort) = effort {
        roko_config.agent.default_effort = effort;
    }
    // `--frozen-learning`, `--no-holdout` and `--no-audit` apply to this run
    // alone, before the manifest, the feedback facade and the dispatcher are
    // built, so every reader sees one value.
    apply_run_switches(
        &mut roko_config,
        switches.frozen_learning,
        switches.no_holdout,
        switches.no_audit,
    );
    // The run's wall-clock time limit: `[timeouts] plan_total_secs`
    // (bug-bfb75a), or a FAST run's own, shorter deadline (gap-9efe8e).
    let time_limit = crate::graph_execution::time_limit::arm(
        interrupt,
        &roko_config,
        fast.as_ref(),
        run_start.elapsed(),
    );
    // Every check the run starts builds with a job cap at a lower priority
    // (bug-b3849c): `[gates] cargo_jobs` and `[gates] nice`.
    let gate_limits = roko_config.gates.gate_limits();
    roko_core::child_env::set_gate_limits(gate_limits);
    tracing::info!(
        cargo_jobs = ?gate_limits.cargo_jobs,
        nice = gate_limits.nice,
        cargo_build_jobs_from_env = ?std::env::var("CARGO_BUILD_JOBS").ok(),
        "gate commands run with a job cap at a lower priority"
    );
    // ... and without the person's credentials (bug-3c4600): `[gates]
    // env_passthrough` and `strip_env`, and an empty GH_CONFIG_DIR for this
    // run, removed when it ends. The first check logs what it left out.
    let check_run = roko_core::child_env::begin_check_run(roko_config.gates.check_env_settings());
    if roko_config.learning.frozen {
        tracing::info!(
            "learning is frozen for this run: it reads learned state and writes none \
             (decision 2218)"
        );
    }
    if roko_config.experiments.maximize {
        tracing::info!(
            "maximize mode: no learning loop is withheld and no route explores in this run, \
             though every decision is logged (decision 4115)"
        );
    }
    roko_core::config::loader::normalize_and_validate_dispatch_models(&mut roko_config)
        .context("validate model configuration before Graph dispatch")?;
    // A run refuses to start on a nearly full disk (reg-7cf6f9).
    crate::graph_execution::disk_admission::check_free_disk(
        workdir,
        &roko_config.resources,
        force_disk_check,
    )?;
    // On a terminal the run shows its live view; the dashboard TUI takes the
    // terminal instead when asked for (`--tui`), and for a plan that holds
    // its tasks for approval, which it answers (gap-2c87f0).
    let launch_tui =
        (tui || !held_plans.is_empty()) && !quiet && !json && std::io::stdout().is_terminal();
    // The run view starts before the ladder probes and the spec gate, whose
    // checks on the base can take minutes: a header, then one line per task,
    // redrawn in place on a terminal or appended in a pipe. Under the TUI it
    // only keeps count, for the summary.
    let run_view = state_hub.filter(|_| !quiet && !json).map(|hub| {
        let style = crate::term_style::Style::stderr();
        let cap = budget_override.unwrap_or_else(|| f64::from(roko_config.budget.max_plan_usd));
        let header = crate::graph_execution::run_view::RunHeader::for_plans(
            &plans,
            plans_dir,
            workdir,
            max_tasks,
            Some(cap),
            style,
        );
        crate::graph_execution::run_view::RunView::start(hub, header, style, launch_tui)
    });
    // The rung probes run before the spec gate, whose red-on-base pre-check
    // can build and run every task's steps on the base for minutes: a run
    // whose ladder can't serve any of its tasks stops here, in the probes'
    // own words (gap-c96097).
    if let Some(stop) = unrunnable_ladder(
        &roko_config,
        workdir,
        &plans,
        no_budget || fast.is_some(),
        cli_model_override,
        run_started_ms,
    )
    .await
    {
        anyhow::bail!(stop);
    }
    // 3231: the plan-load spec gate, which every run passes (plan run,
    // serve, ACP, roko run): score each task, prove its shell checks red on
    // the base when `[spec_quality] red_on_base` is on, and refuse the plans
    // before any dispatch when a task is blocked (decision 3201). Each
    // plan's run records the decisions before its first task starts.
    let spec_files: Vec<PathBuf> = plans
        .iter()
        .map(|plan| plan.dir.join("tasks.toml"))
        .collect();
    // The hub hears the gate start and end, so the minutes its checks can
    // take on the base before any agent starts show (gap-6a319c).
    let gating = std::time::Instant::now();
    if let Some(hub) = state_hub {
        let (tasks_total, steps_total) = red_on_base_work(&plans, &roko_config.spec_quality);
        hub.sender()
            .publish(roko_core::DashboardEvent::SpecGateStarted {
                plan_ids: plans.iter().map(|plan| plan.id.clone()).collect(),
                tasks_total,
                steps_total,
            });
    }
    // Each step the red-on-base check runs on the base, or takes from the
    // cache, shows as it ends (gap-e02ec4). The check is synchronous: what
    // it borrows is gone before the next await.
    let gated = {
        let on_step = |step: &crate::spec_red_on_base::StepDone| {
            if let Some(hub) = state_hub {
                hub.sender()
                    .publish(roko_core::DashboardEvent::SpecGateStep {
                        plan_id: step.plan_id.clone(),
                        task_id: step.task_id.clone(),
                        run: u32::try_from(step.run).unwrap_or(u32::MAX),
                        step: u32::try_from(step.step).unwrap_or(u32::MAX),
                        passed: step.passed,
                        ms: step.ms,
                        cached: step.cached,
                    });
            }
        };
        let gate_run = crate::spec_gate::GateRun {
            warm_build_dirs: roko_config.gates.warm_build_dirs.as_deref(),
            on_step: Some(&on_step),
        };
        crate::spec_gate::gate_plans_with(
            &spec_files,
            workdir,
            &roko_config.spec_quality,
            &gate_run,
        )
    };
    let (spec_gate, checked) = match gated {
        Ok(gated) => gated,
        Err(interrupted) => {
            tracing::error!("{interrupted}");
            return Ok(Prepared::Exit(RunExit::from(128 + interrupted.signal)));
        }
    };
    if let Some(hub) = state_hub {
        hub.sender()
            .publish(roko_core::DashboardEvent::SpecGateFinished {
                elapsed_ms: u64::try_from(gating.elapsed().as_millis()).unwrap_or(u64::MAX),
                tasks_checked: Some(checked.tasks_checked),
                steps_run: Some(checked.steps_run),
                cached: Some(checked.cached),
                blocked: u32::try_from(spec_gate.blocked().count()).unwrap_or(u32::MAX),
            });
    }
    if spec_gate.blocks() {
        crate::spec_gate::log_blocked(&spec_gate);
        // The run's event log and SSE show the refusal too.
        if let Some(hub) = state_hub {
            let sender = hub.sender();
            for event in crate::spec_gate::blocked_events(&spec_gate) {
                sender.publish(event);
            }
        }
        return Ok(Prepared::Exit(RunExit::from(1)));
    }

    Ok(Prepared::Ready(Box::new(RunSetup {
        fast,
        run_start,
        run_started_ms,
        plans,
        held_plans,
        plan_order,
        plan_execution_order,
        roko_config,
        launch_tui,
        run_view,
        spec_gate,
        _time_limit: time_limit,
        _check_run: check_run,
    })))
}
