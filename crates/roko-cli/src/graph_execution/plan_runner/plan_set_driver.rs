//! A plan run's plan-set driver: it starts the plans as the scheduler admits
//! them, routes the operator's commands to the running ones, and settles each
//! plan as it finishes, until every plan is settled or the run stops.
//!
//! The commands come from the TUI and from the run's control socket
//! ([`crate::inject`]: `roko plan pause/resume/cancel/retry`, `roko plan
//! budget raise`, `roko inject` and roko serve's pause and resume), each
//! acknowledged ([`route_execution_commands`]). Pause holds (decision 1206):
//! a paused run starts no plan. Every plan that does not run to a
//! `PlanCompleted` of its own (blocked, cancelled before it started,
//! unconvertible, invalid) still gets a terminal `PlanCompleted`, so the
//! announced plan set can complete. The TUI, when it takes the terminal,
//! runs on a thread of its own for the run ([`TuiSession`]); closing it
//! mid-run stops the run. What the driver settled is [`PlanSetRun`], which
//! the run's close reads.

use super::*;

/// What the driver needs besides the run's setup and services.
pub(super) struct DriveInputs<'a> {
    pub(super) workdir: &'a Path,
    pub(super) run_id: &'a str,
    pub(super) resume_plan: Option<&'a Path>,
    pub(super) checkpoint: crate::graph_execution::run_params::CheckpointMode,
    pub(super) max_retries: Option<u32>,
    pub(super) max_tasks: usize,
    pub(super) rich_topology: bool,
    pub(super) worktree_per_task: bool,
    pub(super) fail_fast: bool,
    pub(super) quiet: bool,
    pub(super) json: bool,
    pub(super) interrupt: &'a PlanRunInterruptHandle,
}

/// What a plan set's run settled.
pub(crate) struct PlanSetRun {
    /// The TUI, while it still owns the terminal.
    pub(crate) tui_session: Option<TuiSession>,
    /// How each plan ended.
    pub(crate) scheduler: PlanSetScheduler,
    /// Every plan succeeded.
    pub(crate) all_succeeded: bool,
    /// The outputs the plans' graphs produced, all together.
    pub(crate) total_output_count: usize,
    /// Each plan that settled, and whether it succeeded.
    pub(crate) plan_outcomes: BTreeMap<String, bool>,
    /// How the tasks of each plan that ran settled.
    pub(crate) plan_task_verdicts: BTreeMap<String, TaskVerdictCounts>,
    /// The work each plan that was not delivered left that no check ran on
    /// (bug-db89d4).
    pub(crate) plan_unverified_work: BTreeMap<String, UnverifiedWork>,
    /// The stop request that stopped the run, if one did.
    pub(crate) stopped_by: Option<PlanRunInterrupt>,
    /// A checkpoint or budget-ledger error of a plan, which fails the run.
    pub(crate) first_error: Option<anyhow::Error>,
    /// How many plans the run has.
    pub(crate) plan_count: usize,
    /// How many tasks they have.
    pub(crate) total_tasks: usize,
}

