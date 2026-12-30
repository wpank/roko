//! Plan reads: list plans, and show a plan, its tasks, gates, costs and
//! estimate.
//!
//! The plan, list and tasks routes answer with typed DTOs (`plan_types`)
//! serialized as they are, never copied field by field into `json!`, so a
//! field added to a DTO reaches the portal, the CLI and the plugin
//! (bug-35c1f3).

use super::*;
use crate::plan_types::{LastRunDto, PlanDetailDto, PlanSummaryRow, PlanTasksDto};

/// The query of `GET /api/plans`.
#[derive(Deserialize, Default)]
pub(super) struct ListPlansQuery {
    /// Also list each plan being written (gap-6774b5).
    #[serde(default)]
    writing: bool,
}

/// `GET /api/plans` — list plans by delegating to the runtime's plan discovery.
///
/// The previous implementation walked `.roko/plans/` and filtered by file
/// extension, which silently skipped every plan stored as a directory (the
/// normal layout). Delegating to `state.runtime.list_plans()` fixes that and
/// also surfaces richer status metadata the portal needs to colour plans.
///
/// With `?writing=true` the list also has a row for each plan being written
/// (gap-6774b5): `status: "writing"`, no tasks, and `writing`, what the write
/// is doing and has spent. Without it the list is unchanged, so older hosts
/// see only plans on disk.
pub(super) async fn list_plans(
    State(state): State<Arc<AppState>>,
    axum::extract::Query(query): axum::extract::Query<ListPlansQuery>,
) -> Result<Json<Vec<PlanSummaryRow>>, ApiError> {
    let plans = state
        .runtime
        .list_plans(&state.workdir)
        .await
        .map_err(|e| {
            ApiError::internal(format!("list plans in {}: {e}", state.workdir.display()))
        })?;

    let mut rows: Vec<PlanSummaryRow> = plans.into_iter().map(PlanSummaryRow::from).collect();
    if query.writing {
        let writing = writing_rows(&state, &rows).await;
        rows.extend(writing);
    }

    Ok(Json(rows))
}

/// A row for each plan being written whose plan isn't in `listed` yet, oldest
/// first (gap-6774b5): the plan summary's fields, with `status: "writing"`
/// and no tasks, and `writing`, what the write is doing and has spent.
async fn writing_rows(state: &AppState, listed: &[PlanSummaryRow]) -> Vec<PlanSummaryRow> {
    let table = state.runs.read().await;
    let mut writes: Vec<_> = table
        .operations()
        .filter(|operation| operation.is_live())
        .filter_map(|operation| Some((operation, operation.write.as_ref()?)))
        .filter(|(_, write)| !listed.iter().any(|row| row.summary.id == write.plan_id))
        .collect();
    writes.sort_by_key(|(operation, _)| operation.started);
    writes
        .into_iter()
        .map(|(operation, write)| {
            let progress = crate::operations::latest_progress(operation).unwrap_or(Value::Null);
            PlanSummaryRow {
                summary: crate::plan_types::PlanSummaryDto {
                    id: write.plan_id.clone(),
                    title: write.title.clone(),
                    task_count: 0,
                    tasks_done: 0,
                    tasks_failed: 0,
                    completed: false,
                    status: "writing".to_string(),
                    superseded_by: None,
                    fixture: false,
                    old_format: false,
                    last_error: None,
                    group: None,
                    estimated_minutes: None,
                },
                completed_task_count: 0,
                writing: Some(json!({
                    "run_id": operation.id,
                    "stage": progress.get("stage"),
                    "elapsed_secs": operation.started.elapsed().as_secs(),
                    "calls": progress.get("calls"),
                    "cost_usd": progress.get("cost_usd"),
                    "max_usd": write.max_usd,
                })),
            }
        })
        .collect()
}

