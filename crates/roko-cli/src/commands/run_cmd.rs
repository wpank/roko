//! `roko run`: run a prompt, or a plan directory, through the Graph engine.
//!
//! `roko run` is the one entry point for work. `roko do` and the PRD pipeline
//! (`roko prd`) were folded into it on 2026-10-02 (tmp/workflow-audit), and
//! `roko develop` is gone: a prompt either runs as one checked task or becomes
//! a plan, and a plan directory runs as `roko plan run` runs it.
//!
//! ## Routes
//!
//! Two checks on the input come first; the rest is the pure
//! [`resolve_run_route`], table-tested below.
//!
//! | Input                              | Route                                         |
//! |------------------------------------|-----------------------------------------------|
//! | a plan directory (`plans/<slug>`)  | run it as `roko plan run <dir>` does          |
//! | one word that names `plans/<word>` | print `roko run plans/<word>`; run nothing    |
//! | `--serve` / `--share`              | one task, with the HTTP control plane         |
//! | prompt sized trivial               | one task at the `mechanical` tier             |
//! | prompt sized simple                | one task at the `focused` tier                |
//! | prompt sized standard or complex   | write a plan from the prompt, then run it     |
//! | `--plan`                           | write a plan; on a terminal show it and ask   |
//! | `--plan --dry-run`                 | write the plan and stop                       |
//! | `--dry-run`                        | print the route; run nothing                  |
//!
//! `--complexity` replaces the detected size. `roko run` does not route by
//! intent: a question is a prompt like any other (`roko think` and
//! `roko research` answer questions).

use crate::*;
use roko_core::TaskDomain;
use roko_core::config::schema::RokoConfig;
use roko_gate::PlanComplexity;
use std::path::{Path, PathBuf};

use super::plan::PlanCmd;

// ─── Routing types ──────────────────────────────────────────────────────

/// Resolved route for a prompt given to `roko run`.
///
/// Each variant maps to one row of the routing table. The resolver is pure:
/// no I/O, no config loading, no filesystem probing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunRoute {
    /// One task at the `mechanical` tier (`mechanical@1`).
    Mechanical,
    /// One task at the `focused` tier (`focused@1`).
    Focused,
    /// Write a plan from the prompt, then run it.
    PromptPlan,
    /// `--dry-run` without `--plan`: print the route, run nothing.
    DryRun {
        /// The route that would run.
        inner: Box<RunRoute>,
    },
}

impl RunRoute {
    /// Canonical template name for display in previews.
    #[must_use]
    pub fn template_name(&self) -> &'static str {
        match self {
            Self::Mechanical => "mechanical@1",
            Self::Focused => "focused@1",
            Self::PromptPlan => "prompt-plan",
            Self::DryRun { inner } => inner.template_name(),
        }
    }

    /// Estimated cost band for display in previews.
    #[must_use]
    pub fn cost_band(&self) -> &'static str {
        match self {
            Self::Mechanical => "<$0.01",
            Self::Focused => "$0.01-$0.05",
            Self::PromptPlan => "$0.05-$0.25",
            Self::DryRun { inner } => inner.cost_band(),
        }
    }

    /// Human-readable pipeline description.
    #[must_use]
    pub fn pipeline_description(&self) -> &'static str {
        match self {
            Self::Mechanical => "single agent (mechanical)",
            Self::Focused => "single agent (focused)",
            Self::PromptPlan => "generate plan -> execute",
            Self::DryRun { inner } => inner.pipeline_description(),
        }
    }
}

/// Inputs to the pure routing resolver.
#[derive(Debug, Clone)]
pub struct RunRouteInput {
    /// Detected or forced size of the prompt.
    pub complexity: PlanComplexity,
    /// Whether `--plan` was passed.
    pub plan_flag: bool,
    /// Whether the route is only to be printed (`--dry-run` without `--plan`).
    pub dry_preview: bool,
}

/// Pure routing resolver: maps [`RunRouteInput`] to a [`RunRoute`].
///
/// `--plan` always plans. Otherwise trivial and simple prompts run as one
/// task, standard and complex ones get a plan first.
#[must_use]
pub fn resolve_run_route(input: &RunRouteInput) -> RunRoute {
    let base = if input.plan_flag {
        RunRoute::PromptPlan
    } else {
        match input.complexity {
            PlanComplexity::Trivial => RunRoute::Mechanical,
            PlanComplexity::Simple => RunRoute::Focused,
            PlanComplexity::Standard | PlanComplexity::Complex => RunRoute::PromptPlan,
        }
    };
    if input.dry_preview {
        return RunRoute::DryRun {
            inner: Box::new(base),
        };
    }
    base
}