/// Drive the run's plan set (see the module docs).
pub(super) async fn drive(
    inputs: DriveInputs<'_>,
    setup: &RunSetup,
    services: &mut RunServices,
) -> anyhow::Result<PlanSetRun> {
    let DriveInputs {
        workdir,
        run_id,
        resume_plan,
        checkpoint,
        max_retries,
        max_tasks,
        rich_topology,
        worktree_per_task,
        fail_fast,
        quiet,
        json,
        interrupt,
    } = inputs;
    let plan_conflicts = std::mem::take(&mut services.plan_conflicts);
    let plans: &[crate::runner::plan_loader::Plan] = &setup.plans;
    let plan_order: &PlanSetOrder = &setup.plan_order;
    let plan_execution_order: &[String] = &setup.plan_execution_order;
    let spec_gate = &setup.spec_gate;
    let launch_tui = setup.launch_tui;
    let RunServices {
        roko_config,
        max_parallel_plans,
        graph_run_config,
        run_manifests,
        provenance_sinks,
        state_hub,
        plan_feedback,
        graph_telemetry,
        graph_tui_bridge,
        cargo,
        plan_checks,
        batch,
        worktrees,
        cell_resources,
        graph_task_dispatcher,
        task_dispatcher,
        ..
    } = &*services;
    let max_parallel_plans = *max_parallel_plans;
    // ── TUI execution command channel (P2-TUI-3) ─────────────────────
    //
    // Create the bi-directional command/ack channel before spawning the TUI
    // so we can wire both ends: sender+ack_rx go to the TUI, cmd_rx+ack_tx
    // stay in the async execution path. The run_id "graph-engine" is a
    // placeholder; per-plan run IDs are substituted when each plan begins.
    // Using tokio::sync::mpsc directly here because ExecutionCommandSender
    // wraps a bounded Tokio sender and we need the raw receiver.
    let (tui_cmd_sender, mut exec_cmd_rx, tui_ack_tx, tui_ack_rx) =
        ExecutionCommandSender::channel("graph-engine");
    let tui_ack_receiver = CommandAckReceiver::new(tui_ack_rx);

    // Shared pause flag: set and cleared by the Pause and Resume commands of
    // every control surface. Pause holds (decision 1206): while it is set the
    // plan-set driver starts no plan and each task's dispatch starts no
    // attempt, a retry included (`hold_while_paused`); running attempts
    // finish, and the deadline keeps running.
    let shared_pause_flag: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));

    // ── Spawn interactive TUI thread ─────────────────────────────────
    //
    // The App runs on a dedicated OS thread, so it owns the terminal while
    // the async engine drives execution on the current task.
    let mut tui_session: Option<TuiSession> = None;
    if launch_tui {
        // Redirect stderr to a log file so tracing output does not
        // corrupt the TUI's raw terminal display. `TuiSession::stop`
        // points it back at the terminal.
        let layout = RokoLayout::for_project(workdir);
        let stderr_log_path = layout.runner_stderr_log();
        let _ = std::fs::create_dir_all(stderr_log_path.parent().unwrap_or(workdir));
        redirect_stderr_to(&stderr_log_path);

        let (tui_shutdown_tx, tui_shutdown_rx) = std::sync::mpsc::channel();
        // When the CLI routes SIGINT/SIGTERM (and SIGHUP) to this run, keep
        // the TUI's terminal-reset handler off them so they stop the run
        // gracefully instead of killing the process.
        let host_owns_signals = crate::cli_signals::cli_owns_termination_signals();
        let host_owns_hangup = plan_run_owns_hangup_signal();
        let state_hub_for_tui = state_hub.clone();
        let workdir_for_tui = workdir.to_path_buf();
        let handle = std::thread::Builder::new()
            .name("roko-graph-engine-tui".to_string())
            .spawn(move || {
                let app = crate::tui::App::new_connected_with_page(
                    &workdir_for_tui,
                    None, // Default page = Tab::Dashboard
                    &state_hub_for_tui,
                )
                .without_mouse_capture()
                // Close once the whole selected plan set is terminal; the
                // runner also stops it explicitly when the run ends early.
                .with_exit_on_plan_completion()
                .with_shutdown_receiver(tui_shutdown_rx);
                let app = if host_owns_signals {
                    app.with_host_termination_signals()
                } else {
                    app
                };
                let app = if host_owns_hangup {
                    app.with_host_hangup_signal()
                } else {
                    app
                };
                // P2-TUI-3: Wire the execution command sender so TUI recovery
                // keybindings (s=soft-retry, S=repair, c=reverify, F=force-advance,
                // V=reverify-plan, p=pause/resume) forward commands to this loop.
                app.with_execution_command_sender(tui_cmd_sender, tui_ack_receiver)
                    .run_to_exit()
            });
        let handle = match handle {
            Ok(handle) => handle,
            Err(error) => {
                restore_redirected_stderr();
                return Err(error).context("spawn Graph Engine TUI thread");
            }
        };
        tui_session = Some(TuiSession {
            shutdown: Some(tui_shutdown_tx),
            handle: Some(handle),
        });
    }

    let total_tasks: usize = plans.iter().map(|p| p.tasks.tasks.len()).sum();
    let plan_count = plans.len();

    if !quiet && !json && !launch_tui {
        let plan_names: Vec<&str> = plan_execution_order.iter().map(String::as_str).collect();
        tracing::info!(
            plan_count,
            total_tasks,
            max_parallel_plans,
            plans = plan_names.join(", "),
            "running plans via Graph Engine"
        );
        if max_parallel_plans > 1 && plan_count > 1 {
            let ceiling = f64::from(roko_config.budget.max_plan_usd);
            for (plan_id, others) in &plan_conflicts {
                tracing::info!(
                    plan_id = %plan_id,
                    never_beside = %others.keys().cloned().collect::<Vec<_>>().join(", "),
                    "plan shares part of the working tree with other plans; they run one at a time"
                );
            }
            if ceiling > 0.0 {
                tracing::info!(
                    in_flight_ceiling_usd = ceiling * max_parallel_plans.min(plan_count) as f64,
                    "up to {} plans run at once, each under its own max_plan_usd ceiling",
                    max_parallel_plans.min(plan_count)
                );
            }
        }
    }
    for (prerequisite, evidence) in &plan_order.satisfied_outside {
        tracing::info!(
            prerequisite = %prerequisite,
            evidence = %evidence,
            "prerequisite plan outside the selected set is complete"
        );
    }

    let mut all_succeeded = true;
    let mut total_output_count = 0usize;
    let mut plan_outcomes = std::collections::BTreeMap::<String, bool>::new();
    // How the tasks of each plan that ran settled, for the run metrics.
    let mut plan_task_verdicts = std::collections::BTreeMap::<String, TaskVerdictCounts>::new();
    // The work each plan that was not delivered left that no check ran on
    // (bug-db89d4).
    let mut plan_unverified_work = std::collections::BTreeMap::<String, UnverifiedWork>::new();
    // Set once a stop request (a signal, closing the TUI, the FAST deadline
    // or the conductor) stops the run; later plans are left unstarted.
    let mut stopped_by: Option<PlanRunInterrupt> = None;

    let failure_issues = graph_run_config.github_ops.clone().map(|ops| {
        crate::graph_execution::failure_issues::FailureIssues::new(
            ops,
            &roko_config.github.label_prefix,
        )
    });
    let run_context = PlanRunContext {
        workdir,
        provenance_sinks: &provenance_sinks,
        resume_plan: resume_plan.as_deref(),
        plan_count,
        fresh: checkpoint.fresh(),
        force_resume: checkpoint.force_resume(),
        max_retries,
        max_tasks,
        rich_topology,
        worktree_per_task,
        cell_resources: &cell_resources,
        batch: batch.as_ref(),
        plan_checks: &plan_checks,
        gate_env_passthrough: &roko_config.gates.env_passthrough,
        warm_build_dirs: roko_config.gates.warm_build_dirs.as_deref(),
        worktrees: worktrees.as_ref(),
        delete_attempt_branches: roko_config.runner.delete_attempt_branches,
        quiet,
        json,
        launch_tui,
        task_dispatcher: &task_dispatcher,
        graph_task_dispatcher: &graph_task_dispatcher,
        feedback: plan_feedback.as_ref(),
        plan_failure_policy: roko_config.conductor.plan_failure_policy,
        graph_tui_bridge: &graph_tui_bridge,
        graph_telemetry: &graph_telemetry,
        shared_pause_flag: &shared_pause_flag,
        interrupt: &interrupt,
        run_manifests: &run_manifests,
        learning: &roko_config.learning,
        caller_run_id: Some(run_id),
        failure_issues: failure_issues.as_ref(),
        spec_gate: spec_gate,
    };
    let mut scheduler = crate::graph_execution::plan_set::PlanSetScheduler::new(
        plan_order,
        plan_conflicts,
        max_parallel_plans,
        fail_fast,
    );
    let mut running = futures::stream::FuturesUnordered::new();
    let mut controls = std::collections::HashMap::<String, PlanControl>::new();
    // A TUI skip stops one task's running agent (gap-c002bb).
    let task_stops = graph_task_dispatcher.operator_stops();
    // `roko inject` reaches the run through a socket of its own, and what it
    // sends is routed like a TUI command (gap-f118b3).
    let operator_directives = graph_task_dispatcher.operator_directives();
    // `roko plan budget raise` raises a running plan's ceiling (backlog 2118).
    let budget_control = graph_task_dispatcher.plan_budget_control();
    let (inject_sender, mut inject_rx, inject_ack_tx, inject_acks) =
        ExecutionCommandSender::channel("graph-engine");
    let inject_target = Arc::clone(&graph_task_dispatcher);
    let inject_server = crate::inject::listen_for_inject(
        workdir,
        crate::inject::InjectLink {
            commands: inject_sender,
            acks: inject_acks,
            target: Arc::new(move |session: &str| inject_target.inject_target(session)),
            answer_timeout: crate::inject::INJECT_ANSWER_TIMEOUT,
        },
    );
    // Plans the operator asked to run again, until they start, and whether
    // any was: the run then settles by each plan's last run.
    let mut pending_reruns = std::collections::HashMap::<String, PlanRerun>::new();
    let mut reran_plans = false;
    // A checkpoint or budget-ledger error in one plan stops the run once the
    // plans still running have finished.
    let mut first_error: Option<anyhow::Error> = None;

    // ── Plan-set driver ──────────────────────────────────────────────
    //
    // Start plans as the scheduler admits them, route TUI commands to the
    // running plans, and settle each plan as it finishes. Every plan that
    // does not run to a PlanCompleted of its own (blocked, cancelled before
    // it started, unconvertible, invalid) still gets a terminal
    // PlanCompleted, so the announced plan set can complete.
    loop {
        if stopped_by.is_none()
            && let Some(reason) = pending_interrupt(&interrupt, &mut tui_session)
        {
            stopped_by = Some(reason);
            scheduler.stop();
        }
        let mut routed = route_execution_commands(
            &mut exec_cmd_rx,
            &tui_ack_tx,
            &controls,
            &mut scheduler,
            &shared_pause_flag,
            &task_stops,
            &operator_directives,
            &budget_control,
            workdir,
        );
        routed.merge(route_execution_commands(
            &mut inject_rx,
            &inject_ack_tx,
            &controls,
            &mut scheduler,
            &shared_pause_flag,
            &task_stops,
            &operator_directives,
            &budget_control,
            workdir,
        ));
        for plan_id in routed.cancelled_before_start {
            graph_tui_bridge.log_event(
                "graph.plan_cancelled",
                &format!("plan '{plan_id}' cancelled before it started"),
            );
            graph_tui_bridge.plan_completed(&plan_id, false);
            plan_outcomes.insert(plan_id, false);
            all_succeeded = false;
        }
        for (plan_id, rerun) in routed.reruns {
            graph_tui_bridge.log_event("graph.plan_rerun", &rerun.describe(&plan_id));
            pending_reruns.insert(plan_id, rerun);
            reran_plans = true;
        }
        // The event log and the plan's run manifest say who raised a plan's
        // ceiling, and to what (backlog 2118); its checkpoint keeps it.
        for raised in routed.budget_raises {
            graph_tui_bridge.log_event("graph.plan_budget_raised", &raised.describe());
            if let Some(run_id) = graph_task_dispatcher.plan_run_id(&raised.plan_id) {
                run_manifests.record_budget_raise(
                    &run_id,
                    &raised.plan_id,
                    &raised.raise,
                    &raised.requested_by,
                );
            }
        }

        // A paused run starts no plan (decision 1206).
        let paused = shared_pause_flag.load(Ordering::Acquire);
        let admission = if paused {
            crate::graph_execution::plan_set::Admission::default()
        } else {
            scheduler.admit()
        };
        for (plan_id, reason) in admission.blocked {
            report_blocked_plan(&graph_tui_bridge, &plan_id, &reason);
            plan_outcomes.insert(plan_id, false);
            all_succeeded = false;
        }
        for (plan_id, holder, reason) in admission.waiting {
            tracing::info!(
                plan_id = %plan_id,
                waits_for = %holder,
                reason = %reason,
                "plan waits: it cannot share the working tree with a running plan"
            );
            graph_tui_bridge.log_event(
                "graph.plan_waiting",
                &format!("plan '{plan_id}' waits for '{holder}': {reason}"),
            );
        }
        for plan_id in admission.start {
            let plan = plans
                .iter()
                .find(|plan| plan.id == plan_id)
                .ok_or_else(|| {
                    anyhow!("Graph execution order references unloaded plan '{plan_id}'")
                })?;
            let control = PlanControl {
                rerun: pending_reruns.remove(&plan_id),
                ..PlanControl::default()
            };
            controls.insert(plan_id, control.clone());
            // Agents of the run's other plans hear what this one writes (gap-c09fc7).
            let footprint =
                crate::graph_execution::plan_set::PlanFootprint::of(plan, workdir, cargo.as_ref());
            let writes = footprint.writes.iter().map(ToString::to_string).collect();
            graph_task_dispatcher.plan_started(&plan.id, writes);
            running.push(run_admitted_plan(&run_context, plan, control));
        }

        // A paused run with plans still to start waits for resume.
        if running.is_empty() && (!paused || scheduler.is_settled()) {
            break;
        }
        tokio::select! {
            Some((plan_id, result)) = running.next() => {
                controls.remove(&plan_id);
                let outcome = match result {
                    Ok(result) => {
                        total_output_count += result.output_count;
                        plan_task_verdicts.insert(plan_id.clone(), result.tasks);
                        match result.unverified_work {
                            Some(work) => plan_unverified_work.insert(plan_id.clone(), work),
                            None => plan_unverified_work.remove(&plan_id),
                        };
                        result.outcome
                    }
                    Err(error) => {
                        tracing::error!(
                            plan_id = %plan_id,
                            error = %error,
                            "plan run failed; starting no further plans"
                        );
                        scheduler.stop();
                        first_error.get_or_insert(error);
                        PlanOutcome::Failed
                    }
                };
                if !outcome.succeeded() {
                    all_succeeded = false;
                }
                plan_outcomes.insert(plan_id.clone(), outcome.succeeded());
                scheduler.finish(&plan_id, outcome);
                graph_task_dispatcher.plan_finished(&plan_id);
                // A pause outlives the plan that was running: the next plan
                // waits for resume.
            }
            () = tokio::time::sleep(PLAN_WATCH_INTERVAL) => {}
        }
    }
    drop(running);
    // A plan the operator ran again settles by its last run.
    if reran_plans {
        all_succeeded = plan_execution_order
            .iter()
            .all(|plan_id| plan_outcomes.get(plan_id) == Some(&true));
    }

    // Commands that arrived after the last plan finished have nothing left
    // to act on. The inject socket stops listening first.
    drop(inject_server);
    for (commands, acks) in [
        (&mut exec_cmd_rx, &tui_ack_tx),
        (&mut inject_rx, &inject_ack_tx),
    ] {
        while let Ok(cmd) = commands.try_recv() {
            let ack = ack_for(
                &cmd,
                CommandAckStatus::Rejected,
                Some("the plan run has finished".into()),
            );
            let _ = acks.try_send(ack);
        }
    }

    Ok(PlanSetRun {
        tui_session,
        scheduler,
        all_succeeded,
        total_output_count,
        plan_outcomes,
        plan_task_verdicts,
        plan_unverified_work,
        stopped_by,
        first_error,
        plan_count,
        total_tasks,
    })
}
