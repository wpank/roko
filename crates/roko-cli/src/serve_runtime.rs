//! [`CliRuntime`] implementation backed by the real CLI internals.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context;
use async_trait::async_trait;
use roko_core::DashboardEvent;
use roko_core::config::schema::RokoConfig;
use roko_fs::RokoLayout;
use roko_runtime::cancel::CancelToken;
use roko_serve::plan_types::{
    CreatePlanOutcome, KeyChangeDto, PlanDiagnosticDto, PlanDiffDto, PlanSourceDto, PlanSummaryDto,
    PlanTaskDto, PlanTaskVerifyDto, PlanTasksDto, PlanValidationDto, RevisionDto, TaskChangeDto,
};
use roko_serve::runtime::{
    CheckpointRun, CliRuntime, DashboardInfo, PlanExecutionResult, PlanGenerationOptions,
    PlanGenerationResult, PlanRunOptions, ProgressReporter, RepoInfo, RestoredCheckpoint,
    RunResult, RunResultUsage, RuntimeGateResult, SessionStatusInfo, TriggerExecutionScope,
};

use crate::config::{Config, RepoRegistry};
use crate::graph_execution::plan_runner::PlanRunInterruptHandle;
use crate::plan_generate;
use crate::runner::tui_bridge::TuiBridge;
use crate::state_hub::SharedStateHub;
use crate::status::collect_session_status;
use crate::tui::DashboardScaffold;
use crate::workspace_paths;

/// Concrete runtime that delegates to the real CLI functions.
pub struct RokoCliRuntime {
    config: Config,
    repo_registry: RepoRegistry,
    state_hub: SharedStateHub,
    /// Shared metric registry from AppState so serve-launched runs increment
    /// counters visible on the live `/metrics` endpoint.
    metrics: Option<Arc<roko_core::obs::metrics::MetricRegistry>>,
    /// Per-workspace extension chains shared by serve status routes and plan runs.
    extension_chains: Arc<
        std::sync::RwLock<
            BTreeMap<PathBuf, Arc<tokio::sync::Mutex<roko_core::extension::ExtensionChain>>>,
        >,
    >,
}

impl RokoCliRuntime {
    #[must_use]
    pub fn new(config: Config, repo_registry: RepoRegistry) -> Self {
        Self::new_with_state_hub(config, repo_registry, SharedStateHub::new_in_process())
    }

    #[must_use]
    pub fn new_with_state_hub(
        config: Config,
        repo_registry: RepoRegistry,
        state_hub: SharedStateHub,
    ) -> Self {
        Self::new_with_state_hub_and_metrics(config, repo_registry, state_hub, Default::default())
    }

    /// Like [`Self::new_with_state_hub`] but also threads a shared
    /// [`MetricRegistry`] so serve-launched runner plans increment counters
    /// visible on the live `/metrics` endpoint.
    #[must_use]
    pub fn new_with_state_hub_and_metrics(
        config: Config,
        repo_registry: RepoRegistry,
        state_hub: SharedStateHub,
        metrics: Option<Arc<roko_core::obs::metrics::MetricRegistry>>,
    ) -> Self {
        Self {
            config,
            repo_registry,
            state_hub,
            metrics,
            extension_chains: Arc::new(std::sync::RwLock::new(BTreeMap::new())),
        }
    }

    pub fn into_arc(self) -> Arc<dyn CliRuntime> {
        Arc::new(self)
    }

    /// Resolve, load, and initialize the extension chain before an HTTP
    /// server binds for this workspace.
    pub async fn prepare_workspace_extensions(&self, workdir: &Path) -> anyhow::Result<()> {
        let chain = self.extension_chain_for_workdir(workdir)?;
        crate::runner::extension_loader::initialize_extensions(Some(&chain)).await
    }
}

#[async_trait]
impl CliRuntime for RokoCliRuntime {
    /// Send `command` to the plan run in `workdir` through its control
    /// socket, for the whole run, as `roko plan pause` and `roko plan resume`
    /// without `--plan-id` do (find-9e63e0).
    async fn send_run_control(
        &self,
        workdir: &Path,
        command: roko_serve::runtime::RunControl,
    ) -> anyhow::Result<Option<roko_serve::runtime::RunControlReply>> {
        let request = crate::inject::InjectWireRequest {
            request_id: uuid::Uuid::new_v4().to_string(),
            session: String::new(),
            kind: command.label().to_string(),
            payload: String::new(),
        };
        Ok(crate::inject::deliver(workdir, &request)
            .await
            .map(|reply| roko_serve::runtime::RunControlReply {
                accepted: reply.outcome == crate::inject::InjectOutcome::Accepted,
                message: reply.message,
            }))
    }

    /// Dispatch a single prompt via the v2 `ModelCallService` path.
    ///
    /// This is the converged entry point for HTTP/serve one-shot dispatch.
    /// Uses `dispatch_bench_prompt()` which routes through the same
    /// `ModelCallService` infrastructure as the WorkflowEngine v2 runner.
    async fn run_once(&self, workdir: &Path, prompt: &str) -> anyhow::Result<RunResult> {
        let result = dispatch_bench_prompt(workdir, &self.config, prompt, None).await?;
        Ok(RunResult {
            success: true,
            output_text: Some(result.text),
            usage: Some(RunResultUsage {
                input_tokens: result.input_tokens,
                output_tokens: result.output_tokens,
                model: Some(result.model),
            }),
            gate_results: Vec::new(),
        })
    }

    /// The holder of the workspace runner lock a prompt run takes (gap-9a8d66).
    fn runner_lock_holder(&self, workdir: &Path) -> Option<String> {
        crate::workspace_lock::runner_lock_holder(roko_fs::RokoLayout::for_project(&workdir).root())
    }

    /// Run `prompt` as a gated one-task plan, as `roko run` does, under the
    /// id serve returned for it (9113). The run publishes into the server's
    /// hub and takes the workspace runner lock, so it fails at once while a
    /// run outside the server holds the lock; serve queues it behind its own
    /// runs (gap-9a8d66).
    async fn run_prompt_plan(
        &self,
        workdir: &Path,
        prompt: &str,
        options: roko_serve::runtime::PromptPlanOptions,
    ) -> anyhow::Result<roko_serve::runtime::PromptPlanResult> {
        refuse_unscreened_chat_run(workdir, &self.repo_registry, &options.origin)?;
        let workdir = workdir.to_path_buf();
        let prompt = prompt.to_string();
        let state_hub = self.state_hub.clone();
        tokio::task::spawn_blocking(move || {
            let origin = options.origin.label();
            let result =
                run_prompt_plan_on_local_runtime(workdir.clone(), prompt, state_hub, options);
            // The run's manifest says where its request came from (9116).
            if let Ok(result) = &result {
                crate::graph_execution::run_manifest::record_origin(
                    &workdir,
                    &result.run_id,
                    &origin,
                );
            }
            result
        })
        .await
        .map_err(|err| anyhow::anyhow!("prompt run worker failed: {err}"))?
    }

    async fn generate_plan_from_prompt(
        &self,
        workdir: &Path,
        slug: &str,
        prompt: &str,
    ) -> anyhow::Result<PlanGenerationResult> {
        self.generate_plan(
            workdir,
            slug,
            prompt,
            false,
            PlanGenerationOptions::default(),
            None,
        )
        .await
    }

    async fn generate_plan_for_chat_host(
        &self,
        workdir: &Path,
        slug: &str,
        prompt: &str,
    ) -> anyhow::Result<PlanGenerationResult> {
        self.generate_plan(
            workdir,
            slug,
            prompt,
            true,
            PlanGenerationOptions::default(),
            None,
        )
        .await
    }

    async fn generate_plan_reporting(
        &self,
        workdir: &Path,
        slug: &str,
        prompt: &str,
        for_chat_host: bool,
        options: PlanGenerationOptions,
        progress: ProgressReporter,
    ) -> anyhow::Result<PlanGenerationResult> {
        // gap-11d870: each stage the generator reports, as the JSON object
        // the operation's status shows.
        let progress: plan_generate::PlanProgressSink =
            Arc::new(move |stage: &plan_generate::PlanProgress| {
                if let Ok(stage) = serde_json::to_value(stage) {
                    progress(stage);
                }
            });
        self.generate_plan(
            workdir,
            slug,
            prompt,
            for_chat_host,
            options,
            Some(progress),
        )
        .await
    }

    async fn run_plan(
        &self,
        workdir: &Path,
        plan_target: &Path,
    ) -> anyhow::Result<PlanExecutionResult> {
        self.run_plan_with_options(workdir, plan_target, PlanRunOptions::default())
            .await
    }

    async fn run_plan_with_options(
        &self,
        workdir: &Path,
        plan_target: &Path,
        options: PlanRunOptions,
    ) -> anyhow::Result<PlanExecutionResult> {
        refuse_unscreened_chat_run(workdir, &self.repo_registry, &options.origin)?;
        let workdir = workdir.to_path_buf();
        let plan_target = plan_target.to_path_buf();
        let config = self.config.clone();
        let repo_registry = self.repo_registry.clone();
        let state_hub = self.state_hub.clone();
        let metrics = self.metrics.clone();
        let extension_chain = self.extension_chain_for_workdir(&workdir)?;
        let live_agent_output = config_live_output_to_dispatcher(options.live_agent_output);
        tokio::task::spawn_blocking(move || {
            let origin = options.origin.label();
            let run_id = options.run_id.clone();
            // A plan a chat host submits holds outbound-effect calls for
            // approval whatever it says itself (decision 9107, gap-1a4563).
            let outbound_floor = crate::graph_execution::outbound_floor(&options.origin);
            let result = run_plan_on_local_runtime(
                workdir.clone(),
                plan_target,
                config,
                repo_registry,
                state_hub,
                metrics,
                extension_chain,
                options.fresh,
                options.force_resume,
                options.only_plans,
                options.max_parallel_plans,
                options.cancel,
                live_agent_output,
                options.run_id,
                options.max_usd,
                outbound_floor,
            );
            // The run's manifest says where its request came from (9116).
            if let Some(run_id) = &run_id {
                crate::graph_execution::run_manifest::record_origin(&workdir, run_id, &origin);
            }
            result
        })
        .await
        .map_err(|err| anyhow::anyhow!("plan execution worker failed: {err}"))?
    }

    async fn validate_plan_run(
        &self,
        workdir: &Path,
        plan_target: &Path,
        only_plans: Option<&[String]>,
    ) -> anyhow::Result<Option<PlanValidationDto>> {
        // The models the run itself would load, as `roko plan run` does.
        let config = load_effective_roko_config(workdir, &self.repo_registry)?;
        plan_run_validation(workdir, plan_target, only_plans, &config.effective_models())
    }

    async fn plan_run_order(
        &self,
        workdir: &Path,
        plan_target: &Path,
        only_plans: Option<Vec<String>>,
    ) -> anyhow::Result<Vec<String>> {
        let workdir = workdir.to_path_buf();
        let plan_target_abs = if plan_target.is_absolute() {
            plan_target.to_path_buf()
        } else {
            workdir.join(plan_target)
        };
        // plan_target might be a single-plan directory (has tasks.toml) or a
        // multi-plan set directory. Resolve the same way run_plan does.
        let plans_dir = if plan_target_abs.is_dir() && !plan_target_abs.join("tasks.toml").is_file()
        {
            plan_target_abs
        } else if plan_target_abs.is_dir() {
            // Single-plan directory: the plans dir is its parent.
            plan_target_abs
                .parent()
                .unwrap_or(&plan_target_abs)
                .to_path_buf()
        } else {
            plan_target_abs
        };
        crate::graph_execution::compute_plan_run_order(&workdir, &plans_dir, only_plans.as_deref())
    }

    async fn resume_skippable_tasks(
        &self,
        workdir: &Path,
        plan_dir: &Path,
    ) -> anyhow::Result<Option<Vec<String>>> {
        let plans = crate::runner::plan_loader::load_plans(plan_dir)?;
        let options = crate::graph_checkpoint::ResumeOptions {
            force_resume: true,
            ..crate::graph_checkpoint::ResumeOptions::default()
        };
        let mut skippable = Vec::new();
        for plan in &plans {
            let preview =
                crate::graph_checkpoint::preview_plan_resume(workdir, plan, plans.len(), &options)?;
            skippable.extend(preview.restored_tasks);
        }
        Ok(Some(skippable))
    }

    async fn checkpoint_run(
        &self,
        workdir: &Path,
        plan_dir: &Path,
    ) -> anyhow::Result<Option<CheckpointRun>> {
        let (workdir, plan_dir) = (workdir.to_path_buf(), plan_dir.to_path_buf());
        on_blocking_pool(move || {
            let plans = crate::runner::plan_loader::load_plans(&plan_dir)?;
            let [plan] = plans.as_slice() else {
                return Ok(None);
            };
            let options = crate::graph_checkpoint::ResumeOptions {
                force_resume: true,
                ..crate::graph_checkpoint::ResumeOptions::default()
            };
            let preview =
                crate::graph_checkpoint::preview_plan_resume(&workdir, plan, 1, &options)?;
            // A checkpoint still `running` is its run's while that run's
            // process lives; one whose process died stopped (bug-693bb3).
            let running =
                preview.status == Some(crate::graph_checkpoint::GraphCheckpointStatus::Running);
            let stopped = running
                && preview.run_id.as_deref().is_some_and(|run_id| {
                    crate::graph_checkpoint::running_checkpoint_has_stopped(&workdir, run_id)
                });
            Ok(checkpoint_run_of(&preview, stopped))
        })
        .await
    }

    async fn restore_checkpoint_run(
        &self,
        workdir: &Path,
        plan_dir: &Path,
        run_id: &str,
    ) -> anyhow::Result<RestoredCheckpoint> {
        let plans = crate::runner::plan_loader::load_plans(plan_dir)?;
        let [plan] = plans.as_slice() else {
            anyhow::bail!("a set-aside checkpoint is put back for one plan, not a plan set");
        };
        // No run may hold the workspace while its checkpoint files move.
        let _runner = crate::workspace_lock::acquire_runner_lock(
            roko_fs::RokoLayout::for_project(&workdir).root(),
        )?;
        let restored =
            crate::graph_checkpoint::restore_set_aside_checkpoint(workdir, plan, run_id)?;
        // This holds the runner lock, so no run of either checkpoint lives.
        let run = checkpoint_run_of(&restored.restored, true)
            .with_context(|| format!("run {run_id}'s checkpoint names no run"))?;
        Ok(RestoredCheckpoint {
            restored: run,
            set_aside: restored.set_aside.as_ref().and_then(set_aside_run),
        })
    }

    async fn run_trigger_graph(
        &self,
        workdir: &Path,
        graph: &Path,
        event: &roko_core::trigger::TriggerEvent,
    ) -> anyhow::Result<PlanExecutionResult> {
        // The graph's cells work in the served workspace, not the server
        // process's working directory (9129).
        let output =
            crate::graph_command::execute_graph(graph, workdir, &self.state_hub, Some(event), None)
                .await?;
        Ok(PlanExecutionResult {
            success: output.success,
            output_text: Some(output.summary()),
            gate_results: Vec::new(),
        })
    }

    async fn run_trigger_graph_scoped(
        &self,
        workdir: &Path,
        graph: &Path,
        event: &roko_core::trigger::TriggerEvent,
        scope: &TriggerExecutionScope,
    ) -> anyhow::Result<PlanExecutionResult> {
        let output = crate::graph_command::execute_graph(
            graph,
            workdir,
            &self.state_hub,
            Some(event),
            scope.capabilities.as_ref(),
        )
        .await?;
        Ok(PlanExecutionResult {
            success: output.success,
            output_text: Some(output.summary()),
            gate_results: Vec::new(),
        })
    }

    fn session_status(&self, workdir: PathBuf) -> SessionStatusInfo {
        let ss = collect_session_status(&workdir);
        SessionStatusInfo {
            session_id: ss.session_id,
            workdir: ss.workdir,
            daemon_running: ss.daemon_running,
            signal_count: ss.signal_count,
            episode_count: ss.episode_count,
            last_episode_passed: ss.last_episode_passed,
        }
    }

    fn dashboard_scaffold(&self, workdir: &Path) -> DashboardInfo {
        let scaffold = DashboardScaffold::new_in(workdir);
        DashboardInfo {
            rendered: scaffold.render_overview_text(),
        }
    }

