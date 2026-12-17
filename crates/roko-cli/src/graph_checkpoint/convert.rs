//! A plan's conversion into the Graph the checkpoint records.

use super::*;

/// `plan`'s tasks as the Graph converters take them, each with the retry
/// budget `max_retries` gives it. `run_one_plan` and the resume preview both
/// build their graphs from this list, so the preview fingerprints the graph a
/// run executes (gap-be7368).
pub(crate) fn plan_task_infos(
    plan: &Plan,
    mut max_retries: impl FnMut(&TaskDef) -> u32,
) -> Vec<(String, PlanTaskInfo)> {
    plan.tasks
        .tasks
        .iter()
        .map(|task| {
            let info = PlanTaskInfo {
                title: task.title.clone(),
                description: task.description.clone(),
                role: task.role.clone(),
                tier: task.tier.clone(),
                model_hint: task.model_hint.clone(),
                files: task.files.clone(),
                depends_on: task.depends_on.clone(),
                depends_on_plan: task.depends_on_plan.clone(),
                timeout_secs: task.timeout_secs,
                max_retries: max_retries(task),
                domain: task.domain.as_ref().map(|domain| format!("{domain:?}")),
                sequence: task.sequence,
                full_config_json: serde_json::to_value(task).unwrap_or_default(),
            };
            (task.id.clone(), info)
        })
        .collect()
}

/// The concurrency `plan` converts at: its own `max_parallel`, and 1 when it
/// omits it, as before that meant "as wide as the DAG allows" (gap-272448).
/// The checkpoint identity hashes the converted concurrency, so a run applies
/// `--max-tasks` and the DAG width only after taking it (gap-7147bb).
pub(crate) fn converted_max_parallel(plan: &Plan) -> u32 {
    plan.tasks.meta.max_parallel.unwrap_or(1)
}

/// Convert `plan`'s `tasks` ([`plan_task_infos`]) with the default topology,
/// at [`converted_max_parallel`]: the graph `run_one_plan` runs, and the one
/// the resume preview fingerprints.
pub(crate) fn convert_plan(plan: &Plan, tasks: &[(String, PlanTaskInfo)]) -> Result<Graph> {
    plan_to_graph(
        &plan.id,
        &plan.dir.display().to_string(),
        tasks,
        converted_max_parallel(plan),
    )
    .with_context(|| format!("convert plan '{}' to a Graph", plan.id))
}