/// `GET /api/plans/:id` — load a specific plan summary, with the plan's last
/// run whatever became of it (`last_run`, or null) and the run a resume would
/// continue (`resumable_run`, or null).
///
/// Delegates to `state.runtime.load_plan_summary()` so that directory-layout
/// plans (the normal layout) are discovered correctly. The previous
/// implementation called `find_plan`, which only probed flat `.json`/`.toml`
/// files and returned 404 for every directory plan.
pub(super) async fn get_plan(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<PlanDetailDto>, ApiError> {
    validate_path_segment(&id, "plan id")?;

    let dto = state
        .runtime
        .load_plan_summary(&state.workdir, &id)
        .await
        .map_err(|e| ApiError::internal(format!("load plan '{id}': {e}")))?
        .ok_or_else(|| ApiError::not_found(format!("plan '{id}' not found")))?;

    // The plan's last run, from its checkpoint, whatever became of it: the
    // portal finds where a run's work went from its id, which the event
    // stream does not carry (gap-6d2dd2). Within it, the run a resume would
    // continue, which a chat host's `plan_run` that says neither `resume` nor
    // `fresh` is refused over (bug-cbdb6b), so the host can ask its person
    // before any paid work is approved (gap-b78706). Reading them changes
    // nothing; a checkpoint it cannot read leaves both null.
    let last_run = state
        .runtime
        .checkpoint_run(&state.workdir, &plan_dir_of(&state.workdir, &dto))
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(plan_id = %id, %error, "could not read the plan's checkpoint");
            None
        });
    let resumable_run = last_run.clone().filter(|run| run.resumable);
    // What only the run's request and its handle know, from the plan's live
    // run, else its newest ended one serve still holds: what it may spend
    // (gap-acfe4b) and when it started (gap-c1726f). A resume continues the
    // run the checkpoint records, and its cap counts the whole run, so they
    // belong to `last_run` too.
    let facts = match last_run {
        Some(_) => run_facts(&state, &id).await,
        None => None,
    };
    // What the run's earlier parts ran, from its manifest (gap-2cd0ec).
    let carried_ms = match &last_run {
        Some(run) => {
            let workdir = state.workdir.clone();
            let run_id = run.run_id.clone();
            let part = facts.as_ref().map(|facts| facts.run_id.clone());
            crate::routes::blocking::blocking_io(move || {
                Ok(earlier_parts_ms(&workdir, &run_id, part.as_deref()))
            })
            .await
            .unwrap_or_default()
        }
        None => None,
    };
    let last_run = last_run.map(|run| LastRunDto {
        run,
        max_usd: facts.as_ref().and_then(|facts| facts.max_usd),
        started_at: facts.as_ref().map(|facts| {
            facts
                .started_at
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        }),
        carried_ms,
    });
    let plan_cap_usd = f64::from(state.load_roko_config().budget.max_plan_usd);
    Ok(Json(PlanDetailDto {
        row: PlanSummaryRow::from(dto),
        resumable_run,
        last_run,
        plan_cap_usd: (plan_cap_usd > 0.0).then_some(plan_cap_usd),
    }))
}

/// What serve's handle of a plan's run knows of it.
struct RunFacts {
    /// The id serve gave the run, under which its events are indexed.
    run_id: String,
    /// The cap its request set (gap-acfe4b).
    max_usd: Option<f64>,
    /// When serve accepted it (gap-c1726f).
    started_at: chrono::DateTime<chrono::Utc>,
}

/// What serve's handle of plan `id`'s live run knows, else its newest ended
/// run's (gap-acfe4b, gap-c1726f); `None` when serve holds no run of the
/// plan.
async fn run_facts(state: &AppState, id: &str) -> Option<RunFacts> {
    let table = state.runs.read().await;
    let key = table
        .live_plan_for(id)
        .or_else(|| table.ended_plan_for(id))?;
    let handle = table.plan(&key)?;
    Some(RunFacts {
        run_id: handle.id.clone(),
        max_usd: handle.max_usd,
        started_at: handle.started_at,
    })
}

/// The run time of run `run_id`'s parts before serve's run `part` (the id
/// serve gave it), as the run's manifest in `workdir` records them
/// (gap-2cd0ec), so `last_run.started_at`, which is `part`'s, and this add
/// up to the run's TIME. With no `part`, the parts before the run's latest.
/// `None` when that is nothing, when the manifest cannot be read, when
/// `part` is not one of the run's recorded parts (a run of the plan that has
/// not reached the plan yet, or another run), and when a part recorded no
/// run time.
fn earlier_parts_ms(workdir: &std::path::Path, run_id: &str, part: Option<&str>) -> Option<u64> {
    let run_dir = roko_fs::RokoLayout::for_project(workdir).run_dir(run_id);
    let manifest = roko_learn::telemetry::RunProvenanceManifest::load(&run_dir).ok()??;
    let inv = match part {
        Some(index_run_id) => manifest.invocation_indexed_as(index_run_id)?.inv,
        None => manifest.latest_invocation()?.inv,
    };
    manifest.run_time_before_ms(inv).filter(|ms| *ms > 0)
}