    fn extension_chain(
        &self,
        workdir: &Path,
    ) -> Option<Arc<tokio::sync::Mutex<roko_core::extension::ExtensionChain>>> {
        self.extension_chain_for_workdir(workdir)
            .map_err(|error| {
                tracing::warn!(
                    workdir = %workdir.display(),
                    %error,
                    "failed to load workspace extensions"
                );
            })
            .ok()
    }

    fn resolve_repo_workdir(&self, repo_full_name: &str) -> Option<PathBuf> {
        self.repo_registry
            .find_by_full_name(repo_full_name)
            .map(|entry| entry.root.clone())
    }

    fn repo_roko_config(&self, repo_name: &str) -> Option<RokoConfig> {
        self.repo_registry
            .get(repo_name)
            .and_then(|entry| entry.roko_config.clone())
    }

    fn list_repos(&self) -> Vec<RepoInfo> {
        self.repo_registry
            .repos()
            .iter()
            .map(|entry| RepoInfo {
                name: entry.config.name.clone(),
                path: entry.root.clone(),
                branch: entry.config.branch.clone(),
            })
            .collect()
    }

    async fn list_plans(&self, workdir: &std::path::Path) -> anyhow::Result<Vec<PlanSummaryDto>> {
        let workdir = workdir.to_path_buf();
        on_blocking_pool(move || {
            // A workspace with no plans directory is empty, not broken: report
            // an empty list rather than a 500. Every other discovery failure is
            // a real error and must stay visible to the operator.
            let mut summaries = match crate::plan::summarize_discovered_plans(&workdir) {
                Ok(summaries) => summaries,
                Err(crate::orchestrator::DiscoveryError::DirMissing(_)) => Vec::new(),
                Err(error) => {
                    return Err(anyhow::Error::new(error)
                        .context(format!("failed to discover plans in {}", workdir.display())));
                }
            };
            summaries.sort_by(|a, b| a.id.cmp(&b.id));
            Ok(summaries.into_iter().map(plan_summary_to_dto).collect())
        })
        .await
    }