/// `roko run`'s options, as clap parses them: the prompt or plan directory
/// and the flags of either kind of run.
#[derive(Debug, Clone, Default, clap::Args)]
pub(crate) struct RunArgs {
    /// The prompt (quote it), or a plan directory such as `plans/<slug>`.
    #[arg(value_name = "PROMPT_OR_PLAN", required = true, num_args = 1..)]
    pub(crate) prompt: Vec<String>,
    /// Write a plan before running, whatever the prompt's size.
    #[arg(long)]
    pub(crate) plan: bool,
    /// Run nothing: show how the prompt would run, or with `--plan` write
    /// the plan and stop. With a plan directory, preview the plan.
    #[arg(long)]
    pub(crate) dry_run: bool,
    /// Run a `--plan` plan without asking first.
    #[arg(long, short = 'y')]
    pub(crate) yes: bool,
    /// Force the prompt's size instead of detecting it: trivial and simple
    /// run one task, standard and complex write a plan first.
    #[arg(long, value_enum)]
    pub(crate) complexity: Option<RunComplexity>,
    /// Additional context files, directories or globs for the planner.
    #[arg(long = "context", value_name = "PATH")]
    pub(crate) context: Vec<PathBuf>,
    /// Disable cascade routing for this run.
    #[arg(long)]
    pub(crate) no_cascade: bool,
    /// Start the HTTP control plane alongside the run (one task).
    #[arg(long)]
    pub(crate) serve: bool,
    /// Generate a shareable URL for the run (one task; starts serve if needed).
    #[arg(long)]
    pub(crate) share: bool,
    /// Override the provider for this run (e.g. anthropic, openai, ollama, moonshot).
    #[arg(long)]
    pub(crate) provider: Option<String>,
    /// Retries after a failed attempt of a task.
    #[arg(long)]
    pub(crate) max_retries: Option<u32>,
    /// The work domain of a one-task run (`code`, `research`, `docs`,
    /// `chain` or a custom label), which picks its tool policy and
    /// verifier pack. Default: the project's `default_domain`.
    #[arg(long, value_name = "LABEL")]
    pub(crate) domain: Option<String>,
    /// With a plan directory: archive old run state and start from scratch.
    #[arg(long)]
    pub(crate) fresh: bool,
    /// With a plan directory: resume from engine state, as `roko plan run
    /// --resume-plan` does (bare: the Graph checkpoints in `.roko/state/graph/`).
    #[arg(
        long = "resume-plan",
        value_name = "PATH",
        num_args = 0..=1,
        default_missing_value = ".roko/state/graph"
    )]
    pub(crate) resume_plan: Option<PathBuf>,
    /// Maximize mode for this run alone, as `roko plan run --no-holdout`
    /// sets it: no learning loop is withheld, no route explores and the
    /// spec gate holds no task out, though every decision is still
    /// logged (decision 4115).
    #[arg(long)]
    pub(crate) no_holdout: bool,
    /// Run no audits, as `roko plan run --no-audit` does: no green
    /// attempt is drawn for a deep audit, for this run alone, so audits
    /// spend nothing (decision 7103).
    #[arg(long)]
    pub(crate) no_audit: bool,
    /// With a plan directory: open the full-screen dashboard on a
    /// terminal instead of the live view, as `roko plan run --tui` does.
    #[arg(long)]
    pub(crate) tui: bool,
    #[command(flatten)]
    pub(crate) agent: AgentArgs,
}

/// Main entry point for `roko run`.
pub(crate) async fn cmd_run(cli: &Cli, args: RunArgs) -> Result<i32> {
    let workdir = resolve_workdir(cli);
    let input = args.prompt.join(" ").trim().to_string();
    let out = roko_cli::cli_output::CliOutput::new(cli.quiet);

    if input.is_empty() {
        out.error("the prompt is empty");
        out.step(
            "Usage",
            "roko run \"fix the bug\"   or   roko run plans/<slug>",
        );
        return Ok(EXIT_AGENT_FAILURE);
    }

    match plan_argument(&workdir, &input) {
        PlanArgument::Plan(plans_dir) => {
            return run_plan_dir(cli, plans_dir, &args).await;
        }
        PlanArgument::NoPlans(dir) => {
            out.error(&format!(
                "{} holds no plan: no tasks.toml in it or in a directory just below it",
                dir.display()
            ));
            out.step("Usage", "roko run plans/<slug> runs a plan; quote a prompt");
            return Ok(EXIT_AGENT_FAILURE);
        }
        PlanArgument::Missing(path) => {
            out.error(&format!("no such plan directory: {}", path.display()));
            out.step("Plans", "roko plan list");
            return Ok(EXIT_AGENT_FAILURE);
        }
        PlanArgument::Prompt => {}
    }
    if args.fresh || args.resume_plan.is_some() {
        out.error("--fresh and --resume-plan apply to a plan directory (roko run plans/<slug>)");
        return Ok(EXIT_AGENT_FAILURE);
    }

    // One word that names a plan: say how to run the plan instead of running
    // the word as a prompt, so a prompt never runs a plan by accident (#278).
    if !input.contains(char::is_whitespace)
        && let Some(plan_dir) = named_plan_dir(&workdir, &input)
    {
        out.step(
            "Plan found",
            &format!("\"{input}\" names the plan at {}", plan_dir.display()),
        );
        out.step(
            "Run with",
            &format!("roko run {}", display_path(&workdir, &plan_dir)),
        );
        return Ok(EXIT_SUCCESS);
    }

    if args.serve || args.share {
        if args.plan || args.dry_run {
            out.error(
                "--serve and --share run the prompt as one task; they do not combine with \
                 --plan or --dry-run",
            );
            return Ok(EXIT_AGENT_FAILURE);
        }
        return run_with_control_plane(
            cli,
            &args.agent,
            input,
            args.serve,
            args.share,
            args.provider,
            args.max_retries,
            args.domain.as_deref().and_then(TaskDomain::from_label),
            args.no_holdout,
            args.no_audit,
        )
        .await;
    }

    let preview_config = load_resolved_config(&workdir)
        .map(|resolved| resolved.config)
        .unwrap_or_default();
    let forced = args.complexity.is_some();
    // `--plan` plans whatever the size, so the prompt is not sized for it.
    let complexity = match args.complexity.map(RunComplexity::into_plan_complexity) {
        Some(complexity) => complexity,
        None if args.plan => PlanComplexity::Standard,
        None => {
            let scope_config = scope_model_config_from_cli_config(&preview_config);
            roko_cli::scope_resolver::ScopeResolver::resolve(&input, &scope_config).await
        }
    };

    let route = resolve_run_route(&RunRouteInput {
        complexity,
        plan_flag: args.plan,
        dry_preview: args.dry_run && !args.plan,
    });

    tracing::info!(
        ?route,
        template = route.template_name(),
        cost_band = route.cost_band(),
        pipeline = route.pipeline_description(),
        complexity_forced = forced,
        plan_flag = args.plan,
        "resolved run route (#278 deterministic template routing)"
    );

    if let RunRoute::DryRun { ref inner } = route {
        print_run_preview(&input, complexity, forced, &args, &preview_config, inner);
        return Ok(EXIT_SUCCESS);
    }

    // A run owns the runner slot for its whole lifetime, plan generation
    // included. Read-only commands with shared workspace locks coexist.
    let _lock = roko_cli::workspace_lock::acquire_runner_lock(
        roko_fs::RokoLayout::for_project(&workdir).root(),
    )?;

    match route {
        RunRoute::Mechanical | RunRoute::Focused => {
            run_one_task(cli, &workdir, &input, complexity, forced, &args).await
        }
        RunRoute::PromptPlan => {
            run_prompt_plan(cli, &workdir, &input, complexity, forced, &args).await
        }
        RunRoute::DryRun { .. } => unreachable!("dry-run routes return above"),
    }
}