/// `GET /api/plans/:id/tasks` — return the task list for a specific plan.
///
/// Delegates to `state.runtime.load_plan_tasks()` so that directory-layout
/// plans (the normal layout) are discovered correctly. The previous
/// implementation called `find_plan`, which only probed flat `.json`/`.toml`
/// files and returned 404 for every directory plan.
///
/// The answer is the runtime's [`PlanTasksDto`]: the plan's tasks with their
/// verify steps, and what else roko checks, so a surface counts every check
/// from the start (gap-c1726f, bug-35c1f3): the plan's own checks and the
/// workspace rungs each task runs, which this fills from the workspace's
/// config (PORT-08).
pub(super) async fn plan_tasks(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<PlanTasksDto>, ApiError> {
    validate_path_segment(&id, "plan id")?;

    let mut dto = state
        .runtime
        .load_plan_tasks(&state.workdir, &id)
        .await
        .map_err(|e| ApiError::internal(format!("load tasks for plan '{id}': {e}")))?
        .ok_or_else(|| ApiError::not_found(format!("plan '{id}' not found")))?;
    dto.workspace_rung_names = if dto.workspace_rungs {
        state
            .load_roko_config()
            .gates
            .required_rungs()
            .map(|rung| rung.name.clone())
            .collect()
    } else {
        Vec::new()
    };
    Ok(Json(dto))
}

// ── Verify results query ──────────────────────────────────────────────

/// `GET /api/plans/:id/gates` — query gate results for a specific plan.
///
/// Returns gate verdicts from the materialized dashboard snapshot, filtered
/// to the requested plan.
pub(super) async fn plan_gates(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    validate_path_segment(&id, "plan id")?;

    // Verify the plan exists via the runtime (finds directory-layout plans).
    let _plan = resolve_plan(&state, &id).await?;

    // Pull gate results from the materialized snapshot.
    let snapshot = state.state_hub.current_snapshot();
    let gates: Vec<Value> = snapshot
        .gates
        .iter()
        .filter(|g| g.plan_id == id)
        .map(|g| {
            json!({
                "plan_id": g.plan_id,
                "task_id": g.task_id,
                "gate": g.gate,
                "passed": g.passed,
                "ts_millis": g.ts_millis,
            })
        })
        .collect();

    Ok(Json(json!({
        "plan_id": id,
        "gate_count": gates.len(),
        "passed": gates.iter().filter(|g| g["passed"] == true).count(),
        "failed": gates.iter().filter(|g| g["passed"] == false).count(),
        "gates": gates,
    })))
}

/// `GET /api/plans/{id}/costs` -- cost breakdown from efficiency events.
///
/// Reads `.roko/learn/efficiency.jsonl`, filters by plan_id, and returns
/// per-task cost breakdown, remaining-cost projection, and budget status.
pub(super) async fn plan_costs(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    validate_path_segment(&id, "plan id")?;

    // Verify the plan exists via the runtime (finds directory-layout plans).
    let plan = resolve_plan(&state, &id).await?;

    // Read efficiency events from the learning log.
    let efficiency_path = roko_fs::RokoLayout::for_project(&state.workdir).efficiency_path();
    let content = tokio::fs::read_to_string(&efficiency_path)
        .await
        .unwrap_or_default();

    #[derive(serde::Deserialize)]
    struct EffRow {
        #[serde(default)]
        plan_id: String,
        #[serde(default)]
        task_id: String,
        #[serde(default)]
        model: String,
        #[serde(default)]
        cost_usd: f64,
        #[serde(default)]
        input_tokens: u64,
        #[serde(default)]
        output_tokens: u64,
    }

    let mut task_costs: std::collections::HashMap<String, (f64, u64, u64, String)> =
        std::collections::HashMap::new();
    let mut total_cost = 0.0_f64;
    let mut total_input = 0_u64;
    let mut total_output = 0_u64;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let row: EffRow = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(_) => continue,
        };
        if row.plan_id != id {
            continue;
        }
        total_cost += row.cost_usd;
        total_input += row.input_tokens;
        total_output += row.output_tokens;
        let entry = task_costs
            .entry(row.task_id.clone())
            .or_insert((0.0, 0, 0, String::new()));
        entry.0 += row.cost_usd;
        entry.1 += row.input_tokens;
        entry.2 += row.output_tokens;
        if entry.3.is_empty() {
            entry.3 = row.model;
        }
    }

    let mut projector = CostProjector::new();
    for (task_id, (cost, _, _, model)) in &task_costs {
        // Spend recorded under an id that is not one of the plan's tasks (plan
        // generation's `generate`, revision's `revise`) is plan spend, not a
        // completed task.
        let Some(task) = plan.tasks.iter().find(|task| task.id == *task_id) else {
            continue;
        };
        projector.record_completed(&CompletedTask {
            tier: task.tier.clone(),
            model: model.clone(),
            cost_usd: *cost,
        });
    }
    let remaining = plan
        .tasks
        .iter()
        .filter(|task| !task.completed && !task_costs.contains_key(&task.id))
        .map(|task| RemainingTask {
            tier: task.tier.clone(),
            model_hint: task.model_hint.clone().unwrap_or_default(),
        })
        .collect::<Vec<_>>();
    let config = state.load_roko_config();
    let default_model = resolve_model(&config, &config.agent.default_model).slug;
    let projection = projector.project_remaining_cost(&remaining, &default_model);
    // Everything the plan has spent, generation and revision included, plus
    // the expected cost of its remaining tasks.
    let projected_total_usd = total_cost + projection.expected_usd;
    let budget_limit_usd = f64::from(config.budget.max_plan_usd);
    let budget_enabled = budget_limit_usd > 0.0;
    let budget_remaining_usd = budget_enabled.then(|| (budget_limit_usd - total_cost).max(0.0));
    let budget_utilization = budget_enabled.then(|| total_cost / budget_limit_usd);
    let budget_status = if !budget_enabled {
        "unlimited"
    } else if total_cost >= budget_limit_usd {
        "exceeded"
    } else if projected_total_usd > budget_limit_usd {
        "projected_exceeded"
    } else if total_cost / budget_limit_usd >= 0.8 {
        "warning"
    } else {
        "ok"
    };

    let mut tasks: Vec<Value> = plan
        .tasks
        .iter()
        .map(|task| {
            let (cost, input, output, model) =
                task_costs.get(&task.id).cloned().unwrap_or_default();
            let task_budget = config
                .budget
                .task_limit_usd(&task.tier, task.model_hint.as_deref());
            json!({
                "id": task.id,
                "task_id": task.id,
                "tier": task.tier,
                "spent": cost,
                "budget": (task_budget > 0.0).then_some(task_budget),
                "cost_usd": cost,
                "input_tokens": input,
                "output_tokens": output,
                "model": model,
                "budget_exhausted": task_budget > 0.0 && cost >= task_budget,
            })
        })
        .collect();
    tasks.sort_by(|a, b| a["task_id"].as_str().cmp(&b["task_id"].as_str()));

    let mut provider_health = state
        .provider_health_registry
        .snapshot()
        .into_values()
        .map(|health| {
            json!({
                "id": health.provider_id,
                "state": health.state,
                "cooldown_until_ms": health.cooldown_until,
            })
        })
        .collect::<Vec<_>>();
    provider_health.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));

    Ok(Json(json!({
        "plan_id": id,
        "plan_spent": total_cost,
        "plan_budget": budget_enabled.then_some(budget_limit_usd),
        "provider_health": provider_health,
        "total_cost_usd": total_cost,
        "total_input_tokens": total_input,
        "total_output_tokens": total_output,
        "task_count": tasks.len(),
        "tasks": tasks,
        "projection": {
            "optimistic_remaining_usd": projection.optimistic_usd,
            "expected_remaining_usd": projection.expected_usd,
            "pessimistic_remaining_usd": projection.pessimistic_usd,
            "projected_total_usd": projected_total_usd,
            "tasks_completed": projection.tasks_completed,
            "tasks_remaining": projection.tasks_remaining,
            "confidence": projection.confidence,
        },
        "budget": {
            "enabled": budget_enabled,
            "limit_usd": budget_enabled.then_some(budget_limit_usd),
            "remaining_usd": budget_remaining_usd,
            "utilization": budget_utilization,
            "status": budget_status,
            "projected_exceeded": budget_enabled && projected_total_usd > budget_limit_usd,
        },
    })))
}

// ── Cost estimation ─────────────────────────────────────────────────

/// `POST /api/plans/:id/estimate`: the cost and time of the plan's remaining
/// tasks (gap-6605f7). Each task is priced on the rung dispatch would start it
/// on, from what similar tasks' recent attempts used, with its likely and
/// worst case; the runtime works it out (`roko_learn::task_estimate`).
pub(super) async fn plan_estimate(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    validate_path_segment(&id, "plan id")?;
    let estimate = state
        .runtime
        .estimate_plan(&state.workdir, &id)
        .await
        .map_err(|e| ApiError::internal(format!("estimate plan '{id}': {e}")))?
        .ok_or_else(|| ApiError::not_found(format!("plan '{id}' not found")))?;
    let body = serde_json::to_value(estimate)
        .map_err(|e| ApiError::internal(format!("estimate plan '{id}': {e}")))?;
    Ok(Json(body))
}