    async fn load_plan_summary(
        &self,
        workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<PlanSummaryDto>> {
        let (workdir, plan_id) = (workdir.to_path_buf(), plan_id.to_string());
        on_blocking_pool(move || {
            let Some(plan_info) = crate::plan::discover_plan_by_id(&workdir, &plan_id)
                .with_context(|| {
                    format!(
                        "failed to discover plan '{}' in {}",
                        plan_id,
                        workdir.display()
                    )
                })?
            else {
                return Ok(None);
            };
            let mut summary = crate::plan::summarize_plan_info(&plan_info);
            crate::plan::overlay_graph_checkpoint_status(
                &workdir,
                std::slice::from_mut(&mut summary),
            );
            let mut dto = plan_summary_to_dto(summary);

            // Enrich estimated_minutes from tasks.toml when available.
            if let Some(tasks_path) = crate::plan::tasks_path(&plan_info) {
                if tasks_path.is_file() {
                    if let Ok(tasks_file) = crate::task_parser::TasksFile::parse(&tasks_path) {
                        dto.estimated_minutes = plan_estimated_minutes(&tasks_file);
                    }
                }
            }

            Ok(Some(dto))
        })
        .await
    }

    async fn load_plan_tasks(
        &self,
        workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<PlanTasksDto>> {
        let (workdir, plan_id) = (workdir.to_path_buf(), plan_id.to_string());
        on_blocking_pool(move || {
            let Some(plan_info) = crate::plan::discover_plan_by_id(&workdir, &plan_id)
                .with_context(|| {
                    format!(
                        "failed to discover plan '{}' in {}",
                        plan_id,
                        workdir.display()
                    )
                })?
            else {
                return Ok(None);
            };

            let Some(tasks_path) = crate::plan::tasks_path(&plan_info) else {
                return Ok(None);
            };

            if !tasks_path.is_file() {
                return Ok(None);
            }

            let tasks_file = crate::task_parser::TasksFile::parse(&tasks_path)
                .with_context(|| format!("failed to parse tasks at {}", tasks_path.display()))?;

            let task_count = tasks_file.tasks.len();
            let tasks: Vec<PlanTaskDto> = tasks_file.tasks.iter().map(task_to_dto).collect();

            Ok(Some(PlanTasksDto {
                plan_id,
                task_count,
                tasks,
                // The listing's title, not `[meta].plan`, which is the plan id
                // (bug-e0624e).
                title: Some(crate::plan::plan_title(&plan_info)),
                max_parallel: crate::plan_policy::plan_max_parallel(&tasks_file),
                // What else roko checks, so a surface counts every check from
                // the start (gap-c1726f).
                plan_checks: tasks_file.meta.verify.iter().map(verify_to_dto).collect(),
                workspace_rungs: tasks_file.meta.runs_workspace_rungs(),
                // The tasks route names them from serve's config (PORT-08).
                workspace_rung_names: Vec::new(),
            }))
        })
        .await
    }

    /// The plan's remaining tasks priced where dispatch would run them, from
    /// the workspace's config, price snapshot and run records (gap-6605f7).
    async fn estimate_plan(
        &self,
        workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<roko_learn::task_estimate::PlanEstimate>> {
        let (workdir, plan_id) = (workdir.to_path_buf(), plan_id.to_string());
        let repo_registry = self.repo_registry.clone();
        on_blocking_pool(move || {
            let Some(plan_info) = crate::plan::discover_plan_by_id(&workdir, &plan_id)
                .with_context(|| {
                    format!(
                        "failed to discover plan '{}' in {}",
                        plan_id,
                        workdir.display()
                    )
                })?
            else {
                return Ok(None);
            };
            let Some(tasks_path) = crate::plan::tasks_path(&plan_info) else {
                return Ok(None);
            };
            if !tasks_path.is_file() {
                return Ok(None);
            }
            let tasks_toml = std::fs::read_to_string(&tasks_path)
                .with_context(|| format!("read {}", tasks_path.display()))?;
            let config = load_effective_roko_config(&workdir, &repo_registry)?;
            let plan_id = crate::plan::stable_plan_id(&plan_info);
            crate::plan_estimate::estimate_plan_tasks(&workdir, &config, plan_id, &tasks_toml)
                .map(Some)
        })
        .await
    }

    async fn plan_source(
        &self,
        workdir: &Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<PlanSourceDto>> {
        let (workdir, plan_id) = (workdir.to_path_buf(), plan_id.to_string());
        on_blocking_pool(move || {
            let Some(plan_info) = crate::plan::discover_plan_by_id(&workdir, &plan_id)
                .with_context(|| {
                    format!(
                        "failed to discover plan '{}' in {}",
                        plan_id,
                        workdir.display()
                    )
                })?
            else {
                return Ok(None);
            };

            let Some(tasks_path) = crate::plan::tasks_path(&plan_info) else {
                return Ok(None);
            };

            if !tasks_path.is_file() {
                return Ok(None);
            }

            let toml = std::fs::read_to_string(&tasks_path).with_context(|| {
                format!("failed to read tasks.toml at {}", tasks_path.display())
            })?;

            let rel_path = tasks_path
                .strip_prefix(&workdir)
                .unwrap_or(&tasks_path)
                .to_string_lossy()
                .into_owned();

            Ok(Some(PlanSourceDto {
                id: plan_id,
                path: rel_path,
                toml,
            }))
        })
        .await
    }

    async fn validate_plan_source(
        &self,
        workdir: &Path,
        plan_id: &str,
        toml: Option<String>,
    ) -> anyhow::Result<Option<PlanValidationDto>> {
        let (workdir, plan_id) = (workdir.to_path_buf(), plan_id.to_string());
        let models = self.config.models.clone();
        on_blocking_pool(move || {
            let Some(plan_info) = crate::plan::discover_plan_by_id(&workdir, &plan_id)
                .with_context(|| {
                    format!(
                        "failed to discover plan '{}' in {}",
                        plan_id,
                        workdir.display()
                    )
                })?
            else {
                return Ok(None);
            };

            // Where the plan's tasks.toml is, or would be for a plan that is
            // only a legacy `.md` file.
            let tasks_path = crate::plan::tasks_path(&plan_info)
                .unwrap_or_else(|| plan_info.path.with_extension("").join("tasks.toml"));
            let plan_dir = tasks_path.parent().unwrap_or(&workdir);
            let source_text = match toml {
                Some(text) => text,
                None => {
                    if !tasks_path.is_file() {
                        return Ok(None);
                    }
                    std::fs::read_to_string(&tasks_path).with_context(|| {
                        format!("failed to read tasks.toml at {}", tasks_path.display())
                    })?
                }
            };

            let report = crate::plan_authoring::validate_plan_source(
                &workdir,
                plan_dir,
                &source_text,
                &models,
            );
            Ok(Some(plan_source_report_to_dto(report)))
        })
        .await
    }

    async fn save_plan_source(
        &self,
        workdir: &Path,
        plan_id: &str,
        toml: String,
    ) -> anyhow::Result<Option<PlanValidationDto>> {
        let (workdir, plan_id) = (workdir.to_path_buf(), plan_id.to_string());
        let models = self.config.models.clone();
        on_blocking_pool(move || {
            let Some(plan_info) = crate::plan::discover_plan_by_id(&workdir, &plan_id)
                .with_context(|| {
                    format!(
                        "failed to discover plan '{}' in {}",
                        plan_id,
                        workdir.display()
                    )
                })?
            else {
                return Ok(None);
            };

            let Some(tasks_path) = crate::plan::tasks_path(&plan_info) else {
                return Ok(None);
            };

            let report =
                crate::plan_authoring::save_plan_source(&workdir, &tasks_path, &toml, &models)?;
            Ok(Some(plan_source_report_to_dto(report)))
        })
        .await
    }

    async fn create_plan(
        &self,
        workdir: &Path,
        slug: &str,
        title: &str,
    ) -> anyhow::Result<CreatePlanOutcome> {
        let (workdir, slug, title) = (workdir.to_path_buf(), slug.to_string(), title.to_string());
        let models = self.config.models.clone();
        on_blocking_pool(move || {
            let plans_root = crate::plan::plans_dir(&workdir);
            let plan_dir = plans_root.join(&slug);
            let tasks_toml_path = plan_dir.join("tasks.toml");

            // If a plan with this slug already exists, report it rather than
            // overwrite.
            if tasks_toml_path.is_file() {
                return Ok(CreatePlanOutcome::AlreadyExists { slug });
            }

            let source = crate::plan_authoring::starter_plan_source(&slug, &title);
            let report =
                crate::plan_authoring::validate_plan_source(&workdir, &plan_dir, &source, &models);
            if !report.valid {
                return Ok(CreatePlanOutcome::Rejected {
                    validation: plan_source_report_to_dto(report),
                });
            }

            // Create plan directory and write files.
            std::fs::create_dir_all(&plan_dir)
                .with_context(|| format!("create plan directory {}", plan_dir.display()))?;
            std::fs::write(&tasks_toml_path, &source)
                .with_context(|| format!("write tasks.toml at {}", tasks_toml_path.display()))?;
            let plan_md_path = plan_dir.join("plan.md");
            std::fs::write(&plan_md_path, format!("# {title}\n"))
                .with_context(|| format!("write plan.md at {}", plan_md_path.display()))?;

            let rel_path = plan_dir
                .strip_prefix(&workdir)
                .unwrap_or(&plan_dir)
                .to_string_lossy()
                .into_owned();

            Ok(CreatePlanOutcome::Created {
                slug,
                path: rel_path,
            })
        })
        .await
    }

    async fn revise_plan(
        &self,
        workdir: &Path,
        plan_id: &str,
        feedback: &str,
    ) -> anyhow::Result<Option<RevisionDto>> {
        let (io_workdir, io_plan_id) = (workdir.to_path_buf(), plan_id.to_string());
        let tasks_path = on_blocking_pool(move || {
            let Some(plan_info) = crate::plan::discover_plan_by_id(&io_workdir, &io_plan_id)
                .with_context(|| {
                    format!(
                        "failed to discover plan '{}' in {}",
                        io_plan_id,
                        io_workdir.display()
                    )
                })?
            else {
                return Ok(None);
            };
            Ok(crate::plan::tasks_path(&plan_info).filter(|tasks_path| tasks_path.is_file()))
        })
        .await?;
        let Some(tasks_path) = tasks_path else {
            return Ok(None);
        };

        let outcome = crate::plan_authoring::revise_plan_source(
            workdir,
            plan_id,
            &tasks_path,
            feedback,
            &self.config.models,
            Some(self.spend_bridge()),
        )
        .await?;

        Ok(Some(revision_to_dto(outcome)))
    }

    async fn list_effects(
        &self,
        workdir: &Path,
        run_id: Option<&str>,
    ) -> anyhow::Result<serde_json::Value> {
        let (workdir, run_id) = (workdir.to_path_buf(), run_id.map(str::to_string));
        on_blocking_pool(move || {
            Ok(crate::effects_apply::effects_report(
                &workdir,
                run_id.as_deref(),
            ))
        })
        .await
    }

    async fn decide_effect(
        &self,
        workdir: &Path,
        effect_id: &str,
        decision: roko_serve::runtime::EffectDecisionInput,
    ) -> Result<serde_json::Value, roko_serve::runtime::EffectDecisionError> {
        use crate::effects_apply::{DecideError, EffectDecision, McpEffectApplier};
        use roko_serve::runtime::EffectDecisionError;

        let (io_workdir, repo_registry) = (workdir.to_path_buf(), self.repo_registry.clone());
        let config =
            on_blocking_pool(move || load_effective_roko_config(&io_workdir, &repo_registry))
                .await
                .map_err(|error| EffectDecisionError::Failed(format!("{error:#}")))?;
        let applier = McpEffectApplier::new(workdir.to_path_buf(), config.clone());
        let decision = EffectDecision {
            approve: decision.approve,
            note: decision.note,
            decided_by: decision.decided_by,
        };
        let record =
            crate::effects_apply::decide_effect(workdir, &config, effect_id, decision, &applier)
                .await
                .map_err(|error| match error {
                    DecideError::NotFound(id) => EffectDecisionError::NotFound(id),
                    DecideError::AlreadyDecided(id, outcome) => {
                        EffectDecisionError::AlreadyDecided(id, outcome.to_string())
                    }
                    DecideError::InFlight(id) => EffectDecisionError::InFlight(id),
                    DecideError::Io(error) => EffectDecisionError::Failed(error.to_string()),
                })?;
        serde_json::to_value(record).map_err(|error| EffectDecisionError::Failed(error.to_string()))
    }
}

impl RokoCliRuntime {
    /// Generate the plan `slug` from `prompt` with the plan generator. The
    /// planner model writes the plan; each call's spend reaches the server's
    /// hub as it returns, and the result says what they cost together
    /// (bug-a0432b). A chat host's plan runs with nobody to answer its open
    /// questions, so the planner decides them (bug-7a08a8), and only a model
    /// roko's own tool loop runs writes it (bug-a0432b). A plan that cannot
    /// run is an error that names why and what it cost, so the operation
    /// fails. Each stage goes to `progress` as it starts (gap-11d870). The
    /// planner calls may cost `options.max_usd` together (gap-33d458; `None`
    /// is `[authoring] max_generation_usd`), and every task reads the file
    /// `options.spec_path` the prompt is, when it is one (bug-60ad88).
    async fn generate_plan(
        &self,
        workdir: &Path,
        slug: &str,
        prompt: &str,
        for_chat_host: bool,
        options: PlanGenerationOptions,
        progress: Option<plan_generate::PlanProgressSink>,
    ) -> anyhow::Result<PlanGenerationResult> {
        let plans_root = workspace_paths::plans_dir(workdir);
        let before = snapshot_plan_artifacts(&plans_root);
        let request = plan_generate::PlanRequest {
            live: Some(self.spend_bridge()),
            unattended: for_chat_host,
            for_chat_host,
            progress,
            max_usd: options.max_usd,
            source_path: options.spec_path.as_deref(),
            ..plan_generate::PlanRequest::new(
                plan_generate::PlanSource::Text {
                    text: prompt,
                    kind: "prompt",
                },
                slug,
                workdir,
            )
        };
        let (generated_root, outcome) =
            plan_generate::generate_plan(request)
                .await
                .map_err(|error| {
                    match error.downcast_ref::<plan_generate::PlanFailsValidation>() {
                        Some(failure) => anyhow::anyhow!(
                            "{failure}\nWriting the plan cost ${:.4}.",
                            failure.cost_usd
                        ),
                        None => error,
                    }
                })?;
        let after = snapshot_plan_artifacts(&generated_root);

        let mut plan_targets = changed_plan_targets(&generated_root, &before, &after);
        if plan_targets.is_empty() {
            plan_targets.push(generated_root.clone());
        }

        Ok(PlanGenerationResult {
            plans_root: generated_root,
            artifacts: plan_artifact_paths(&plan_targets),
            plan_targets,
            cost_usd: outcome.cost_usd,
            source_checks: outcome
                .source_checks
                .as_ref()
                .and_then(|checks| serde_json::to_value(checks).ok()),
            repairs: outcome.repairs,
        })
    }

    /// Where plan generation and revision publish their agent calls' spend:
    /// the hub the server streams, so `stats.cost_usd_total` and the event
    /// stream count it as they count task spend.
    fn spend_bridge(&self) -> TuiBridge {
        TuiBridge::new(self.state_hub.sender())
    }

    fn extension_chain_for_workdir(
        &self,
        workdir: &Path,
    ) -> anyhow::Result<Arc<tokio::sync::Mutex<roko_core::extension::ExtensionChain>>> {
        let key = workdir
            .canonicalize()
            .unwrap_or_else(|_| workdir.to_path_buf());
        if let Some(chain) = self
            .extension_chains
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .cloned()
        {
            return Ok(chain);
        }

        let config = load_effective_roko_config(workdir, &self.repo_registry)?;
        let chain = load_serve_extension_chain(workdir, &config)?;
        let chain = Arc::new(tokio::sync::Mutex::new(chain));
        let mut chains = self
            .extension_chains
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(chains.entry(key).or_insert_with(|| chain).clone())
    }
}

/// Run `read` on tokio's blocking pool and await it. Serve awaits the
/// runtime's plan, checkpoint and effect reads and writes on its worker
/// threads, and these walk directories and read and write files: on a worker
/// they stalled every other request while the disk answered (ASYNC-08,
/// gap-6199dd).
async fn on_blocking_pool<T: Send + 'static>(
    read: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(read)
        .await
        .map_err(|error| anyhow::anyhow!("a blocking read failed: {error}"))?
}

fn load_serve_extension_chain(
    workdir: &Path,
    config: &RokoConfig,
) -> anyhow::Result<roko_core::extension::ExtensionChain> {
    let registry_base =
        crate::runner::extension_registry::registry_base_url(config.relay.url.as_deref());
    let registry_failures = crate::runner::extension_registry::fetch_missing_registry_extensions(
        workdir,
        &config.agent.extensions,
        registry_base.as_deref(),
    )
    .into_iter()
    .map(
        |(extension, message)| crate::runner::extension_loader::ExtensionStartupFailure {
            extension,
            stage: "registry_fetch",
            message,
        },
    )
    .collect();
    let mut chain = roko_core::extension::ExtensionChain::new();
    let report = crate::runner::extension_loader::load_extensions_for_startup(
        workdir,
        &config.agent.extensions,
        &[],
        &mut chain,
        registry_failures,
    );
    if !report.required_failures.is_empty() {
        let failures = report
            .required_failures
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        anyhow::bail!("workspace extension startup failed: {failures}");
    }
    Ok(chain)
}

/// Convert the config-side `LiveAgentOutput` (from `roko-core`) into the
/// dispatcher-side variant (from `roko-cli`).  `None` becomes `ToolSteps`.
fn config_live_output_to_dispatcher(
    setting: Option<roko_core::config::serve::LiveAgentOutput>,
) -> crate::graph_task_dispatch::LiveAgentOutput {
    setting.unwrap_or_default().into()
}

#[allow(clippy::too_many_arguments)]
/// The run checkpoint `preview` records, as `roko serve` reports it
/// (bug-cbdb6b): resumable when the run stopped part way with tasks passed,
/// and its checkpoint resumes. That includes a run whose tasks all passed but
/// whose delivery a crash cut (bug-4fadf8): a resume replays every task and
/// runs only the delivery, `delivery_pending`. A `running` checkpoint whose
/// run has stopped (`run_stopped`), because its process died, reads
/// `interrupted` (bug-693bb3); while its process lives it is that run's,
/// running. A
/// checkpoint a resume cannot continue says why, and still names the tasks
/// it recorded as passed, which a run that starts over runs again
/// (bug-b7f6a8).
fn checkpoint_run_of(
    preview: &crate::graph_checkpoint::ResumePreview,
    run_stopped: bool,
) -> Option<CheckpointRun> {
    use crate::graph_checkpoint::GraphCheckpointStatus;
    let run_id = preview.run_id.clone()?;
    let status = match preview.status? {
        GraphCheckpointStatus::Running if run_stopped => GraphCheckpointStatus::Interrupted,
        status => status,
    };
    let continues = preview.action == crate::graph_checkpoint::ResumeAction::Resume;
    let tasks_left = if continues {
        preview.tasks_to_run.clone()
    } else {
        Vec::new()
    };
    let passed_tasks = preview.recorded_tasks.clone();
    let stopped = status.stopped_part_way() && status != GraphCheckpointStatus::Running;
    let resumable = continues && stopped && !passed_tasks.is_empty();
    Some(CheckpointRun {
        run_id,
        status: status.as_str().to_string(),
        resumable,
        delivery_pending: resumable && tasks_left.is_empty(),
        passed_tasks,
        tasks_left,
        continues,
        reason: preview.cause.clone().filter(|_| !continues),
        spent_usd: preview
            .spent_micro_usd
            .map(crate::graph_task_dispatch::micro_usd_to_usd),
    })
}

/// The run a checkpoint `set_aside` records, as `roko serve` reports it. A
/// resume would have continued it when it named the tasks it passed or left,
/// and a run that passed every task would have delivered them (bug-4fadf8).
/// A run set aside still `running` had stopped: setting it aside took the
/// workspace from it (bug-693bb3).
fn set_aside_run(set_aside: &crate::graph_checkpoint::SetAsideCheckpoint) -> Option<CheckpointRun> {
    use crate::graph_checkpoint::GraphCheckpointStatus;
    let status = match set_aside.status? {
        GraphCheckpointStatus::Running => GraphCheckpointStatus::Interrupted,
        status => status,
    };
    let resumable = status.stopped_part_way() && !set_aside.passed_tasks.is_empty();
    Some(CheckpointRun {
        run_id: set_aside.run_id.clone()?,
        status: status.as_str().to_string(),
        resumable,
        delivery_pending: resumable && set_aside.tasks_left.is_empty(),
        passed_tasks: set_aside.passed_tasks.clone(),
        tasks_left: set_aside.tasks_left.clone(),
        continues: !set_aside.passed_tasks.is_empty() || !set_aside.tasks_left.is_empty(),
        reason: None,
        spent_usd: None,
    })
}

fn run_plan_on_local_runtime(
    workdir: PathBuf,
    plan_target: PathBuf,
    _config: Config,
    repo_registry: RepoRegistry,
    state_hub: SharedStateHub,
    metrics: Option<Arc<roko_core::obs::metrics::MetricRegistry>>,
    _extension_chain: Arc<tokio::sync::Mutex<roko_core::extension::ExtensionChain>>,
    fresh: bool,
    force_resume: bool,
    only_plans: Option<Vec<String>>,
    max_parallel_plans: Option<usize>,
    cancel: Option<CancelToken>,
    live_agent_output: crate::graph_task_dispatch::LiveAgentOutput,
    run_id: Option<String>,
    budget_override: Option<f64>,
    outbound_floor: Option<roko_core::tool::OutboundPolicy>,
) -> anyhow::Result<PlanExecutionResult> {
    // Acquire the runner lock before touching the workspace.  Server-side runs
    // and `roko plan run` both take this lock, so only one plan executor can be
    // active at a time.  If the lock is already held the error message names the
    // owning PID; return it immediately without retrying.
    let _runner_lock = crate::workspace_lock::acquire_runner_lock(
        roko_fs::RokoLayout::for_project(&workdir).root(),
    )?;
    // The run's agents are spawned on this thread: scope them so stopping the
    // run signals them and not the server's other agents (find-65ff6b).
    let _spawn_scope =
        roko_agent::process::enter_spawn_scope(roko_agent::process::new_spawn_scope());

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async move {
        let execution_root = prepare_plan_execution_root(&workdir, &plan_target)?;
        ensure_git_repo_for_runner(&workdir);

        // Load plans now to capture plan IDs for post-run gate evidence collection.
        // run_graph_plan also loads plans internally from the same execution_root.
        let plans = crate::runner::plan_loader::load_plans(&execution_root)?;
        let plan_ids = plans
            .iter()
            .map(|plan| plan.id.clone())
            .collect::<BTreeSet<_>>();

        let roko_config = load_effective_roko_config(&workdir, &repo_registry)?;
        let dangerously_skip_permissions = roko_config.runner.dangerously_skip_permissions;

        // The id the run records its events under: its gate results are read
        // back from its event index, which no rotation or compaction of the
        // workspace event log touches (bug-a40f30).
        let run_id = crate::graph_execution::event_log::graph_run_id(run_id.as_deref());

        // Create the interrupt handle shared between the cancel bridge and the
        // graph run. When the token fires, the run stops: as `Shutdown` when
        // serve is shutting down (the token's parent, the server's, was
        // cancelled; ASYNC-01), as `Cancel` when the run itself was cancelled,
        // never as a SIGINT (bug-1d09e8). The stop cancels the in-flight graph,
        // SIGTERMs/SIGKILLs agent processes and finalizes the checkpoint as
        // `interrupted`.
        let interrupt_handle = PlanRunInterruptHandle::default();
        if let Some(cancel) = cancel {
            interrupt_handle.stop_when_cancelled(cancel);
        }

        // The run takes the id the server returned to its client, so the
        // client can find the run's events, status and, for a fresh single
        // plan, its checkpoint by it (bug-4f833d).
        let exit_code = crate::graph_execution::plan_runner::run_graph_plan_in_run(
            crate::graph_execution::GraphPlanRunParams {
                // Suppress interactive output (and so any TUI): this runs
                // inside an HTTP handler.
                output: crate::graph_execution::RunOutput::quiet(),
                checkpoint: crate::graph_execution::CheckpointMode::from_flags(fresh, force_resume),
                // A chat host's spending cap is the run's ceiling (9116).
                budget: budget_override.map_or(
                    crate::graph_execution::BudgetMode::Config,
                    crate::graph_execution::BudgetMode::Ceiling,
                ),
                dangerously_skip_permissions,
                // The server's `[runner] worktree_per_task`, where the workdir
                // can isolate tasks (gap-4ec59f).
                worktrees: crate::graph_execution::WorktreeMode::configured(
                    roko_config.runner.worktree_per_task,
                    &workdir,
                ),
                // Publish into the server's hub so API/SSE clients see the run.
                state_hub: Some(state_hub),
                // Bridge from the CancelToken: interrupt_handle.request() fires when
                // the token is cancelled.
                interrupt: Some(interrupt_handle),
                // Per-run override for max parallel plans; None defers to config.
                max_parallel_plans,
                only_plans,
                live_agent_output,
                metrics,
                // A chat host's run stages outbound effects whatever its
                // plans say (decision 9107, gap-1a4563).
                outbound_floor,
                ..crate::graph_execution::GraphPlanRunParams::new(execution_root, workdir.clone())
            },
            Some(run_id.clone()),
        )
        .await?;

        let success = exit_code == crate::exit_codes::EXIT_SUCCESS;

        let gate_results = collect_runner_gate_results(&workdir, &run_id, &plan_ids)
            .unwrap_or_else(|err| {
                tracing::warn!(error = %err, "failed to collect runner gate evidence");
                Vec::new()
            });

        let task_count: usize = plans.iter().map(|p| p.tasks.tasks.len()).sum();
        let output_text = Some(format!(
            "graph engine plan execution {}: {} plan(s), {} task(s), {} gate results",
            if success { "succeeded" } else { "failed" },
            plans.len(),
            task_count,
            gate_results.len(),
        ));

        Ok(PlanExecutionResult {
            success,
            output_text,
            gate_results,
        })
    })
}

/// Run `prompt` as a gated one-task plan on this thread's own runtime, as
/// [`run_plan_on_local_runtime`] runs a plan: under the workspace runner lock,
/// with the run's agents scoped to it (9113).
fn run_prompt_plan_on_local_runtime(
    workdir: PathBuf,
    prompt: String,
    state_hub: SharedStateHub,
    options: roko_serve::runtime::PromptPlanOptions,
) -> anyhow::Result<roko_serve::runtime::PromptPlanResult> {
    // One plan executor at a time: serve queues its runs behind each other
    // (gap-9a8d66), so a prompt run finds the lock taken only while a run
    // outside the server holds it, and then fails at once. Its own index says
    // why, so its id resolves to that failure (bug-09e21e).
    let _runner_lock = match crate::workspace_lock::acquire_runner_lock(
        roko_fs::RokoLayout::for_project(&workdir).root(),
    ) {
        Ok(lock) => lock,
        Err(error) => {
            let error = error.context("a run is active in this workspace");
            if let Some(run_id) = &options.run_id {
                let why = format!("{error:#}");
                let reason = roko_serve::run_end::first_line(&why);
                record_refused_run(&workdir, run_id, &format!("run failed: {why}"), reason);
            }
            return Err(error);
        }
    };
    let _spawn_scope =
        roko_agent::process::enter_spawn_scope(roko_agent::process::new_spawn_scope());

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async move {
        // Always a token, so the run never takes over the server's signals.
        let cancel = options.cancel.unwrap_or_default();
        let overrides = crate::run::CliOverrides::default();
        let report = crate::run::run_prompt(crate::run::PromptRun {
            prompt: &prompt,
            workdir: &workdir,
            // A host's prompt runs at the tier `roko run` gives a simple one.
            tier: "focused",
            overrides: &overrides,
            max_retries: None,
            quiet: true,
            state_hub: Some(state_hub.clone()),
            run_id: options.run_id,
            cancel: Some(cancel.clone()),
            domain: options.domain,
            max_usd: options.max_usd,
            origin: options.origin,
            no_holdout: false,
            no_audit: false,
            live_agent_output: config_live_output_to_dispatcher(options.live_agent_output),
            title: options.title.clone(),
        })
        .await?;
        let snapshot = state_hub.current_snapshot();
        Ok(prompt_plan_result(
            &report,
            &snapshot,
            roko_serve::state::RunState::of_stop(&cancel),
        ))
    })
}

/// Write into run `run_id`'s own index the rows of a run that ended before it
/// started: the `error` that says why (`message`) and its `run_completed`,
/// outcome `refused` with `reason` (bug-09e21e, bug-9a5970; the rows serve
/// writes for a plan run refused at its start). They go to the index only,
/// never to the shared state hub, whose events the run holding the workspace
/// would record as its own.
fn record_refused_run(workdir: &Path, run_id: &str, message: &str, reason: &str) {
    let rows = roko_serve::run_end::refused_rows(run_id, message, reason, 0);
    let recorded = crate::runner::persist::PersistPaths::from_workdir(workdir).and_then(|paths| {
        for row in &rows {
            crate::runner::persist::append_run_index_event(&paths, run_id, row, true)?;
        }
        crate::runner::persist::flush_run_index(&paths, run_id)
    });
    if let Err(error) = recorded {
        tracing::warn!(%run_id, error = %format!("{error:#}"), "the refused run's index was not written");
    }
}

/// Refuse a chat host's run when the workspace has no data-model boundary
/// (`[agent.data_llm]`) and does not allow running without one (9117), or
/// when no model its tasks can be routed to runs in roko's own tool loop
/// (gap-cf427e), as serve's `/mcp` refuses it before queueing it.
fn refuse_unscreened_chat_run(
    workdir: &Path,
    repo_registry: &RepoRegistry,
    origin: &roko_serve::runtime::RunOrigin,
) -> anyhow::Result<()> {
    if !origin.is_chat() {
        return Ok(());
    }
    let config = load_effective_roko_config(workdir, repo_registry)?;
    let prices = roko_core::pricing_snapshot::PriceSnapshot::shared(&config.pricing, workdir);
    match config.chat_run_refusal(prices.as_deref()) {
        Some(refusal) => anyhow::bail!("{}", refusal.message),
        None => Ok(()),
    }
}

/// What a prompt run reports to serve: its id; its verdict, which
/// [`roko_serve::state::RunState::of_ended_run`] gives from how it was
/// `stopped`, if it was, and its task's outcome, as for plan runs; its output
/// and its cost.
pub(crate) fn prompt_plan_result(
    report: &roko_runtime::run_report::WorkflowRunReport,
    snapshot: &roko_core::DashboardSnapshot,
    stopped: Option<roko_serve::state::RunState>,
) -> roko_serve::runtime::PromptPlanResult {
    use roko_core::dashboard_snapshot::classify_task_outcome;
    use roko_serve::state::RunState;

    let tasks = snapshot
        .tasks
        .values()
        .filter(|task| task.plan_id == report.run_id)
        .filter_map(|task| task.outcome.as_deref())
        .map(classify_task_outcome);
    let verdict = RunState::of_ended_run(stopped, report.success, tasks);
    roko_serve::runtime::PromptPlanResult {
        run_id: report.run_id.clone(),
        verdict,
        success: verdict == RunState::Succeeded,
        output_text: Some(report.output.clone()).filter(|output| !output.is_empty()),
        cost_usd: report.cost,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PlanArtifactSnapshot {
    modified: Option<SystemTime>,
    len: u64,
}

fn snapshot_plan_artifacts(root: &Path) -> BTreeMap<PathBuf, PlanArtifactSnapshot> {
    let mut out = BTreeMap::new();
    collect_plan_artifact_snapshots(root, root, &mut out);
    out
}

fn collect_plan_artifact_snapshots(
    root: &Path,
    dir: &Path,
    out: &mut BTreeMap<PathBuf, PlanArtifactSnapshot>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            collect_plan_artifact_snapshots(root, &path, out);
            continue;
        }
        if !meta.is_file() || !is_plan_artifact_file(&path) {
            continue;
        }
        let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        out.insert(
            rel,
            PlanArtifactSnapshot {
                modified: meta.modified().ok(),
                len: meta.len(),
            },
        );
    }
}

fn is_plan_artifact_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    name == "tasks.toml" || name == "plan.md" || path.extension().is_some_and(|ext| ext == "md")
}