// ─── Plan directories ───────────────────────────────────────────────────

/// What the positional argument of `roko run` names.
#[derive(Debug, PartialEq, Eq)]
enum PlanArgument {
    /// A plan directory, or a directory of plans, to run.
    Plan(PathBuf),
    /// An existing directory that holds no plan.
    NoPlans(PathBuf),
    /// One word written as a path (`plans/x`, `./x`, `x/tasks.toml`) that
    /// does not exist.
    Missing(PathBuf),
    /// Prompt text.
    Prompt,
}

/// Read `input` as a path when it is one word naming an existing directory
/// (relative to `workdir`, or absolute) or a `tasks.toml` file. A directory
/// is a plan when it holds a `tasks.toml`, or when a directory just below it
/// does (`plans/`, a plan set). One word written as a path that does not
/// exist is reported as missing rather than run as a prompt.
fn plan_argument(workdir: &Path, input: &str) -> PlanArgument {
    if input.contains(char::is_whitespace) {
        return PlanArgument::Prompt;
    }
    let raw = Path::new(input);
    let path = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        workdir.join(raw)
    };
    if path.is_file() && path.file_name().is_some_and(|name| name == "tasks.toml") {
        return path.parent().map_or(PlanArgument::Prompt, |dir| {
            PlanArgument::Plan(dir.to_path_buf())
        });
    }
    if path.is_dir() {
        return if holds_plan(&path) {
            PlanArgument::Plan(path)
        } else {
            PlanArgument::NoPlans(path)
        };
    }
    let looks_like_path = input.contains('/') || input.ends_with("tasks.toml");
    if looks_like_path {
        PlanArgument::Missing(path)
    } else {
        PlanArgument::Prompt
    }
}

/// Whether `dir` holds a `tasks.toml`, or a directory just below it does.
fn holds_plan(dir: &Path) -> bool {
    if dir.join("tasks.toml").is_file() {
        return true;
    }
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| entry.path().join("tasks.toml").is_file())
}

/// The plan directory a single `word` names, in the workspace plans
/// directory (`plans/<word>`) or the legacy `.roko/plans/<word>`.
fn named_plan_dir(workdir: &Path, word: &str) -> Option<PathBuf> {
    [
        workdir.join("plans").join(word),
        roko_fs::RokoLayout::for_project(&workdir)
            .plans_dir()
            .join(word),
    ]
    .into_iter()
    .find(|dir| dir.join("tasks.toml").is_file())
}