fn changed_plan_targets(
    root: &Path,
    before: &BTreeMap<PathBuf, PlanArtifactSnapshot>,
    after: &BTreeMap<PathBuf, PlanArtifactSnapshot>,
) -> Vec<PathBuf> {
    let mut targets = BTreeSet::new();
    for (rel, snapshot) in after {
        let changed = before.get(rel).is_none_or(|old| old != snapshot);
        if !changed {
            continue;
        }
        if rel
            .file_name()
            .is_some_and(|name| name == "tasks.toml" || name == "plan.md")
        {
            if let Some(parent) = rel.parent() {
                targets.insert(root.join(parent));
            }
        } else {
            targets.insert(root.join(rel));
        }
    }
    targets.into_iter().collect()
}

fn plan_artifact_paths(targets: &[PathBuf]) -> Vec<PathBuf> {
    let mut artifacts = BTreeSet::new();
    for target in targets {
        if target.extension().is_some_and(|ext| ext == "md") {
            artifacts.insert(target.clone());
            continue;
        }
        artifacts.insert(target.join("plan.md"));
        artifacts.insert(target.join("tasks.toml"));
    }
    artifacts.into_iter().collect()
}

fn prepare_plan_execution_root(workdir: &Path, plan_target: &Path) -> anyhow::Result<PathBuf> {
    let absolute_target = if plan_target.is_absolute() {
        plan_target.to_path_buf()
    } else {
        workdir.join(plan_target)
    };

    // Any directory target runs in place — both a plan-set directory (no
    // tasks.toml at the top level) and a single-plan directory (contains
    // tasks.toml). Running in place keeps `plan_dir` identical across every
    // invocation, so the fingerprint that `plan_to_graph` embeds in each
    // node's config never changes between runs and checkpoints under
    // `.roko/state/graph/<plan_id>/` can always be resumed.
    if absolute_target.is_dir() {
        return Ok(absolute_target);
    }

    // The only case that still needs a copy: a bare tasks.toml file target.
    // Resolve to its parent directory and copy it to a uniquely-named run
    // root so the original is not mutated by the run.
    let copy_source = if absolute_target.is_file() {
        let parent = absolute_target.parent().ok_or_else(|| {
            anyhow::anyhow!(
                "plan target has no parent directory: {}",
                absolute_target.display()
            )
        })?;
        if !parent.join("tasks.toml").is_file() {
            anyhow::bail!(
                "a plan run needs a tasks.toml plan directory; the file target is not inside one: {}",
                absolute_target.display()
            );
        }
        parent.to_path_buf()
    } else {
        anyhow::bail!("plan target does not exist: {}", absolute_target.display());
    };

    let plan_base = copy_source
        .file_stem()
        .or_else(|| copy_source.file_name())
        .and_then(|name| name.to_str())
        .map(sanitize_plan_base)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "job-plan".to_string());
    let run_root = RokoLayout::for_project(workdir)
        .plan_runs_dir()
        .join(format!("{plan_base}-{}", unique_suffix()));
    std::fs::create_dir_all(&run_root)?;

    copy_dir_recursive(&copy_source, &run_root.join(&plan_base))?;

    Ok(run_root)
}