/// `path` relative to `workdir` when it lies inside it, for hints.
fn display_path(workdir: &Path, path: &Path) -> String {
    path.strip_prefix(workdir)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Run a plan directory as `roko plan run <dir>` runs it, with the plan-run
/// options `roko run` shares (`--dry-run`, `--fresh`, `--resume-plan`,
/// `--max-retries`). The options that only mean something for a prompt are
/// refused.
async fn run_plan_dir(cli: &Cli, plans_dir: PathBuf, args: &RunArgs) -> Result<i32> {
    let prompt_only: Vec<&str> = [
        (args.plan, "--plan"),
        (args.yes, "--yes"),
        (args.complexity.is_some(), "--complexity"),
        (!args.context.is_empty(), "--context"),
        (args.no_cascade, "--no-cascade"),
        (args.provider.is_some(), "--provider"),
        (args.serve, "--serve"),
        (args.share, "--share"),
    ]
    .into_iter()
    .filter_map(|(set, flag)| set.then_some(flag))
    .collect();
    if !prompt_only.is_empty() {
        let out = roko_cli::cli_output::CliOutput::new(cli.quiet);
        out.error(&format!(
            "{} only applies to a prompt, not to a plan directory",
            prompt_only.join(", ")
        ));
        out.step(
            "Options",
            "roko plan run --help lists every plan-run option",
        );
        return Ok(EXIT_AGENT_FAILURE);
    }

    // Neither worktree flag: the run follows `[runner] worktree_per_task`,
    // resolved as `roko plan run` resolves it (backlog 3112). A plan run
    // started this way learns as usual (2219: `--frozen-learning` is a `plan
    // run` flag).
    let plan_cmd = PlanCmd::Run(super::plan::PlanRunArgs {
        resume_plan: args.resume_plan.clone(),
        tui: args.tui,
        max_retries: args.max_retries,
        dry_run: args.dry_run,
        fresh: args.fresh,
        no_holdout: args.no_holdout,
        no_audit: args.no_audit,
        ..super::plan::PlanRunArgs::for_plans(plans_dir)
    });
    // Leaves the operator checkout as it found it: `roko plan run` does not
    // rebuild the plan indexes after a run that succeeds (1222, bug-26935e),
    // and this is the same run, so it does not either.
    super::plan::cmd_plan(cli, plan_cmd).await
}

// ─── One task: a one-task plan through the Graph engine ─────────────────

async fn run_one_task(
    cli: &Cli,
    workdir: &Path,
    prompt: &str,
    complexity: PlanComplexity,
    forced: bool,
    args: &RunArgs,
) -> Result<i32> {
    let tier = workflow_template_for_complexity(complexity);
    // The run view's header names the run by its request (gap-2c87f0); the
    // size it was given is detail.
    tracing::info!(
        complexity = complexity_label(complexity),
        sized = if forced { "forced" } else { "auto-detected" },
        "roko run: one checked task"
    );

    prepare_runtime_hooks(workdir, cli.quiet);

    let overrides = roko_cli::run::CliOverrides {
        model: cli.model.clone(),
        role: args.agent.role.clone(),
        provider: args.provider.clone(),
        cascade_enabled: Some(!args.no_cascade),
        effort: args.agent.effort.map(|e| e.to_string()),
    };

    tracing::debug!(
        complexity = complexity_label(complexity),
        tier,
        cascade_enabled = !args.no_cascade,
        engine = "graph",
        "dispatching roko run as a one-task Graph plan"
    );

    let result = roko_cli::run::run_prompt(roko_cli::run::PromptRun {
        prompt,
        workdir,
        tier,
        overrides: &overrides,
        max_retries: args.max_retries,
        quiet: cli.quiet || cli.json,
        state_hub: None,
        run_id: None,
        cancel: None,
        domain: args.domain.as_deref().and_then(TaskDomain::from_label),
        max_usd: None,
        origin: roko_serve::runtime::RunOrigin::Cli,
        no_holdout: args.no_holdout,
        no_audit: args.no_audit,
        live_agent_output: roko_cli::graph_task_dispatch::LiveAgentOutput::for_local_run(workdir),
        title: None,
    })
    .await;

    handle_workflow_result(cli, result)
}

// ─── Plan: write a plan from the prompt, then run it ────────────────────

async fn run_prompt_plan(
    cli: &Cli,
    workdir: &Path,
    prompt: &str,
    complexity: PlanComplexity,
    forced: bool,
    args: &RunArgs,
) -> Result<i32> {
    use anyhow::Context as _;

    let out = roko_cli::cli_output::CliOutput::new(cli.quiet);
    // A request sized for a plan says why it gets one only in the log; the
    // view's header says it is writing a plan first (gap-3436e7).
    tracing::info!(
        complexity = complexity_label(complexity),
        forced,
        planned_by_flag = args.plan,
        "roko run writes a plan first"
    );

    prepare_runtime_hooks(workdir, cli.quiet);

    let model_key = roko_cli::model_selection::resolve_planner_model(
        workdir,
        cli.model.clone(),
        "roko run (plan)",
    )?;

    preflight_planner(workdir, &model_key)?;
    let context_block = context_block(workdir, &args.context);
    // Only `--dry-run` leaves the plan for a person to review before it runs.
    let unattended = !args.dry_run;
    // gap-3436e7: the writing shows in the run view's style, and the
    // generator prints nothing of its own; `--quiet` and `--json` show none.
    let style = roko_cli::term_style::Style::stderr();
    let view = (!cli.quiet && !cli.json).then(|| {
        roko_cli::plan_write_view::PlanWriteView::start(
            &write_header(workdir, prompt, &model_key),
            style,
        )
    });
    let written = generate_prompt_plan(
        workdir,
        prompt,
        &model_key,
        args.agent.effort,
        &context_block,
        unattended,
        view.as_ref()
            .map(roko_cli::plan_write_view::PlanWriteView::sink),
    )
    .await
    .and_then(|(generated, spent)| {
        let plans = roko_cli::runner::plan_loader::load_plans(&generated)
            .with_context(|| format!("load the plan written in {}", generated.display()))?;
        if plans.is_empty() {
            anyhow::bail!(
                "the plan written in {} has no tasks to run",
                generated.display()
            );
        }
        Ok((generated, spent, plans))
    });
    let (generated, spent, plans) = match written {
        Ok(written) => written,
        Err(error) => {
            match view {
                Some(view) => {
                    view.finish(&roko_cli::plan_write_view::failed_lines(
                        &error, prompt, style,
                    ));
                }
                None => out.error(&format!("Plan generation failed: {error:#}")),
            }
            return Ok(EXIT_AGENT_FAILURE);
        }
    };
    let run_hint = format!("roko run {}", display_path(workdir, &generated));
    // The plans index lists the new plan, as after `roko plan generate`.
    roko_cli::index::rebuild_all(workdir)?;

    if let Some(view) = view {
        let written = roko_cli::plan_write_view::WrittenPlan::of(
            &plans[0].tasks,
            display_path(workdir, &generated),
        );
        let mut lines =
            roko_cli::plan_write_view::written_lines(&written, view.elapsed(), spent, style);
        if args.dry_run {
            lines.extend(roko_cli::term_style::next_lines(style, &run_hint));
        }
        view.finish(&lines);
    }
    if args.dry_run {
        return Ok(EXIT_SUCCESS);
    }

    if args.plan && !confirm_plan_run(cli, args.yes, style)? {
        if !cli.quiet {
            eprintln!("{}", kept_plan_lines(style, &run_hint).join("\n"));
        }
        return Ok(EXIT_SUCCESS);
    }

    if args.provider.is_some() {
        out.warning(
            "--provider applies to one-task runs; the plan's tasks use the providers their \
             models route to",
        );
    }
    // The run's own view follows the plan's, a blank line apart.
    if !cli.quiet && !cli.json {
        eprintln!();
    }

    let code = run_plan_execution(
        cli,
        workdir,
        &generated,
        args.agent.effort,
        args.no_cascade,
        args.max_retries,
        args.no_holdout,
        args.no_audit,
    )
    .await?;
    // Leaves the operator checkout as it found it: the run's results go to
    // the plan branch and `.roko/`, not to a rebuilt `plans/INDEX.md` (bug-26935e).
    Ok(code)
}

/// Pre-flight for writing a plan: the planner model's provider can be used.
/// A roko.toml that does not parse is reported and the defaults used.
fn preflight_planner(workdir: &Path, model_key: &str) -> Result<()> {
    let run_config: RokoConfig = std::fs::read_to_string(workdir.join("roko.toml"))
        .ok()
        .and_then(|s| match RokoConfig::from_toml(&s) {
            Ok(cfg) => Some(cfg),
            Err(e) => {
                tracing::warn!(
                    path = %workdir.join("roko.toml").display(),
                    error = %e,
                    "roko.toml parse error; using default config. Run `roko config validate` to fix."
                );
                None
            }
        })
        .unwrap_or_default();
    preflight_provider_for_model(&run_config, model_key)
}

/// `--context` files for the planner, as one `<context>` block within the
/// loader's budget; empty without any.
pub(crate) fn context_block(workdir: &Path, context: &[PathBuf]) -> String {
    if context.is_empty() {
        return String::new();
    }
    let loaded = roko_cli::context_loader::load_context_files(
        context,
        roko_cli::context_loader::DEFAULT_BUDGET,
        workdir,
    );
    if loaded.is_empty() {
        String::new()
    } else {
        format!("<context>\n{loaded}</context>")
    }
}

/// What a declined `--plan` run says: the plan is kept, and Next runs it.
fn kept_plan_lines(style: roko_cli::term_style::Style, run_hint: &str) -> Vec<String> {
    let mut lines = vec![format!(
        "  {}",
        style.paint(
            roko_cli::term_style::Role::Dim,
            "The plan is kept; nothing ran."
        )
    )];
    lines.extend(roko_cli::term_style::next_lines(style, run_hint));
    lines
}

/// On a terminal, ask whether to run the plan `--plan` wrote, which the
/// view has shown (gap-3436e7). `--yes`, `--json`, or input that is not a
/// terminal run it without asking; end of input keeps the plan without
/// running it.
fn confirm_plan_run(cli: &Cli, yes: bool, style: roko_cli::term_style::Style) -> Result<bool> {
    use std::io::{BufRead, Write};

    if yes || cli.json || !roko_cli::stdin_is_tty() {
        return Ok(true);
    }
    let mut err = std::io::stderr().lock();
    write!(err, "{}", roko_cli::plan_write_view::question(style))?;
    err.flush()?;
    drop(err);

    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer)? == 0 {
        return Ok(false);
    }
    Ok(plan_answer_runs(&answer))
}

/// Whether an answer to "Run it now? [Y/n]" means yes: empty (the default),
/// `y` or `yes`, in any case.
fn plan_answer_runs(answer: &str) -> bool {
    matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "" | "y" | "yes"
    )
}

// ─── Shared: execute a plan directory through the Graph engine ──────────

async fn run_plan_execution(
    cli: &Cli,
    workdir: &Path,
    plans_dir: &Path,
    effort: Option<Effort>,
    no_cascade: bool,
    max_retries: Option<u32>,
    no_holdout: bool,
    no_audit: bool,
) -> Result<i32> {
    use roko_cli::graph_execution::plan_runner::{
        PlanRunInterruptHandle, install_plan_run_signal_handlers, run_graph_plan,
    };

    let out = roko_cli::cli_output::CliOutput::new(cli.quiet);

    // Load and verify plans exist.
    let plans = roko_cli::runner::plan_loader::load_plans(plans_dir)?;
    if plans.is_empty() {
        out.error(&format!("No plans found at {}", plans_dir.display()));
        return Ok(EXIT_AGENT_FAILURE);
    }

    // Scaffold missing crates if needed.
    let scaffolded = roko_cli::runner::plan_loader::scaffold_missing_crates(workdir, &plans)?;
    if !scaffolded.is_empty() {
        out.step(
            "Scaffolded",
            &format!(
                "{} new crate(s): {}",
                scaffolded.len(),
                scaffolded.join(", ")
            ),
        );
    }

    // SIGINT, SIGTERM and SIGHUP stop the run gracefully (cancel, finalize
    // checkpoints, exit 130, 143 or 129) for as long as the guard lives. The
    // Graph engine prints the run summary itself: one JSON document with
    // --json, else a line.
    let interrupt = PlanRunInterruptHandle::default();
    let _signals = install_plan_run_signal_handlers(interrupt.clone())?;
    use roko_cli::graph_execution::{GraphPlanRunParams, RunOutput, RunSwitches, WorktreeMode};
    run_graph_plan(GraphPlanRunParams {
        // Inline progress on stderr; `roko dashboard` is the TUI. Each plan
        // runs its own `max_parallel`, as `roko plan run` defaults to.
        output: RunOutput {
            quiet: cli.quiet,
            json: cli.json,
            ..RunOutput::default()
        },
        max_retries,
        cli_model_override: cli.model.clone(),
        // `[runner] worktree_per_task`, as `roko plan run` resolves it with no
        // flag (backlog 3113); the run then ends with the merge hint.
        worktrees: WorktreeMode::resolve(None, workdir),
        interrupt: Some(interrupt),
        live_agent_output: roko_cli::graph_task_dispatch::LiveAgentOutput::for_local_run(workdir),
        effort: effort.map(|effort| effort.to_string()),
        no_cascade,
        switches: RunSwitches {
            no_holdout,
            no_audit,
            ..RunSwitches::default()
        },
        ..GraphPlanRunParams::new(plans_dir, workdir)
    })
    .await
}

/// The header `roko run --plan` writes its plan under: the request, the
/// planner's plain name and the writing's cap (gap-3436e7).
fn write_header(
    workdir: &Path,
    prompt: &str,
    model_key: &str,
) -> roko_cli::plan_write_view::WriteHeader {
    let config = roko_core::config::loader::load_config_unified(workdir).ok();
    let model_names: std::collections::BTreeMap<String, String> = config
        .as_ref()
        .map(|config| {
            config
                .effective_models()
                .into_iter()
                .map(|(key, profile)| (key, profile.slug))
                .collect()
        })
        .unwrap_or_default();
    roko_cli::plan_write_view::WriteHeader {
        request: prompt.to_string(),
        model: Some(
            model_names
                .get(model_key)
                .cloned()
                .unwrap_or_else(|| model_key.to_string()),
        ),
        cap_usd: config.map(|config| config.authoring.max_generation_usd),
        model_names,
    }
}

/// Plan `prompt` with the one plan generator (gap-2623b2), which validates
/// the plan and writes it to the workspace plans directory; `context` follows
/// the prompt. Returns the new plan's directory, so `roko run` runs that plan
/// and no other plan beside it, and what writing it cost. An `unattended`
/// plan runs with nobody to answer its open questions (bug-7a08a8). The
/// generator prints nothing of its own; `progress` hears what it does
/// (gap-3436e7).
async fn generate_prompt_plan(
    workdir: &Path,
    prompt: &str,
    model_key: &str,
    effort: Option<Effort>,
    context: &str,
    unattended: bool,
    progress: Option<roko_cli::plan_generate::PlanProgressSink>,
) -> Result<(PathBuf, f64)> {
    let effort = effort.map(|e| e.to_string());
    let slug = roko_cli::plan_generate::slugify(prompt);
    let request = roko_cli::plan_generate::PlanRequest {
        context: Some(context),
        model: Some(model_key),
        effort: Some(effort.as_deref().unwrap_or("high")),
        unattended,
        progress,
        quiet: true,
        ..roko_cli::plan_generate::PlanRequest::new(
            roko_cli::plan_generate::PlanSource::Text {
                text: prompt,
                kind: "prompt",
            },
            &slug,
            workdir,
        )
    };
    let (plans_root, outcome) = roko_cli::plan_generate::generate_plan(request).await?;
    Ok((plans_root.join(&slug), outcome.cost_usd))
}