fn ensure_git_repo_for_runner(workdir: &Path) {
    if workdir.join(".git").exists() {
        return;
    }

    tracing::info!(workdir = %workdir.display(), "initializing git repo for runner tooling");
    for args in [
        &["init"][..],
        &["add", "-A"][..],
        &[
            "commit",
            "-m",
            "init (auto-created by roko)",
            "--allow-empty",
        ][..],
    ] {
        let mut git = std::process::Command::new("git");
        git.args(args)
            .current_dir(workdir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // The commit runs global git hooks: no provider key reaches them.
        roko_core::child_env::CredentialScrub::default().apply(&mut git);
        let _ = git.status();
    }
}

fn load_effective_roko_config(
    workdir: &Path,
    repo_registry: &RepoRegistry,
) -> anyhow::Result<RokoConfig> {
    use roko_core::config::loader::{LoadOptions, load_config_file, load_config_unified};

    // If workdir matches a configured repo entry, load that repo's roko.toml
    // directly via the unified loader (which applies global merge and env overrides).
    if let Some(repo_config) = repo_roko_config_for_workdir_path(workdir, repo_registry) {
        return load_config_file(&repo_config, &LoadOptions::default())
            .map_err(|e| anyhow::anyhow!("{e}"));
    }

    // Standard path: unified loader applies ancestor walk, ROKO_CONFIG env,
    // global merge, named env overrides, and hierarchical ROKO__* overrides.
    load_config_unified(workdir).map_err(|e| anyhow::anyhow!("{e}"))
}

/// Return the roko.toml path for the repo entry that owns `workdir`, if any.
///
/// Used by `load_effective_roko_config` to route per-repo config loading
/// through the unified loader rather than a bare file read.
fn repo_roko_config_for_workdir_path(
    workdir: &Path,
    repo_registry: &RepoRegistry,
) -> Option<PathBuf> {
    let canonical_workdir = workdir
        .canonicalize()
        .unwrap_or_else(|_| workdir.to_path_buf());
    repo_registry
        .repos()
        .iter()
        .find(|entry| canonical_workdir == entry.root || canonical_workdir.starts_with(&entry.root))
        .and_then(|entry| entry.roko_config_path.clone())
}

/// Dispatch a bench prompt via the `ModelCallService` path.
///
/// Uses the same ModelCallService that `WorkflowEngine` uses, preserving
/// routing, budget, and feedback behavior. The planned model is a preference,
/// as on Graph runs (gap-28ceb9): a provider that is disabled, has no
/// credentials, is held out by the persisted health registry, or refuses
/// with a usage exhaustion hands the prompt to the next usable model of
/// `roko_learn::provider_failover`. An exhausted provider is quarantined
/// until its reset. `model_override` pins the model, which never fails over.
pub(crate) async fn dispatch_bench_prompt(
    workdir: &Path,
    config: &Config,
    prompt: &str,
    model_override: Option<&str>,
) -> anyhow::Result<BenchDispatchResult> {
    use crate::learning_helpers::provider_id_for_model;
    use roko_core::agent::resolve_model;
    use roko_core::config::schema::RokoConfig;
    use roko_learn::provider_failover::Failover;
    use roko_learn::provider_health::{ErrorClass, ProviderHealthRegistry};

    // Build a RokoConfig from CLI config.
    let mut model_config = RokoConfig::default();
    model_config.providers.extend(config.providers.clone());
    model_config.models.extend(config.models.clone());
    model_config.agent.command = Some(config.agent.command.clone());
    model_config.agent.args = Some(config.agent.args.clone());
    model_config.agent.timeout_ms = Some(config.agent.timeout_ms);
    model_config.agent.env = Some(config.agent.env.clone());
    model_config.agent.default_effort = config.agent.effort.clone();
    model_config.agent.bare_mode = config.agent.bare_mode;
    model_config.agent.fallback_model = config.agent.fallback_model.clone();
    model_config.agent.tier_models = config.agent.tier_models.clone();
    if let Some(ref model) = model_override
        .map(ToString::to_string)
        .or_else(|| config.agent.model.clone())
    {
        model_config.agent.default_model = model.clone();
    }
    // `[routing]` names the fallback models, the disabled providers and the
    // exhaustion cooldown the failover follows; `[budget]` the day's
    // ceiling, which is the workspace's whatever config the caller passed.
    let workspace_config =
        roko_core::config::loader::load_config_unified(workdir).unwrap_or_default();
    model_config.routing = workspace_config.routing;

    let model_key = model_override
        .map(ToString::to_string)
        .or_else(|| config.agent.model.clone())
        .unwrap_or_else(|| model_config.agent.default_model.clone());
    let model_config = Arc::new(model_config);

    // One registry for the prompt: it holds providers out, takes each
    // outcome, and persists them when it drops.
    let health = ProviderHealthRegistry::load_or_new(
        &roko_fs::RokoLayout::for_project(workdir).provider_health_path(),
    );
    let mut failover = Failover::new(Arc::clone(&model_config), model_override.is_some(), false);
    let mut candidate = match failover.start(&health, &model_key) {
        Ok(candidate) => candidate,
        Err(error) => {
            // A provider that rejected roko's credentials needs a login
            // (gap-ade918), as `roko run` and ACP say.
            let mut reason = vec![error];
            reason.extend(failover.credentials_hints());
            anyhow::bail!(
                "ModelCallService bench dispatch failed: {}",
                reason.join(" ")
            );
        }
    };
    // The day's ceiling, before each call, a failover's included
    // (bug-219ca7); each call's cost row counts toward it. A refusal is no
    // provider's failure.
    let day =
        roko_learn::spend_ceilings::DailyCeiling::for_workspace(workdir, &workspace_config.budget);
    loop {
        day.admit_async(roko_learn::spend_ceilings::Unlogged::default())
            .await
            .map_err(|stop| anyhow::anyhow!("the call was refused: {stop}"))?;
        let call_config = candidate
            .config
            .clone()
            .unwrap_or_else(|| Arc::clone(&model_config));
        // A candidate with a config of its own serves a slug on another
        // provider, which only its key names.
        let model = if candidate.config.is_some() {
            candidate.model_key.clone()
        } else {
            resolve_model(&call_config, &candidate.model_key).slug
        };
        let error = match call_bench_model(workdir, config, &call_config, &model, prompt).await {
            Ok(response) => {
                if let Some(provider) = provider_id_for_model(&call_config, &response.model) {
                    health.record_success(&provider);
                }
                return Ok(BenchDispatchResult {
                    text: response.content,
                    input_tokens: response.usage.input_tokens,
                    output_tokens: response.usage.output_tokens,
                    model: response.model,
                });
            }
            Err(error) => error,
        };
        let failure = format!("{error:#}");
        match failover.after_refusal(&health, &candidate, &failure) {
            Ok(Some(next)) => candidate = next,
            Ok(None) => {
                // The shared classifier names the failure, an auth failure
                // included, rather than recording it as unknown (bug-52c48f).
                if let Some(provider) = provider_id_for_model(&call_config, &model) {
                    health.record_failure(&provider, ErrorClass::from_failure_text(&failure));
                }
                return Err(error).context("ModelCallService bench dispatch failed");
            }
            Err(why) => {
                return Err(error)
                    .context(format!("ModelCallService bench dispatch failed; {why}"));
            }
        }
    }
}

/// One `ModelCallService` call of `prompt` on `model` under `model_config`,
/// with a bench dispatch's feedback ([`bench_feedback_sink`]). Provider health
/// is the caller's to record.
async fn call_bench_model(
    workdir: &Path,
    config: &Config,
    model_config: &roko_core::config::schema::RokoConfig,
    model: &str,
    prompt: &str,
) -> anyhow::Result<roko_core::foundation::ModelCallResponse> {
    use roko_agent::model_call_service::ModelCallService;
    use roko_core::foundation::{ChatMessage, MessageRole, ModelCallRequest, ModelCaller, caller};

    let cost_table =
        roko_agent::CostTable::from_config_with_defaults(&model_config.billed_models());
    let mut service = ModelCallService::new(model.to_string())
        .with_config(model_config.clone())
        .with_working_dir(workdir)
        .with_immune_root(workdir)
        .with_cost_table(cost_table)
        .with_feedback_sink(bench_feedback_sink(workdir))
        .with_inference_observer(Arc::new(
            crate::inference_observer::RuntimeEventInferenceObserver::new(),
        ))
        .with_dangerously_skip_permissions(config.runner.dangerously_skip_permissions);
    if let Some(ref mcp_path) = config.agent.mcp_config {
        service = service.with_mcp_config(mcp_path.clone());
    }

    let request = ModelCallRequest {
        model: model.to_string(),
        system: None,
        messages: vec![ChatMessage {
            role: MessageRole::User,
            content: prompt.to_string(),
        }],
        max_tokens: None,
        caller: Some(caller::CLI.to_string()),
        ..Default::default()
    };

    service.call(request).await.map_err(anyhow::Error::from)
}

/// The feedback a bench call records: its efficiency row and its cost row,
/// where `roko status` and the daily ceiling read spend (bug-219ca7), and no
/// router observation. A bench call is a capture, which no check settles, and
/// Graph runs own the router (find-c4e0f8). Nothing else costs its call.
fn bench_feedback_sink(workdir: &Path) -> Arc<dyn roko_core::foundation::FeedbackSink> {
    Arc::new(
        roko_learn::feedback_service::FeedbackService::from_roko_dir(
            roko_fs::RokoLayout::for_project(workdir).root(),
        )
        .with_cost_records(),
    )
}

/// Result from dispatching a bench prompt via `ModelCallService`.
pub(crate) struct BenchDispatchResult {
    pub(crate) text: String,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    /// The model the provider reported serving the call.
    pub(crate) model: String,
}

/// The gates a serve plan run ran: the `GateResult` events of `plan_ids` in
/// the run's event index, `.roko/events-by-run/<sha256(run id)>.jsonl`, the
/// last result of each gate of each task, so a retried gate counts once.
/// Graph runs record the hub's [`DashboardEvent`]s there and flush it before
/// they return (bug-230de6). The index holds only its run's events and is
/// never rotated, so the workspace event log beside it can be rotated or
/// compacted during the run without losing any (bug-a40f30).
fn collect_runner_gate_results(
    workdir: &Path,
    run_id: &str,
    plan_ids: &BTreeSet<String>,
) -> anyhow::Result<Vec<RuntimeGateResult>> {
    let events = read_run_events(workdir, run_id)?;
    let mut final_results = BTreeMap::new();
    for line in events.lines() {
        let Ok(DashboardEvent::GateResult {
            plan_id,
            task_id,
            gate,
            passed,
            output_text,
        }) = serde_json::from_str::<DashboardEvent>(line)
        else {
            continue;
        };
        if !plan_ids.contains(&plan_id) {
            continue;
        }
        let result = RuntimeGateResult {
            gate: format!("{plan_id}:{task_id}:{gate}"),
            passed,
            detail: gate_detail(passed, output_text.as_deref()),
        };
        final_results.insert((plan_id, task_id, gate), result);
    }
    Ok(final_results.into_values().collect())
}

/// The lines of run `run_id`'s event index in `workdir`; none when it has
/// none yet.
fn read_run_events(workdir: &Path, run_id: &str) -> anyhow::Result<String> {
    let events_log = RokoLayout::for_project(workdir).events_jsonl_path();
    let path =
        roko_fs::run_index::run_index_path(&events_log, run_id).map_err(anyhow::Error::msg)?;
    let mut file = match roko_fs::run_index::open_existing_run_index(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(err) => return Err(err).with_context(|| format!("open {}", path.display())),
    };
    let mut events = String::new();
    file.read_to_string(&mut events)
        .with_context(|| format!("read {}", path.display()))?;
    Ok(events)
}

/// A gate result's detail: the command its output leads with
/// (`$ cargo check`), and for a failure its last line, which says how the
/// command ended (`✗ exit status 101`).
fn gate_detail(passed: bool, output: Option<&str>) -> String {
    let mut lines = output
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let verdict = if passed { "passed" } else { "failed" };
    let Some(command) = lines.next() else {
        return format!("gate {verdict}");
    };
    let command = command.strip_prefix("$ ").unwrap_or(command);
    match lines.last().filter(|_| !passed) {
        Some(ending) => format!("{command}: {verdict}: {ending}"),
        None => format!("{command}: {verdict}"),
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        let meta = entry.metadata()?;
        if meta.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else if meta.is_file() {
            std::fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

fn sanitize_plan_base(value: &str) -> String {
    let mut out = value
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_ascii_lowercase();
    if out
        .chars()
        .next()
        .is_none_or(|ch| !ch.is_ascii_alphanumeric())
    {
        out.insert_str(0, "job-");
    }
    out
}

fn unique_suffix() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    format!("{}-{millis}", std::process::id())
}

/// Map a [`crate::plan::PlanSummary`] to the wire-format [`PlanSummaryDto`].
///
/// `estimated_minutes` is left as `None` here; callers that have access to the
/// tasks file should call [`plan_estimated_minutes`] and set it afterwards.
fn plan_summary_to_dto(summary: crate::plan::PlanSummary) -> PlanSummaryDto {
    PlanSummaryDto {
        id: summary.id,
        title: summary.title,
        task_count: summary.task_count,
        tasks_done: summary.tasks_done,
        tasks_failed: summary.tasks_failed,
        completed: summary.completed,
        status: summary.status,
        superseded_by: summary.superseded_by,
        fixture: summary.fixture,
        old_format: summary.old_format,
        last_error: summary.last_error,
        group: summary.group,
        estimated_minutes: None,
    }
}

/// Map a single [`crate::task_parser::TaskDef`] to the wire-format [`PlanTaskDto`].
///
/// A verify step with `timeout_ms == 0` is treated as "use default" and
/// serialised as `None` on the wire.
pub(crate) fn task_to_dto(task: &crate::task_parser::TaskDef) -> PlanTaskDto {
    PlanTaskDto {
        id: task.id.clone(),
        title: task.title.clone(),
        description: task.description.clone(),
        role: task.role.clone(),
        tier: task.tier.clone(),
        status: task.status.clone(),
        depends_on: task.depends_on.clone(),
        files: task.files.clone(),
        completed: crate::plan::task_status_is_complete(&task.status),
        verify_phases: task.verify.iter().map(|v| v.phase.clone()).collect(),
        model_hint: task.model_hint.clone(),
        estimated_minutes: task.estimated_minutes,
        verify: task.verify.iter().map(verify_to_dto).collect(),
    }
}

/// A verify step as the plan API gives it.
fn verify_to_dto(step: &crate::task_parser::VerifyStep) -> PlanTaskVerifyDto {
    PlanTaskVerifyDto {
        phase: step.phase.clone(),
        command: step.command.clone(),
        fail_msg: step.fail_msg.clone(),
        timeout_ms: if step.timeout_ms == 0 {
            None
        } else {
            Some(step.timeout_ms)
        },
    }
}

/// Compute the estimated minutes for a plan from its tasks file.
///
/// Prefers `[meta].estimated_total_minutes` when non-zero; falls back to the
/// sum of per-task `estimated_minutes`.  Returns `None` when no estimate is
/// available.
fn plan_estimated_minutes(tasks_file: &crate::task_parser::TasksFile) -> Option<u32> {
    if tasks_file.meta.estimated_total_minutes > 0 {
        return Some(tasks_file.meta.estimated_total_minutes);
    }
    let sum: u32 = tasks_file
        .tasks
        .iter()
        .filter_map(|t| t.estimated_minutes)
        .sum();
    if sum > 0 { Some(sum) } else { None }
}

/// The validation `roko plan run` does before it starts any agent
/// (`validate_before_run` in `commands/plan.rs`), for a server run of
/// `plan_target` (gap-655d19): `plan_validate::validate_plans_dir_with_workdir`
/// as a refusal reads it ([`crate::plan_validate::ValidationReport::as_refusal`]),
/// which stops the run on a finding that keeps a plan from running and on no
/// other. `only_plans` keeps the plans the run names, by plan id or
/// directory.
///
/// Returns the report of the plans that would run when one of them has such
/// a finding, the error, beside the other findings as warnings, and `None`
/// when the run may start or there is nothing to check. A graph's `plan.run`
/// node checks its plan with it too (9128).
pub(crate) fn plan_run_validation(
    workdir: &Path,
    plan_target: &Path,
    only_plans: Option<&[String]>,
    models: &indexmap::IndexMap<String, roko_core::config::schema::ModelProfile>,
) -> anyhow::Result<Option<PlanValidationDto>> {
    use crate::plan_validate::{PlanDiagnostics, Severity};

    if !plan_target.exists() {
        return Ok(None);
    }
    let report = crate::plan_validate::validate_plans_dir_with_workdir(
        plan_target,
        Some(models),
        Some(workdir),
    )?
    .as_refusal();
    let runs = |plan: &PlanDiagnostics| {
        let Some(ids) = only_plans else {
            return true;
        };
        let dir = Path::new(&plan.path)
            .parent()
            .and_then(Path::file_name)
            .and_then(std::ffi::OsStr::to_str);
        let named = |id: &String| *id == plan.plan_id || Some(id.as_str()) == dir;
        ids.iter().any(named)
    };
    let diagnostics: Vec<PlanDiagnosticDto> = report
        .plans
        .iter()
        .filter(|plan| runs(plan))
        .flat_map(|plan| &plan.diagnostics)
        .map(|d| PlanDiagnosticDto {
            severity: match d.severity {
                Severity::Error => "error".to_string(),
                Severity::Warning => "warning".to_string(),
            },
            rule_id: d.rule_id.clone(),
            task_id: d.task_id.clone(),
            message: d.message.clone(),
        })
        .collect();
    let blocks = diagnostics.iter().any(|d| d.severity == "error");
    Ok(blocks.then(|| PlanValidationDto::from_diagnostics(diagnostics)))
}

/// Convert a [`crate::plan_authoring::PlanSourceReport`] to the wire-format
/// [`PlanValidationDto`]: an error is a finding that keeps the plan from
/// running, a warning any other.
fn plan_source_report_to_dto(report: crate::plan_authoring::PlanSourceReport) -> PlanValidationDto {
    use crate::plan_validate::Severity;
    PlanValidationDto::from_diagnostics(
        report
            .diagnostics
            .into_iter()
            .map(|d| PlanDiagnosticDto {
                severity: match d.severity {
                    Severity::Error => "error".to_string(),
                    Severity::Warning => "warning".to_string(),
                },
                rule_id: d.rule_id,
                task_id: d.task_id,
                message: d.message,
            })
            .collect(),
    )
}

/// The response to a plan revision: whether it was written, its validation
/// report and, when written, what it changed task by task (3216).
pub(crate) fn revision_to_dto(outcome: crate::plan_authoring::RevisionOutcome) -> RevisionDto {
    RevisionDto {
        revised: outcome.written,
        task_count: outcome.task_count,
        validation: plan_source_report_to_dto(outcome.report),
        diff: outcome.diff.map(plan_diff_to_dto),
    }
}

fn plan_diff_to_dto(diff: crate::plan_authoring::PlanDiff) -> PlanDiffDto {
    let keys = |changes: Vec<crate::plan_authoring::KeyChange>| -> Vec<KeyChangeDto> {
        changes
            .into_iter()
            .map(|change| KeyChangeDto {
                key: change.key,
                before: change.before,
                after: change.after,
            })
            .collect()
    };
    PlanDiffDto {
        meta: keys(diff.meta),
        added: diff.added,
        removed: diff.removed,
        changed: diff
            .changed
            .into_iter()
            .map(|task| TaskChangeDto {
                id: task.id,
                keys: keys(task.keys),
            })
            .collect(),
    }
}

// ---------------------------------------------------------------------------
// Building roko serve's server
// ---------------------------------------------------------------------------

/// The command line's settings for a serve launcher's server, which hold for
/// the server's life (bug-3eec27) and which `serve.json` records so `roko
/// serve restart` starts it the same way (gap-fb1594).
#[derive(Debug, Clone, Default)]
pub struct ServeLaunch {
    /// `--bind`, over `[server] bind`.
    pub bind: Option<String>,
    /// `--port`, over `[server] port`.
    pub port: Option<u16>,
    /// `--enable-terminal`.
    pub enable_terminal: bool,
    /// `--idle-exit`: seconds idle before the server exits.
    pub idle_exit: Option<u64>,
    /// `roko --config <file>`, absolute.
    pub config_file: Option<PathBuf>,
    /// The build `serve.json` and `/health` report.
    pub build: roko_serve::BuildInfo,
}

/// A server built for `roko serve` or `roko daemon start`, before it starts,
/// with what the launcher shows: the portal's address and sign-in token.
pub struct ServeBuild {
    /// The server, which advertises itself in `.roko/runtime/serve.json`.
    pub builder: roko_serve::ServerBuilder,
    /// The state hub the server and in-process runtimes share, which the
    /// dashboard IPC serves.
    pub state_hub: SharedStateHub,
    /// The portal's one-time sign-in token, when auth is on, the bind is
    /// loopback and no API key is configured.
    pub launch_token: Option<String>,
    /// The bind the server listens on.
    pub bind: String,
    /// The port it listens on, unless the OS picks one.
    pub port: u16,
}

/// The workspace's configured `[[repos]]`. A list that does not load (an
/// empty or duplicate name, a root that is not there) is reported and
/// left out, so the server still starts and the person sees why the repos
/// are missing.
#[must_use]
pub fn load_repo_registry(config: &Config, workdir: &Path) -> RepoRegistry {
    RepoRegistry::load(config, workdir).unwrap_or_else(|error| {
        tracing::warn!(error = format!("{error:#}"), "[[repos]] not loaded");
        eprintln!("warning: [[repos]] in roko.toml not loaded: {error:#}");
        RepoRegistry::default()
    })
}

/// Build roko serve's server for `workdir`, the one way `roko serve` and
/// `roko daemon start` both build it: the CLI runtime over the configured
/// repos, with the extensions the workspace declares, a metric registry the
/// runtime and `/metrics` share, the launcher's settings over `roko.toml`'s,
/// and an advertised endpoint (`serve.json`, the machine's serve registry,
/// `/health`), so `roko serve status`, `roko plan run` and the Hermes plugin
/// find the server whichever launcher started it.
///
/// # Errors
///
/// The workspace's extensions or its config cannot be loaded.
pub async fn build_server(
    workdir: &Path,
    config: Config,
    launch: ServeLaunch,
) -> anyhow::Result<ServeBuild> {
    let repo_registry = load_repo_registry(&config, workdir);
    let state_hub = roko_serve::state::AppState::state_hub_for_workdir(workdir);
    // The runtime and the HTTP server expose the same counters on /metrics
    // (E09-T03).
    let metrics = Arc::new(roko_core::obs::metrics::MetricRegistry::new());
    let runtime = RokoCliRuntime::new_with_state_hub_and_metrics(
        config,
        repo_registry,
        state_hub.clone(),
        Some(Arc::clone(&metrics)),
    );
    runtime.prepare_workspace_extensions(workdir).await?;
    let runtime = runtime.into_arc();

    let boot = crate::bootstrap::RokoBootstrap::new(
        workdir,
        crate::bootstrap::BootOpts {
            // serve creates .roko/ itself (bootstrap_observability_dirs)
            require_workspace: false,
            require_provider: false,
            // the launcher holds the workspace lock
            acquire_lock: false,
        },
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut roko_config = boot.config;
    if let Some(bind) = launch.bind.as_ref() {
        roko_config.server.bind = bind.clone();
    }
    if let Some(port) = launch.port {
        roko_config.server.port = port;
    }
    if launch.enable_terminal {
        roko_config.serve.terminal_enabled = true;
    }
    let bind = roko_config.server.bind.clone();
    let port = roko_config
        .server
        .listen_port(launch.port, std::env::var("PORT").ok().as_deref())
        .unwrap_or(roko_config.server.port);
    // A one-time sign-in token when auth is on, the bind is loopback-only
    // and no API key is configured. It reaches the person in the portal
    // link's URL fragment, never a server log.
    let launch_token = {
        let auth = &roko_config.serve.auth;
        (auth.enabled
            && is_loopback_bind(&bind)
            && auth.api_key.is_empty()
            && auth.api_keys.is_empty())
        .then(|| {
            format!(
                "{}{}",
                uuid::Uuid::new_v4().as_simple(),
                uuid::Uuid::new_v4().as_simple()
            )
        })
    };
    let mut server_config = roko_serve::ServerBuildConfig::new(
        workdir.to_path_buf(),
        runtime,
        roko_config,
        launch.bind,
        launch.port,
    )
    .with_terminal_enabled(launch.enable_terminal)
    .with_state_hub(state_hub.clone())
    .with_metrics(metrics)
    .with_advertised_endpoint()
    .with_build_info(launch.build)
    .with_idle_exit(launch.idle_exit)
    .with_config_file(launch.config_file);
    if let Some(token) = &launch_token {
        server_config = server_config.with_launch_token(token.clone());
    }
    Ok(ServeBuild {
        builder: roko_serve::ServerBuilder::new(server_config),
        state_hub,
        launch_token,
        bind,
        port,
    })
}

/// Whether `bind` is a loopback address (or `localhost`).
#[must_use]
pub fn is_loopback_bind(bind: &str) -> bool {
    if let Ok(ip) = bind.parse::<std::net::IpAddr>() {
        ip.is_loopback()
    } else {
        bind.eq_ignore_ascii_case("localhost")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// find-c4e0f8: a bench call is a capture. Its feedback records the
    /// call's efficiency row and trains no router: a successful call leaves
    /// no `cascade-router.json` and journals nothing for one.
    #[tokio::test]
    async fn a_bench_call_trains_no_router() {
        use roko_core::foundation::FeedbackEvent;

        let tmp = tempfile::tempdir().expect("tempdir");
        let sink = bench_feedback_sink(tmp.path());
        sink.record(FeedbackEvent::ModelCall {
            run_id: None,
            request_id: Some("bench-call".to_string()),
            prompt_section_ids: Vec::new(),
            knowledge_ids: Vec::new(),
            model: Some("claude-sonnet-4-6".to_string()),
            provider: Some("anthropic".to_string()),
            token_usage: Some(120),
            cost: Some(0.01),
            role: "bench".to_string(),
            input_tokens: 100,
            output_tokens: 20,
            cost_usd: 0.01,
            latency_ms: 1_500,
            success: true,
            error_class: None,
            model_reported: None,
            attempt_key: None,
            cache_hit: false,
            priced_as: None,
        })
        .await
        .expect("record the call");
        sink.flush().await.expect("flush the feedback");

        let learn = tmp.path().join(".roko/learn");
        let efficiency = std::fs::read_to_string(learn.join("efficiency.jsonl")).expect("rows");
        assert!(efficiency.contains(r#""role":"bench""#), "{efficiency}");
        assert!(!learn.join("cascade-router.json").exists());
        assert!(!learn.join(roko_learn::wal::SEGMENTS_DIR).exists());
    }

    /// A directory that contains `tasks.toml` is a single-plan directory.
    /// It must be returned unchanged (not copied into `.roko/plan-runs/`) so
    /// that `plan_to_graph` always records the same `plan_dir` in every node's
    /// config.  A stable `plan_dir` produces a stable graph fingerprint, which
    /// is required for checkpoints to survive between runs and across CLI vs
    /// server invocations.
    #[test]
    fn plan_directory_runs_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let plan_dir = tmp.path().join("my-plan");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(
            plan_dir.join("tasks.toml"),
            "[meta]\nid = \"my-plan\"\nmax_parallel = 1\n\n[tasks]\n",
        )
        .unwrap();

        // prepare_plan_execution_root must return the directory itself, not a copy.
        let result = prepare_plan_execution_root(tmp.path(), &plan_dir).unwrap();
        assert_eq!(
            result, plan_dir,
            "a plan directory must run in place; got a different path"
        );
    }

    /// gap-c1726f: a plan's tasks say what else roko checks, so a surface
    /// counts every check from the start: the plan's own checks (`[meta]
    /// verify`) as `plan_checks`, and whether its tasks run the workspace's
    /// rungs (`workspace_rungs`).
    #[tokio::test]
    async fn plan_tasks_list_the_plans_own_checks() {
        let workdir = tempfile::tempdir().unwrap();
        let plan_dir = workdir.path().join("plans").join("checked");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(
            plan_dir.join("tasks.toml"),
            "[meta]\nplan = \"checked\"\nworkspace_rungs = false\n\n\
             [[meta.verify]]\nphase = \"plan\"\ncommand = \"tools/check.sh --plugin\"\n\n\
             [[task]]\nid = \"T1\"\ntitle = \"One\"\nstatus = \"ready\"\n",
        )
        .unwrap();
        let runtime = RokoCliRuntime::new(Config::default(), RepoRegistry::default());
        let dto = runtime
            .load_plan_tasks(workdir.path(), "checked")
            .await
            .unwrap()
            .expect("the plan is found");
        let dto = serde_json::to_value(&dto).unwrap();
        // The step as a task's is given: its phase and command, and the timeout
        // a plan check gets by default.
        assert_eq!(
            dto["plan_checks"].as_array().map(Vec::len),
            Some(1),
            "{dto}"
        );
        assert_eq!(dto["plan_checks"][0]["phase"], "plan", "{dto}");
        assert_eq!(
            dto["plan_checks"][0]["command"], "tools/check.sh --plugin",
            "{dto}"
        );
        assert_eq!(dto["workspace_rungs"], false, "{dto}");

        // A plan that says neither has no checks of its own, and runs the rungs.
        let plain = workdir.path().join("plans").join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::write(
            plain.join("tasks.toml"),
            "[meta]\nplan = \"plain\"\n\n[[task]]\nid = \"T1\"\ntitle = \"One\"\nstatus = \"ready\"\n",
        )
        .unwrap();
        let dto = runtime
            .load_plan_tasks(workdir.path(), "plain")
            .await
            .unwrap()
            .expect("the plan is found");
        let dto = serde_json::to_value(&dto).unwrap();
        assert_eq!(dto["plan_checks"], serde_json::json!([]), "{dto}");
        assert_eq!(dto["workspace_rungs"], true, "{dto}");
    }

    /// bug-9f340c: the plan API counts a task as completed exactly when the
    /// CLI's plan listing does: `done`, `completed`, `passed` or `skipped`.
    #[tokio::test]
    async fn task_to_dto_treats_passed_and_skipped_as_completed() {
        let workdir = tempfile::tempdir().unwrap();
        let plan_dir = workdir.path().join("plans").join("statuses");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let cases = [
            ("done", true),
            ("completed", true),
            ("passed", true),
            ("skipped", true),
            ("pending", false),
            ("ready", false),
            ("active", false),
            ("blocked", false),
            ("failed", false),
        ];
        let tasks: String = cases
            .iter()
            .map(|(status, _)| {
                format!("\n[[task]]\nid = {status:?}\ntitle = {status:?}\nstatus = {status:?}\n")
            })
            .collect();
        let tasks_toml = format!("[meta]\nplan = \"statuses\"\n{tasks}");
        std::fs::write(plan_dir.join("tasks.toml"), tasks_toml).unwrap();

        let runtime = RokoCliRuntime::new(Config::default(), RepoRegistry::default());
        let dto = runtime
            .load_plan_tasks(workdir.path(), "statuses")
            .await
            .unwrap()
            .expect("the directory plan is found");
        let completed: Vec<(&str, bool)> = dto
            .tasks
            .iter()
            .map(|task| (task.id.as_str(), task.completed))
            .collect();
        assert_eq!(completed, cases);

        // The plan's summary counts the same four tasks as done.
        let summary = runtime
            .load_plan_summary(workdir.path(), "statuses")
            .await
            .unwrap()
            .expect("the directory plan is listed");
        assert_eq!(
            (summary.task_count, summary.tasks_done, summary.tasks_failed),
            (9, 4, 1)
        );
    }

    /// bug-e0624e: `GET /api/plans/{id}/tasks` titles a plan as the listing
    /// does, with the first heading of its `plan.md`, not with `[meta].plan`,
    /// which is the plan id. A plan with no `plan.md` keeps its id.
    #[tokio::test]
    async fn plan_tasks_title_is_the_listing_title() {
        let workdir = tempfile::tempdir().unwrap();
        let plans = workdir.path().join("plans");
        let tasks =
            |id: &str| format!("[meta]\nplan = {id:?}\n\n[[task]]\nid = \"T1\"\ntitle = \"One\"\n");
        std::fs::create_dir_all(plans.join("demo-titled")).unwrap();
        std::fs::write(
            plans.join("demo-titled").join("plan.md"),
            "---\nplan: demo-titled\n---\n\n# Start here: a titled demo\n\nThe body.\n",
        )
        .unwrap();
        std::fs::write(
            plans.join("demo-titled").join("tasks.toml"),
            tasks("demo-titled"),
        )
        .unwrap();
        std::fs::create_dir_all(plans.join("tasks-only")).unwrap();
        std::fs::write(
            plans.join("tasks-only").join("tasks.toml"),
            tasks("tasks-only"),
        )
        .unwrap();

        let runtime = RokoCliRuntime::new(Config::default(), RepoRegistry::default());
        let listed = runtime.list_plans(workdir.path()).await.unwrap();
        for (id, title) in [
            ("demo-titled", "Start here: a titled demo"),
            ("tasks-only", "tasks-only"),
        ] {
            let listing = listed.iter().find(|plan| plan.id == id).expect("listed");
            assert_eq!(listing.title, title);
            let detail = runtime
                .load_plan_tasks(workdir.path(), id)
                .await
                .unwrap()
                .expect("the plan is found");
            assert_eq!(detail.title.as_deref(), Some(title), "{id}");
        }
    }

    /// gap-8f84d1: a fixture plan (`[meta].status = "fixture"`, such as a
    /// demo) stays marked `fixture` in the listing once it has run, when its
    /// Graph checkpoint's state replaces `status`. No other plan is marked.
    #[tokio::test]
    async fn plan_listing_marks_fixture_plans_after_a_run() {
        let workdir = tempfile::tempdir().unwrap();
        for (id, status, ran) in [
            ("demo-ran", "fixture", true),
            ("demo-new", "fixture", false),
            ("work-ran", "ready", true),
        ] {
            let plan = workdir.path().join("plans").join(id);
            std::fs::create_dir_all(&plan).unwrap();
            std::fs::write(
                plan.join("tasks.toml"),
                format!(
                    "[meta]\nplan = {id:?}\nstatus = {status:?}\n\n\
                     [[task]]\nid = \"T1\"\ntitle = \"One\"\n"
                ),
            )
            .unwrap();
            if ran {
                let state = workdir.path().join(".roko/state/graph").join(id);
                std::fs::create_dir_all(&state).unwrap();
                std::fs::write(state.join("checkpoint.json"), r#"{"status":"succeeded"}"#).unwrap();
            }
        }

        let runtime = RokoCliRuntime::new(Config::default(), RepoRegistry::default());
        let listed = runtime.list_plans(workdir.path()).await.unwrap();
        let row = |id: &str| listed.iter().find(|plan| plan.id == id).expect("listed");
        assert_eq!(
            row("demo-ran").status,
            "done",
            "the run's state replaces the status"
        );
        assert!(
            row("demo-ran").fixture,
            "a demo that has run is still a fixture"
        );
        assert_eq!(row("demo-new").status, "fixture");
        assert!(row("demo-new").fixture);
        assert!(!row("work-ran").fixture);
        let one = runtime
            .load_plan_summary(workdir.path(), "demo-ran")
            .await
            .unwrap()
            .expect("the plan is found");
        assert!(one.fixture);
    }

    /// gap-655d19: a server run is validated as `roko plan run` validates it.
    /// A plan with a blocking error is refused with its diagnostics, and a
    /// run that names other plans does not check it.
    #[tokio::test]
    async fn server_plan_runs_are_validated_like_roko_plan_run() {
        let workdir = tempfile::tempdir().unwrap();
        let plans_root = workdir.path().join("plans");
        let plan_dir = plans_root.join("broken");
        std::fs::create_dir_all(&plan_dir).unwrap();
        std::fs::write(
            plan_dir.join("tasks.toml"),
            r#"[meta]
plan = "broken"

[[task]]
id = "T1"
title = "Waits on a task the plan does not have"
depends_on = ["T9"]
"#,
        )
        .unwrap();
        let runtime = RokoCliRuntime::new(Config::default(), RepoRegistry::default());

        let refused = runtime
            .validate_plan_run(workdir.path(), &plan_dir, None)
            .await
            .unwrap()
            .expect("an unknown dependency stops the run");
        assert!(!refused.valid);
        assert!(
            refused
                .diagnostics
                .iter()
                .any(|d| d.rule_id == crate::plan_rules::PLAN_005.id),
            "{:?}",
            refused.diagnostics
        );

        let broken = vec!["broken".to_string()];
        let named = runtime
            .validate_plan_run(workdir.path(), &plans_root, Some(broken.as_slice()))
            .await
            .unwrap();
        assert!(named.is_some(), "a set run of the broken plan is refused");
        let others = vec!["other".to_string()];
        let unrelated = runtime
            .validate_plan_run(workdir.path(), &plans_root, Some(others.as_slice()))
            .await
            .unwrap();
        assert!(unrelated.is_none(), "{unrelated:?}");
    }

    /// gap-9310eb: the editor's save keeps a plan whose only error is
    /// PLAN_CONCURRENT_OVERLAP, which `plan run` runs. Through serve's routes,
    /// `PUT /api/plans/{id}/source` saves it (200, the file written) and
    /// returns the finding as a warning, `POST /api/plans/{id}/validate` says
    /// it is valid, and a run of it is not refused.
    #[tokio::test]
    async fn the_editor_saves_a_plan_whose_only_error_is_an_overlap() {
        let workdir = tempfile::tempdir().unwrap();
        let plan_dir = workdir.path().join("plans").join("overlap");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let tasks_path = plan_dir.join("tasks.toml");
        std::fs::write(
            &tasks_path,
            crate::plan_authoring::starter_plan_source("overlap", "Parse"),
        )
        .unwrap();
        let toml = r#"[meta]
plan = "overlap"
max_parallel = 2

[[task]]
id = "T1"
title = "Write the parser"
role = "implementer"
files = ["src/parser.rs"]

[[task.verify]]
phase = "test"
command = "test -f src/parser.rs"

[[task]]
id = "T2"
title = "Document the parser"
role = "implementer"
files = ["src/parser.rs"]

[[task.verify]]
phase = "test"
command = "grep -q '///' src/parser.rs"
"#;
        let (state, base) = served(workdir.path()).await;
        let client = reqwest::Client::new();

        let saved = client
            .put(format!("{base}/api/plans/overlap/source"))
            .json(&serde_json::json!({ "toml": toml }))
            .send()
            .await
            .unwrap();
        assert_eq!(saved.status(), reqwest::StatusCode::OK);
        let saved: serde_json::Value = saved.json().await.unwrap();
        assert_eq!(saved["saved"], true, "{saved}");
        assert_eq!(saved["errors"], serde_json::json!([]), "{saved}");
        let warnings = saved["warnings"].as_array().expect("warnings");
        assert_eq!(warnings.len(), 1, "{saved}");
        assert!(
            warnings[0]
                .as_str()
                .is_some_and(|line| line.starts_with("PLAN_CONCURRENT_OVERLAP: ")),
            "{saved}"
        );
        assert_eq!(saved["diagnostics"][0]["severity"], "warning", "{saved}");
        assert_eq!(std::fs::read_to_string(&tasks_path).unwrap(), toml);

        let checked: serde_json::Value = client
            .post(format!("{base}/api/plans/overlap/validate"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(checked["valid"], true, "{checked}");
        assert_eq!(
            checked["diagnostics"][0]["severity"], "warning",
            "{checked}"
        );

        let refused = state
            .runtime
            .validate_plan_run(workdir.path(), &plan_dir, None)
            .await
            .unwrap();
        assert!(refused.is_none(), "{refused:?}");
    }

    /// gap-574794: serve's plan routes check a plan as one of the
    /// workspace's plans. Plan `b` reads `a/src/lib.rs`, which plan `a`, the
    /// plan it depends on (`depends_on_plan`), writes: `PUT
    /// /api/plans/b/source` saves it (200, the file written) and `POST
    /// /api/plans/b/validate` says it is valid, as a run of the set takes
    /// it. A run of `b` alone is still refused, since it does not run `a`
    /// first, and says the file comes from plan `a` (gap-d3a273).
    #[tokio::test]
    async fn the_editor_saves_a_plan_that_reads_what_a_plan_beside_it_writes() {
        let workdir = tempfile::tempdir().unwrap();
        let plans = workdir.path().join("plans");
        let starter = crate::plan_authoring::starter_plan_source;
        for id in ["a", "b"] {
            std::fs::create_dir_all(plans.join(id)).unwrap();
            std::fs::write(plans.join(id).join("tasks.toml"), starter(id, "Start")).unwrap();
        }
        let reads_a = starter("b", "Summarize a").replace(
            "depends_on = []\n",
            "depends_on = []\ndepends_on_plan = [\"a\"]\n\n[task.context]\n\
             read_files = [{ path = \"a/src/lib.rs\", why = \"plan a writes it\" }]\n",
        );
        let (state, base) = served(workdir.path()).await;
        let client = reqwest::Client::new();

        let saved = client
            .put(format!("{base}/api/plans/b/source"))
            .json(&serde_json::json!({ "toml": reads_a }))
            .send()
            .await
            .unwrap();
        assert_eq!(saved.status(), reqwest::StatusCode::OK);
        let saved: serde_json::Value = saved.json().await.unwrap();
        assert_eq!(saved["saved"], true, "{saved}");
        assert_eq!(saved["errors"], serde_json::json!([]), "{saved}");
        assert_eq!(
            std::fs::read_to_string(plans.join("b/tasks.toml")).unwrap(),
            reads_a
        );

        let checked: serde_json::Value = client
            .post(format!("{base}/api/plans/b/validate"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(checked["valid"], true, "{checked}");

        let set = state
            .runtime
            .validate_plan_run(workdir.path(), &plans, None)
            .await
            .unwrap();
        assert!(set.is_none(), "{set:?}");
        let alone = state
            .runtime
            .validate_plan_run(workdir.path(), &plans.join("b"), None)
            .await
            .unwrap()
            .expect("a run of b alone is refused");
        assert_eq!(
            alone.errors,
            [
                "PLAN_CONTEXT_MISSING: declared context file `a/src/lib.rs` does not exist yet: \
                 plan `a`, which this task depends on, writes it, and this run does not include \
                 `a`; run `a` first, or run the set: `roko plan run plans`"
            ]
        );
    }

    /// Serve `workdir` through this runtime and serve's routes, without
    /// auth, on a port the OS picks: the server's state and its base URL.
    async fn served(workdir: &Path) -> (std::sync::Arc<roko_serve::state::AppState>, String) {
        let runtime = RokoCliRuntime::new(Config::default(), RepoRegistry::default());
        let state = std::sync::Arc::new(
            roko_serve::state::AppState::new(
                workdir.to_path_buf(),
                runtime.into_arc(),
                roko_core::config::schema::RokoConfig::default(),
                std::sync::Arc::from(
                    roko_serve::deploy::create_backend("manual", None, None, None)
                        .expect("manual backend"),
                ),
            )
            .expect("serve state"),
        );
        let app = roko_serve::routes::build_router(
            std::sync::Arc::clone(&state),
            &[],
            roko_core::config::ServeAuthConfig {
                enabled: false,
                ..roko_core::config::ServeAuthConfig::default()
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (state, base)
    }

    /// A plan-set directory (no top-level tasks.toml) must also be returned
    /// unchanged — this was already the case, but the test guards it explicitly
    /// now that both branches share the same early-return path.
    #[test]
    fn plan_set_directory_runs_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        // A plan-set directory contains child plan dirs, not a root tasks.toml.
        let child = tmp.path().join("child-plan");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(
            child.join("tasks.toml"),
            "[meta]\nid = \"child-plan\"\nmax_parallel = 1\n\n[tasks]\n",
        )
        .unwrap();

        let result = prepare_plan_execution_root(tmp.path(), tmp.path()).unwrap();
        assert_eq!(
            result,
            tmp.path(),
            "a plan-set directory must run in place; got a different path"
        );
    }

    async fn listed_plan_ids(runtime: &RokoCliRuntime, workdir: &Path) -> Vec<String> {
        runtime
            .list_plans(workdir)
            .await
            .unwrap()
            .into_iter()
            .map(|plan| plan.id)
            .collect()
    }

    /// `POST /api/plans` and `GET /api/plans` through the runtime: a new
    /// workspace (only the empty `.roko/plans/` that `roko init` leaves) gets
    /// its first plan in `plans/`; a workspace that keeps its plans in
    /// `.roko/plans/` gets new ones there, listed beside the old ones.
    #[tokio::test]
    async fn created_plans_land_in_the_workspace_plans_dir_and_are_listed() {
        let runtime = RokoCliRuntime::new(Config::default(), RepoRegistry::default());

        let fresh = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(fresh.path().join(".roko/plans")).unwrap();
        assert!(listed_plan_ids(&runtime, fresh.path()).await.is_empty());
        let outcome = runtime
            .create_plan(fresh.path(), "first-plan", "First plan")
            .await
            .unwrap();
        assert!(
            matches!(&outcome, CreatePlanOutcome::Created { path, .. } if path == "plans/first-plan"),
            "{outcome:?}"
        );
        assert_eq!(
            listed_plan_ids(&runtime, fresh.path()).await,
            vec!["first-plan"]
        );

        let legacy = tempfile::tempdir().unwrap();
        let old_plan = legacy.path().join(".roko/plans/old-plan");
        std::fs::create_dir_all(&old_plan).unwrap();
        std::fs::write(
            old_plan.join("tasks.toml"),
            "[meta]\nplan = \"old-plan\"\n\n[[task]]\nid = \"T1\"\ntitle = \"Old\"\n",
        )
        .unwrap();
        let outcome = runtime
            .create_plan(legacy.path(), "new-plan", "New plan")
            .await
            .unwrap();
        assert!(
            matches!(&outcome, CreatePlanOutcome::Created { path, .. } if path == ".roko/plans/new-plan"),
            "{outcome:?}"
        );
        assert!(!legacy.path().join("plans").exists());
        assert_eq!(
            listed_plan_ids(&runtime, legacy.path()).await,
            vec!["new-plan", "old-plan"]
        );
        assert!(
            runtime
                .load_plan_summary(legacy.path(), "old-plan")
                .await
                .unwrap()
                .is_some()
        );
    }

    /// A gate result line as a Graph run records it.
    fn gate_event(plan_id: &str, task_id: &str, passed: bool, output: &str) -> serde_json::Value {
        serde_json::to_value(DashboardEvent::GateResult {
            plan_id: plan_id.to_string(),
            task_id: task_id.to_string(),
            gate: "verify[0:compile]".to_string(),
            passed,
            output_text: Some(output.to_string()),
        })
        .unwrap()
    }

    /// Record `event` for run `run_id` in `workdir` as a CLI Graph run does:
    /// in the workspace event log and the run's index.
    fn record_run_event(workdir: &Path, run_id: &str, event: &serde_json::Value) {
        let paths = crate::runner::persist::PersistPaths::from_workdir(workdir).unwrap();
        crate::runner::persist::append_run_scoped_event(
            &paths,
            run_id,
            event,
            crate::runner::persist::EventDurability::Durable,
            true,
        )
        .unwrap();
    }

    /// bug-230de6: a serve plan run's gate evidence is the `GateResult`
    /// events of its plans that the run recorded: the last result of each
    /// gate counts, and earlier runs' and other plans' results do not.
    #[test]
    fn serve_gate_evidence_reads_the_runs_gate_results() {
        let tmp = tempfile::tempdir().unwrap();
        let failed = "$ cargo check\nerror[E0308]: mismatched types\n✗ exit status 101";
        record_run_event(
            tmp.path(),
            "graph-0",
            &gate_event("p1", "T1", false, failed),
        );
        for event in [
            gate_event("p1", "T1", false, failed),
            serde_json::json!({"type": "task_started", "plan_id": "p1", "task_id": "T1", "phase": "verify"}),
            gate_event("p1", "T1", true, "$ cargo check"),
            gate_event("p1", "T2", false, failed),
            gate_event("p2", "T1", true, "$ cargo check"),
        ] {
            record_run_event(tmp.path(), "graph-1", &event);
        }

        let plan_ids = BTreeSet::from(["p1".to_string()]);
        let results = collect_runner_gate_results(tmp.path(), "graph-1", &plan_ids).unwrap();
        let summary: Vec<(&str, bool, &str)> = results
            .iter()
            .map(|result| (result.gate.as_str(), result.passed, result.detail.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                ("p1:T1:verify[0:compile]", true, "cargo check: passed"),
                (
                    "p1:T2:verify[0:compile]",
                    false,
                    "cargo check: failed: ✗ exit status 101"
                ),
            ]
        );
    }

    /// bug-a40f30: a serve plan run reports every gate it ran though the
    /// workspace event log was rotated part way through the run (it read a
    /// byte offset into that log, and found none); a run that recorded
    /// nothing has none.
    #[test]
    fn serve_gate_evidence_survives_a_rotation_of_the_event_log() {
        let tmp = tempfile::tempdir().unwrap();
        let log = RokoLayout::for_project(tmp.path()).events_jsonl_path();
        record_run_event(
            tmp.path(),
            "graph-0",
            &serde_json::json!({"type": "earlier"}),
        );
        record_run_event(
            tmp.path(),
            "graph-1",
            &gate_event("p1", "T1", true, "$ cargo check"),
        );
        roko_fs::log_rotation::rotate_if_needed_sync(&log, 0)
            .unwrap()
            .expect("the log is rotated");
        record_run_event(
            tmp.path(),
            "graph-1",
            &gate_event("p1", "T2", true, "$ cargo check"),
        );

        let plan_ids = BTreeSet::from(["p1".to_string()]);
        let results = collect_runner_gate_results(tmp.path(), "graph-1", &plan_ids).unwrap();
        let gates: Vec<&str> = results.iter().map(|result| result.gate.as_str()).collect();
        assert_eq!(
            gates,
            ["p1:T1:verify[0:compile]", "p1:T2:verify[0:compile]"]
        );
        let none = collect_runner_gate_results(tmp.path(), "graph-2", &plan_ids).unwrap();
        assert!(none.is_empty());
    }

    /// bug-693bb3: once the process running a plan's run dies, the plan reads
    /// `interrupted` in the plan list, the plan detail and the run its
    /// checkpoint records, with the task it passed counted, as the run's
    /// summary says. While that process lives the plan is running, and a
    /// failed run keeps its state.
    #[tokio::test]
    async fn a_dead_runs_plan_reads_interrupted_everywhere() {
        use roko_graph::cells::task_executor::TaskGateVerdict;
        use roko_learn::telemetry::RunProvenanceManifest;
        use roko_learn::telemetry::records::RunInvocation;

        let workdir = tempfile::tempdir().unwrap();
        let workdir = workdir.path();
        let plan_dir = workdir.join("plans").join("p");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let task = |id: &str, after: &str| {
            format!(
                "[[task]]\nid = \"{id}\"\ntitle = \"{id}\"\nrole = \"implementer\"\n\
                 files = [\"{id}.txt\"]\n{after}\
                 verify = [{{ phase = \"structural\", command = \"test -f {id}.txt\" }}]\n\n"
            )
        };
        let tasks = format!(
            "[meta]\nplan = \"p\"\n\n{}{}",
            task("T1", ""),
            task("T2", "depends_on = [\"T1\"]\n")
        );
        std::fs::write(plan_dir.join("tasks.toml"), tasks).unwrap();
        let plans = crate::runner::plan_loader::load_plans(&plan_dir).unwrap();
        let infos = crate::graph_checkpoint::plan_task_infos(&plans[0], |task| task.max_retries);
        let graph = crate::graph_checkpoint::convert_plan(&plans[0], &infos).unwrap();
        // A run of the plan passed T1, and T2 was next.
        let mut checkpoint = crate::graph_checkpoint::prepare_graph_checkpoint(
            workdir, None, "p", 1, &graph, false, false,
        )
        .unwrap();
        let mut output = vec![
            roko_core::Signal::builder(roko_core::Kind::AgentOutput)
                .body(roko_core::Body::text("T1 done"))
                .build(),
        ];
        TaskGateVerdict::Passed.stamp(&mut output);
        checkpoint
            .take_recorder()
            .record("p", "T1", 0, output)
            .unwrap();
        let run_id = checkpoint.run_id().to_string();
        // The run's manifest names the process that runs it.
        let run_by = |pid: u32, started_at: String| {
            let mut manifest = RunProvenanceManifest::new(&run_id, "plan_run");
            manifest.begin_invocation(RunInvocation {
                started_at,
                pid,
                host: "local".to_string(),
                ..RunInvocation::default()
            });
            manifest
                .store(&RokoLayout::for_project(workdir).run_dir(&run_id))
                .unwrap();
        };
        let runtime = &RokoCliRuntime::new(Config::default(), RepoRegistry::default());
        let plan_dir = &plan_dir;
        // The plan as the list, the detail and the plan's run say it.
        let read = move || async move {
            let listed = runtime.list_plans(workdir).await.unwrap();
            let detail = runtime
                .load_plan_summary(workdir, "p")
                .await
                .unwrap()
                .unwrap();
            let run = runtime
                .checkpoint_run(workdir, &plan_dir)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                (&listed[0].status, listed[0].tasks_done),
                (&detail.status, detail.tasks_done)
            );
            (detail.status, detail.tasks_done, run.status, run.resumable)
        };

        // Its process died.
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        let dead_pid = gone.id();
        gone.wait().unwrap();
        run_by(
            dead_pid,
            (chrono::Utc::now() - chrono::Duration::minutes(1)).to_rfc3339(),
        );
        let (status, done, run_status, resumable) = read().await;
        assert!(status.starts_with("interrupted"), "{status}");
        assert_eq!(
            (done, run_status.as_str(), resumable),
            (1, "interrupted", true)
        );

        // Its process lives: the run is going.
        run_by(std::process::id(), chrono::Utc::now().to_rfc3339());
        let (status, done, run_status, resumable) = read().await;
        assert_eq!(
            (status.as_str(), done, run_status.as_str(), resumable),
            ("running", 1, "running", false)
        );

        // It failed: it stays failed, whoever ran it.
        checkpoint.finish(false).unwrap();
        let (status, done, run_status, resumable) = read().await;
        assert!(status.starts_with("failed"), "{status}");
        assert_eq!((done, run_status.as_str(), resumable), (1, "failed", true));
    }

    /// bug-4fadf8: a run whose tasks all passed but whose delivery a crash
    /// cut is resumable, for its delivery alone. One with tasks left is
    /// resumable as before; one that finished, or passed nothing, is not.
    #[test]
    fn a_stopped_run_whose_tasks_all_passed_is_resumable_for_its_delivery() {
        use crate::graph_checkpoint::{GraphCheckpointStatus, ResumeAction, ResumePreview};

        let tasks = |ids: &[&str]| ids.iter().map(ToString::to_string).collect::<Vec<_>>();
        let run = |status, passed: &[&str], left: &[&str]| {
            let preview = ResumePreview {
                manifest: PathBuf::from("checkpoint.json"),
                run_id: Some("run-cut".to_string()),
                status: Some(status),
                fingerprint_match: None,
                action: ResumeAction::Resume,
                reason: None,
                restored_tasks: tasks(passed),
                tasks_to_run: tasks(left),
                cause: None,
                recorded_tasks: tasks(passed),
                spent_micro_usd: None,
            };
            let run = checkpoint_run_of(&preview, true).expect("a run");
            (run.status, run.resumable, run.delivery_pending)
        };
        assert_eq!(
            run(GraphCheckpointStatus::Running, &["T1", "T2"], &[]),
            ("interrupted".to_string(), true, true)
        );
        assert_eq!(
            run(GraphCheckpointStatus::Failed, &["T1", "T2"], &[]),
            ("failed".to_string(), true, true)
        );
        assert_eq!(
            run(GraphCheckpointStatus::Failed, &["T1"], &["T2"]),
            ("failed".to_string(), true, false)
        );
        assert_eq!(
            run(GraphCheckpointStatus::Succeeded, &["T1", "T2"], &[]),
            ("succeeded".to_string(), false, false)
        );
        assert_eq!(
            run(GraphCheckpointStatus::Interrupted, &[], &["T1", "T2"]),
            ("interrupted".to_string(), false, false)
        );
    }
}

#[cfg(test)]
mod tests_extension_startup {
    use super::*;

    fn write_native_manifest(workdir: &Path, name: &str, optional: bool) {
        let directory = RokoLayout::for_project(workdir).extensions_dir().join(name);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("extension.toml"),
            format!(
                r#"[extension]
name = "{name}"
version = "1.0.0"
layer = "action"
tier = "native_rust"
optional = {optional}
"#
            ),
        )
        .unwrap();
    }

    fn write_failing_init_wasm(workdir: &Path, name: &str) {
        let directory = RokoLayout::for_project(workdir).extensions_dir().join(name);
        std::fs::create_dir_all(&directory).unwrap();
        let output = r#"{"error":"fixture init failure"}"#;
        let escaped = output
            .as_bytes()
            .iter()
            .map(|byte| format!("\\{byte:02x}"))
            .collect::<String>();
        let wat = format!(
            r#"(module
                (memory (export "memory") 1)
                (func (export "roko_alloc") (param i32) (result i32) i32.const 4096)
                (data (i32.const 0) "{escaped}")
                (func (export "on_init") (param i32 i32) (result i64)
                    i64.const {length}))"#,
            length = output.len(),
        );
        std::fs::write(directory.join("hook.wasm"), wat::parse_str(wat).unwrap()).unwrap();
        std::fs::write(
            directory.join("extension.toml"),
            format!(
                r#"[extension]
name = "{name}"
version = "1.0.0"
layer = "foundation"
tier = "wasm"
optional = false

[extension.config]
module = "hook.wasm"
memory_mb = 1
fuel = 100000
hooks = ["on_init"]
"#,
            ),
        )
        .unwrap();
    }

    #[test]
    fn serve_startup_rejects_configured_required_extension_load_failure() {
        let tmp = tempfile::tempdir().unwrap();
        write_native_manifest(tmp.path(), "required-native", false);
        let mut config = RokoConfig::default();
        config.agent.extensions = vec!["required-native".to_string()];

        let error = match load_serve_extension_chain(tmp.path(), &config) {
            Ok(_) => panic!("required extension load failure must reject serve startup"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("required-native"));
        assert!(error.to_string().contains("native_load"));
    }

    #[test]
    fn serve_startup_isolates_configured_optional_extension_load_failure() {
        let tmp = tempfile::tempdir().unwrap();
        write_native_manifest(tmp.path(), "optional-native", true);
        let mut config = RokoConfig::default();
        config.agent.extensions = vec!["optional-native".to_string()];

        let chain = load_serve_extension_chain(tmp.path(), &config).unwrap();
        assert!(chain.is_empty());
    }

    #[ignore = "bug-92bd7d: the WASM extension system is dormant; its fixtures are not built for the current wasmtime"]
    #[tokio::test]
    async fn serve_preflight_rejects_required_init_failure_before_bind() {
        let tmp = tempfile::tempdir().unwrap();
        write_failing_init_wasm(tmp.path(), "init-fail");
        std::fs::write(
            tmp.path().join("roko.toml"),
            "[agent]\nextensions = [\"init-fail\"]\n",
        )
        .unwrap();
        let runtime = RokoCliRuntime::new(Config::default(), RepoRegistry::default());

        let error = runtime
            .prepare_workspace_extensions(tmp.path())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("init-fail"));
        assert!(error.to_string().contains("fixture init failure"));
    }
}

#[cfg(all(test, unix))]
mod tests_authoring_spend {
    use std::os::unix::fs::PermissionsExt;

    use roko_core::dashboard_snapshot::DashboardEvent;

    use super::*;

    /// What the fake provider charges per call. A power of two, so it survives
    /// the provider usage's `f32` exactly.
    const CALL_COST_USD: f64 = 0.0625;

    const DEMO_PLAN: &str = r#"[meta]
plan = "demo"
total = 1
done = 0
status = "ready"
max_parallel = 1

[[task]]
id = "T01"
title = "Write the hello world program"
description = "Create hello/main.rs, a Rust program that prints hello world."
status = "ready"
role = "implementer"
tier = "focused"
files = ["hello/main.rs"]
depends_on = []

[[task.verify]]
phase = "structural"
command = "test -f hello/main.rs"
fail_msg = "hello/main.rs was not written"
"#;

    /// A workspace whose only model runs a fake Claude CLI: it answers every
    /// prompt with [`DEMO_PLAN`] in a fenced toml block, reports
    /// [`CALL_COST_USD`], and appends a line to `fake-claude.calls`.
    fn fake_provider_workspace() -> tempfile::TempDir {
        let workspace = tempfile::tempdir().expect("workspace");
        let text = format!("```toml\n{DEMO_PLAN}```\n");
        let assistant = serde_json::json!({
            "type": "assistant",
            "message": {"content": [{"type": "text", "text": text}]},
        });
        let result = serde_json::json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "result": text,
            "model": "claude-sonnet-4-6",
            "total_cost_usd": CALL_COST_USD,
            "usage": {"input_tokens": 1200, "output_tokens": 340},
        });
        let script = workspace.path().join("fake-claude");
        let calls = workspace.path().join("fake-claude.calls");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ncat >/dev/null\necho call >> '{}'\ncat <<'JSON'\n{assistant}\n{result}\nJSON\n",
                calls.display()
            ),
        )
        .expect("write fake provider");
        let mut permissions = std::fs::metadata(&script)
            .expect("fake provider metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).expect("make fake provider executable");
        std::fs::write(
            workspace.path().join("roko.toml"),
            format!(
                r#"[agent]
default_model = "fake-model"

[providers.fake-cli]
kind = "claude_cli"
command = {script:?}

[models.fake-model]
provider = "fake-cli"
slug = "claude-sonnet-4-6"
context_window = 200000

# One planner call per generation: these tests count cost rows, and the
# spec-quality gate would ask again for this minimal plan (3218).
[spec_quality]
mode = "off"

# Audits are on by default (decision 7103): a fixture runs none, so no test
# writes to the operator's ~/.roko/audit.
[audit]
enabled = false
"#,
                script = script.display().to_string()
            ),
        )
        .expect("write roko.toml");
        workspace
    }

    fn provider_calls(workspace: &Path) -> usize {
        std::fs::read_to_string(workspace.join("fake-claude.calls"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// The `cost_usd` efficiency events on the hub, as `(plan_id, task_id, value)`.
    fn live_costs(hub: &SharedStateHub) -> Vec<(String, String, f64)> {
        hub.replay_from(0)
            .into_iter()
            .filter_map(|envelope| match envelope.payload {
                DashboardEvent::EfficiencyEvent {
                    plan_id,
                    task_id,
                    metric,
                    value,
                    ..
                } if metric == "cost_usd" => Some((plan_id, task_id, value)),
                _ => None,
            })
            .collect()
    }

    /// Rows of `.roko/learn/<file>` that name the plan and the pseudo task.
    fn logged_costs(workspace: &Path, file: &str, task_id: &str) -> Vec<f64> {
        let path = workspace.join(".roko").join("learn").join(file);
        std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("JSONL row"))
            .filter(|row| row["plan_id"] == "demo" && row["task_id"] == task_id)
            .map(|row| row["cost_usd"].as_f64().expect("cost_usd"))
            .collect()
    }

    fn runtime_on(hub: &SharedStateHub) -> RokoCliRuntime {
        RokoCliRuntime::new_with_state_hub(Config::default(), RepoRegistry::default(), hub.clone())
    }

    /// gap-a6e2c3: `POST /api/plans/generate` runs generation through this
    /// runtime. Its provider spend must reach the hub the server streams (so
    /// `stats.cost_usd_total` counts it) and the cost logs, attributed to the
    /// plan.
    #[tokio::test]
    async fn generation_spend_reaches_the_server_hub_and_cost_logs() {
        let workspace = fake_provider_workspace();
        let hub = SharedStateHub::new_in_process();

        let generated = runtime_on(&hub)
            .generate_plan_from_prompt(workspace.path(), "demo", "# Demo\n\nPrint hello world.\n")
            .await
            .expect("generate plan");

        assert!(
            generated
                .plan_targets
                .iter()
                .any(|target| target.join("tasks.toml").is_file()),
            "no generated plan in {:?}",
            generated.plan_targets
        );
        // Persisting the generation episode also starts a background
        // distillation call on the same provider, so the fake may have run
        // twice; that call is not recorded as plan spend.
        assert!(provider_calls(workspace.path()) >= 1);
        assert_eq!(
            live_costs(&hub),
            vec![("demo".to_string(), "generate".to_string(), CALL_COST_USD)]
        );
        let stats = hub.current_snapshot().stats;
        assert_eq!(stats.cost_usd_total, CALL_COST_USD);
        assert_eq!(stats.total_input_tokens, 1200);
        assert_eq!(stats.total_output_tokens, 340);
        for file in ["costs.jsonl", "efficiency.jsonl"] {
            assert_eq!(
                logged_costs(workspace.path(), file, "generate"),
                vec![CALL_COST_USD],
                "{file}"
            );
        }
    }

    /// gap-a6e2c3: `POST /api/plans/{id}/revise` runs the revision through this
    /// runtime; its spend is counted the same way, under the `revise` task.
    #[tokio::test]
    async fn revision_spend_reaches_the_server_hub_and_cost_logs() {
        let workspace = fake_provider_workspace();
        let plan_dir = workspace.path().join("plans").join("demo");
        std::fs::create_dir_all(&plan_dir).expect("create plan dir");
        std::fs::write(plan_dir.join("tasks.toml"), DEMO_PLAN).expect("write tasks.toml");
        std::fs::write(plan_dir.join("plan.md"), "# demo\n").expect("write plan.md");
        let hub = SharedStateHub::new_in_process();

        let revision = runtime_on(&hub)
            .revise_plan(workspace.path(), "demo", "Keep the plan as it is.")
            .await
            .expect("revise plan")
            .expect("plan exists");

        assert!(revision.revised, "{:?}", revision.validation);
        assert_eq!(provider_calls(workspace.path()), 1);
        assert_eq!(
            live_costs(&hub),
            vec![("demo".to_string(), "revise".to_string(), CALL_COST_USD)]
        );
        assert_eq!(hub.current_snapshot().stats.cost_usd_total, CALL_COST_USD);
        for file in ["costs.jsonl", "efficiency.jsonl"] {
            assert_eq!(
                logged_costs(workspace.path(), file, "revise"),
                vec![CALL_COST_USD],
                "{file}"
            );
        }
    }

    /// [`fake_provider_workspace`] whose `[authoring] planner_model` names a
    /// second model on the same fake provider. Its slug differs from the
    /// default model's, so a cost row shows which of the two ran.
    fn planner_workspace() -> tempfile::TempDir {
        let workspace = fake_provider_workspace();
        let config_path = workspace.path().join("roko.toml");
        let mut config = std::fs::read_to_string(&config_path).expect("read roko.toml");
        config.push_str(
            r#"
[models.fake-planner]
provider = "fake-cli"
slug = "claude-opus-4-6"
context_window = 200000

[authoring]
planner_model = "fake-planner"
"#,
        );
        std::fs::write(&config_path, config).expect("write roko.toml");
        workspace
    }

    /// The model slug of each `.roko/learn/costs.jsonl` row that names the plan
    /// and the pseudo task.
    fn logged_models(workspace: &Path, task_id: &str) -> Vec<String> {
        let path = workspace.join(".roko").join("learn").join("costs.jsonl");
        std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("JSONL row"))
            .filter(|row| row["plan_id"] == "demo" && row["task_id"] == task_id)
            .map(|row| row["model"].as_str().expect("model").to_string())
            .collect()
    }

    /// gap-853b31: with `[authoring] planner_model` set, `POST
    /// /api/plans/generate` plans with that model, not `[agent] default_model`.
    #[tokio::test]
    async fn generation_plans_with_the_authoring_planner_model() {
        let workspace = planner_workspace();
        let hub = SharedStateHub::new_in_process();

        let generated = runtime_on(&hub)
            .generate_plan_from_prompt(workspace.path(), "demo", "# Demo\n\nPrint hello world.\n")
            .await
            .expect("generate plan");

        assert!(
            generated
                .plan_targets
                .iter()
                .any(|target| target.join("tasks.toml").is_file()),
            "no generated plan in {:?}",
            generated.plan_targets
        );
        assert_eq!(
            logged_models(workspace.path(), "generate"),
            vec!["claude-opus-4-6"]
        );
    }

    /// gap-853b31: `POST /api/plans/{id}/revise` revises with the planner model
    /// too.
    #[tokio::test]
    async fn revision_plans_with_the_authoring_planner_model() {
        let workspace = planner_workspace();
        let plan_dir = workspace.path().join("plans").join("demo");
        std::fs::create_dir_all(&plan_dir).expect("create plan dir");
        std::fs::write(plan_dir.join("tasks.toml"), DEMO_PLAN).expect("write tasks.toml");
        std::fs::write(plan_dir.join("plan.md"), "# demo\n").expect("write plan.md");
        let hub = SharedStateHub::new_in_process();

        let revision = runtime_on(&hub)
            .revise_plan(workspace.path(), "demo", "Keep the plan as it is.")
            .await
            .expect("revise plan")
            .expect("plan exists");

        assert!(revision.revised, "{:?}", revision.validation);
        assert_eq!(
            logged_models(workspace.path(), "revise"),
            vec!["claude-opus-4-6"]
        );
    }
}

#[cfg(all(test, unix))]
mod tests_provider_failover {
    use std::os::unix::fs::PermissionsExt;

    use roko_core::agent::ProviderKind;
    use roko_core::config::schema::{ModelProfile, ProviderConfig};
    use roko_learn::provider_health::ProviderHealthRegistry;

    use super::*;

    /// A fake Claude CLI `dir/name` that appends a line to `dir/name.calls`,
    /// prints `output` and exits with `status`.
    fn fake_claude(dir: &Path, name: &str, output: &str, status: i32) -> PathBuf {
        let script = dir.join(name);
        let calls = dir.join(format!("{name}.calls"));
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ncat >/dev/null\necho call >> '{}'\ncat <<'JSON'\n{output}\nJSON\n\
                 exit {status}\n",
                calls.display()
            ),
        )
        .expect("write fake provider");
        let mut permissions = std::fs::metadata(&script)
            .expect("fake provider metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).expect("make fake provider executable");
        script
    }

    fn calls(dir: &Path, name: &str) -> usize {
        std::fs::read_to_string(dir.join(format!("{name}.calls")))
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// The answer of the backup provider.
    const ANSWER: &str = "answered by the backup provider";

    /// A workspace with model `primary` on `limited-cli`, a fake Claude CLI out
    /// of usage, and a second Claude CLI provider, `backup-cli`, that answers
    /// with [`ANSWER`]. A key in the environment would synthesize an
    /// `anthropic` provider of the same family, so `[routing]` disables it.
    fn failover_workspace() -> (tempfile::TempDir, Config) {
        let workspace = tempfile::tempdir().expect("workspace");
        let dir = workspace.path();
        let refusal = serde_json::json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "total_cost_usd": 0,
            "result": "You’ve hit your session limit · resets 4pm (Europe/Berlin)",
        });
        let assistant = serde_json::json!({
            "type": "assistant",
            "message": {"content": [{"type": "text", "text": ANSWER}]},
        });
        let result = serde_json::json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "result": ANSWER,
            "model": "claude-sonnet-4-6",
            "total_cost_usd": 0.0,
            "usage": {"input_tokens": 10, "output_tokens": 5},
        });
        let limited = fake_claude(dir, "limited-claude", &refusal.to_string(), 1);
        let backup = fake_claude(dir, "backup-claude", &format!("{assistant}\n{result}"), 0);
        std::fs::write(
            dir.join("roko.toml"),
            "[routing]\ndisabled_providers = [\"anthropic\"]\n",
        )
        .expect("write roko.toml");
        let mut config = Config::default();
        for (id, script) in [("limited-cli", &limited), ("backup-cli", &backup)] {
            config.providers.insert(
                id.to_string(),
                ProviderConfig {
                    kind: ProviderKind::ClaudeCli,
                    command: Some(script.display().to_string()),
                    ..ProviderConfig::default()
                },
            );
        }
        config.models.insert(
            "primary".to_string(),
            ModelProfile {
                provider: "limited-cli".to_string(),
                slug: "claude-sonnet-4-6".to_string(),
                context_window: 200_000,
                ..ModelProfile::default()
            },
        );
        config.agent.model = Some("primary".to_string());
        (workspace, config)
    }

    fn persisted_health(dir: &Path) -> ProviderHealthRegistry {
        ProviderHealthRegistry::load_or_new(
            &dir.join(".roko").join("learn").join("provider-health.json"),
        )
    }

    /// gap-28ceb9: a serve prompt whose planned model's provider is out of
    /// usage runs on the same slug on another provider of its family in the
    /// same call, as Graph runs fail over, and the refusing provider stays
    /// quarantined in the persisted health registry until its reset.
    #[tokio::test]
    async fn a_one_shot_prompt_fails_over_from_an_exhausted_provider() {
        let (workspace, config) = failover_workspace();
        let dir = workspace.path();

        let dispatched = dispatch_bench_prompt(dir, &config, "Say hello.", None)
            .await
            .expect("the backup provider answers");

        assert!(dispatched.text.contains(ANSWER), "{}", dispatched.text);
        assert_eq!(calls(dir, "limited-claude"), 1);
        assert!(calls(dir, "backup-claude") >= 1);
        let health = persisted_health(dir);
        assert!(!health.is_available("limited-cli"));
        assert!(health.is_available("backup-cli"));
    }

    /// An explicit model pins the prompt: its provider's exhaustion fails it,
    /// says so, and still quarantines the provider.
    #[tokio::test]
    async fn a_pinned_one_shot_prompt_does_not_fail_over() {
        let (workspace, config) = failover_workspace();
        let dir = workspace.path();

        let error = dispatch_bench_prompt(dir, &config, "Say hello.", Some("primary"))
            .await
            .err()
            .expect("the pinned model is out of usage");

        let message = format!("{error:#}");
        assert!(message.contains("pinned"), "{message}");
        assert_eq!(calls(dir, "backup-claude"), 0);
        assert!(!persisted_health(dir).is_available("limited-cli"));
    }

    /// 9319: a one-shot prompt whose provider answers ends with no gate
    /// result, so its verdict is `unverified`: the answer alone is not a pass.
    #[tokio::test]
    async fn one_shot_prompt_without_gates_is_unverified() {
        let (workspace, mut config) = failover_workspace();
        let dir = workspace.path();
        // The prompt's model runs on the provider that answers.
        let primary = config.models.get_mut("primary").expect("primary model");
        primary.provider = "backup-cli".to_string();
        let runtime = RokoCliRuntime::new(config, RepoRegistry::default());

        let result = runtime
            .run_once(dir, "Say hello.")
            .await
            .expect("one-shot run");

        let output = result.output_text.as_deref().unwrap_or_default();
        assert!(output.contains(ANSWER), "{output}");
        assert!(result.success, "the provider answered");
        assert!(result.gate_results.is_empty());
        assert_eq!(result.verdict(), roko_serve::state::RunState::Unverified);
    }
}