// ─── Preview / formatting helpers ───────────────────────────────────────

fn print_run_preview(
    prompt: &str,
    complexity: PlanComplexity,
    forced: bool,
    args: &RunArgs,
    config: &Config,
    route: &RunRoute,
) {
    let gate_count = roko_cli::run::workflow_enabled_gate_names(&config.gates).len();

    println!("roko run");
    println!("prompt      : {}", truncate_for_preview(prompt, 80));
    println!(
        "complexity  : {} ({})",
        complexity_label(complexity),
        if forced {
            "forced"
        } else {
            "auto-detected, override with --complexity simple"
        }
    );
    println!("template    : {}", route.template_name());
    println!("pipeline    : {}", route.pipeline_description());
    println!("cost        : {}", route.cost_band());
    println!("gates       : {gate_count}");
    println!(
        "cascade     : {}",
        if args.no_cascade {
            "disabled"
        } else {
            "enabled"
        }
    );
    println!("execution   : skipped");
}

fn handle_workflow_result(
    cli: &Cli,
    result: anyhow::Result<roko_runtime::run_report::WorkflowRunReport>,
) -> Result<i32> {
    match result {
        Ok(report) => {
            // In text the run printed its own summary (gap-2c87f0).
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            }

            if report.success {
                Ok(EXIT_SUCCESS)
            } else {
                Ok(EXIT_AGENT_FAILURE)
            }
        }
        Err(error) => {
            let out = roko_cli::cli_output::CliOutput::new(cli.quiet);
            out.error(&format!("roko run failed: {error:#}"));
            Ok(EXIT_AGENT_FAILURE)
        }
    }
}

/// Task tier a one-task route runs the prompt at.
pub(crate) fn workflow_template_for_complexity(complexity: PlanComplexity) -> &'static str {
    match complexity {
        PlanComplexity::Trivial => "mechanical",
        PlanComplexity::Simple => "focused",
        PlanComplexity::Standard => "integrative",
        PlanComplexity::Complex => "architectural",
    }
}

fn complexity_label(complexity: PlanComplexity) -> &'static str {
    match complexity {
        PlanComplexity::Trivial => "trivial",
        PlanComplexity::Simple => "simple",
        PlanComplexity::Standard => "standard",
        PlanComplexity::Complex => "complex",
    }
}

fn truncate_for_preview(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let mut truncated = value
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect::<String>();
    truncated.push_str("...");
    truncated
}

fn scope_model_config_from_cli_config(config: &Config) -> RokoConfig {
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
    if let Some(model) = config.agent.model.clone() {
        model_config.agent.default_model = model;
    }
    model_config
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── complexity_label ───────────────────────────────────────────

    #[test]
    fn complexity_labels_are_stable() {
        assert_eq!(complexity_label(PlanComplexity::Trivial), "trivial");
        assert_eq!(complexity_label(PlanComplexity::Simple), "simple");
        assert_eq!(complexity_label(PlanComplexity::Standard), "standard");
        assert_eq!(complexity_label(PlanComplexity::Complex), "complex");
    }

    // ── workflow_template_for_complexity ────────────────────────────

    #[test]
    fn workflow_templates_follow_the_size() {
        assert_eq!(
            workflow_template_for_complexity(PlanComplexity::Trivial),
            "mechanical"
        );
        assert_eq!(
            workflow_template_for_complexity(PlanComplexity::Simple),
            "focused"
        );
        assert_eq!(
            workflow_template_for_complexity(PlanComplexity::Standard),
            "integrative"
        );
        assert_eq!(
            workflow_template_for_complexity(PlanComplexity::Complex),
            "architectural"
        );
    }

    // ── truncate_for_preview ───────────────────────────────────────

    #[test]
    fn truncate_short_string_unchanged() {
        assert_eq!(truncate_for_preview("hello", 80), "hello");
    }

    #[test]
    fn truncate_exact_boundary() {
        assert_eq!(truncate_for_preview("abcde", 5), "abcde");
    }

    #[test]
    fn truncate_over_limit_adds_ellipsis() {
        assert_eq!(truncate_for_preview("abcdefghij", 5), "abcd...");
    }

    #[test]
    fn truncate_empty_string() {
        assert_eq!(truncate_for_preview("", 10), "");
    }

    #[test]
    fn truncate_unicode() {
        // Unicode chars count by char, not byte.
        let emoji = "\u{1f600}\u{1f600}\u{1f600}\u{1f600}\u{1f600}"; // 5 emoji
        assert_eq!(truncate_for_preview(emoji, 5), emoji);
    }

    // ── resolve_run_route table-driven tests (#278) ──────────────

    fn route(complexity: PlanComplexity, plan: bool, dry: bool) -> RunRoute {
        resolve_run_route(&RunRouteInput {
            complexity,
            plan_flag: plan,
            dry_preview: dry,
        })
    }

    #[test]
    fn trivial_prompt_runs_one_mechanical_task() {
        let r = route(PlanComplexity::Trivial, false, false);
        assert_eq!(r, RunRoute::Mechanical);
        assert_eq!(r.template_name(), "mechanical@1");
    }

    #[test]
    fn simple_prompt_runs_one_focused_task() {
        let r = route(PlanComplexity::Simple, false, false);
        assert_eq!(r, RunRoute::Focused);
        assert_eq!(r.template_name(), "focused@1");
    }

    #[test]
    fn standard_and_complex_prompts_get_a_plan() {
        assert_eq!(
            route(PlanComplexity::Standard, false, false),
            RunRoute::PromptPlan
        );
        // Complex no longer drafts a PRD first: it plans from the prompt.
        assert_eq!(
            route(PlanComplexity::Complex, false, false),
            RunRoute::PromptPlan
        );
    }

    #[test]
    fn plan_flag_plans_whatever_the_size() {
        for complexity in [
            PlanComplexity::Trivial,
            PlanComplexity::Simple,
            PlanComplexity::Standard,
            PlanComplexity::Complex,
        ] {
            assert_eq!(route(complexity, true, false), RunRoute::PromptPlan);
        }
    }

    #[test]
    fn dry_run_wraps_the_route_and_delegates_its_names() {
        let r = route(PlanComplexity::Simple, false, true);
        assert_eq!(
            r,
            RunRoute::DryRun {
                inner: Box::new(RunRoute::Focused)
            }
        );
        assert_eq!(r.template_name(), "focused@1");
        assert_eq!(r.cost_band(), "$0.01-$0.05");
        assert_eq!(r.pipeline_description(), "single agent (focused)");
    }

    #[test]
    fn route_names_are_stable() {
        assert_eq!(RunRoute::Mechanical.cost_band(), "<$0.01");
        assert_eq!(RunRoute::PromptPlan.cost_band(), "$0.05-$0.25");
        assert_eq!(RunRoute::PromptPlan.template_name(), "prompt-plan");
        assert_eq!(
            RunRoute::PromptPlan.pipeline_description(),
            "generate plan -> execute"
        );
        assert_eq!(
            RunRoute::Mechanical.pipeline_description(),
            "single agent (mechanical)"
        );
    }

    // ── plan_argument ───────────────────────────────────────────────

    fn write_plan(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("tasks.toml"), "[meta]\nplan = \"p\"\n").unwrap();
    }

    #[test]
    fn a_plan_directory_runs_as_a_plan() {
        let tmp = tempfile::tempdir().unwrap();
        write_plan(&tmp.path().join("plans").join("add-login"));
        assert_eq!(
            plan_argument(tmp.path(), "plans/add-login"),
            PlanArgument::Plan(tmp.path().join("plans/add-login"))
        );
        // The plans root holds plans one level down.
        assert_eq!(
            plan_argument(tmp.path(), "plans"),
            PlanArgument::Plan(tmp.path().join("plans"))
        );
        // A tasks.toml path names its directory.
        assert_eq!(
            plan_argument(tmp.path(), "plans/add-login/tasks.toml"),
            PlanArgument::Plan(tmp.path().join("plans/add-login"))
        );
    }

    #[test]
    fn a_directory_without_plans_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        assert_eq!(
            plan_argument(tmp.path(), "src"),
            PlanArgument::NoPlans(tmp.path().join("src"))
        );
    }

    #[test]
    fn a_missing_path_is_not_run_as_a_prompt() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            plan_argument(tmp.path(), "plans/typo"),
            PlanArgument::Missing(tmp.path().join("plans/typo"))
        );
    }

    #[test]
    fn prompt_text_stays_a_prompt() {
        let tmp = tempfile::tempdir().unwrap();
        write_plan(&tmp.path().join("plans").join("login"));
        assert_eq!(
            plan_argument(tmp.path(), "fix the login bug"),
            PlanArgument::Prompt
        );
        // One word is a prompt unless it is a path; a plan it names is only
        // hinted at (named_plan_dir), never run.
        assert_eq!(plan_argument(tmp.path(), "refactor"), PlanArgument::Prompt);
        assert_eq!(
            named_plan_dir(tmp.path(), "login"),
            Some(tmp.path().join("plans").join("login"))
        );
        assert_eq!(named_plan_dir(tmp.path(), "refactor"), None);
    }

    #[test]
    fn plan_answers() {
        for yes in ["", "\n", "y", "Y\n", "yes", " YES "] {
            assert!(plan_answer_runs(yes), "{yes:?}");
        }
        for no in ["n", "no\n", "later", "q"] {
            assert!(!plan_answer_runs(no), "{no:?}");
        }
    }
}

// ─── --serve / --share: one task beside the HTTP control plane ──────────

/// `roko run --serve` / `--share`: run the prompt as one task with the HTTP
/// control plane beside it, publishing to the server's hub, and with
/// `--share` write a shareable record of the run.
async fn run_with_control_plane(
    cli: &Cli,
    agent: &AgentArgs,
    prompt: String,
    serve: bool,
    share: bool,
    provider: Option<String>,
    max_retries: Option<u32>,
    domain: Option<roko_core::TaskDomain>,
    no_holdout: bool,
    no_audit: bool,
) -> Result<i32> {
    // Build CLI overrides from clap-parsed args instead of re-parsing
    // process args or laundering through env vars.
    let overrides = roko_cli::run::CliOverrides {
        model: cli.model.clone(),
        role: agent.role.clone(),
        provider,
        cascade_enabled: None,
        effort: agent.effort.map(|e| e.to_string()),
    };

    let workdir = resolve_workdir(cli);
    prepare_runtime_hooks(&workdir, cli.quiet);
    let _lock = roko_cli::workspace_lock::acquire_workspace_lock(&workdir.join(".roko"))?;
    let mut config = resolve_config_for_workdir(cli, &workdir)?;
    apply_agent_args(&mut config, agent);

    // The plan run behind the prompt applies the plan, task, turn and daily
    // ceilings to every model call. `max_plan_usd` caps that plan alone: a
    // config that relied on it as a daily cap is told so once (bug-58ec32).
    roko_learn::spend_ceilings::warn_plan_cap_scope_once(
        &config.budget.core(),
        roko_learn::spend_ceilings::PlanCapScope::Day,
    );

    // Optionally start the HTTP control plane for external observability.
    // The run publishes to the server's hub, so API/SSE clients watch it live.
    let serve_hub =
        (serve || share).then(|| roko_serve::state::AppState::state_hub_for_workdir(&workdir));
    let server_guard = match serve_hub.clone() {
        Some(state_hub) => Some(start_control_plane(cli, &workdir, &config, state_hub).await?),
        None => None,
    };

    // The prompt runs as one task at the tier its classified scope maps to.
    let tier = crate::commands::run_cmd::workflow_template_for_complexity(
        roko_cli::scope_resolver::ScopeResolver::classify_prompt_complexity(&prompt),
    );

    let result = roko_cli::run::run_prompt(roko_cli::run::PromptRun {
        prompt: &prompt,
        workdir: &workdir,
        tier,
        overrides: &overrides,
        max_retries,
        quiet: cli.quiet || cli.json,
        state_hub: serve_hub,
        run_id: None,
        cancel: None,
        domain,
        max_usd: None,
        origin: roko_serve::runtime::RunOrigin::Cli,
        no_holdout,
        no_audit,
        // The server this command started, if any, decides as for its own
        // runs (gap-5fda00).
        live_agent_output: server_guard.as_ref().map_or_else(
            || roko_cli::graph_task_dispatch::LiveAgentOutput::for_local_run(&workdir),
            |(state, _)| state.effective_live_agent_output().into(),
        ),
        title: None,
    })
    .await;

    // Shut down the HTTP server if it was started.
    if let Some((state, handle)) = server_guard {
        state.cancel.cancel();
        let _ = handle.await;
    }

    match result {
        Ok(report) => {
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else if !cli.quiet {
                roko_cli::run::print_workflow_run_report(&workdir, &prompt, tier, &report);
            }

            if !report.success {
                log_failed_run(&report);
            }

            if share
                && let Err(err) = roko_cli::run::write_shared_workflow_run(
                    &workdir,
                    &prompt,
                    &config.agent.command,
                    &config.prompt.role,
                    &report,
                )
                && !cli.quiet
            {
                tracing::warn!(error = %err, "share failed");
            }

            if report.success {
                Ok(EXIT_SUCCESS)
            } else {
                Ok(EXIT_AGENT_FAILURE)
            }
        }
        Err(e) => {
            if !cli.quiet {
                tracing::error!(error = %e, "roko run failed");
            }
            Ok(EXIT_AGENT_FAILURE)
        }
    }
}

/// The HTTP control plane `roko run --serve` starts beside its run, on the
/// run's hub, so API and SSE clients watch it live. The runtime and the
/// server share one MetricRegistry, so /metrics shows the run's counters
/// (E09-T03).
async fn start_control_plane(
    cli: &Cli,
    workdir: &Path,
    config: &Config,
    state_hub: roko_runtime::SharedStateHub,
) -> Result<(
    std::sync::Arc<roko_serve::state::AppState>,
    tokio::task::JoinHandle<anyhow::Result<()>>,
)> {
    let repo_registry = RepoRegistry::load(config, workdir).unwrap_or_default();
    let metrics = std::sync::Arc::new(roko_core::obs::metrics::MetricRegistry::new());
    let runtime = roko_cli::serve_runtime::RokoCliRuntime::new_with_state_hub_and_metrics(
        config.clone(),
        repo_registry,
        state_hub.clone(),
        Some(std::sync::Arc::clone(&metrics)),
    );
    runtime.prepare_workspace_extensions(workdir).await?;
    let runtime = runtime.into_arc();
    let roko_config = roko_core::config::loader::load_config_unified(workdir)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let server_config =
        roko_serve::ServerBuildConfig::new(workdir.to_path_buf(), runtime, roko_config, None, None)
            .with_state_hub(state_hub)
            .with_metrics(metrics);
    let (state, handle) = roko_serve::ServerBuilder::new(server_config)
        .start_background()
        .await?;
    if !cli.quiet {
        tracing::info!("HTTP server started on :6677");
    }
    Ok((state, handle))
}

/// Log how a failed `roko run --serve` run ended, with where to look next.
fn log_failed_run(report: &roko_runtime::run_report::WorkflowRunReport) {
    match roko_cli::run::workflow_report_outcome(report) {
        Some(roko_core::WorkflowOutcome::Halted { reason }) => {
            tracing::error!(
                %reason,
                "workflow halted; check logs at .roko/roko.log or run `roko doctor`"
            );
        }
        Some(roko_core::WorkflowOutcome::Cancelled) => {
            tracing::warn!("workflow cancelled; resume with: roko plan run <dir> --resume-plan");
        }
        Some(roko_core::WorkflowOutcome::Success { .. }) | None => {
            tracing::error!("workflow failed; check logs at .roko/roko.log or run `roko doctor`");
        }
    }
}

/// Check that configured providers have their API keys set and CLI binaries on
/// PATH. Returns an error with an actionable message on the first failure.
///
/// Only providers that have at least one of `api_key_env` or `command` set are
/// checked — providers with neither are silently skipped (local/mock providers).
/// Check that the provider for a specific model has its API key set and CLI
/// binary on PATH. Skips credential checks for local providers (empty
/// `api_key_env`).
fn preflight_provider_for_model(config: &RokoConfig, model_key: &str) -> anyhow::Result<()> {
    let model = config.models.get(model_key);
    if model.is_none() {
        // Builtin registry fallback: the model isn't in roko.toml but may be a
        // well-known model that works with an available API key.
        if let Some(builtin) = roko_core::config::model_registry::builtin_model(model_key) {
            // If the env var is set, dispatch will succeed.
            if std::env::var(builtin.api_key_env).is_ok() {
                return Ok(());
            }
            // The key isn't set — report an actionable error.
            anyhow::bail!(
                "model '{}' requires {} but it is not set.\n  hint: export {}=<your-key>",
                model_key,
                builtin.api_key_env,
                builtin.api_key_env
            );
        }
        anyhow::bail!(
            "model '{}' not found in config.\n  hint: run `roko config models list` to see configured models, or add a [[models]] entry in roko.toml",
            model_key
        );
    }
    let model = model.expect("model should be Some after config lookup loop");
    let provider_name = &model.provider;
    let provider = config.providers.get(provider_name).ok_or_else(|| {
        anyhow!(
            "provider '{}' (for model '{}') not found in config",
            provider_name,
            model_key
        )
    })?;

    if let Some(ref env_var) = provider.api_key_env
        && !env_var.trim().is_empty()
    {
        match std::env::var(env_var) {
            Ok(val) if val.is_empty() => {
                anyhow::bail!(
                    "provider '{}' requires {} but it is empty.\n  hint: export {}=<your-key>",
                    provider_name,
                    env_var,
                    env_var
                );
            }
            Err(_) => {
                anyhow::bail!(
                    "provider '{}' requires {} but it is not set.\n  hint: export {}=<your-key>",
                    provider_name,
                    env_var,
                    env_var
                );
            }
            Ok(_) => {}
        }
    }

    if let Some(ref binary) = provider.command
        && !binary_on_path(binary)
    {
        anyhow::bail!(
            "provider '{}' requires '{}' on PATH but it was not found.\n  hint: install {} or change provider in roko.toml",
            provider_name,
            binary,
            binary
        );
    }

    Ok(())
}

/// Return `true` if `name` is found on `PATH`.
fn binary_on_path(name: &str) -> bool {
    std::process::Command::new("which")
        .arg(name)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}
