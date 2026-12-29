use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use indexmap::IndexMap;
use roko_cli::orchestrator::plan_discovery::{PlanDir, find_plan_dirs};
use roko_core::AgentRole;
use roko_core::WorkspaceKind;
use roko_core::config::GatesConfig;
use roko_core::config::routing::LadderConfig;
use roko_core::config::schema::{ModelProfile, RokoConfig};
use roko_core::task::TaskSpeedPriority;
use roko_gate::AcceptanceContract;
use serde::Serialize;
use toml::Value;

use roko_cli::plan_policy::PlanOutputs;
use roko_cli::plan_rules::{self as rules, PlanRule};
use roko_cli::task_parser::{
    CONTEXT_KEYS, META_KEYS, TASK_KEYS, TaskDef, TasksFile, VERIFY_KEYS, detect_cycle_nodes,
    normalize_model_alias, suggest_field_correction,
};
use roko_gate::spec_quality::{HiddenRunnerOutput, ac_id, hidden_runner_output};

pub use roko_cli::plan_rules::Severity;

/// One finding about a plan: a finding of one of the rules in
/// [`rules::ALL`], where it applies and what is wrong. `rule_id` is the
/// rule's id, as `--json` and serve give it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub rule_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub message: String,
    /// For a finding that a read prerequisite is missing, the file: the
    /// lint's PLAN_030/PLAN_031 and the policy's `PLAN_CONTEXT_MISSING` name
    /// the same one, so a refusal lists it once
    /// ([`PlanDiagnostics::as_refusal`]). Not in `--json`.
    #[serde(skip)]
    pub file: Option<String>,
}

impl Diagnostic {
    /// A finding of `rule`, at the rule's severity.
    #[must_use]
    pub fn new(
        rule: &PlanRule,
        plan_id: Option<String>,
        task_id: Option<String>,
        message: String,
    ) -> Self {
        Self {
            severity: rule.severity,
            rule_id: rule.id.to_string(),
            plan_id,
            task_id,
            message,
            file: None,
        }
    }

    /// This finding at `severity`, for a rule whose check decides the
    /// severity case by case.
    #[must_use]
    pub fn with_severity(self, severity: Severity) -> Self {
        Self { severity, ..self }
    }

    /// Whether this is a finding of `rule`.
    #[must_use]
    pub fn is(&self, rule: &PlanRule) -> bool {
        self.rule_id == rule.id
    }

    /// Whether this finding keeps its plan from running: an error of a rule
    /// that blocks a run ([`rules::blocks_run`]).
    #[must_use]
    pub fn blocks_run(&self) -> bool {
        self.severity == Severity::Error && rules::blocks_run(&self.rule_id)
    }
}

/// `RULE [task]: message`, or `RULE: message` for a finding about the whole
/// plan: one line of a refusal, as the runner's plan loader gives it.
impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.task_id {
            Some(task_id) => write!(f, "{} [{task_id}]: {}", self.rule_id, self.message),
            None => write!(f, "{}: {}", self.rule_id, self.message),
        }
    }
}

/// One plan's findings, from [`validate_plan_text`] or a directory's
/// validation, which check each plan the same way.
///
/// The lint (`plan validate`) shows `diagnostics`, each at its own severity,
/// and calls the plan ready to run only when nothing in [`Self::blocking`]
/// refuses it either ([`ValidationReport::ready`]).
/// Every layer that refuses a plan, `plan run`'s preflight, serve's run, the
/// editor's save and the runner's plan loader, refuses it on exactly
/// [`Self::blocking`], and shows its findings as [`Self::as_refusal`] gives
/// them: a finding that does not block refuses nothing, whatever its
/// severity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanDiagnostics {
    pub plan_id: String,
    pub path: String,
    pub diagnostics: Vec<Diagnostic>,
    /// The plan's tasks, id and title, in plan order: the text lists each
    /// task's problems under them (gap-5043c6). Not in `--json`.
    #[serde(skip)]
    pub tasks: Vec<(String, String)>,
    /// The findings of rules the lint shows as another rule's
    /// ([`PlanRule::lint_reports_as`]): a missing read prerequisite, which
    /// `diagnostics` holds as a PLAN_030/PLAN_031 warning, is also a
    /// `PLAN_CONTEXT_MISSING` error that stops a run. The lint leaves these
    /// out, so it lists a finding once; [`Self::blocking`] keeps them, and a
    /// refusal lists them in place of the lint's form ([`Self::as_refusal`]).
    /// Not in `--json`.
    #[serde(skip)]
    pub shown_as_other: Vec<Diagnostic>,
}

impl PlanDiagnostics {
    /// The findings that keep this plan from running: each error of a rule
    /// that blocks a run ([`Diagnostic::blocks_run`]), those the lint shows
    /// as another rule's included.
    pub fn blocking(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics
            .iter()
            .chain(&self.shown_as_other)
            .filter(|diagnostic| diagnostic.blocks_run())
    }

    /// This plan's findings as a layer that refuses a plan shows them: each
    /// finding that keeps the plan from running ([`Self::blocking`]) is an
    /// error, and every other finding a warning, among them an error of a
    /// rule that does not block (`PLAN_CONCURRENT_OVERLAP`: a run still runs
    /// such tasks, one after the other). The lint keeps each finding's own
    /// severity: `plan validate` exits 1 on any error, and with `--strict`
    /// on any warning, which is its contract and refuses nothing.
    ///
    /// A finding the lint shows as another rule's is listed once, as the
    /// finding that blocks: a missing read prerequisite is the
    /// `PLAN_CONTEXT_MISSING` error, and the lint's PLAN_030/PLAN_031
    /// warning for the same task and file is left out. The refusal keeps
    /// the policy's form because it is the one [`Self::blocking`] holds,
    /// which every refusing layer counts as its errors and the runner's plan
    /// loader names; the lint's form is a warning of a rule that blocks
    /// nothing.
    #[must_use]
    pub fn as_refusal(&self) -> Self {
        let blocking_as_other: Vec<&Diagnostic> = self
            .shown_as_other
            .iter()
            .filter(|diagnostic| diagnostic.blocks_run())
            .collect();
        // The lint's form of a finding listed below as the rule that blocks.
        let lint_form = |diagnostic: &Diagnostic| {
            diagnostic.file.is_some()
                && blocking_as_other.iter().any(|other| {
                    other.task_id == diagnostic.task_id
                        && other.file == diagnostic.file
                        && rules::by_id(&other.rule_id).is_some_and(|rule| {
                            rule.lint_reports_as.iter().any(|form| diagnostic.is(form))
                        })
                })
        };
        let mut diagnostics: Vec<Diagnostic> = self
            .diagnostics
            .iter()
            .filter(|diagnostic| !lint_form(diagnostic))
            .map(|diagnostic| {
                let severity = if diagnostic.blocks_run() {
                    Severity::Error
                } else {
                    Severity::Warning
                };
                diagnostic.clone().with_severity(severity)
            })
            .chain(blocking_as_other.iter().copied().cloned())
            .collect();
        sort_diagnostics(&mut diagnostics);
        Self {
            plan_id: self.plan_id.clone(),
            path: self.path.clone(),
            diagnostics,
            tasks: self.tasks.clone(),
            shown_as_other: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct Totals {
    pub errors: usize,
    pub warnings: usize,
    pub plans_checked: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationReport {
    /// The plans with a finding. A plan whose only findings are ones the
    /// lint shows as another rule's ([`PlanDiagnostics::shown_as_other`]) is
    /// here for [`Self::as_refusal`], and left out of `--json`, which lists
    /// the plans with a finding it shows.
    #[serde(serialize_with = "plans_with_shown_findings")]
    pub plans: Vec<PlanDiagnostics>,
    pub totals: Totals,
}

/// `--json`'s `plans`: those with a finding the lint shows.
fn plans_with_shown_findings<S: serde::Serializer>(
    plans: &[PlanDiagnostics],
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.collect_seq(plans.iter().filter(|plan| !plan.diagnostics.is_empty()))
}

impl ValidationReport {
    /// The report as a layer that refuses a plan reads it: each plan's
    /// findings [`PlanDiagnostics::as_refusal`], and the totals of those. A
    /// run is refused when it counts an error.
    #[must_use]
    pub fn as_refusal(&self) -> Self {
        let plans: Vec<PlanDiagnostics> =
            self.plans.iter().map(PlanDiagnostics::as_refusal).collect();
        let mut totals = Totals {
            plans_checked: self.totals.plans_checked,
            ..Totals::default()
        };
        for diagnostic in plans.iter().flat_map(|plan| &plan.diagnostics) {
            match diagnostic.severity {
                Severity::Error => totals.errors += 1,
                Severity::Warning => totals.warnings += 1,
            }
        }
        Self { plans, totals }
    }

    /// Return an exit code: 0 if no errors (and no warnings in strict mode),
    /// 1 otherwise.
    pub fn exit_code(&self, strict: bool) -> i32 {
        if self.totals.errors > 0 {
            return 1;
        }
        if strict && self.totals.warnings > 0 {
            return 1;
        }
        0
    }

    /// The findings that keep a plan of the report from running
    /// ([`PlanDiagnostics::blocking`]): the errors [`Self::as_refusal`]
    /// counts.
    pub fn blocking(&self) -> impl Iterator<Item = &Diagnostic> {
        self.plans.iter().flat_map(PlanDiagnostics::blocking)
    }

    /// Whether `plan validate` calls the plans ready to run: the lint passes
    /// them ([`Self::exit_code`] is 0) and a run would take them, no finding
    /// keeping one from running ([`Self::blocking`]). A missing read
    /// prerequisite is a warning to the lint, which exits 0 on it, and a run
    /// refuses the plan on it.
    #[must_use]
    pub fn ready(&self, strict: bool) -> bool {
        self.exit_code(strict) == 0 && self.blocking().next().is_none()
    }
}

/// Render the validation report as pretty-printed JSON.
pub fn render_json(report: &ValidationReport) -> anyhow::Result<String> {
    serde_json::to_string_pretty(report).map_err(|e| anyhow::anyhow!("json serialize: {e}"))
}

#[derive(Debug, Clone)]
struct TaskSnapshot {
    ordinal: usize,
    task_id: Option<String>,
    title: Option<String>,
    role: Option<String>,
    model: Option<String>,
    depends_on: Vec<String>,
    has_depends_on_field: bool,
    gate_rung: Option<u32>,
    gate_rung_invalid: bool,
    has_files: bool,
    has_context_read_files: bool,
    has_verify_steps: bool,
    /// Acceptance that something checks (decision 3205): criteria in
    /// `acceptance` that a verify step `covers`, or a pinned `[task.accept]`
    /// test. A typed `acceptance_contract` is not enforced at run time.
    has_enforced_acceptance: bool,
    acceptance_contract: Option<Value>,
    has_required_parity_ledger_rows: bool,
    deferral_missing_fields: Vec<&'static str>,
}

impl TaskSnapshot {
    fn label(&self) -> String {
        self.task_id
            .clone()
            .unwrap_or_else(|| format!("task #{}", self.ordinal))
    }
}

pub fn validate_plans_dir(
    dir: &Path,
    models: Option<&IndexMap<String, ModelProfile>>,
) -> Result<ValidationReport> {
    validate_plans_dir_impl(dir, models, None, false)
}

/// Validate plans in `dir` with optional prerequisite checking against `workdir`.
///
/// Task `files` and `write_files` entries are creation or mutation outputs and
/// need not exist before execution. When `workdir` is provided, declared
/// `context.read_files` prerequisites must exist in the workspace unless a
/// declared task or loaded plan dependency produces the exact path first.
pub fn validate_plans_dir_with_workdir(
    dir: &Path,
    models: Option<&IndexMap<String, ModelProfile>>,
    workdir: Option<&Path>,
) -> Result<ValidationReport> {
    validate_plans_dir_impl(dir, models, workdir, false)
}

/// [`validate_plans_dir_with_workdir`], also asking this machine what it can
/// run (gap-ff78e1): a check whose runner, or Python module, it does not have
/// cannot run here (PLAN_060). `plan validate --dynamic` asks it; the rest of
/// validation reports a plan the same way on every machine.
pub fn validate_plans_dir_on_this_machine(
    dir: &Path,
    models: Option<&IndexMap<String, ModelProfile>>,
    workdir: &Path,
) -> Result<ValidationReport> {
    validate_plans_dir_impl(dir, models, Some(workdir), true)
}

fn validate_plans_dir_impl(
    dir: &Path,
    models: Option<&IndexMap<String, ModelProfile>>,
    workdir: Option<&Path>,
    on_this_machine: bool,
) -> Result<ValidationReport> {
    let tasks_files = collect_tasks_files(dir)?;
    let plan_outputs = collect_plan_output_paths(&tasks_files);
    let checks = PlanChecks::new(models, workdir, on_this_machine, &plan_outputs);
    let mut plans = Vec::with_capacity(tasks_files.len());
    let mut totals = Totals {
        plans_checked: tasks_files.len(),
        ..Totals::default()
    };
    for tasks_path in tasks_files {
        let content = std::fs::read_to_string(&tasks_path)
            .with_context(|| format!("read {}", tasks_path.display()))
            .with_context(|| format!("validate {}", tasks_path.display()))?;
        let plan = checks.plan(&tasks_path, &content);
        for diagnostic in &plan.diagnostics {
            match diagnostic.severity {
                Severity::Error => totals.errors += 1,
                Severity::Warning => totals.warnings += 1,
            }
        }
        if !plan.diagnostics.is_empty() || !plan.shown_as_other.is_empty() {
            plans.push(plan);
        }
    }

    Ok(ValidationReport { plans, totals })
}

/// Validate `content` as the tasks.toml of the plan in `plan_dir`, which need
/// not hold it yet: a source an editor or a revision is about to save, the
/// starter plan of a plan about to be created, or the tasks.toml the runner's
/// plan loader read. Plan-relative files (a `[task.accept]` test, PLAN_038)
/// resolve against `plan_dir`, and the rules are the ones `roko plan
/// validate` runs on that one plan, so a source passes here exactly when it
/// would pass there once saved, and is refused on the same findings
/// ([`PlanDiagnostics::blocking`]). `plan_outputs` holds what the plans of
/// the plan's set write ([`collect_plan_output_paths`], or
/// [`collect_set_output_paths`] for a source about to be saved) when it is
/// checked as one of a set, as `plan validate` checks a plans directory and
/// the editor's save a plan of the workspace's; a plan checked on its own
/// has none.
#[must_use]
pub fn validate_plan_text(
    plan_dir: &Path,
    content: &str,
    models: Option<&IndexMap<String, ModelProfile>>,
    workdir: Option<&Path>,
    plan_outputs: &PlanOutputs,
) -> PlanDiagnostics {
    PlanChecks::new(models, workdir, false, plan_outputs)
        .plan(&plan_dir.join("tasks.toml"), content)
}

/// What validation reads once for every plan it checks: the models, the
/// workspace (its ladder and its config), what any machine and, when asked,
/// this one can run, and the files each plan of the set writes, which a
/// task's `depends_on_plan` makes available to it.
struct PlanChecks<'a> {
    models: Option<&'a IndexMap<String, ModelProfile>>,
    workdir: Option<&'a Path>,
    ladder: Option<LadderConfig>,
    /// The `[profiles]` defaults the scratch_dir rule reads (9134).
    workspace_config: RokoConfig,
    /// gap-ff78e1: what holds on any machine.
    portable: roko_cli::plan_generate::Probe,
    /// What this machine can run, when `plan validate --dynamic` asks.
    machine: Option<roko_cli::plan_generate::Probe>,
    plan_outputs: &'a PlanOutputs,
}

impl<'a> PlanChecks<'a> {
    fn new(
        models: Option<&'a IndexMap<String, ModelProfile>>,
        workdir: Option<&'a Path>,
        on_this_machine: bool,
        plan_outputs: &'a PlanOutputs,
    ) -> Self {
        Self {
            models,
            workdir,
            ladder: workdir.map(workspace_ladder),
            workspace_config: workdir
                .and_then(|workdir| roko_core::config::loader::load_config_unified(workdir).ok())
                .unwrap_or_default(),
            portable: roko_cli::plan_generate::Probe::portable(),
            machine: on_this_machine.then(roko_cli::plan_generate::Probe::default),
            plan_outputs,
        }
    }

    /// Every rule, for `content`, the tasks.toml at `tasks_path`: the plan's
    /// own rules, then, with a workspace, the rules that read it too.
    fn plan(&self, tasks_path: &Path, content: &str) -> PlanDiagnostics {
        let Self {
            models,
            workdir,
            ladder,
            workspace_config,
            portable,
            machine,
            plan_outputs,
        } = self;
        let mut plan = validate_tasks_text(tasks_path, content, *models);
        if let Some(workdir) = *workdir {
            // Whether a read prerequisite is there: the file-reference pass
            // and the execution policy answer it from the same outputs, so
            // the PLAN_030/PLAN_031 warning the lint shows is the
            // PLAN_CONTEXT_MISSING a run refuses. A plan alone in its set
            // depends on no other plan of it.
            let alone = PlanOutputs::new();
            let plan_outputs = if plan_outputs.len() > 1 {
                *plan_outputs
            } else {
                &alone
            };
            let beside = outputs_beside(tasks_path, content, workdir, plan_outputs);
            if let Ok(ref_diagnostics) =
                file_reference_diagnostics(tasks_path, content, workdir, plan_outputs, &beside)
            {
                plan.diagnostics.extend(ref_diagnostics);
            }

            if let Ok(tasks_file) = roko_cli::task_parser::TasksFile::parse_str(content) {
                let plan_dir = tasks_path.parent().unwrap_or_else(|| Path::new("."));
                for issue in roko_cli::plan_policy::validate_plan_context(
                    &tasks_file,
                    workdir,
                    plan_dir,
                    roko_cli::plan_policy::PlanExecutionPolicy::for_environment(),
                    plan_outputs,
                    &beside,
                ) {
                    // `content` is the plan's tasks.toml, read from
                    // `tasks_path` or about to be saved there, so whether that
                    // file is saved answers itself.
                    if issue.rule.checks_saved_file {
                        continue;
                    }
                    let diagnostic = Diagnostic {
                        file: issue.file,
                        ..Diagnostic::new(
                            issue.rule,
                            Some(plan.plan_id.clone()),
                            issue.task_id,
                            issue.message,
                        )
                    };
                    // A missing read prerequisite is shown once, by the
                    // file-reference pass above as a PLAN_030/PLAN_031
                    // warning; the run is still refused on it.
                    if !issue.rule.lint_reports_as.is_empty() {
                        plan.shown_as_other.push(diagnostic);
                    } else {
                        plan.diagnostics.push(diagnostic);
                    }
                }
                if let Some(ladder) = ladder {
                    let diagnostics = ladder_diagnostics(&tasks_file, &plan.plan_id, ladder);
                    plan.diagnostics.extend(diagnostics);
                }
                // bug-df9aff: a task that creates a file it may not write, and
                // one whose tests import what another task writes without
                // waiting for it.
                for (task, file) in
                    roko_cli::plan_generate::creates_without_write(&tasks_file, workdir)
                {
                    plan.diagnostics.push(Diagnostic::new(
                        &rules::PLAN_052,
                        Some(plan.plan_id.clone()),
                        Some(task.clone()),
                        format!(
                            "task '{task}' creates `{file}`, but its allowed_tools do not include \
                             write_file, so no try can create it"
                        ),
                    ));
                }
                for (task, dependency, module) in
                    roko_cli::plan_generate::missing_dependencies(&tasks_file, workdir)
                {
                    plan.diagnostics.push(Diagnostic::new(
                        &rules::PLAN_053,
                        Some(plan.plan_id.clone()),
                        Some(task.clone()),
                        format!(
                            "task '{task}' uses `{module}` (its tests import it, or it names what \
                             the plan's tests import from it), which task '{dependency}' writes, \
                             but it does not depend on '{dependency}', so it can run first"
                        ),
                    ));
                }
                // bug-27f00b: a check that only reads files no task of the
                // plan writes is settled before the plan runs. One that fails
                // can never pass (PLAN_054); one that passes checks nothing
                // its task does (PLAN_055).
                // The steps a rule below names, which PLAN_059 leaves alone.
                let mut named: HashSet<(String, usize)> = HashSet::new();
                for settled in roko_cli::plan_generate::settled_steps(&tasks_file, workdir) {
                    let rule = match settled.passes {
                        Some(false) => &rules::PLAN_054,
                        Some(true) => &rules::PLAN_055,
                        None => continue,
                    };
                    named.insert((settled.task.clone(), settled.step));
                    plan.diagnostics.push(Diagnostic::new(
                        rule,
                        Some(plan.plan_id.clone()),
                        Some(settled.task.clone()),
                        format!(
                            "task '{}' verify step {} {}",
                            settled.task,
                            settled.step,
                            settled.outcome()
                        ),
                    ));
                }
                // Round v7, phase-0 finding #2: a check that needs a file only
                // a task after its own writes cannot pass when its task ends
                // (PLAN_058): an error when every writer waits for the task, a
                // warning when one may run alongside it, or when roko only
                // guesses the need from a type's name (gap-3f4d97).
                for later in roko_cli::plan_generate::later_files(&tasks_file, workdir) {
                    if !later.guessed {
                        named.insert((later.task.clone(), later.step));
                    }
                    plan.diagnostics.push(
                        Diagnostic::new(
                            &rules::PLAN_058,
                            Some(plan.plan_id.clone()),
                            Some(later.task.clone()),
                            format!(
                                "task '{}' verify step {} cannot pass when its task ends: {}",
                                later.task,
                                later.step,
                                later.why()
                            ),
                        )
                        .with_severity(if later.after && !later.guessed {
                            Severity::Error
                        } else {
                            Severity::Warning
                        }),
                    );
                }
                // bug-d758f6: an implementer whose checks run code but whose
                // tools leave out a shell cannot build or run them (PLAN_057).
                for (task, command) in
                    roko_cli::plan_generate::implementers_without_a_shell(&tasks_file)
                {
                    let command = command.lines().next().unwrap_or_default();
                    plan.diagnostics.push(Diagnostic::new(
                        &rules::PLAN_057,
                        Some(plan.plan_id.clone()),
                        Some(task.clone()),
                        format!(
                            "task '{task}' cannot run its own checks: its check `{command}` runs \
                             code, but its tools leave out bash, so its agent cannot build, run \
                             the check or see a compiler error; leave allowed_tools out"
                        ),
                    ));
                }
                // bug-27f00b: a check of roko's own state checks no task's
                // work (PLAN_056).
                for task in &tasks_file.tasks {
                    for (number, step) in (1..).zip(&task.verify) {
                        let Some(path) =
                            roko_cli::plan_generate::roko_state_read(&step.command, workdir)
                        else {
                            continue;
                        };
                        named.insert((task.id.clone(), number));
                        plan.diagnostics.push(Diagnostic::new(
                            &rules::PLAN_056,
                            Some(plan.plan_id.clone()),
                            Some(task.id.clone()),
                            format!(
                                "task '{}' verify step {number} reads `{path}`, roko's own state: \
                                 no task writes it, and roko changes it as it runs",
                                task.id
                            ),
                        ));
                    }
                }
                // gap-ff78e1: a check that cannot pass as written, as plan
                // generation finds it, for a reason no rule above names and
                // that holds on any machine: a build tool without its
                // manifest, a file that does not exist and no task writes, or
                // a test its file does not define (PLAN_059). Asked, this
                // machine adds a check whose runner, or Python module, it
                // does not have (PLAN_060).
                let probes =
                    std::iter::once((portable, &rules::PLAN_059, "cannot pass as written")).chain(
                        machine.as_ref().map(|machine| {
                            (machine, &rules::PLAN_060, "cannot run on this machine")
                        }),
                    );
                for (probe, rule, outcome) in probes {
                    for step in
                        roko_cli::plan_generate::unrunnable_steps(&tasks_file, workdir, probe)
                    {
                        if !named.insert((step.task.clone(), step.step)) {
                            continue;
                        }
                        plan.diagnostics.push(Diagnostic::new(
                            rule,
                            Some(plan.plan_id.clone()),
                            Some(step.task.clone()),
                            format!(
                                "task '{}' verify step {} {outcome}: {}",
                                step.task, step.step, step.why
                            ),
                        ));
                    }
                }
                // bug-60ad88: a task that does not read a document its plan
                // is written from may never see what it states (PLAN_061).
                for (index, task) in tasks_file.tasks.iter().enumerate() {
                    for source in roko_cli::plan_generate::unread_sources(&tasks_file, index) {
                        plan.diagnostics.push(Diagnostic::new(
                            &rules::PLAN_061,
                            Some(plan.plan_id.clone()),
                            Some(task.id.clone()),
                            format!(
                                "task '{}' does not read `{source}`, which its plan is written \
                                 from ([meta] sources): its agent may never see what it states; \
                                 add it to the task's read_files",
                                task.id
                            ),
                        ));
                    }
                }
                // bug-aa93e9: the size limits count no file a task deletes,
                // and a file the plan's sources tell a task to delete or
                // change that no task lists is warned about (PLAN_062).
                let mut named = roko_cli::plan_generate::named_files_of_plan(&tasks_file, workdir);
                // gap-708931: a file a shorthand names beside one a task owns
                // (`plugin/PluginEditor.h/.cpp`) is a file to change too.
                named
                    .changed
                    .extend(roko_cli::plan_generate::shorthand_partners_of_plan(
                        &tasks_file,
                        workdir,
                    ));
                if !named.deleted.is_empty() {
                    plan.diagnostics
                        .retain(|diagnostic| !diagnostic.is(&rules::PLAN_TIER_SIZE));
                    let sized =
                        roko_cli::plan_generate::without_deleted(&tasks_file, &named.deleted);
                    for issue in roko_cli::plan_policy::validate_tier_sizes(
                        &sized,
                        roko_cli::plan_policy::PlanExecutionPolicy::for_environment(),
                    ) {
                        plan.diagnostics.push(Diagnostic::new(
                            issue.rule,
                            Some(plan.plan_id.clone()),
                            issue.task_id,
                            issue.message,
                        ));
                    }
                }
                if let Some(message) =
                    roko_cli::plan_generate::unlisted_named_files_line(&tasks_file, &named)
                {
                    plan.diagnostics.push(Diagnostic::new(
                        &rules::PLAN_062,
                        Some(plan.plan_id.clone()),
                        None,
                        message,
                    ));
                }
                // gap-708931: sources that delete files only in words
                // (PLAN_063).
                if let Some(message) =
                    roko_cli::plan_generate::vague_deletions_line(&tasks_file, workdir)
                {
                    plan.diagnostics.push(Diagnostic::new(
                        &rules::PLAN_063,
                        Some(plan.plan_id.clone()),
                        None,
                        message,
                    ));
                }
                // gap-29c1e8: sources that give a task a tier its stated size
                // is over, "Focused: about 90 lines" (PLAN_064).
                if let Some(message) =
                    roko_cli::plan_generate::tiers_under_sizes_line(&tasks_file, workdir)
                {
                    plan.diagnostics.push(Diagnostic::new(
                        &rules::PLAN_064,
                        Some(plan.plan_id.clone()),
                        None,
                        message,
                    ));
                }
                let diagnostics = speed_priority_diagnostics(&tasks_file, &plan.plan_id);
                plan.diagnostics.extend(diagnostics);
                let diagnostics =
                    scratch_dir_diagnostics(&tasks_file, &plan.plan_id, workdir, workspace_config);
                plan.diagnostics.extend(diagnostics);
            }

            let existing_crates = collect_workspace_package_names(workdir, "crates");
            if !existing_crates.is_empty()
                && let Ok(parsed) = toml::from_str::<Value>(content)
            {
                let gf_plan_id = parsed
                    .get("meta")
                    .and_then(Value::as_table)
                    .and_then(|meta| meta.get("plan"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or("unknown-plan");
                let gf_diagnostics =
                    validate_no_greenfield_duplicates(&parsed, gf_plan_id, &existing_crates);
                plan.diagnostics.extend(gf_diagnostics);
            }

            sort_diagnostics(&mut plan.diagnostics);
        }
        plan
    }
}

/// The order findings are listed in: errors first, then by rule, task and
/// message.
fn sort_diagnostics(diagnostics: &mut [Diagnostic]) {
    diagnostics.sort_by(|left, right| {
        left.severity
            .cmp(&right.severity)
            .then_with(|| left.rule_id.cmp(&right.rule_id))
            .then_with(|| left.task_id.cmp(&right.task_id))
            .then_with(|| left.message.cmp(&right.message))
    });
}

/// The plan `plan validate` checked, when it checked one (gap-5043c6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedPlan {
    /// Its id: what runs and `roko diagnose` name it.
    pub plan_id: String,
    /// Its directory, as the person types it: what `roko run` takes.
    pub dir: String,
    /// Its tasks, its checks (`[[task.verify]]` steps) and whether it has a
    /// plan check (`[meta] verify`); `None` when its tasks.toml does not
    /// parse.
    pub shape: Option<(usize, usize, bool)>,
}

impl CheckedPlan {
    /// The plan of `tasks_path`, its directory shown relative to `workdir`.
    #[must_use]
    pub fn read(tasks_path: &Path, workdir: &Path) -> Self {
        let dir = tasks_path.parent().unwrap_or(tasks_path);
        let tasks = TasksFile::parse(tasks_path).ok();
        let plan_id = tasks
            .as_ref()
            .map(|tasks| tasks.meta.plan.trim())
            .filter(|plan| !plan.is_empty())
            .map_or_else(
                || {
                    dir.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                },
                str::to_string,
            );
        Self {
            plan_id,
            dir: shown_path(Some(workdir), dir),
            shape: tasks.map(|tasks| {
                (
                    tasks.tasks.len(),
                    tasks.tasks.iter().map(|task| task.verify.len()).sum(),
                    !tasks.meta.verify.is_empty(),
                )
            }),
        }
    }
}

/// What `plan validate` says around a report (gap-5043c6).
#[derive(Debug, Clone, Default)]
pub struct ValidateView<'a> {
    /// The directory it checked, as the person types it: `plans`.
    pub shown: String,
    /// The plan it checked, when it checked one.
    pub plan: Option<CheckedPlan>,
    /// The workspace checks every task also runs.
    pub rungs: Option<&'a WorkspaceRungs>,
    /// `--strict`: a warning stops a plan too.
    pub strict: bool,
    /// `plan run` refuses the plans: the words are about running them.
    pub before_run: bool,
    /// The workspace, which paths are shown relative to.
    pub workdir: Option<&'a Path>,
}

/// The report as plain text: each plan's problems by task, then the line
/// they add up to. `plan import` prints it after its own report.
pub fn render_text(report: &ValidationReport) -> String {
    let style = roko_cli::term_style::Style::plain();
    let view = ValidateView::default();
    let mut lines = problem_lines(report, true, None, style);
    lines.push(result_line(report, &view, style));
    lines.join("\n")
}

/// What `plan validate` prints before Next ([`next_command`]), in `style`:
/// the header, each plan's problems by task, the line they add up to, and
/// the workspace checks every task also runs.
#[must_use]
pub fn view_lines(
    report: &ValidationReport,
    view: &ValidateView<'_>,
    style: roko_cli::term_style::Style,
) -> Vec<String> {
    use roko_cli::term_style::{self, Glyph, Role};
    let dot = format!(" {} ", style.glyph(Glyph::Dot));
    let verb = if view.before_run { "run" } else { "validate" };
    let (title, context) = match &view.plan {
        Some(plan) => {
            let mut facts = vec![format!("{}/tasks.toml", plan.dir)];
            if let Some((tasks, checks, plan_check)) = plan.shape {
                facts.push(term_style::plural(tasks, "task", "tasks"));
                facts.push(term_style::plural(checks, "check", "checks"));
                if plan_check {
                    facts.push("a plan check".to_string());
                }
            }
            (
                format!("{verb} {}", style.bold(&plan.plan_id)),
                facts.join(&dot),
            )
        }
        None => (
            format!("{verb} {}", style.bold(&view.shown)),
            term_style::plural(report.totals.plans_checked, "plan", "plans"),
        ),
    };
    let mut out = term_style::header(style, &title, &context);
    out.extend(problem_lines(
        report,
        view.plan.is_none(),
        view.workdir,
        style,
    ));
    out.push(result_line(report, view, style));
    if view.before_run {
        out.push(format!(
            "  {}",
            style.paint(Role::Dim, "Nothing ran; your checkout is unchanged.")
        ));
    } else if let Some(rungs) = view.rungs {
        out.extend(rung_lines(rungs, view.workdir, style));
    }
    out
}

/// The command `plan validate` ends with: run a plan that is ready
/// ([`ValidationReport::ready`]), or check again once its problems are
/// fixed.
#[must_use]
pub fn next_command(report: &ValidationReport, view: &ValidateView<'_>) -> Option<String> {
    let stops = !report.ready(view.strict);
    let strict = if view.strict { " --strict" } else { "" };
    let dir = view
        .plan
        .as_ref()
        .map_or(view.shown.as_str(), |plan| plan.dir.as_str());
    match (stops, view.before_run, &view.plan) {
        (false, _, Some(_)) | (true, true, _) => Some(format!("roko run {dir}")),
        (true, false, _) => Some(format!("roko plan validate {dir}{strict}")),
        (false, _, None) => None,
    }
}

/// Each plan's problems: the plan's own first, then each task's under its
/// id and title, in plan order. With `several` plans, each plan's path
/// heads its problems.
fn problem_lines(
    report: &ValidationReport,
    several: bool,
    workdir: Option<&Path>,
    style: roko_cli::term_style::Style,
) -> Vec<String> {
    let mut out = Vec::new();
    for plan in report
        .plans
        .iter()
        .filter(|plan| !plan.diagnostics.is_empty())
    {
        let base = if several {
            let path = shown_path(workdir, Path::new(&plan.path));
            out.push(format!("  {}", style.bold(path)));
            4
        } else {
            2
        };
        // The plan's own problems, then its tasks', each task once.
        let mut groups: Vec<Option<&str>> = vec![None];
        groups.extend(plan.tasks.iter().map(|(id, _)| Some(id.as_str())));
        for diagnostic in &plan.diagnostics {
            let task = diagnostic.task_id.as_deref();
            if !groups.contains(&task) {
                groups.push(task);
            }
        }
        for task in groups {
            let problems: Vec<&Diagnostic> = plan
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.task_id.as_deref() == task)
                .collect();
            if problems.is_empty() {
                continue;
            }
            let indent = match task {
                Some(task_id) => {
                    let title = plan
                        .tasks
                        .iter()
                        .find(|(id, _)| id == task_id)
                        .map_or("", |(_, title)| title.as_str());
                    let line = format!("{}{}  {title}", " ".repeat(base), style.bold(task_id));
                    out.push(line.trim_end().to_string());
                    base + 2
                }
                None => base,
            };
            for diagnostic in problems {
                out.extend(diagnostic_lines(diagnostic, indent, style));
            }
        }
        out.push(String::new());
    }
    out
}

/// One problem: its glyph, its message, its rule id faint at the end. On a
/// terminal the message wraps under itself; elsewhere it keeps one line
/// (its own line breaks aside), so a search finds it whole.
fn diagnostic_lines(
    diagnostic: &Diagnostic,
    indent: usize,
    style: roko_cli::term_style::Style,
) -> Vec<String> {
    use roko_cli::term_style::{self, Glyph, Role};
    let glyph = match diagnostic.severity {
        Severity::Error => style.paint(Role::Fail, style.glyph(Glyph::Fail)),
        Severity::Warning => style.paint(Role::You, style.glyph(Glyph::Warning)),
    };
    // Message lines start after the glyph: indent, glyph, space.
    let room = style.width().saturating_sub(indent + 2 + 1).max(20);
    let lines: Vec<String> = if style.live() {
        term_style::wrap(&diagnostic.message, room)
    } else {
        diagnostic.message.split('\n').map(str::to_string).collect()
    };
    let rule = &diagnostic.rule_id;
    let last = lines
        .last()
        .map_or(0, |line| term_style::visible_width(line));
    let rule_on_its_own = style.live() && last + 2 + rule.len() > room;
    let mut out = Vec::new();
    let hang = " ".repeat(indent + 2);
    let count = lines.len();
    for (index, line) in lines.into_iter().enumerate() {
        let lead = if index == 0 {
            format!("{}{glyph} ", " ".repeat(indent))
        } else {
            hang.clone()
        };
        let tail = if index + 1 == count && !rule_on_its_own {
            format!("  {}", style.paint(Role::Dim, rule))
        } else {
            String::new()
        };
        out.push(format!("{lead}{line}{tail}"));
    }
    if rule_on_its_own {
        out.push(format!("{hang}{}", style.paint(Role::Dim, rule)));
    }
    out
}

/// The line the problems add up to: ready to run, or what stops it. The
/// plans are ready when the lint passes them and a run would take them
/// ([`ValidationReport::ready`]). Without an error, what stops them is a
/// warning a run refuses, a missing read prerequisite, named as one that
/// stops a run although the lint exits 0 on it; or, with `--strict`, any
/// warning.
fn result_line(
    report: &ValidationReport,
    view: &ValidateView<'_>,
    style: roko_cli::term_style::Style,
) -> String {
    use roko_cli::term_style::{self, Glyph, Role};
    let (errors, warnings) = (report.totals.errors, report.totals.warnings);
    let problems = match (errors, warnings) {
        (0, warnings) => term_style::plural(warnings, "warning", "warnings"),
        (errors, 0) => term_style::plural(errors, "error", "errors"),
        (errors, warnings) => format!(
            "{} and {}",
            term_style::plural(errors, "error", "errors"),
            term_style::plural(warnings, "warning", "warnings")
        ),
    };
    let plans = term_style::plural(report.totals.plans_checked, "plan", "plans");
    let pass = style.paint(Role::Pass, style.glyph(Glyph::Pass));
    let fail = style.paint(Role::Fail, style.glyph(Glyph::Fail));
    let dim = |text: String| style.paint(Role::Dim, text);
    if report.ready(view.strict) {
        let ready = style.paint_bold(Role::Pass, "Ready to run");
        return match (&view.plan, errors + warnings) {
            (Some(_), 0) => format!("  {pass} {ready}"),
            (Some(_), _) => format!("  {pass} {ready}  {}", dim(format!("with {problems}"))),
            (None, 0) => format!("  {pass} {}", style.bold(format!("No problems in {plans}"))),
            (None, _) => format!(
                "  {} {}  {}",
                style.paint(Role::You, style.glyph(Glyph::Warning)),
                style.bold(format!("{problems} in {plans}")),
                dim("none stops a run".to_string())
            ),
        };
    }
    // Without an error, the findings that keep a plan from running are
    // warnings here.
    let refused = if errors == 0 {
        report.blocking().count()
    } else {
        0
    };
    let (problems, count, why) = if refused > 0 {
        let stop = if refused == 1 { "stops" } else { "stop" };
        (
            term_style::plural(refused, "warning", "warnings"),
            refused,
            format!(" {stop} a run"),
        )
    } else if errors == 0 {
        (problems, warnings, " (--strict)".to_string())
    } else {
        (problems, errors + warnings, String::new())
    };
    let it = if count == 1 { "it" } else { "them" };
    match &view.plan {
        Some(plan) => {
            let then = if view.before_run {
                "run it again"
            } else {
                "check again"
            };
            format!(
                "  {fail} {}  {}",
                style.paint_bold(Role::Fail, format!("{problems}{why}")),
                dim(format!("fix {it} in {}/tasks.toml, then {then}", plan.dir))
            )
        }
        None => {
            // The plans a run refuses, and those the lint fails when no
            // warning stops a run.
            let stopped = report
                .plans
                .iter()
                .filter(|plan| {
                    plan.blocking().next().is_some()
                        || (refused == 0
                            && plan.diagnostics.iter().any(|diagnostic| {
                                diagnostic.severity == Severity::Error || view.strict
                            }))
                })
                .count();
            let which = if stopped == report.totals.plans_checked {
                plans
            } else {
                format!("{stopped} of {plans}")
            };
            let then = if view.before_run {
                format!("fix {it}, then run them again")
            } else {
                format!("fix {it}, then check again")
            };
            format!(
                "  {fail} {}  {}",
                style.paint_bold(Role::Fail, format!("{problems}{why} in {which}")),
                dim(then)
            )
        }
    }
}

/// The workspace checks every task runs after its own, faint: those that
/// run (one per line under the sentence when they don't fit beside it on a
/// terminal, so a command is never broken), those that don't, and the plans
/// that opt out.
fn rung_lines(
    rungs: &WorkspaceRungs,
    workdir: Option<&Path>,
    style: roko_cli::term_style::Style,
) -> Vec<String> {
    use roko_cli::term_style::{self, Role};
    let room = style.width().saturating_sub(3);
    let mut lines = Vec::new();
    let running: Vec<&RungSummary> = rungs.rungs.iter().filter(|rung| rung.runs).collect();
    if !running.is_empty() {
        let lead = if running.len() == 1 {
            "Every task also runs the workspace check:"
        } else {
            "Every task also runs the workspace checks:"
        };
        let named: Vec<String> = running
            .iter()
            .map(|rung| format!("{} ({})", rung.name, rung.command))
            .collect();
        let line = format!("{lead} {}", named.join(", "));
        if !style.live() || term_style::visible_width(&line) <= room {
            lines.push(line);
        } else {
            lines.push(lead.to_string());
            for rung in running {
                let line = format!("  {}: {}", rung.name, rung.command);
                lines.push(term_style::truncate(&line, room));
            }
        }
    }
    let wrapped = |sentence: String| {
        if style.live() {
            term_style::wrap(&sentence, room)
        } else {
            vec![sentence]
        }
    };
    let idle: Vec<String> = rungs
        .rungs
        .iter()
        .filter(|rung| !rung.runs)
        .map(|rung| {
            let why = if rung.required {
                "it has no command"
            } else {
                "it is optional"
            };
            format!("{} ({why})", rung.name)
        })
        .collect();
    if !idle.is_empty() {
        lines.extend(wrapped(format!("Not run: {}", idle.join(", "))));
    }
    if !rungs.opted_out.is_empty() {
        let plans: Vec<String> = rungs
            .opted_out
            .iter()
            .map(|path| shown_path(workdir, Path::new(path)))
            .collect();
        lines.extend(wrapped(format!(
            "Opted out with [meta] workspace_rungs = false: {}",
            plans.join(", ")
        )));
    }
    lines
        .into_iter()
        .map(|line| format!("  {}", style.paint(Role::Dim, line)))
        .collect()
}

/// `path` as the person types it: relative to `workdir` when inside it.
fn shown_path(workdir: Option<&Path>, path: &Path) -> String {
    workdir
        .and_then(|workdir| path.strip_prefix(workdir).ok())
        .unwrap_or(path)
        .display()
        .to_string()
}

/// The `[routing.ladder]` of the workspace at `workdir`, whose rungs task
/// `rung` hints must name. A workspace whose config does not load has the
/// default ladder.
pub fn workspace_ladder(workdir: &Path) -> LadderConfig {
    roko_core::config::loader::load_config_unified(workdir)
        .map(|config| config.routing.ladder)
        .unwrap_or_default()
}

/// Remove a generated `[[task]]` table's `rung` hint unless it names one of
/// the task's `ladder` rungs, as plan generators must. Returns the value it
/// removed.
pub fn drop_unknown_rung(task: &mut toml::Table, ladder: &LadderConfig) -> Option<Value> {
    let rung = task.get("rung")?;
    let role = task
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("implementer");
    if rung
        .as_str()
        .is_some_and(|name| ladder.has_rung(role, name))
    {
        return None;
    }
    task.remove("rung")
}

/// backlog 3109 (decision 3108): `speed_priority = "latency"` asked the
/// router for cheaper models through a routing bias that no longer exists,
/// so a task that sets it gets a PLAN_047 warning that it routes nothing.
fn speed_priority_diagnostics(
    tasks_file: &roko_cli::task_parser::TasksFile,
    plan_id: &str,
) -> Vec<Diagnostic> {
    tasks_file
        .tasks
        .iter()
        .filter(|task| task.hints.speed_priority == Some(TaskSpeedPriority::Latency))
        .map(|task| {
            Diagnostic::new(
                &rules::PLAN_047,
                Some(plan_id.to_string()),
                Some(task.id.clone()),
                format!(
                    "task '{}' sets speed_priority = \"latency\", which has no effect on routing; \
                 use `rung` to start it on a cheaper model",
                    task.id
                ),
            )
        })
        .collect()
}

/// 9134: a task whose attempts work in a scratch copy of its data
/// (`workspace = "scratch_dir"`, its own or its domain profile's) names that
/// data in `files` (PLAN_048), and none of it may be a path git tracks
/// (PLAN_049): tracked files belong in a git worktree.
fn scratch_dir_diagnostics(
    tasks_file: &roko_cli::task_parser::TasksFile,
    plan_id: &str,
    workdir: &Path,
    config: &RokoConfig,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for task in &tasks_file.tasks {
        if task.workspace_kind(config) != WorkspaceKind::ScratchDir {
            continue;
        }
        let (rule, message) = if task.files.is_empty() {
            (
                &rules::PLAN_048,
                format!(
                    "task '{}' works in a scratch_dir workspace but names no data in `files`",
                    task.id
                ),
            )
        } else {
            let tracked = git_tracked(workdir, &task.files);
            if tracked.is_empty() {
                continue;
            }
            (
                &rules::PLAN_049,
                format!(
                    "task '{}' works in a scratch_dir workspace, but git tracks {}: tracked \
                     files need a git_worktree workspace",
                    task.id,
                    tracked.join(", ")
                ),
            )
        };
        diagnostics.push(Diagnostic::new(
            rule,
            Some(plan_id.to_string()),
            Some(task.id.clone()),
            message,
        ));
    }
    diagnostics
}

/// Those of `paths` that name files git tracks in `workdir`: none when
/// `workdir` is not a git checkout.
fn git_tracked(workdir: &Path, paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .filter(|path| {
            std::process::Command::new("git")
                .args(["ls-files", "--error-unmatch", "--"])
                .arg(path)
                .current_dir(workdir)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        })
        .cloned()
        .collect()
}

/// gap-dbf2a6: a `rung` hint must name one of its task's ladder rungs, and a
/// task on the ladder that pins a model bypasses it.
fn ladder_diagnostics(
    tasks_file: &roko_cli::task_parser::TasksFile,
    plan_id: &str,
    ladder: &LadderConfig,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for task in &tasks_file.tasks {
        let role = task.role.as_deref().unwrap_or("implementer");
        if let Some(rung) = task.hints.rung.as_deref()
            && !ladder.has_rung(role, rung)
        {
            diagnostics.push(Diagnostic::new(
                &rules::PLAN_040,
                Some(plan_id.to_string()),
                Some(task.id.clone()),
                format!(
                    "task '{}' names rung '{rung}', which is not a rung of its routing ladder",
                    task.id
                ),
            ));
        }
        if ladder
            .resolve(role, task.tier_class(), None, |_| true)
            .is_none()
        {
            continue;
        }
        let pins = [
            ("model_hint", task.model_hint.as_deref()),
            ("preferred_model", task.hints.preferred_model.as_deref()),
        ];
        for (key, model) in pins {
            if let Some(model) = model.map(str::trim).filter(|model| !model.is_empty()) {
                diagnostics.push(Diagnostic::new(
                    &rules::PLAN_041,
                    Some(plan_id.to_string()),
                    Some(task.id.clone()),
                    format!(
                        "task '{}' sets {key} = '{model}', which pins a model and bypasses the \
                         routing ladder; use `rung`",
                        task.id
                    ),
                ));
            }
        }
    }
    diagnostics
}

/// A workspace gate rung (`[[gates.rungs]]`) as `plan validate` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RungSummary {
    pub name: String,
    pub command: String,
    pub required: bool,
    /// Whether plan tasks run it: it is required and has a command.
    pub runs: bool,
}

/// The workspace's gate rungs for the plans `plan validate` checked. Every
/// task of a plan runs the rungs that run after its own verify steps,
/// unless the plan opts out with `[meta] workspace_rungs = false`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WorkspaceRungs {
    /// Every declared rung, in `roko.toml` order.
    pub rungs: Vec<RungSummary>,
    /// The `tasks.toml` of each plan that opts out.
    pub opted_out: Vec<String>,
}

/// The rungs `gates` declares, and the plans under `dir` that opt out of
/// them.
pub fn workspace_rungs(dir: &Path, gates: &GatesConfig) -> Result<WorkspaceRungs> {
    let rungs = gates
        .custom_rungs
        .iter()
        .map(|rung| RungSummary {
            name: rung.name.clone(),
            command: rung.command.clone(),
            required: rung.required,
            runs: gates.required_rungs().any(|running| running == rung),
        })
        .collect();
    let opted_out = collect_tasks_files(dir)?
        .into_iter()
        .filter(|path| {
            roko_cli::task_parser::TasksFile::parse(path)
                .is_ok_and(|tasks| !tasks.meta.runs_workspace_rungs())
        })
        .map(|path| path.display().to_string())
        .collect();
    Ok(WorkspaceRungs { rungs, opted_out })
}

/// Whether `command` negates a `grep` (`! grep -q TODO src/lib.rs`): such a
/// step passes only while some text is absent (find-70edcb).
fn negates_a_grep(command: &str) -> bool {
    command.split(['\n', ';', '&', '|']).any(|part| {
        part.trim_start().strip_prefix('!').is_some_and(|rest| {
            let program = rest.split_whitespace().next().unwrap_or_default();
            matches!(program, "grep" | "egrep" | "fgrep" | "rg")
        })
    })
}

/// bug-59ed90: a check of a plan that hides its test runner's output, so
/// when it fails neither the retry nor the person sees why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenOutputCheck {
    /// The task it checks; `None` for a whole-plan `[[meta.verify]]` step.
    pub task_id: Option<String>,
    /// Which check it is: `verify step 1`, `[task.accept] runner 1`,
    /// `[[meta.verify]] step 1`.
    pub label: String,
    /// The check's command.
    pub command: String,
    /// What it does with its runner's output.
    pub hidden: HiddenRunnerOutput,
}

impl HiddenOutputCheck {
    /// Whether it is a `[task.accept]` runner, whose output roko shows and
    /// whose passing tests roko counts itself.
    fn is_accept_runner(&self) -> bool {
        self.label.starts_with("[task.accept]")
    }

    /// What is wrong with it and what to write instead (PLAN_050).
    pub fn message(&self) -> String {
        let owner = match &self.task_id {
            Some(task_id) => format!("task '{task_id}' {}", self.label),
            None => self.label.clone(),
        };
        let mut message = format!(
            "{owner} `{}` {}, so when it fails neither the retry nor the person sees why",
            self.command,
            self.hidden.describe()
        );
        if self.hidden.counts {
            message.push_str(
                "; a test count also fails correct work that writes a different number of tests",
            );
        }
        if self.is_accept_runner() {
            let _ = write!(
                message,
                "; roko shows a pinned test's output and counts its passing tests itself, so \
                 the runner is the test command alone: `{}`",
                self.hidden.runner
            );
        } else {
            let _ = write!(
                message,
                "; run `{}` on its own, naming the new tests (or putting a `grep -q` for them \
                 first) so it fails before the task is done, and give any other check its own \
                 `&&` command",
                self.hidden.runner
            );
        }
        message
    }
}

/// bug-59ed90: every check of `tasks_file` that hides its test runner's
/// output ([`hidden_runner_output`]): the tasks' verify steps and
/// `[task.accept]` runners, and the whole-plan `[[meta.verify]]` steps.
pub fn hidden_output_checks(tasks_file: &TasksFile) -> Vec<HiddenOutputCheck> {
    let mut checks = Vec::new();
    let mut check = |task_id: Option<&str>, label: String, command: &str| {
        if let Some(hidden) = hidden_runner_output(command) {
            checks.push(HiddenOutputCheck {
                task_id: task_id.map(str::to_string),
                label,
                command: command.to_string(),
                hidden,
            });
        }
    };
    for task in &tasks_file.tasks {
        for (index, step) in task.verify.iter().enumerate() {
            check(
                Some(&task.id),
                format!("verify step {}", index + 1),
                &step.command,
            );
        }
        let accepted = task.accept.iter().flat_map(|accept| &accept.files);
        for (index, file) in accepted.enumerate() {
            check(
                Some(&task.id),
                format!("[task.accept] runner {}", index + 1),
                &file.runner,
            );
        }
    }
    for (index, step) in tasks_file.meta.verify.iter().enumerate() {
        check(
            None,
            format!("[[meta.verify]] step {}", index + 1),
            &step.command,
        );
    }
    checks
}

/// gap-e2d2e5: the PLAN_051 warning of a plan none of whose verify steps has
/// a phase that gate learning observes ([`roko_gate::rung_for_verify_phase`])
/// though one runs tests or compiles: its runs move no gate threshold. It
/// names the first such step. A plan of custom checks only (a file exists, a
/// grep) gets none: gate learning has nothing to learn from it.
fn gate_learning_message(tasks_file: &TasksFile) -> Option<String> {
    use roko_gate::spec_quality::{VerifyClass, analyze_step};

    let mut steps = tasks_file.tasks.iter().flat_map(|task| {
        task.verify
            .iter()
            .enumerate()
            .map(move |(index, step)| (task, index, step))
    });
    if steps
        .clone()
        .any(|(_, _, step)| roko_gate::rung_for_verify_phase(&step.phase).is_some())
    {
        return None;
    }
    let (task, index, step, does) = steps.find_map(|(task, index, step)| {
        let does = match analyze_step(&step.command, &BTreeSet::new()).class {
            VerifyClass::Test => "runs tests",
            VerifyClass::Compile => "compiles or lints",
            _ => return None,
        };
        Some((task, index, step, does))
    })?;
    let phase = match step.phase.trim() {
        "" => "no phase".to_string(),
        phase => format!("the phase '{phase}'"),
    };
    Some(format!(
        "no verify step has a phase that gate learning observes, so this plan's runs move no \
         gate threshold, though task '{}' verify step {} {does} under {phase}; name a step's \
         phase `test` (or `unit_test`, `acceptance`, `integration`) when it runs tests, \
         `compile` when it compiles and `clippy` when it lints",
        task.id,
        index + 1
    ))
}

/// 3206: one PLAN_043 warning per key of `parsed` that `plan run` does not
/// read, naming its table, so `--strict` rejects it. The parser drops such a
/// key without a word, which turns a precise spec into a vague one: R3's
/// plans set `read_files` beside `files`, and no task got its context file.
fn unknown_key_diagnostics(parsed: &Value, plan_id: &str) -> Vec<Diagnostic> {
    let warning = |task_id: Option<String>, message: String| {
        Diagnostic::new(
            &rules::PLAN_043,
            Some(plan_id.to_string()),
            task_id,
            message,
        )
    };
    let mut diagnostics = Vec::new();
    if let Some(meta) = parsed.get("meta").and_then(Value::as_table) {
        for key in unknown_keys(meta, META_KEYS) {
            let message = unknown_key_message("[meta]", key, META_KEYS);
            diagnostics.push(warning(None, message));
        }
        for (index, step) in table_items(meta.get("verify")).enumerate() {
            let owner = format!("[[meta.verify]] step {}", index + 1);
            for key in unknown_keys(step, VERIFY_KEYS) {
                let message = unknown_key_message(&owner, key, VERIFY_KEYS);
                diagnostics.push(warning(None, message));
            }
        }
    }
    for (index, task) in table_items(parsed.get("task")).enumerate() {
        let task_id = string_field(task.get("id"));
        let label = task_id
            .clone()
            .unwrap_or_else(|| format!("task #{}", index + 1));
        for key in unknown_keys(task, TASK_KEYS) {
            let message = if CONTEXT_KEYS.contains(&key) {
                format!(
                    "task '{label}' sets `{key}` at the top level of [[task]], where plan run \
                     ignores it; move it under [task.context]"
                )
            } else {
                unknown_key_message(&format!("task '{label}' [[task]]"), key, TASK_KEYS)
            };
            diagnostics.push(warning(task_id.clone(), message));
        }
        if let Some(context) = task.get("context").and_then(Value::as_table) {
            let owner = format!("task '{label}' [task.context]");
            for key in unknown_keys(context, CONTEXT_KEYS) {
                let message = unknown_key_message(&owner, key, CONTEXT_KEYS);
                diagnostics.push(warning(task_id.clone(), message));
            }
        }
        for (step_index, step) in table_items(task.get("verify")).enumerate() {
            let owner = format!("task '{label}' verify step {}", step_index + 1);
            for key in unknown_keys(step, VERIFY_KEYS) {
                let message = unknown_key_message(&owner, key, VERIFY_KEYS);
                diagnostics.push(warning(task_id.clone(), message));
            }
        }
    }
    diagnostics
}

/// 3208: PLAN_044 for a task whose verify steps name acceptance criteria in
/// `covers`, by the ids the spec-quality score uses ([`ac_id`]): an error for
/// an id its `acceptance` does not define, and a warning for a criterion no
/// step covers. A task that uses no `covers` gets neither.
fn covers_diagnostics(task: &TaskDef, plan_id: &str) -> Vec<Diagnostic> {
    if task.verify.iter().all(|step| step.covers.is_empty()) {
        return Vec::new();
    }
    let ids: Vec<String> = task
        .acceptance
        .iter()
        .enumerate()
        .map(|(index, item)| ac_id(item, index))
        .collect();
    let diagnostic = |severity, message| {
        Diagnostic::new(
            &rules::PLAN_044,
            Some(plan_id.to_string()),
            Some(task.id.clone()),
            message,
        )
        .with_severity(severity)
    };
    let mut diagnostics = Vec::new();
    let mut covered = BTreeSet::new();
    for (index, step) in task.verify.iter().enumerate() {
        for id in step.covers.iter().map(|id| id.trim()) {
            if ids.iter().any(|known| known == id) {
                covered.insert(id);
                continue;
            }
            let defined = if ids.is_empty() {
                "it has no acceptance criteria".to_string()
            } else {
                format!("its criteria are {}", ids.join(", "))
            };
            let message = format!(
                "task '{}' verify step {} covers `{id}`, which is not one of its acceptance \
                 criteria: {defined}",
                task.id,
                index + 1
            );
            diagnostics.push(diagnostic(Severity::Error, message));
        }
    }
    for (id, item) in ids.iter().zip(&task.acceptance) {
        if !covered.contains(id.as_str()) {
            let message = format!(
                "task '{}' acceptance criterion {id} is covered by no verify step: {item}",
                task.id
            );
            diagnostics.push(diagnostic(Severity::Warning, message));
        }
    }
    diagnostics
}

/// 3209: what PLAN_045 says about a task with open questions, one question
/// per line, or `None` when it has none.
fn open_questions_message(task: &TaskDef) -> Option<String> {
    let questions: Vec<&str> = task
        .spec
        .open_questions
        .iter()
        .map(|question| question.trim())
        .filter(|question| !question.is_empty())
        .collect();
    if questions.is_empty() {
        return None;
    }
    let mut message = format!(
        "task '{}' has open questions, so its plan cannot run; answer each in the spec, then \
         delete it from open_questions:",
        task.id
    );
    for question in questions {
        message.push_str("\n- ");
        message.push_str(question);
    }
    Some(message)
}

/// The keys of `table` that `known` does not list.
fn unknown_keys<'a>(
    table: &'a toml::map::Map<String, Value>,
    known: &'a [&'a str],
) -> impl Iterator<Item = &'a str> {
    table
        .keys()
        .map(String::as_str)
        .filter(move |key| !known.contains(key))
}

/// The tables of an array field: `[[task]]`, or a list of verify steps.
fn table_items(value: Option<&Value>) -> impl Iterator<Item = &toml::map::Map<String, Value>> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_table)
}

/// What PLAN_043 says about `key` in `owner`, with the key it most likely
/// means when one is close.
fn unknown_key_message(owner: &str, key: &str, known: &[&str]) -> String {
    let mut message = format!("{owner} has unknown key `{key}`, which plan run ignores");
    if let Some(correction) = suggest_field_correction(key, known) {
        let _ = write!(message, "; did you mean `{correction}`?");
    }
    message
}

/// The `tasks.toml` files of the plans under `dir`, sorted: `dir` itself
/// when it is one, otherwise those of the plans `roko plan run` finds there
/// ([`find_plan_dirs`]), so `plan validate` checks the plans that run
/// (gap-9ed15e). `plan validate --spec-quality` lints the same set
/// (gap-4b3bd5).
///
/// # Errors
///
/// Returns an error when `dir` does not exist, is a file other than
/// `tasks.toml`, or cannot be read, and when two plans under it share a plan
/// id.
pub fn collect_tasks_files(dir: &Path) -> Result<Vec<PathBuf>> {
    if dir.is_file() {
        if dir.file_name().is_some_and(|name| name == "tasks.toml") {
            return Ok(vec![dir.to_path_buf()]);
        }
        bail!(
            "{} is not a plans directory or tasks.toml file",
            dir.display()
        );
    }

    if !dir.exists() {
        bail!("{} does not exist", dir.display());
    }
    if !dir.is_dir() {
        bail!("{} is not a directory", dir.display());
    }

    let plans =
        find_plan_dirs(dir).with_context(|| format!("find the plans in {}", dir.display()))?;
    Ok(plans
        .into_iter()
        .filter(PlanDir::has_tasks)
        .map(|plan| plan.dir.join("tasks.toml"))
        .collect())
}

/// The rules that read the plan alone: `content` is the tasks.toml at
/// `tasks_path`, whose directory plan-relative files resolve against.
fn validate_tasks_text(
    tasks_path: &Path,
    content: &str,
    models: Option<&IndexMap<String, ModelProfile>>,
) -> PlanDiagnostics {
    let path = tasks_path.display().to_string();
    let fallback_plan_id = tasks_path
        .parent()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "unknown-plan".to_string());

    let parsed: Value = match toml::from_str(content) {
        Ok(value) => value,
        Err(error) => {
            return PlanDiagnostics {
                plan_id: fallback_plan_id.clone(),
                path,
                diagnostics: vec![Diagnostic::new(
                    &rules::PLAN_001,
                    Some(fallback_plan_id),
                    None,
                    format!("failed to parse TOML: {error}"),
                )],
                tasks: Vec::new(),
                shown_as_other: Vec::new(),
            };
        }
    };

    let plan_id = parsed
        .get("meta")
        .and_then(Value::as_table)
        .and_then(|meta| meta.get("plan"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or(fallback_plan_id);
    let is_architecture_queue = parsed
        .get("meta")
        .and_then(Value::as_table)
        .is_some_and(is_architecture_queue_meta);
    // 3212: only the plan itself can let its tasks end unverified.
    let allow_unverified = parsed
        .get("meta")
        .and_then(|meta| meta.get("allow_unverified"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut diagnostics = Vec::new();

    // Try parsing with the runtime parser — if this fails, `plan run` would
    // also fail on the same file.  Report any deserialization error so that
    // `plan validate` and `plan run` agree on whether a file is acceptable.
    match roko_cli::task_parser::TasksFile::parse_str(content) {
        Ok(tasks_file) => {
            for schema_issue in tasks_file.validate_against_schema() {
                diagnostics.push(Diagnostic::new(
                    &rules::PLAN_035,
                    Some(plan_id.clone()),
                    None,
                    format!("schema validation failed: {schema_issue}"),
                ));
            }
            // gap-0f3980: a hint that `plan run` ignores should not look like
            // it steers the task.
            for task in &tasks_file.tasks {
                let fields = task.unused_hints();
                if !fields.is_empty() {
                    diagnostics.push(Diagnostic::new(
                        &rules::PLAN_039,
                        Some(plan_id.clone()),
                        Some(task.id.clone()),
                        format!(
                            "task '{}' sets {}, which plan run parses but does not act on yet",
                            task.id,
                            fields.join(", ")
                        ),
                    ));
                }
            }
            // find-70edcb: a verify step that passes only while some text is
            // absent fails correct code that happens to contain it.
            for task in &tasks_file.tasks {
                for step in &task.verify {
                    if !negates_a_grep(&step.command) {
                        continue;
                    }
                    diagnostics.push(Diagnostic::new(
                        &rules::PLAN_042,
                        Some(plan_id.clone()),
                        Some(task.id.clone()),
                        format!(
                            "task '{}' verify step `{}` passes only while some text is absent, \
                             so correct code that contains it fails; check what the code does \
                             instead, with a test or a compile",
                            task.id, step.command
                        ),
                    ));
                }
            }
            // bug-59ed90: a check that hides its test runner's output fails
            // without saying why, to the retry and to the person.
            for check in hidden_output_checks(&tasks_file) {
                diagnostics.push(Diagnostic::new(
                    &rules::PLAN_050,
                    Some(plan_id.clone()),
                    check.task_id.clone(),
                    check.message(),
                ));
            }
            // gap-e2d2e5: a plan whose verify steps all have phases gate
            // learning does not observe teaches the gate thresholds nothing.
            if let Some(message) = gate_learning_message(&tasks_file) {
                diagnostics.push(Diagnostic::new(
                    &rules::PLAN_051,
                    Some(plan_id.clone()),
                    None,
                    message,
                ));
            }
            // 3208: a verify step names the acceptance criteria it checks.
            for task in &tasks_file.tasks {
                diagnostics.extend(covers_diagnostics(task, &plan_id));
            }
            // 3209: a task whose planner left open questions keeps its plan
            // from running until the author answers them in the spec and
            // deletes them.
            for task in &tasks_file.tasks {
                if let Some(message) = open_questions_message(task) {
                    diagnostics.push(Diagnostic::new(
                        &rules::PLAN_045,
                        Some(plan_id.clone()),
                        Some(task.id.clone()),
                        message,
                    ));
                }
            }
            // A role whose safety contract denies write tools cannot produce
            // the task's declared `files`; the task would fail at runtime.
            for issue in tasks_file.write_capability_issues() {
                diagnostics.push(Diagnostic::new(
                    &rules::PLAN_036,
                    Some(plan_id.clone()),
                    Some(issue.task_id.clone()),
                    issue.to_string(),
                ));
            }
            // gap-d14a43: a `[task.accept]` test must exist and pin a real
            // passing count; a verify step that still copies a test out of
            // `accept/` by hand should declare it in `[task.accept]` instead.
            let plan_dir = tasks_path.parent().unwrap_or_else(|| Path::new("."));
            for task in &tasks_file.tasks {
                for issue in roko_cli::task_accept::accept_issues(task, plan_dir) {
                    diagnostics.push(
                        Diagnostic::new(
                            &rules::PLAN_038,
                            Some(plan_id.clone()),
                            Some(task.id.clone()),
                            issue.message,
                        )
                        .with_severity(if issue.blocking {
                            Severity::Error
                        } else {
                            Severity::Warning
                        }),
                    );
                }
            }
            // gap-1d1fa6: a task too big for its tier's executor is a warning,
            // so `--strict` rejects it.
            for issue in roko_cli::plan_policy::validate_tier_sizes(
                &tasks_file,
                roko_cli::plan_policy::PlanExecutionPolicy::for_environment(),
            ) {
                diagnostics.push(Diagnostic::new(
                    issue.rule,
                    Some(plan_id.clone()),
                    issue.task_id,
                    issue.message,
                ));
            }
        }
        Err(runtime_err) => {
            diagnostics.push(Diagnostic::new(
                &rules::PLAN_034,
                Some(plan_id.clone()),
                None,
                format!("plan would fail at runtime: {runtime_err}"),
            ));
        }
    }
    // 3206: `plan run` drops a key it does not read without a word.
    diagnostics.extend(unknown_key_diagnostics(&parsed, &plan_id));
    let tasks = parsed
        .get("task")
        .and_then(Value::as_array)
        .map(|array| {
            array
                .iter()
                .enumerate()
                .map(|(index, task)| snapshot_task(index + 1, task))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    if tasks.is_empty() {
        diagnostics.push(Diagnostic::new(
            &rules::PLAN_002,
            Some(plan_id.clone()),
            None,
            "task array is missing or empty".to_string(),
        ));
    }

    for task in &tasks {
        emit_required_field(
            &mut diagnostics,
            &plan_id,
            task,
            "id",
            task.task_id.as_deref(),
        );
        emit_required_field(
            &mut diagnostics,
            &plan_id,
            task,
            "title",
            task.title.as_deref(),
        );
        emit_required_field(
            &mut diagnostics,
            &plan_id,
            task,
            "role",
            task.role.as_deref(),
        );

        if task.gate_rung_invalid || task.gate_rung.is_some_and(|gate_rung| gate_rung > 6) {
            diagnostics.push(Diagnostic::new(
                &rules::PLAN_007,
                Some(plan_id.clone()),
                task.task_id.clone(),
                format!(
                    "task '{}' uses invalid gate_rung; expected an integer in 0..=6",
                    task.label()
                ),
            ));
        }

        if task.gate_rung == Some(0) && !task.has_verify_steps {
            diagnostics.push(Diagnostic::new(
                &rules::PLAN_011,
                Some(plan_id.clone()),
                task.task_id.clone(),
                format!(
                    "task '{}' sets gate_rung = 0 but has no verify steps",
                    task.label()
                ),
            ));
        }

        // gap-29a84b, 3212: a task that runs no verify step ends unverified,
        // and a plan with an unverified task does not succeed. An error for
        // every role, unless the plan sets `[meta] allow_unverified`; then a
        // warning, which `--strict` rejects.
        if !task.has_verify_steps {
            let (severity, remedy) = if allow_unverified {
                (Severity::Warning, "")
            } else {
                (
                    Severity::Error,
                    "; give it a verify step, or set [meta] allow_unverified = true",
                )
            };
            diagnostics.push(
                Diagnostic::new(
                    &rules::PLAN_037,
                    Some(plan_id.clone()),
                    task.task_id.clone(),
                    format!(
                        "task '{}' has no verify steps: it can only end unverified, and then \
                     its plan does not succeed{remedy}",
                        task.label()
                    ),
                )
                .with_severity(severity),
            );
        }

        if let Some(contract_value) = &task.acceptance_contract {
            // 3230 (decision 3205): the contract evaluator is retired. A
            // contract still parses and its shape is still checked, but
            // nothing enforces it at run time, so it warns when it is the
            // task's only acceptance; beside checked acceptance it is only
            // metadata, such as an architecture packet's parity rows
            // (bug-ac2a51).
            if !task.has_enforced_acceptance {
                diagnostics.push(Diagnostic::new(
                    &rules::PLAN_046,
                    Some(plan_id.clone()),
                    task.task_id.clone(),
                    format!(
                        "task '{}' has an acceptance_contract, which is not enforced at run \
                         time; state its criteria in `acceptance` with verify `covers`, or pin \
                         a test with `[task.accept]`",
                        task.label()
                    ),
                ));
            }
            match contract_value.clone().try_into::<AcceptanceContract>() {
                Ok(contract) => {
                    let decision = contract.validate_contract();
                    // roko-gate's contract check names its own rules
                    // (`ACCEPT_001`, ...), which `plan_rules` registers.
                    for issue in decision.issues {
                        diagnostics.push(Diagnostic {
                            severity: if issue.blocking {
                                Severity::Error
                            } else {
                                Severity::Warning
                            },
                            rule_id: issue.code,
                            plan_id: Some(plan_id.clone()),
                            task_id: task.task_id.clone(),
                            message: format!(
                                "task '{}' has invalid acceptance_contract: {}",
                                task.label(),
                                issue.message
                            ),
                            file: None,
                        });
                    }
                }
                Err(error) => diagnostics.push(Diagnostic::new(
                    &rules::PLAN_012,
                    Some(plan_id.clone()),
                    task.task_id.clone(),
                    format!(
                        "task '{}' has malformed acceptance_contract: {error}",
                        task.label()
                    ),
                )),
            }
        }

        if is_architecture_queue {
            validate_architecture_queue_task(&mut diagnostics, &plan_id, task);
        }
    }

    let mut seen_ids = HashSet::new();
    let mut duplicate_ids = BTreeSet::new();
    let known_ids = tasks
        .iter()
        .filter_map(|task| normalized_field(task.task_id.as_deref()))
        .map(ToOwned::to_owned)
        .collect::<HashSet<_>>();

    for task in &tasks {
        if let Some(task_id) = normalized_field(task.task_id.as_deref())
            && !seen_ids.insert(task_id.to_string())
        {
            duplicate_ids.insert(task_id.to_string());
        }
    }

    for task_id in duplicate_ids {
        diagnostics.push(Diagnostic::new(
            &rules::PLAN_004,
            Some(plan_id.clone()),
            Some(task_id.clone()),
            format!("task id '{task_id}' is duplicated within this plan"),
        ));
    }

    for task in &tasks {
        for dependency in &task.depends_on {
            if !known_ids.contains(dependency.as_str()) {
                diagnostics.push(Diagnostic::new(
                    &rules::PLAN_005,
                    Some(plan_id.clone()),
                    task.task_id.clone(),
                    format!(
                        "task '{}' depends on unknown task '{}'",
                        task.label(),
                        dependency
                    ),
                ));
            }
        }
    }

    let mut valid_deps = BTreeMap::<String, BTreeSet<String>>::new();
    for task in &tasks {
        if let Some(task_id) = normalized_field(task.task_id.as_deref()) {
            valid_deps.insert(
                task_id.to_string(),
                task.depends_on
                    .iter()
                    .filter(|dependency| known_ids.contains(dependency.as_str()))
                    .cloned()
                    .collect(),
            );
        }
    }

    let cycle_nodes = detect_cycle_nodes(&valid_deps);
    for cycle_node in &cycle_nodes {
        let peers = cycle_nodes
            .iter()
            .filter(|candidate| *candidate != cycle_node)
            .cloned()
            .collect::<Vec<_>>();
        let message = if peers.is_empty() {
            format!("task '{cycle_node}' participates in a cycle")
        } else {
            format!(
                "task '{cycle_node}' forms a cycle with {}",
                peers
                    .iter()
                    .map(|peer| format!("'{peer}'"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        diagnostics.push(Diagnostic::new(
            &rules::PLAN_006,
            Some(plan_id.clone()),
            Some(cycle_node.clone()),
            message,
        ));
    }

    let reachable = reachable_from_roots(&tasks, &known_ids);
    for task in &tasks {
        if let Some(task_id) = normalized_field(task.task_id.as_deref())
            && !reachable.contains(task_id)
        {
            diagnostics.push(Diagnostic::new(
                &rules::PLAN_010,
                Some(plan_id.clone()),
                Some(task_id.to_string()),
                format!("task '{task_id}' is reachable from no root"),
            ));
        }
    }

    for task in &tasks {
        if let Some(role) = normalized_field(task.role.as_deref()) {
            let has_template = parse_task_role(role).is_some_and(role_has_compose_template);
            if !has_template {
                diagnostics.push(Diagnostic::new(
                    &rules::PLAN_008,
                    Some(plan_id.clone()),
                    task.task_id.clone(),
                    format!(
                        "task '{}' uses role '{}' which has no template",
                        task.label(),
                        role
                    ),
                ));
            }
        }

        if let Some(model) = normalized_field(task.model.as_deref()) {
            let normalized = normalize_model_alias(model);
            if normalized != model {
                diagnostics.push(
                    Diagnostic::new(
                        &rules::PLAN_012,
                        Some(plan_id.clone()),
                        task.task_id.clone(),
                        format!(
                            "task '{}' uses model alias '{}'; prefer the full name '{}'",
                            task.label(),
                            model,
                            normalized
                        ),
                    )
                    .with_severity(Severity::Warning),
                );
            }
            if let Some(known_models) = models
                && !model_is_known(normalized, known_models)
            {
                diagnostics.push(Diagnostic::new(
                    &rules::PLAN_009,
                    Some(plan_id.clone()),
                    task.task_id.clone(),
                    format!(
                        "task '{}' uses model '{}' which is not configured in roko.toml",
                        task.label(),
                        model
                    ),
                ));
            }
        }
    }

    drop_duplicate_missing_verify(&mut diagnostics);
    sort_diagnostics(&mut diagnostics);

    let tasks = parsed
        .get("task")
        .and_then(Value::as_array)
        .map(|tasks| {
            tasks
                .iter()
                .filter_map(|task| {
                    let id = task.get("id")?.as_str()?.to_string();
                    let title = task
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    Some((id, title.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    PlanDiagnostics {
        plan_id,
        path,
        diagnostics,
        tasks,
        shown_as_other: Vec::new(),
    }
}

/// A task with no verify step is one problem, not two (bug-81993d): the
/// schema check's "missing 'verify'" (PLAN_035) goes when PLAN_037's error
/// reports the same task, since PLAN_037 says why it matters and how to fix
/// it.
fn drop_duplicate_missing_verify(diagnostics: &mut Vec<Diagnostic>) {
    let unchecked: Vec<String> = diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.is(&rules::PLAN_037) && diagnostic.severity == Severity::Error
        })
        .filter_map(|diagnostic| diagnostic.task_id.clone())
        .collect();
    diagnostics.retain(|diagnostic| {
        !diagnostic.is(&rules::PLAN_035)
            || !unchecked.iter().any(|task| {
                diagnostic.message.starts_with(&format!(
                    "schema validation failed: {task}: missing 'verify'"
                ))
            })
    });
}

fn snapshot_task(ordinal: usize, task: &Value) -> TaskSnapshot {
    let table = task.as_table();
    let gate_rung_value = table.and_then(|table| table.get("gate_rung"));

    TaskSnapshot {
        ordinal,
        task_id: table.and_then(|table| string_field(table.get("id"))),
        title: table.and_then(|table| string_field(table.get("title"))),
        role: table.and_then(|table| string_field(table.get("role"))),
        model: table.and_then(|table| {
            string_field(table.get("model")).or_else(|| string_field(table.get("model_hint")))
        }),
        has_depends_on_field: table.is_some_and(|table| table.contains_key("depends_on")),
        depends_on: table
            .and_then(|table| table.get("depends_on"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| string_field(Some(item)))
                    .collect()
            })
            .unwrap_or_default(),
        gate_rung: gate_rung_value
            .and_then(Value::as_integer)
            .and_then(|value| u32::try_from(value).ok()),
        gate_rung_invalid: gate_rung_value.is_some()
            && gate_rung_value
                .and_then(Value::as_integer)
                .and_then(|value| u32::try_from(value).ok())
                .is_none(),
        has_files: table
            .and_then(|table| table.get("files"))
            .or_else(|| table.and_then(|table| table.get("write_files")))
            .and_then(Value::as_array)
            .is_some_and(|files| files.iter().any(|file| string_field(Some(file)).is_some())),
        has_context_read_files: table
            .and_then(|table| table.get("context"))
            .and_then(Value::as_table)
            .and_then(|context| context.get("read_files"))
            .and_then(Value::as_array)
            .is_some_and(|files| {
                files.iter().any(|file| {
                    file.as_table()
                        .and_then(|table| table.get("path"))
                        .and_then(Value::as_str)
                        .is_some_and(|path| !path.trim().is_empty())
                })
            }),
        // Pinned `[task.accept]` tests run as verify steps (gap-d14a43).
        has_verify_steps: table
            .and_then(|table| table.get("verify"))
            .and_then(Value::as_array)
            .is_some_and(|steps| !steps.is_empty())
            || table
                .and_then(|table| table.get("accept"))
                .and_then(Value::as_table)
                .and_then(|accept| accept.get("files"))
                .and_then(Value::as_array)
                .is_some_and(|files| !files.is_empty()),
        has_enforced_acceptance: table.is_some_and(has_enforced_acceptance),
        acceptance_contract: table
            .and_then(|table| table.get("acceptance_contract"))
            .cloned(),
        has_required_parity_ledger_rows: table.is_some_and(has_required_parity_ledger_rows),
        deferral_missing_fields: table
            .and_then(|table| table.get("deferral"))
            .and_then(Value::as_table)
            .map(deferral_missing_fields)
            .unwrap_or_default(),
    }
}

fn is_architecture_queue_meta(meta: &toml::map::Map<String, Value>) -> bool {
    ["queue_kind", "queue_schema", "kind"].iter().any(|field| {
        meta.get(*field)
            .and_then(Value::as_str)
            .is_some_and(|value| value.trim() == "architecture_implementation")
    })
}

fn validate_architecture_queue_task(
    diagnostics: &mut Vec<Diagnostic>,
    plan_id: &str,
    task: &TaskSnapshot,
) {
    let requirements = [
        (
            !task.has_depends_on_field,
            &rules::PLAN_020,
            "declares no depends_on array for dependency metadata",
        ),
        (
            !task.has_context_read_files,
            &rules::PLAN_021,
            "declares no context.read_files source docs",
        ),
        (
            !task.has_files,
            &rules::PLAN_022,
            "declares no files list for likely crates/artifacts",
        ),
        (
            !task.has_verify_steps,
            &rules::PLAN_023,
            "declares no executable verify steps",
        ),
        (
            !task.has_enforced_acceptance,
            &rules::PLAN_024,
            "declares no checked acceptance: criteria in `acceptance` that verify steps \
             `covers`, or a pinned `[task.accept]` test",
        ),
        (
            !task.has_required_parity_ledger_rows,
            &rules::PLAN_025,
            "declares no required parity ledger rows",
        ),
    ];

    for (missing, rule, message) in requirements {
        if missing {
            diagnostics.push(Diagnostic::new(
                rule,
                Some(plan_id.to_string()),
                task.task_id.clone(),
                format!("architecture queue task '{}' {message}", task.label()),
            ));
        }
    }

    for field in &task.deferral_missing_fields {
        diagnostics.push(Diagnostic::new(
            &rules::PLAN_026,
            Some(plan_id.to_string()),
            task.task_id.clone(),
            format!(
                "architecture queue task '{}' has incomplete deferral metadata: missing {field}",
                task.label()
            ),
        ));
    }
}

/// Whether a task's acceptance is checked (decision 3205): criteria in
/// `acceptance` that a verify step `covers`, or a pinned `[task.accept]` test,
/// which runs as a verify step (gap-d14a43).
fn has_enforced_acceptance(table: &toml::map::Map<String, Value>) -> bool {
    let non_empty = |value: Option<&Value>| {
        value
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty())
    };
    let covered = non_empty(table.get("acceptance"))
        && table
            .get("verify")
            .and_then(Value::as_array)
            .is_some_and(|steps| steps.iter().any(|step| non_empty(step.get("covers"))));
    let pinned = non_empty(
        table
            .get("accept")
            .and_then(Value::as_table)
            .and_then(|accept| accept.get("files")),
    );
    covered || pinned
}

fn has_required_parity_ledger_rows(table: &toml::map::Map<String, Value>) -> bool {
    table
        .get("acceptance_contract")
        .and_then(Value::as_table)
        .and_then(|contract| contract.get("parity_ledger"))
        .and_then(Value::as_table)
        .filter(|parity| {
            parity
                .get("required")
                .and_then(Value::as_bool)
                .unwrap_or(true)
        })
        .and_then(|parity| parity.get("rows"))
        .and_then(Value::as_array)
        .is_some_and(|rows| !rows.is_empty())
}

fn deferral_missing_fields(table: &toml::map::Map<String, Value>) -> Vec<&'static str> {
    let string_array_present = |field: &str| {
        table
            .get(field)
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item.as_str().is_some_and(|value| !value.trim().is_empty()))
            })
    };

    let mut missing = Vec::new();
    if !table
        .get("rationale")
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty())
    {
        missing.push("deferral.rationale");
    }
    for field in [
        "prerequisite_runtime_policy_gates",
        "acceptance_gates",
        "risk_notes",
        "parity_requirements",
    ] {
        if !string_array_present(field) {
            missing.push(match field {
                "prerequisite_runtime_policy_gates" => "deferral.prerequisite_runtime_policy_gates",
                "acceptance_gates" => "deferral.acceptance_gates",
                "risk_notes" => "deferral.risk_notes",
                "parity_requirements" => "deferral.parity_requirements",
                _ => unreachable!("checked field list is exhaustive"),
            });
        }
    }
    missing
}

fn string_field(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn normalized_field(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn emit_required_field(
    diagnostics: &mut Vec<Diagnostic>,
    plan_id: &str,
    task: &TaskSnapshot,
    field: &'static str,
    value: Option<&str>,
) {
    if value.is_some_and(|value| !value.trim().is_empty()) {
        return;
    }

    diagnostics.push(Diagnostic::new(
        &rules::PLAN_003,
        Some(plan_id.to_string()),
        task.task_id.clone(),
        format!(
            "task '{}' is missing required field '{}'",
            task.label(),
            field
        ),
    ));
}

fn reachable_from_roots(tasks: &[TaskSnapshot], known_ids: &HashSet<String>) -> HashSet<String> {
    let mut dependents = HashMap::<String, Vec<String>>::new();
    let mut roots = Vec::new();

    for task in tasks {
        let Some(task_id) = normalized_field(task.task_id.as_deref()) else {
            continue;
        };

        let valid_deps = task
            .depends_on
            .iter()
            .filter(|dependency| known_ids.contains(dependency.as_str()))
            .cloned()
            .collect::<Vec<_>>();

        if valid_deps.is_empty() && task.depends_on.is_empty() {
            roots.push(task_id.to_string());
        }

        for dependency in valid_deps {
            dependents
                .entry(dependency)
                .or_default()
                .push(task_id.to_string());
        }
    }

    roots.sort();
    for children in dependents.values_mut() {
        children.sort();
    }

    let mut reachable = HashSet::new();
    let mut stack = roots;
    while let Some(task_id) = stack.pop() {
        if !reachable.insert(task_id.clone()) {
            continue;
        }
        if let Some(children) = dependents.get(&task_id) {
            for child in children.iter().rev() {
                stack.push(child.clone());
            }
        }
    }

    reachable
}

fn role_has_compose_template(role: AgentRole) -> bool {
    matches!(
        role,
        AgentRole::Strategist
            | AgentRole::Implementer
            | AgentRole::Architect
            | AgentRole::Auditor
            | AgentRole::QuickReviewer
            | AgentRole::Scribe
            | AgentRole::Critic
            | AgentRole::AutoFixer
            | AgentRole::IntegrationTester
            | AgentRole::Refactorer
    )
}

fn parse_task_role(role: &str) -> Option<AgentRole> {
    let normalized = role.trim().to_ascii_lowercase();
    let normalized = normalized
        .strip_prefix("agentrole::")
        .unwrap_or(&normalized)
        .replace(['_', ' '], "-");
    Some(match normalized.as_str() {
        "conductor" => AgentRole::Conductor,
        "strategist" => AgentRole::Strategist,
        "implementer" | "engineer" | "coder" => AgentRole::Implementer,
        "architect" => AgentRole::Architect,
        "researcher" => AgentRole::Researcher,
        "auditor" => AgentRole::Auditor,
        // `reviewer` is prompted with the read-only quick-reviewer template.
        "quick-reviewer" | "quickreviewer" | "reviewer" => AgentRole::QuickReviewer,
        "scribe" => AgentRole::Scribe,
        "critic" => AgentRole::Critic,
        "auto-fixer" | "autofixer" => AgentRole::AutoFixer,
        "refactorer" => AgentRole::Refactorer,
        "pre-planner" | "preplanner" => AgentRole::PrePlanner,
        "doc-verifier" | "docverifier" => AgentRole::DocVerifier,
        "integration-tester" | "integrationtester" => AgentRole::IntegrationTester,
        "merge-resolver" | "mergeresolver" => AgentRole::MergeResolver,
        "terminal-validator" | "terminalvalidator" => AgentRole::TerminalValidator,
        "lifecycle-tester"
        | "lifecycletester"
        | "golem-lifecycle-tester"
        | "golemlifecycletester" => AgentRole::LifecycleTester,
        "spec-drift-detector" | "specdriftdetector" => AgentRole::SpecDriftDetector,
        "regression-detector" | "regressiondetector" => AgentRole::RegressionDetector,
        "performance-sentinel" | "performancesentinel" => AgentRole::PerformanceSentinel,
        "coverage-tracker" | "coveragetracker" => AgentRole::CoverageTracker,
        "plan-lifecycle-mgr" | "plan-lifecycle-manager" | "planlifecyclemanager" => {
            AgentRole::PlanLifecycleManager
        }
        "cross-system-tester" | "crosssystemtester" => AgentRole::CrossSystemTester,
        "error-diagnoser" | "errordiagnoser" => AgentRole::ErrorDiagnoser,
        "dep-validator" | "dependency-validator" | "dependencyvalidator" => {
            AgentRole::DependencyValidator
        }
        "pattern-extractor" | "patternextractor" => AgentRole::PatternExtractor,
        "snapshot-comparator" | "snapshotcomparator" => AgentRole::SnapshotComparator,
        "full-loop-validator" | "fullloopvalidator" => AgentRole::FullLoopValidator,
        _ => return None,
    })
}

fn model_is_known(model: &str, known_models: &IndexMap<String, ModelProfile>) -> bool {
    known_models.contains_key(model) || known_models.values().any(|profile| profile.slug == model)
}

/// Extract the workspace package/crate name from a task file path.
///
/// Returns `Some(name)` for paths like `crates/roko-foo/src/lib.rs` and
/// `packages/app-one/package.json`. Returns `None` for paths outside those
/// workspace roots.
fn extract_crate_from_path(path: &str) -> Option<&str> {
    let parts: Vec<&str> = path.splitn(3, '/').collect();
    if parts.len() >= 2 && (parts[0] == "crates" || parts[0] == "packages") {
        Some(parts[1])
    } else {
        None
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct TaskPathReferences {
    task_id: String,
    outputs: BTreeSet<String>,
    prerequisites: BTreeSet<String>,
    depends_on: Vec<String>,
    depends_on_plan: Vec<String>,
}

fn string_array(table: &toml::map::Map<String, Value>, field: &str) -> Vec<String> {
    table
        .get(field)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.as_str()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(ToOwned::to_owned)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Classify task paths according to the executable task schema.
///
/// `files` and `write_files` are mutation outputs and may be created by the
/// task. `context.read_files` are inputs that must exist before dispatch,
/// unless a declared dependency produces the exact path first.
fn collect_task_path_references(parsed: &Value) -> Vec<TaskPathReferences> {
    let mut out = Vec::new();
    let tasks = parsed
        .get("task")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    for task in tasks {
        let table = match task.as_table() {
            Some(table) => table,
            None => continue,
        };

        let task_id = table
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("unknown")
            .to_string();

        let mut outputs = BTreeSet::new();
        for field in ["files", "write_files"] {
            outputs.extend(string_array(table, field));
        }

        let mut prerequisites: BTreeSet<String> = table
            .get("context")
            .and_then(Value::as_table)
            .and_then(|context| context.get("read_files"))
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .filter_map(|file| {
                        file.as_table()
                            .and_then(|table| table.get("path"))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                            .map(ToOwned::to_owned)
                    })
                    .collect()
            })
            .unwrap_or_default();
        // A task's `context_files` join its `read_files` when it is parsed.
        prerequisites.extend(string_array(table, "context_files"));

        out.push(TaskPathReferences {
            task_id,
            outputs,
            prerequisites,
            depends_on: string_array(table, "depends_on"),
            depends_on_plan: string_array(table, "depends_on_plan"),
        });
    }

    out
}

fn parsed_plan_id(parsed: &Value) -> String {
    parsed
        .get("meta")
        .and_then(Value::as_table)
        .and_then(|meta| meta.get("plan"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("unknown-plan")
        .to_string()
}

/// What the plans of a set, the tasks.toml files `tasks_files`, write
/// ([`PlanOutputs`]): each task's `files` and `write_files`, by its plan's
/// `[meta] plan`. A tasks.toml that cannot be read or parsed writes nothing
/// here.
#[must_use]
pub fn collect_plan_output_paths(tasks_files: &[PathBuf]) -> PlanOutputs {
    let mut outputs = PlanOutputs::new();
    for tasks_path in tasks_files {
        if let Ok(content) = std::fs::read_to_string(tasks_path) {
            add_plan_output_paths(&mut outputs, &content);
        }
    }
    outputs
}

/// What the plans beside the one whose tasks.toml is `content`, at
/// `tasks_path`, write, in its own set (the directory above its own), for
/// the plans its tasks depend on (`depends_on_plan`) that `plan_outputs`,
/// what this check counts, leaves out: `plan run plans/b` checks `b` alone.
/// A read one of them writes is refused all the same, since such a run does
/// not run that plan first, but the refusal names it and how to run the set
/// (gap-d3a273). The set is read only when a task depends on such a plan,
/// and never when it is `workdir` itself or outside it.
fn outputs_beside(
    tasks_path: &Path,
    content: &str,
    workdir: &Path,
    plan_outputs: &PlanOutputs,
) -> PlanOutputs {
    let Ok(parsed) = toml::from_str::<Value>(content) else {
        return PlanOutputs::new();
    };
    let left_out: BTreeSet<String> = collect_task_path_references(&parsed)
        .into_iter()
        .flat_map(|task| task.depends_on_plan)
        .filter(|plan| !plan_outputs.contains_key(plan))
        .collect();
    if left_out.is_empty() {
        return PlanOutputs::new();
    }
    let set = tasks_path.parent().and_then(Path::parent);
    let (Some(set), Ok(root)) = (set, workdir.canonicalize()) else {
        return PlanOutputs::new();
    };
    let in_workspace = set
        .canonicalize()
        .is_ok_and(|set| set != root && set.starts_with(&root));
    if !in_workspace {
        return PlanOutputs::new();
    }
    let mut outputs = collect_plan_output_paths(&collect_tasks_files(set).unwrap_or_default());
    outputs.retain(|plan, _| left_out.contains(plan));
    outputs
}

/// [`collect_plan_output_paths`] of the plans under `dir`, as `plan
/// validate` and `plan run` find them ([`collect_tasks_files`]), with
/// `content` read as the tasks.toml at `tasks_path`, one of them or about to
/// be: the source an editor is about to save there, in place of the file.
/// A `dir` whose plans cannot be found adds none.
#[must_use]
pub fn collect_set_output_paths(dir: &Path, tasks_path: &Path, content: &str) -> PlanOutputs {
    let others: Vec<PathBuf> = collect_tasks_files(dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|file| file != tasks_path)
        .collect();
    let mut outputs = collect_plan_output_paths(&others);
    add_plan_output_paths(&mut outputs, content);
    outputs
}

/// Add what the plan whose tasks.toml is `content` writes to `outputs`,
/// under its `[meta] plan`. A text that does not parse writes nothing.
fn add_plan_output_paths(outputs: &mut PlanOutputs, content: &str) {
    let Ok(parsed) = toml::from_str::<Value>(content) else {
        return;
    };
    let plan_outputs = outputs.entry(parsed_plan_id(&parsed)).or_default();
    for task in collect_task_path_references(&parsed) {
        plan_outputs.extend(task.outputs);
    }
}

fn dependency_created_paths(
    task: &TaskPathReferences,
    tasks_by_id: &HashMap<String, TaskPathReferences>,
    plan_output_paths: &PlanOutputs,
) -> BTreeSet<String> {
    let mut created = BTreeSet::new();
    let mut visited = HashSet::new();
    let mut pending = task.depends_on.clone();

    while let Some(dependency_id) = pending.pop() {
        if !visited.insert(dependency_id.clone()) {
            continue;
        }
        if let Some(dependency) = tasks_by_id.get(&dependency_id) {
            created.extend(dependency.outputs.iter().cloned());
            pending.extend(dependency.depends_on.iter().cloned());
        }
    }

    for plan_id in &task.depends_on_plan {
        if let Some(outputs) = plan_output_paths.get(plan_id) {
            created.extend(outputs.iter().cloned());
        }
    }

    created
}

/// The lint's finding for `file_path`, a read prerequisite of task `task_id`
/// of plan `plan_id` that is not there and that nothing the check counts
/// writes: PLAN_030 when it lies in a crate or package the workspace does not
/// have, else PLAN_031. `written_beside` names the plan beside it that writes
/// the file and the command that runs the set, when a plan the task depends
/// on that the check leaves out writes it (gap-d3a273).
fn missing_prerequisite_diagnostic(
    plan_id: &str,
    task_id: &str,
    file_path: &str,
    written_beside: Option<(&str, String)>,
    existing_crates: &HashSet<String>,
    existing_packages: &HashSet<String>,
) -> Diagnostic {
    let missing_workspace_root = match file_path.split_once('/') {
        Some(("crates", _)) => extract_crate_from_path(file_path)
            .filter(|crate_name| !existing_crates.contains(*crate_name))
            .map(|crate_name| ("crate", crate_name, "crates/")),
        Some(("packages", _)) => extract_crate_from_path(file_path)
            .filter(|package_name| !existing_packages.contains(*package_name))
            .map(|package_name| ("package", package_name, "packages/")),
        _ => None,
    };

    let diagnostic = if let Some((writer, run_the_set)) = written_beside {
        Diagnostic::new(
            if missing_workspace_root.is_some() {
                &rules::PLAN_030
            } else {
                &rules::PLAN_031
            },
            Some(plan_id.to_string()),
            Some(task_id.to_string()),
            format!(
                "task '{task_id}' requires prerequisite '{file_path}', which plan '{writer}' \
                 writes, and this check does not include plan '{writer}'; run '{writer}' \
                 first, or run the set: `{run_the_set}`"
            ),
        )
    } else if let Some((kind, name, root)) = missing_workspace_root {
        Diagnostic::new(
            &rules::PLAN_030,
            Some(plan_id.to_string()),
            Some(task_id.to_string()),
            format!(
                "task '{}' requires prerequisite '{}' in {} '{}' which does not exist in {}",
                task_id, file_path, kind, name, root
            ),
        )
    } else {
        Diagnostic::new(
            &rules::PLAN_031,
            Some(plan_id.to_string()),
            Some(task_id.to_string()),
            format!(
                "task '{}' requires prerequisite '{}' which does not exist on disk and is not created by a declared dependency",
                task_id, file_path
            ),
        )
    };
    Diagnostic {
        file: Some(file_path.to_string()),
        ..diagnostic
    }
}

/// The `context.read_files` prerequisites of `content`, the tasks.toml at
/// `tasks_path`, that neither exist under `workdir` nor come from a declared
/// dependency, a task of the plan or a plan in `plan_output_paths`.
fn file_reference_diagnostics(
    tasks_path: &Path,
    content: &str,
    workdir: &Path,
    plan_output_paths: &PlanOutputs,
    beside: &PlanOutputs,
) -> Result<Vec<Diagnostic>> {
    let parsed: Value =
        toml::from_str(content).with_context(|| format!("parse TOML {}", tasks_path.display()))?;
    let plan_id = parsed_plan_id(&parsed);
    let existing_crates = collect_workspace_package_names(workdir, "crates");
    let existing_packages = collect_workspace_package_names(workdir, "packages");
    let tasks = collect_task_path_references(&parsed);
    let tasks_by_id = tasks
        .iter()
        .cloned()
        .map(|task| (task.task_id.clone(), task))
        .collect::<HashMap<_, _>>();
    let mut diagnostics = Vec::new();

    for task in &tasks {
        let created_by_dependencies =
            dependency_created_paths(task, &tasks_by_id, plan_output_paths);
        for prerequisite in &task.prerequisites {
            if workdir.join(prerequisite).exists() || created_by_dependencies.contains(prerequisite)
            {
                continue;
            }

            let written_beside = roko_cli::plan_policy::plan_beside_that_writes(
                &task.depends_on_plan,
                prerequisite,
                beside,
            )
            .map(|writer| {
                let plan_dir = tasks_path.parent().unwrap_or_else(|| Path::new("."));
                (
                    writer,
                    roko_cli::plan_policy::run_the_set(workdir, plan_dir),
                )
            });
            diagnostics.push(missing_prerequisite_diagnostic(
                &plan_id,
                &task.task_id,
                prerequisite,
                written_beside,
                &existing_crates,
                &existing_packages,
            ));
        }
    }

    Ok(diagnostics)
}

fn collect_workspace_package_names(workdir: &Path, root_dir_name: &str) -> HashSet<String> {
    let mut names = HashSet::new();
    let root = workdir.join(root_dir_name);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return names;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
            names.insert(name.to_string());
        }
    }

    names
}

/// Validate that task prerequisites exist in the workspace.
///
/// Task `files`/`write_files` are outputs and may be created by the task.
/// `context.read_files` are prerequisites and must already exist, unless an
/// explicitly declared task dependency produces the exact path.
pub fn validate_file_references(tasks_path: &Path, workdir: &Path) -> Result<Vec<Diagnostic>> {
    let content = std::fs::read_to_string(tasks_path)
        .with_context(|| format!("read {}", tasks_path.display()))?;
    file_reference_diagnostics(
        tasks_path,
        &content,
        workdir,
        &HashMap::new(),
        &HashMap::new(),
    )
}

/// Phrases that indicate ungrounded generation in an existing workspace.
///
/// These phrases should never appear in a plan generated for a workspace with
/// existing crates.
const GREENFIELD_PHRASES: &[&str] = &[
    "no rust crates exist",
    "no existing crates",
    "starting from scratch",
    "greenfield project",
    "greenfield implementation",
    "new project from scratch",
    "no existing code",
    "empty workspace",
];

/// Validate that a plan does not treat an existing workspace as greenfield.
///
/// Checks:
/// 1. Task prompts for "create crate X" where X already exists -> PLAN_032 Error
/// 2. Task prompts for banned greenfield phrases in a non-empty workspace -> PLAN_033 Error
///
/// If workspace is empty (no crates dir or zero members), all checks are skipped.
fn validate_no_greenfield_duplicates(
    parsed: &Value,
    plan_id: &str,
    existing_crates: &HashSet<String>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();

    if existing_crates.is_empty() {
        return diagnostics;
    }

    let plan_id = plan_id.to_owned();
    let existing_crates_lower = existing_crates
        .iter()
        .map(|crate_name| crate_name.to_ascii_lowercase())
        .collect::<HashSet<_>>();

    let tasks = parsed
        .get("task")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    for task in tasks {
        let table = match task.as_table() {
            Some(table) => table,
            None => continue,
        };
        let task_id = table
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();

        let text_fields = [
            table.get("prompt").and_then(Value::as_str),
            table.get("description").and_then(Value::as_str),
            table.get("title").and_then(Value::as_str),
        ];

        for text in text_fields.into_iter().flatten() {
            let text_lower = text.to_ascii_lowercase();

            for pattern in &["create crate ", "new crate ", "add crate "] {
                if let Some(idx) = text_lower.find(pattern) {
                    let after_raw = &text[idx + pattern.len()..];
                    let candidate = after_raw.trim_start_matches(|c: char| {
                        c.is_whitespace()
                            || matches!(
                                c,
                                '`' | '"' | '\'' | ':' | ',' | '.' | ';' | '(' | '[' | '{' | '='
                            )
                    });
                    let proposed = candidate
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                        .collect::<String>()
                        .to_ascii_lowercase();

                    if !proposed.is_empty() && existing_crates_lower.contains(&proposed) {
                        diagnostics.push(Diagnostic::new(&rules::PLAN_032, Some(plan_id.clone()), Some(task_id.clone()), format!(
                                "task '{}' proposes creating crate '{}' which already exists in the workspace",
                                task_id, proposed
                            )));
                    }
                }
            }

            for phrase in GREENFIELD_PHRASES {
                if text_lower.contains(phrase) {
                    diagnostics.push(Diagnostic::new(&rules::PLAN_033, Some(plan_id.clone()), Some(task_id.clone()), format!(
                            "task '{}' contains greenfield claim '{}' but workspace has {} existing crates",
                            task_id,
                            phrase,
                            existing_crates.len()
                        )));
                }
            }
        }
    }

    diagnostics
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn extract_crate_from_path_handles_workspace_roots() {
        assert_eq!(
            extract_crate_from_path("crates/roko-foo/src/lib.rs"),
            Some("roko-foo")
        );
        assert_eq!(
            extract_crate_from_path("packages/app-one/package.json"),
            Some("app-one")
        );
        assert_eq!(extract_crate_from_path("src/lib.rs"), None);
    }

    #[test]
    fn collect_task_path_references_classifies_outputs_and_prerequisites() {
        let parsed: Value = toml::from_str(
            r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
files = ["src/lib.rs", "docs/guide.md"]
write_files = ["crates/roko-cli/src/plan_validate.rs", " "]
depends_on = []
context_files = ["Cargo.lock", "Cargo.toml"]

[task.context]
read_files = [
  { path = "Cargo.toml", why = "workspace manifest" },
  { path = " ", why = "ignored empty path" },
]

[[task]]
id = "T2"
write_files = ["docs/guide.md", "packages/app-one/package.json"]
depends_on = ["T1"]
depends_on_plan = ["foundation"]
"#,
        )
        .unwrap();

        let refs = collect_task_path_references(&parsed);
        assert_eq!(refs.len(), 2);
        assert_eq!(
            refs[0].outputs,
            BTreeSet::from([
                "crates/roko-cli/src/plan_validate.rs".to_string(),
                "docs/guide.md".to_string(),
                "src/lib.rs".to_string(),
            ])
        );
        // `context_files` are read files too (gap-0f3980).
        assert_eq!(
            refs[0].prerequisites,
            BTreeSet::from(["Cargo.lock".to_string(), "Cargo.toml".to_string()])
        );
        assert_eq!(refs[1].depends_on, vec!["T1"]);
        assert_eq!(refs[1].depends_on_plan, vec!["foundation"]);
    }

    #[test]
    fn validate_file_references_warns_for_missing_workspace_paths() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        fs::create_dir_all(root.join("plans/demo")).unwrap();
        fs::create_dir_all(root.join("crates/existing-crate/src")).unwrap();
        // The plan's check runs cargo from the root (PLAN_059).
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\n",
        )
        .unwrap();
        fs::write(
            root.join("crates/existing-crate/Cargo.toml"),
            "[package]\nname = \"existing-crate\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(root.join("crates/existing-crate/src/lib.rs"), "// exists\n").unwrap();
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/existing.md"), "# exists\n").unwrap();
        fs::create_dir_all(root.join("packages/existing-app")).unwrap();
        fs::write(
            root.join("packages/existing-app/package.json"),
            "{\n  \"name\": \"existing-app\"\n}\n",
        )
        .unwrap();

        let tasks_path = root.join("plans/demo/tasks.toml");
        fs::write(
            &tasks_path,
            r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Validate file refs"
role = "implementer"
files = [
  "crates/output-crate/src/lib.rs",
  "docs/generated.md",
]
depends_on = []
verify = [{ phase = "compile", command = "cargo check -p roko-cli" }]

[task.context]
read_files = [
  { path = "crates/existing-crate/src/lib.rs", why = "existing input" },
  { path = "crates/existing-crate/src/missing.rs", why = "missing file in existing crate" },
  { path = "crates/missing-crate/src/lib.rs", why = "missing crate input" },
  { path = "docs/existing.md", why = "existing input" },
  { path = "docs/missing.md", why = "missing input" },
  { path = "packages/existing-app/package.json", why = "existing package input" },
  { path = "packages/missing-app/package.json", why = "missing package input" },
]
"#,
        )
        .unwrap();

        let plans_dir = root.join("plans");

        let no_workdir = validate_plans_dir(plans_dir.as_path(), None).unwrap();
        assert_eq!(no_workdir.totals.errors, 0);
        assert_eq!(no_workdir.totals.warnings, 0);

        let diagnostics = validate_file_references(&tasks_path, root).unwrap();
        assert_eq!(diagnostics.len(), 4);
        assert!(
            diagnostics
                .iter()
                .any(|diag| diag.is(&rules::PLAN_030) && diag.message.contains("missing-crate"))
        );
        assert!(
            diagnostics
                .iter()
                .any(|diag| diag.is(&rules::PLAN_030) && diag.message.contains("missing-app"))
        );
        assert!(
            diagnostics
                .iter()
                .any(|diag| diag.is(&rules::PLAN_031) && diag.message.contains("docs/missing.md"))
        );
        assert!(diagnostics.iter().any(|diag| {
            diag.is(&rules::PLAN_031) && diag.message.contains("existing-crate/src/missing.rs")
        }));
        assert!(
            !diagnostics
                .iter()
                .any(|diag| diag.message.contains("existing-crate/src/lib.rs"))
        );
        assert!(
            !diagnostics
                .iter()
                .any(|diag| diag.message.contains("existing-app/package.json"))
        );
        assert!(
            !diagnostics
                .iter()
                .any(|diag| diag.message.contains("output-crate")
                    || diag.message.contains("generated.md"))
        );

        let with_workdir =
            validate_plans_dir_with_workdir(plans_dir.as_path(), None, Some(root)).unwrap();
        assert_eq!(with_workdir.totals.errors, 0);
        assert_eq!(with_workdir.totals.warnings, 4);
        assert_eq!(with_workdir.plans.len(), 1);
        assert!(
            with_workdir.plans[0]
                .diagnostics
                .iter()
                .any(|diag| diag.is(&rules::PLAN_030))
        );
        assert!(
            with_workdir.plans[0]
                .diagnostics
                .iter()
                .any(|diag| diag.is(&rules::PLAN_031))
        );
    }

    /// gap-29a84b, 3212: a task with no verify steps is a PLAN_037 error,
    /// whatever its role; in a plan that sets `allow_unverified` it is a
    /// warning, which `plan validate --strict` rejects.
    #[test]
    fn task_without_verify_is_an_error_unless_the_plan_allows_it() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("plans/demo")).unwrap();
        fs::write(
            root.join("plans/demo/tasks.toml"),
            r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Write the code"
role = "implementer"
files = ["src/lib.rs"]
depends_on = []
verify = [{ phase = "compile", command = "cargo check -p roko-cli" }]

[[task]]
id = "T2"
title = "Document it"
role = "scribe"
files = ["docs/guide.md"]
depends_on = ["T1"]
"#,
        )
        .unwrap();

        let report = validate_plans_dir(root.join("plans").as_path(), None).unwrap();

        let unverifiable = report
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .filter(|diag| diag.is(&rules::PLAN_037))
            .collect::<Vec<_>>();
        assert_eq!(unverifiable.len(), 1, "{report:?}");
        assert_eq!(unverifiable[0].task_id.as_deref(), Some("T2"));
        assert_eq!(unverifiable[0].severity, Severity::Error);
        assert_eq!(report.totals.errors, 1, "{report:?}");
        assert_eq!(report.exit_code(false), 1, "an error without --strict");

        let tasks = root.join("plans/demo/tasks.toml");
        let content = fs::read_to_string(&tasks).unwrap();
        let allowed = content.replace(
            "plan = \"demo\"\n",
            "plan = \"demo\"\nallow_unverified = true\n",
        );
        fs::write(&tasks, allowed).unwrap();
        let report = validate_plans_dir(root.join("plans").as_path(), None).unwrap();
        let unverifiable = report
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .filter(|diag| diag.is(&rules::PLAN_037))
            .collect::<Vec<_>>();
        assert_eq!(unverifiable.len(), 1, "{report:?}");
        assert_eq!(unverifiable[0].severity, Severity::Warning);
        assert_eq!(report.totals.errors, 0, "{report:?}");
        assert_eq!(report.exit_code(false), 0, "a warning without --strict");
        assert_eq!(report.exit_code(true), 1, "--strict rejects it");
    }

    /// gap-1d1fa6: a task over its tier's size limits is a PLAN_TIER_SIZE
    /// warning, which `--strict` rejects; the same task as integrative passes.
    #[test]
    fn task_over_its_tier_size_is_a_warning() {
        for (tier, flagged) in [("mechanical", true), ("integrative", false)] {
            let temp = TempDir::new().unwrap();
            let root = temp.path();
            fs::create_dir_all(root.join("plans/demo")).unwrap();
            fs::write(
                root.join("plans/demo/tasks.toml"),
                format!(
                    r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Rename the setting everywhere"
role = "implementer"
tier = "{tier}"
files = ["src/a.rs", "src/b.rs", "src/c.rs", "src/d.rs", "src/e.rs", "src/f.rs"]
max_loc = 150
depends_on = []
verify = [{{ phase = "compile", command = "cargo check -p roko-cli" }}]
"#
                ),
            )
            .unwrap();

            let report = validate_plans_dir(root.join("plans").as_path(), None).unwrap();

            let oversized = report
                .plans
                .iter()
                .flat_map(|plan| &plan.diagnostics)
                .filter(|diag| diag.is(&rules::PLAN_TIER_SIZE))
                .collect::<Vec<_>>();
            assert_eq!(oversized.len(), usize::from(flagged), "{tier}: {report:?}");
            assert_eq!(report.totals.errors, 0, "{report:?}");
            assert_eq!(report.exit_code(false), 0, "{tier}");
            assert_eq!(report.exit_code(true), i32::from(flagged), "{tier}");
            if flagged {
                assert_eq!(oversized[0].severity, Severity::Warning);
                assert_eq!(oversized[0].task_id.as_deref(), Some("T1"));
                assert!(
                    oversized[0]
                        .message
                        .contains("raise its tier to integrative"),
                    "{}",
                    oversized[0].message
                );
            }
        }
    }

    /// gap-8c0a20: a tier that `TaskTier::parse` cannot read is a PLAN_035
    /// schema error (`plan run` refuses the plan on the same check); a tier
    /// alias passes.
    #[test]
    fn unknown_tier_is_a_schema_error_and_tier_aliases_pass() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("plans/demo")).unwrap();
        fs::write(
            root.join("plans/demo/tasks.toml"),
            r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Rename the field"
role = "implementer"
tier = "T0"
files = ["src/lib.rs"]
depends_on = []
verify = [{ phase = "compile", command = "cargo check -p roko-cli" }]

[[task]]
id = "T2"
title = "Wire the field through"
role = "implementer"
tier = "mechancial"
files = ["src/lib.rs"]
depends_on = ["T1"]
verify = [{ phase = "compile", command = "cargo check -p roko-cli" }]
"#,
        )
        .unwrap();

        let report = validate_plans_dir(root.join("plans").as_path(), None).unwrap();

        let tier_errors = report
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .filter(|diag| diag.message.contains("unknown tier"))
            .collect::<Vec<_>>();
        assert_eq!(tier_errors.len(), 1, "{report:?}");
        assert_eq!(tier_errors[0].rule_id, "PLAN_035");
        assert_eq!(tier_errors[0].severity, Severity::Error);
        assert!(
            tier_errors[0]
                .message
                .contains("T2: unknown tier 'mechancial'"),
            "{report:?}"
        );
        assert_eq!(report.exit_code(true), 1, "--strict rejects it");
    }

    /// find-70edcb: a verify step that negates a grep is a PLAN_042 warning.
    #[test]
    fn a_negative_grep_verify_step_is_a_plan_042_warning() {
        assert!(negates_a_grep("! grep -q TODO src/lib.rs"));
        assert!(negates_a_grep("cargo check -p demo && ! rg unwrap src/"));
        assert!(!negates_a_grep("grep -q 'pub fn run' src/lib.rs"));
        assert!(!negates_a_grep("test ! -f src/old.rs"));

        let temp = TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("plans/demo")).unwrap();
        fs::write(
            root.join("plans/demo/tasks.toml"),
            r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Remove the TODOs"
role = "implementer"
files = ["src/lib.rs"]
depends_on = []
verify = [{ phase = "structural", command = "! grep -q TODO src/lib.rs" }]
"#,
        )
        .unwrap();

        let report = validate_plans_dir(root.join("plans").as_path(), None).unwrap();

        let negative = report
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .filter(|diag| diag.is(&rules::PLAN_042))
            .collect::<Vec<_>>();
        assert_eq!(negative.len(), 1, "{report:?}");
        assert_eq!(negative[0].severity, Severity::Warning);
        assert_eq!(negative[0].task_id.as_deref(), Some("T1"));
    }

    /// gap-e2d2e5: a plan none of whose verify steps has a phase gate
    /// learning observes, though one runs tests, gets one PLAN_051 warning
    /// that names the step; an `acceptance` phase on that step clears it, and
    /// a plan of custom checks only gets none.
    #[test]
    fn plan_validate_warns_when_no_verify_step_feeds_gate_learning() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let plan = |phase: &str, command: &str| {
            format!(
                r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Synth voice"
role = "implementer"
files = ["synth/voice.py"]
depends_on = []
verify = [{{ phase = "structural", command = "test -f synth/voice.py" }}]

[[task]]
id = "T2"
title = "Synth envelope"
role = "implementer"
files = ["synth/env.py"]
depends_on = ["T1"]
verify = [{{ phase = "{phase}", command = "{command}" }}]
"#
            )
        };
        let warnings = |phase: &str, command: &str| {
            fs::create_dir_all(root.join("plans/demo")).unwrap();
            fs::write(root.join("plans/demo/tasks.toml"), plan(phase, command)).unwrap();
            let report = validate_plans_dir(root.join("plans").as_path(), None).unwrap();
            report
                .plans
                .iter()
                .flat_map(|plan| &plan.diagnostics)
                .filter(|diag| diag.is(&rules::PLAN_051))
                .cloned()
                .collect::<Vec<_>>()
        };
        let unittest = "python3 -m unittest tests.test_env";

        let unobserved = warnings("check", unittest);
        let [warning] = unobserved.as_slice() else {
            panic!("one PLAN_051 warning: {unobserved:?}");
        };
        assert_eq!(warning.severity, Severity::Warning);
        assert_eq!(warning.task_id, None);
        assert!(
            warning
                .message
                .contains("though task 'T2' verify step 1 runs tests under the phase 'check'"),
            "{}",
            warning.message
        );
        assert!(warnings("acceptance", unittest).is_empty());
        assert!(warnings("content", "grep -q envelope synth/env.py").is_empty());
    }

    /// bug-59ed90: a check that pipes, redirects or captures its test
    /// runner's output is a PLAN_050 warning that names the runner to run on
    /// its own: fresh-guide's guessed-count check, a pinned test's runner and
    /// a whole-plan step. Plain and `grep -q`-guarded runners pass.
    #[test]
    fn plan_validate_warns_on_a_check_that_hides_its_runner_output() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("plans/demo")).unwrap();
        fs::write(
            root.join("plans/demo/tasks.toml"),
            r#"
[meta]
plan = "demo"

[[meta.verify]]
phase = "test"
command = "cargo test 2>&1 | grep -q 'test result: ok'"

[[task]]
id = "T1"
title = "Test the new flags"
role = "implementer"
files = ["tests/test_cli.py"]
depends_on = []

[[task.verify]]
phase = "test"
command = "python3 -m unittest tests.test_cli 2>&1 | grep -E '^Ran [0-9]+ test' | awk '{if ($2 >= 11) exit 0; else exit 1}'"

[[task.accept.files]]
src = "accept/test_new_flags.py"
dest = "tests/test_new_flags.py"
runner = "python3 -m unittest tests.test_new_flags -v 2>&1 | tail -5"
count = 5

[[task]]
id = "T2"
title = "Count characters"
role = "implementer"
files = ["wordy/cli.py", "tests/test_cli.py"]
depends_on = ["T1"]

[[task.verify]]
phase = "test"
command = "python3 -m unittest tests.test_cli.CharsTests"

[[task.verify]]
phase = "test"
command = "grep -qw 'def test_chars' tests/test_cli.py && pytest tests/test_cli.py -k chars"
"#,
        )
        .unwrap();

        let report = validate_plans_dir(root.join("plans").as_path(), None).unwrap();

        let hidden = report
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .filter(|diag| diag.is(&rules::PLAN_050))
            .collect::<Vec<_>>();
        assert_eq!(hidden.len(), 3, "{report:?}");
        assert!(
            hidden.iter().all(|diag| diag.severity == Severity::Warning),
            "{hidden:?}"
        );
        let find = |owner: &str| {
            hidden
                .iter()
                .find(|diag| diag.message.starts_with(owner))
                .unwrap_or_else(|| panic!("no warning for {owner}: {hidden:?}"))
        };
        let step = find("task 'T1' verify step 1 `python3 -m unittest tests.test_cli 2>&1");
        assert_eq!(step.task_id.as_deref(), Some("T1"));
        assert!(
            step.message.contains(
                "pipes the output of `python3 -m unittest tests.test_cli` into `grep`, `awk` \
                 and checks a count on it, so when it fails neither the retry nor the person \
                 sees why; a test count also fails correct work"
            ),
            "{}",
            step.message
        );
        assert!(
            step.message
                .contains("run `python3 -m unittest tests.test_cli` on its own"),
            "{}",
            step.message
        );
        let runner = find(
            "task 'T1' [task.accept] runner 1 `python3 -m unittest tests.test_new_flags -v 2>&1 | \
             tail -5` pipes the output of",
        );
        assert_eq!(runner.task_id.as_deref(), Some("T1"));
        assert!(
            runner.message.contains(
                "the runner is the test command alone: `python3 -m unittest tests.test_new_flags -v`"
            ),
            "{}",
            runner.message
        );
        let whole_plan = find("[[meta.verify]] step 1 `cargo test 2>&1");
        assert_eq!(whole_plan.task_id, None);
    }

    /// 3208: a verify step's `covers` must name one of its task's acceptance
    /// criteria (a PLAN_044 error), and a task that uses `covers` gets a
    /// PLAN_044 warning for each criterion no step covers. A task without
    /// `covers` gets neither.
    #[test]
    fn covers_must_name_an_acceptance_criterion() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("plans/demo")).unwrap();
        fs::write(
            root.join("plans/demo/tasks.toml"),
            r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Retry limit"
role = "implementer"
files = ["src/config.rs"]
depends_on = []
acceptance = [
  "AC1: a negative limit is rejected",
  "the default limit is 3",
  "AC7: the limit is logged",
]

[[task.verify]]
phase = "test"
command = "cargo test -p demo --lib retry"
covers = ["AC1", "AC9"]

[[task.verify]]
phase = "test"
command = "cargo test -p demo --lib config"
covers = ["AC2"]

[[task]]
id = "T2"
title = "Retry docs"
role = "implementer"
files = ["docs/retry.md"]
depends_on = []
acceptance = ["the docs name the limit"]
verify = [{ phase = "structural", command = "grep -q limit docs/retry.md" }]
"#,
        )
        .unwrap();

        let report = validate_plans_dir(root.join("plans").as_path(), None).unwrap();

        let covers = report
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .filter(|diag| diag.is(&rules::PLAN_044))
            .collect::<Vec<_>>();
        assert_eq!(covers.len(), 2, "{report:?}");
        assert_eq!(covers[0].severity, Severity::Error);
        assert_eq!(covers[0].task_id.as_deref(), Some("T1"));
        assert_eq!(
            covers[0].message,
            "task 'T1' verify step 1 covers `AC9`, which is not one of its acceptance criteria: \
             its criteria are AC1, AC2, AC7"
        );
        assert_eq!(covers[1].severity, Severity::Warning);
        assert_eq!(covers[1].task_id.as_deref(), Some("T1"));
        assert_eq!(
            covers[1].message,
            "task 'T1' acceptance criterion AC7 is covered by no verify step: AC7: the limit is \
             logged"
        );
        assert_eq!(report.totals.errors, 1, "{report:?}");
    }

    /// gap-9ed15e: `plan validate` checks the plans `plan run` finds: none
    /// under `_meta/` or a dot-directory, and none nested in another plan.
    #[test]
    fn validate_reads_the_plans_that_discovery_finds() {
        let temp = TempDir::new().unwrap();
        let plans = temp.path().join("plans");
        for dir in ["demo", "demo/nested", "_meta/notes", ".hidden/old"] {
            fs::create_dir_all(plans.join(dir)).unwrap();
            fs::write(plans.join(dir).join("tasks.toml"), "[meta]\nplan = \"x\"\n").unwrap();
        }

        let files = collect_tasks_files(&plans).unwrap();

        assert_eq!(files, [plans.join("demo/tasks.toml")]);
    }

    /// `replan_strategy`, a key no run reads, still parses, and `plan
    /// validate` says once that plan run ignores it (PLAN_043).
    #[test]
    fn replan_strategy_parses_and_is_a_plan_043_warning() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("plans/demo")).unwrap();
        let toml = r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Write the code"
role = "implementer"
files = ["src/lib.rs"]
depends_on = []
replan_strategy = "decompose"
verify = [{ phase = "compile", command = "cargo check -p roko-cli" }]
"#;
        fs::write(root.join("plans/demo/tasks.toml"), toml).unwrap();
        assert!(roko_cli::task_parser::TasksFile::parse_str(toml).is_ok());

        let report = validate_plans_dir(root.join("plans").as_path(), None).unwrap();

        let ignored: Vec<&str> = report
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .filter(|diag| diag.is(&rules::PLAN_043))
            .map(|diag| diag.message.as_str())
            .collect();
        assert_eq!(ignored.len(), 1, "{report:?}");
        assert!(
            ignored[0].starts_with(
                "task 'T1' [[task]] has unknown key `replan_strategy`, which plan run ignores"
            ),
            "{report:?}"
        );
        assert_eq!(report.totals.errors, 0, "{report:?}");
    }

    /// gap-0f3980: a hint that `plan run` parses but ignores is a PLAN_039
    /// warning naming it; a hint it acts on is not.
    #[test]
    fn unused_task_hints_are_a_plan_039_warning() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("plans/demo")).unwrap();
        fs::write(
            root.join("plans/demo/tasks.toml"),
            r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Write the code"
role = "implementer"
files = ["src/lib.rs"]
depends_on = []
category = "verification"
quality_profile = "hardened"
tags = ["parser"]
verify = [{ phase = "compile", command = "cargo check -p roko-cli" }]
"#,
        )
        .unwrap();

        let report = validate_plans_dir(root.join("plans").as_path(), None).unwrap();

        let unused = report
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .filter(|diag| diag.is(&rules::PLAN_039))
            .collect::<Vec<_>>();
        assert_eq!(unused.len(), 1, "{report:?}");
        assert_eq!(unused[0].severity, Severity::Warning);
        assert_eq!(unused[0].task_id.as_deref(), Some("T1"));
        assert!(
            unused[0]
                .message
                .contains("sets tags, which plan run parses but does not act on yet"),
            "{report:?}"
        );
        assert_eq!(report.totals.errors, 0, "{report:?}");
    }

    /// gap-dbf2a6: a `rung` hint must name one of its task's ladder rungs
    /// (PLAN_040), and a task on the ladder that pins a model gets a PLAN_041
    /// warning.
    #[test]
    fn rung_hints_and_model_pins_are_checked_against_the_ladder() {
        let tasks = roko_cli::task_parser::TasksFile::parse_str(
            r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Rework error recovery"
role = "implementer"
tier = "mechanical"
rung = "strong"

[[task]]
id = "T2"
title = "Misspelt rung"
role = "implementer"
rung = "stronk"

[[task]]
id = "T3"
title = "Pinned model"
role = "implementer"
model_hint = "claude-sonnet-4-6"
"#,
        )
        .unwrap();

        let diagnostics = ladder_diagnostics(&tasks, "demo", &LadderConfig::default());
        let found: Vec<(&str, Severity, Option<&str>)> = diagnostics
            .iter()
            .map(|diag| {
                (
                    diag.rule_id.as_str(),
                    diag.severity,
                    diag.task_id.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("PLAN_040", Severity::Error, Some("T2")),
                ("PLAN_041", Severity::Warning, Some("T3")),
            ]
        );
        assert!(diagnostics[0].message.contains("rung 'stronk'"));
        assert!(
            diagnostics[1]
                .message
                .contains("model_hint = 'claude-sonnet-4-6'")
        );

        // With the ladder off a pin bypasses nothing, but an unknown rung is
        // still an error.
        let off = LadderConfig {
            enabled: false,
            ..LadderConfig::default()
        };
        let rules: Vec<String> = ladder_diagnostics(&tasks, "demo", &off)
            .into_iter()
            .map(|diag| diag.rule_id)
            .collect();
        assert_eq!(rules, ["PLAN_040"]);
    }

    /// gap-dbf2a6: plan generation drops a drafted task's `rung` unless it
    /// names one of the task's ladder rungs, its role's own included, and
    /// says which value it dropped.
    #[test]
    fn generated_rungs_outside_the_ladder_are_dropped() {
        use roko_core::config::routing::{LadderRoleConfig, LadderRung};

        let mut ladder = LadderConfig::default();
        ladder.roles.push(LadderRoleConfig {
            role: "scribe".to_string(),
            rungs: Some(vec![LadderRung::new("docs", "gpt-4o-mini")]),
            ..LadderRoleConfig::default()
        });
        let task = |text: &str| -> toml::Table { toml::from_str(text).unwrap() };

        let mut strong = task("role = \"implementer\"\nrung = \"strong\"");
        assert_eq!(drop_unknown_rung(&mut strong, &ladder), None);
        assert!(strong.contains_key("rung"));

        let mut misspelt = task("role = \"implementer\"\nrung = \"stronk\"");
        assert_eq!(
            drop_unknown_rung(&mut misspelt, &ladder),
            Some(Value::String("stronk".to_string()))
        );
        assert!(!misspelt.contains_key("rung"));

        let mut docs = task("role = \"scribe\"\nrung = \"docs\"");
        assert_eq!(drop_unknown_rung(&mut docs, &ladder), None);
        let mut docs_elsewhere = task("role = \"implementer\"\nrung = \"docs\"");
        assert!(drop_unknown_rung(&mut docs_elsewhere, &ladder).is_some());

        let mut none = task("role = \"implementer\"");
        assert_eq!(drop_unknown_rung(&mut none, &ladder), None);
    }

    /// backlog 3109: a task with `speed_priority = "latency"` gets a PLAN_047
    /// warning, since no routing bias reads it any more; other priorities and
    /// tasks without one get none.
    #[test]
    fn latency_speed_priority_warns_that_it_routes_nothing() {
        let tasks = roko_cli::task_parser::TasksFile::parse_str(
            r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Fast turnaround"
role = "implementer"
speed_priority = "latency"

[[task]]
id = "T2"
title = "Careful work"
role = "implementer"
speed_priority = "accuracy"

[[task]]
id = "T3"
title = "No priority"
role = "implementer"
"#,
        )
        .unwrap();

        let diagnostics = speed_priority_diagnostics(&tasks, "demo");
        let found: Vec<(&str, Severity, Option<&str>)> = diagnostics
            .iter()
            .map(|diag| {
                (
                    diag.rule_id.as_str(),
                    diag.severity,
                    diag.task_id.as_deref(),
                )
            })
            .collect();
        assert_eq!(found, [("PLAN_047", Severity::Warning, Some("T1"))]);
        assert!(diagnostics[0].message.contains("no effect on routing"));
    }

    /// gap-d14a43: `[task.accept]` problems are PLAN_038 errors, a hand copy
    /// out of `accept/` is a PLAN_038 warning, and a task whose only checks
    /// are pinned acceptance tests counts as verified.
    #[test]
    fn accept_tests_are_validated_as_plan_038() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("plans/demo/accept")).unwrap();
        fs::write(
            root.join("plans/demo/accept/x.test.ts"),
            "test('x', () => {});\n",
        )
        .unwrap();
        fs::write(
            root.join("plans/demo/tasks.toml"),
            r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Pass the pinned test"
role = "implementer"
files = ["src/x.ts", "src/x.test.ts"]
depends_on = []

[task.accept]
files = [
    { src = "accept/x.test.ts", dest = "src/x.test.ts", runner = "npx vitest run {dest}", count = 3 },
]

[[task]]
id = "T2"
title = "Pass two broken ones"
role = "implementer"
files = ["src/y.ts"]
depends_on = ["T1"]
verify = [{ phase = "test", command = "cp plans/demo/accept/x.test.ts src/y.test.ts && npx vitest run src/y.test.ts" }]

[task.accept]
files = [
    { src = "accept/missing.test.ts", dest = "src/m.test.ts", runner = "npx vitest run {dest}", count = 1 },
    { src = "accept/x.test.ts", dest = "src/z.test.ts", runner = "npx vitest run {dest}", count = 0 },
]
"#,
        )
        .unwrap();

        let report = validate_plans_dir(root.join("plans").as_path(), None).unwrap();
        let accept = report
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .filter(|diag| diag.is(&rules::PLAN_038))
            .collect::<Vec<_>>();
        let errors = accept
            .iter()
            .filter(|diag| diag.severity == Severity::Error)
            .map(|diag| diag.message.as_str())
            .collect::<Vec<_>>();
        assert_eq!(errors.len(), 2, "{report:?}");
        assert!(
            errors
                .iter()
                .any(|m| m.contains("src `accept/missing.test.ts` is missing"))
        );
        assert!(
            errors
                .iter()
                .any(|m| m.contains("count of `accept/x.test.ts` is 0"))
        );
        let warnings = accept
            .iter()
            .filter(|diag| diag.severity == Severity::Warning)
            .collect::<Vec<_>>();
        assert_eq!(warnings.len(), 1, "{report:?}");
        assert_eq!(warnings[0].task_id.as_deref(), Some("T2"));
        assert!(
            accept
                .iter()
                .all(|diag| diag.task_id.as_deref() == Some("T2")),
            "T1's entry is valid: {report:?}"
        );
        // T1 has no [[task.verify]], yet its pinned test verifies it.
        assert!(
            report
                .plans
                .iter()
                .flat_map(|plan| &plan.diagnostics)
                .all(|diag| !(diag.is(&rules::PLAN_037) || diag.is(&rules::PLAN_035))),
            "{report:?}"
        );
    }

    /// gap-ba4d01: the portal plans that ship planner-written acceptance tests
    /// pin every one with `[task.accept]`; none copies a test out of `accept/`
    /// by hand, so none gets PLAN_038.
    #[test]
    fn portal_plans_have_no_hand_copied_acceptance_tests() {
        let portal = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plans/portal-programme");
        for name in [
            "08b-portal-polish",
            "08c-portal-live-steps",
            "08d-portal-legibility",
            "08e-portal-refine",
            "08f-final-polish",
            "08g-first-run",
        ] {
            let report = validate_plans_dir(&portal.join(name), None).unwrap();
            // A plan with no diagnostics at all is checked but not listed.
            assert_eq!(report.totals.plans_checked, 1, "{name}: {report:?}");
            let accept: Vec<&str> = report
                .plans
                .iter()
                .flat_map(|plan| &plan.diagnostics)
                .filter(|diag| diag.is(&rules::PLAN_038))
                .map(|diag| diag.message.as_str())
                .collect();
            assert!(accept.is_empty(), "{name}: {accept:#?}");
        }
    }

    #[test]
    fn validate_file_references_allows_only_declared_dependency_outputs() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("plans/demo")).unwrap();
        let tasks_path = root.join("plans/demo/tasks.toml");
        fs::write(
            &tasks_path,
            r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Create generated input"
role = "implementer"
files = ["generated/input.md"]
depends_on = []
verify = [{ phase = "structural", command = "test -f generated/input.md" }]

[[task]]
id = "T2"
title = "Read generated input after its producer"
role = "implementer"
files = ["src/consumer.rs"]
depends_on = ["T1"]
verify = [{ phase = "compile", command = "echo ok" }]

[task.context]
read_files = [{ path = "generated/input.md", why = "created by T1" }]

[[task]]
id = "T3"
title = "Read generated input without declaring its producer"
role = "implementer"
files = ["src/other.rs"]
depends_on = []
verify = [{ phase = "compile", command = "echo ok" }]

[task.context]
read_files = [{ path = "generated/input.md", why = "undeclared producer" }]
"#,
        )
        .unwrap();

        let diagnostics = validate_file_references(&tasks_path, root).unwrap();
        assert_eq!(
            diagnostics.len(),
            1,
            "unexpected diagnostics: {diagnostics:?}"
        );
        assert_eq!(diagnostics[0].task_id.as_deref(), Some("T3"));
        assert_eq!(diagnostics[0].rule_id, "PLAN_031");
    }

    #[test]
    fn validate_no_greenfield_duplicates_flags_existing_crate_and_phrases() {
        let parsed: Value = toml::from_str(
            r#"
[meta]
plan = "demo-plan"

[[task]]
id = "T1"
prompt = "Please Create Crate ROKO-COMPOSE."
title = "Build the bridge"

[[task]]
id = "T2"
description = "This is a GREENFIELD PROJECT starting from scratch."
title = "Rewrite the pipeline"

[[task]]
id = "T3"
title = "Add crate ROKO-CORE"
"#,
        )
        .unwrap();
        let existing_crates = ["roko-compose".to_string(), "roko-core".to_string()]
            .into_iter()
            .collect::<HashSet<_>>();

        let diagnostics = validate_no_greenfield_duplicates(&parsed, "demo-plan", &existing_crates);

        assert_eq!(
            diagnostics
                .iter()
                .filter(|diag| diag.is(&rules::PLAN_032))
                .count(),
            2
        );
        assert_eq!(
            diagnostics
                .iter()
                .filter(|diag| diag.is(&rules::PLAN_033))
                .count(),
            2
        );
        assert!(
            diagnostics
                .iter()
                .any(|diag| { diag.is(&rules::PLAN_032) && diag.task_id.as_deref() == Some("T1") })
        );
        assert!(
            diagnostics
                .iter()
                .any(|diag| { diag.is(&rules::PLAN_033) && diag.task_id.as_deref() == Some("T2") })
        );
        assert!(
            diagnostics
                .iter()
                .any(|diag| { diag.is(&rules::PLAN_032) && diag.task_id.as_deref() == Some("T3") })
        );
    }

    #[test]
    fn validate_plans_dir_with_workdir_rejects_greenfield_duplicates() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        fs::create_dir_all(root.join("plans/demo")).unwrap();
        fs::create_dir_all(root.join("crates/roko-compose")).unwrap();
        fs::create_dir_all(root.join("crates/roko-core")).unwrap();

        let tasks_path = root.join("plans/demo/tasks.toml");
        fs::write(
            &tasks_path,
            r#"
[meta]
plan = "demo-plan"

[[task]]
id = "T1"
title = "Create crate ROKO-COMPOSE"
prompt = "Please create crate ROKO-COMPOSE for the workspace."
role = "implementer"
depends_on = []
files = ["crates/roko-compose/src/lib.rs"]
verify = [{ phase = "compile", command = "cargo check -p roko-cli" }]

[[task]]
id = "T2"
title = "Rewrite the pipeline"
description = "This is a greenfield implementation starting from scratch."
role = "implementer"
depends_on = []
files = ["crates/roko-core/src/lib.rs"]
verify = [{ phase = "compile", command = "cargo check -p roko-cli" }]
"#,
        )
        .unwrap();

        let report =
            validate_plans_dir_with_workdir(root.join("plans").as_path(), None, Some(root))
                .unwrap();

        assert_eq!(report.totals.errors, 4);
        assert!(report.plans.iter().any(|plan| {
            plan.diagnostics
                .iter()
                .any(|diag| diag.is(&rules::PLAN_032) && diag.task_id.as_deref() == Some("T1"))
        }));
        assert!(report.plans.iter().any(|plan| {
            plan.diagnostics
                .iter()
                .any(|diag| diag.is(&rules::PLAN_033) && diag.task_id.as_deref() == Some("T2"))
        }));
    }

    #[test]
    fn validate_plans_dir_with_workdir_skips_greenfield_checks_for_empty_workspace() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        fs::create_dir_all(root.join("plans/demo")).unwrap();
        let tasks_path = root.join("plans/demo/tasks.toml");
        fs::write(
            &tasks_path,
            r#"
[meta]
plan = "demo-plan"

[[task]]
id = "T1"
title = "Create crate roko-compose"
prompt = "Please create crate roko-compose."
role = "implementer"
depends_on = []
files = ["crates/roko-compose/src/lib.rs"]
verify = [{ phase = "compile", command = "cargo check -p roko-cli" }]
"#,
        )
        .unwrap();

        let report =
            validate_plans_dir_with_workdir(root.join("plans").as_path(), None, Some(root))
                .unwrap();

        assert_eq!(report.totals.errors, 0);
        assert!(report.plans.iter().all(|plan| {
            plan.diagnostics
                .iter()
                .all(|diag| !diag.is(&rules::PLAN_032) && !diag.is(&rules::PLAN_033))
        }));
    }

    #[test]
    fn plan_validate_lists_the_rungs_that_will_run() {
        let temp = TempDir::new().expect("tempdir");
        for (plan, meta) in [("default", ""), ("opted-out", "workspace_rungs = false")] {
            let dir = temp.path().join(plan);
            fs::create_dir_all(&dir).expect("plan dir");
            let text = format!(
                r#"
[meta]
plan = "{plan}"
{meta}

[[task]]
id = "T1"
title = "One task"
"#
            );
            fs::write(dir.join("tasks.toml"), text).expect("tasks.toml");
        }
        let rung = |name: &str, command: &str, required| roko_core::config::GateRungConfig {
            name: name.to_string(),
            command: command.to_string(),
            timeout_secs: 60,
            required,
            parallel_with: Vec::new(),
            ..Default::default()
        };
        let gates = GatesConfig {
            custom_rungs: vec![
                rung("lint", "cargo clippy", true),
                rung("bench", "cargo bench", false),
            ],
            ..GatesConfig::default()
        };

        let rungs = workspace_rungs(temp.path(), &gates).expect("rungs");
        let runs: Vec<(&str, bool)> = rungs
            .rungs
            .iter()
            .map(|rung| (rung.name.as_str(), rung.runs))
            .collect();
        assert_eq!(runs, [("lint", true), ("bench", false)]);
        assert_eq!(rungs.opted_out.len(), 1);
        assert!(
            rungs.opted_out[0].ends_with("opted-out/tasks.toml"),
            "{:?}",
            rungs.opted_out
        );

        let style = roko_cli::term_style::Style::plain();
        let text = rung_lines(&rungs, Some(temp.path()), style).join("\n");
        assert_eq!(
            text,
            "  Every task also runs the workspace check: lint (cargo clippy)\n  \
             Not run: bench (it is optional)\n  \
             Opted out with [meta] workspace_rungs = false: opted-out/tasks.toml",
        );
        assert!(rung_lines(&WorkspaceRungs::default(), None, style).is_empty());
    }

    /// The draft plan of round v8's captures: T2 has no check.
    const DRAFT: &str = r#"
[meta]
plan = "draft"

[[task]]
id = "T1"
title = "Write the greeting"
role = "implementer"
files = ["greeting.py"]
depends_on = []
verify = [{ phase = "imports", command = "python3 -c 'import greeting'" }]

[[task]]
id = "T2"
title = "Mention farewell in the README"
role = "implementer"
files = ["README.md"]
depends_on = ["T1"]
"#;

    /// bug-81993d: a task with no verify step is one problem, PLAN_037's
    /// error, not that and the schema's "missing 'verify'" too. Under `[meta]
    /// allow_unverified` it is PLAN_037's warning alone.
    #[test]
    fn a_task_without_a_check_is_reported_once() {
        let temp = TempDir::new().unwrap();
        let plan = temp.path().join("plans/draft");
        fs::create_dir_all(&plan).unwrap();
        fs::write(plan.join("tasks.toml"), DRAFT).unwrap();

        let report = validate_plans_dir(&temp.path().join("plans"), None).unwrap();
        let about_t2: Vec<(&str, Severity)> = report
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .filter(|diagnostic| diagnostic.message.contains("T2"))
            .map(|diagnostic| (diagnostic.rule_id.as_str(), diagnostic.severity))
            .collect();
        assert_eq!(about_t2, [("PLAN_037", Severity::Error)], "{report:#?}");
        assert_eq!(report.totals.errors, 1, "{report:#?}");
        let json = render_json(&report).unwrap();
        assert!(!json.contains("missing 'verify'"), "{json}");

        let allowed = DRAFT.replace(
            "plan = \"draft\"\n",
            "plan = \"draft\"\nallow_unverified = true\n",
        );
        fs::write(plan.join("tasks.toml"), allowed).unwrap();
        let report = validate_plans_dir(&temp.path().join("plans"), None).unwrap();
        let rules: Vec<(&str, Severity)> = report
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .filter(|diagnostic| diagnostic.message.contains("T2"))
            .map(|diagnostic| (diagnostic.rule_id.as_str(), diagnostic.severity))
            .collect();
        assert_eq!(rules, [("PLAN_037", Severity::Warning)], "{report:#?}");
    }

    /// gap-5043c6: `plan validate` names the plan and what it holds, lists
    /// each task's problems once under the task, the rule id last, says what
    /// they add up to and which workspace check every task also runs, and
    /// ends with the command to run: on a terminal wrapped to its width, in a
    /// pipe one line per problem. A clean plan is ready to run.
    #[test]
    fn validate_reads_as_one_list_per_task() {
        use roko_cli::term_style::Style;

        let temp = TempDir::new().unwrap();
        let plan = temp.path().join("plans/draft");
        fs::create_dir_all(&plan).unwrap();
        fs::write(plan.join("tasks.toml"), DRAFT).unwrap();
        let report = validate_plans_dir(&temp.path().join("plans"), None).unwrap();
        let rungs = WorkspaceRungs {
            rungs: vec![RungSummary {
                name: "compile".to_string(),
                command: "python3 -m compileall -q .".to_string(),
                required: true,
                runs: true,
            }],
            opted_out: Vec::new(),
        };
        let view = ValidateView {
            shown: "plans".to_string(),
            plan: Some(CheckedPlan::read(&plan.join("tasks.toml"), temp.path())),
            rungs: Some(&rungs),
            strict: false,
            before_run: false,
            workdir: Some(temp.path()),
        };
        let text = |style: Style| {
            let mut lines = view_lines(&report, &view, style);
            if let Some(next) = next_command(&report, &view) {
                lines.extend(roko_cli::term_style::next_lines(style, &next));
            }
            lines.join("\n")
        };

        let piped = text(Style::plain());
        assert_eq!(
            piped.matches("T2  Mention farewell in the README").count(),
            1,
            "{piped}"
        );
        // Exact text: tests/plan_validation.rs includes this file, so no
        // snapshot file, whose name would follow the module path.
        assert_eq!(
            piped,
            "\
◆ roko  validate draft
  plans/draft/tasks.toml · 2 tasks · 1 check

  T2  Mention farewell in the README
    ✗ task 'T2' has no verify steps: it can only end unverified, and then its plan does not succeed; give \
             it a verify step, or set [meta] allow_unverified = true  PLAN_037

  ✗ 1 error  fix it in plans/draft/tasks.toml, then check again
  Every task also runs the workspace check: compile (python3 -m compileall -q .)

  Next  roko plan validate plans/draft"
        );
        let terminal = text(Style::plain().with_live(true).with_width(80));
        assert!(
            terminal
                .lines()
                .all(|line| roko_cli::term_style::visible_width(line) < 80),
            "{terminal}"
        );
        assert_eq!(
            terminal,
            "\
◆ roko  validate draft
  plans/draft/tasks.toml · 2 tasks · 1 check

  T2  Mention farewell in the README
    ✗ task 'T2' has no verify steps: it can only end unverified, and then its
      plan does not succeed; give it a verify step, or set [meta]
      allow_unverified = true  PLAN_037

  ✗ 1 error  fix it in plans/draft/tasks.toml, then check again
  Every task also runs the workspace check:
    compile: python3 -m compileall -q .

  Next  roko plan validate plans/draft"
        );

        // Given its check, T2 is ready, and so is the plan.
        let fixed = DRAFT.replace(
            "depends_on = [\"T1\"]\n",
            "depends_on = [\"T1\"]\nverify = [{ phase = \"usage\", command = \"grep -q farewell README.md\" }]\n",
        );
        fs::write(plan.join("tasks.toml"), fixed).unwrap();
        let report = validate_plans_dir(&temp.path().join("plans"), None).unwrap();
        let view = ValidateView {
            plan: Some(CheckedPlan::read(&plan.join("tasks.toml"), temp.path())),
            ..view
        };
        let mut lines = view_lines(&report, &view, Style::plain());
        lines.extend(roko_cli::term_style::next_lines(
            Style::plain(),
            &next_command(&report, &view).expect("a next step"),
        ));
        assert_eq!(
            lines.join("\n"),
            "\
◆ roko  validate draft
  plans/draft/tasks.toml · 2 tasks · 2 checks

  ✓ Ready to run
  Every task also runs the workspace check: compile (python3 -m compileall -q .)

  Next  roko run plans/draft"
        );
    }

    /// gap-58670f: a read prerequisite that does not exist, and that nothing
    /// its task waits for writes, is a PLAN_031 warning to the lint and a
    /// `PLAN_CONTEXT_MISSING` refusal to a run. So `plan validate` does not
    /// call the plan ready: it says the warning stops a run, and Next checks
    /// the plan again. Its exit code, `--strict` and `--json` stay the
    /// lint's. Once the file is there, the plan is ready.
    #[test]
    fn a_plan_with_a_missing_read_prerequisite_is_not_ready() {
        use roko_cli::term_style::Style;

        let temp = TempDir::new().unwrap();
        let plans = temp.path().join("plans");
        let plan = |id: &str, title: &str, file: &str, context: &str| {
            fs::create_dir_all(plans.join(id)).unwrap();
            fs::write(
                plans.join(id).join("tasks.toml"),
                format!(
                    "[meta]\nplan = \"{id}\"\n\n[[task]]\nid = \"T1\"\ntitle = \"{title}\"\n\
                     role = \"implementer\"\nfiles = [\"{file}\"]\n\
                     verify = [{{ phase = \"usage\", command = \"grep -q . {file}\" }}]\n{context}"
                ),
            )
            .unwrap();
        };
        plan(
            "reads",
            "Summarize the grammar",
            "summary.md",
            "\n[task.context]\nread_files = [{ path = \"docs/grammar.md\", why = \"its input\" }]\n",
        );
        plan("clean", "Write the greeting", "greeting.md", "");
        let validate =
            |dir: &Path| validate_plans_dir_with_workdir(dir, None, Some(temp.path())).unwrap();
        let text = |report: &ValidationReport, view: &ValidateView<'_>| {
            let mut lines = view_lines(report, view, Style::plain());
            if let Some(next) = next_command(report, view) {
                lines.extend(roko_cli::term_style::next_lines(Style::plain(), &next));
            }
            lines.join("\n")
        };

        let one = validate(&plans.join("reads"));
        assert_eq!((one.totals.errors, one.totals.warnings), (0, 1), "{one:#?}");
        assert_eq!((one.exit_code(false), one.exit_code(true)), (0, 1));
        let json = render_json(&one).unwrap();
        assert!(
            json.contains("\"PLAN_031\"") && !json.contains("PLAN_CONTEXT_MISSING"),
            "{json}"
        );
        let view = ValidateView {
            shown: "plans/reads".to_string(),
            plan: Some(CheckedPlan::read(
                &plans.join("reads/tasks.toml"),
                temp.path(),
            )),
            workdir: Some(temp.path()),
            ..ValidateView::default()
        };
        assert_eq!(
            text(&one, &view),
            "\
◆ roko  validate reads
  plans/reads/tasks.toml · 1 task · 1 check

  T1  Summarize the grammar
    ! task 'T1' requires prerequisite 'docs/grammar.md' which does not exist on disk and is not \
             created by a declared dependency  PLAN_031

  ✗ 1 warning stops a run  fix it in plans/reads/tasks.toml, then check again

  Next  roko plan validate plans/reads"
        );
        let strict = ValidateView {
            strict: true,
            ..view.clone()
        };
        assert!(
            text(&one, &strict).ends_with(
                "\n  ✗ 1 warning stops a run  fix it in plans/reads/tasks.toml, then check \
                 again\n\n  Next  roko plan validate plans/reads --strict"
            ),
            "{}",
            text(&one, &strict)
        );

        let all = validate(&plans);
        let several = ValidateView {
            shown: "plans".to_string(),
            workdir: Some(temp.path()),
            ..ValidateView::default()
        };
        assert_eq!(
            text(&all, &several),
            "\
◆ roko  validate plans
  2 plans

  plans/reads/tasks.toml
    T1  Summarize the grammar
      ! task 'T1' requires prerequisite 'docs/grammar.md' which does not exist on disk and is \
             not created by a declared dependency  PLAN_031

  ✗ 1 warning stops a run in 1 of 2 plans  fix it, then check again

  Next  roko plan validate plans"
        );

        fs::create_dir_all(temp.path().join("docs")).unwrap();
        fs::write(temp.path().join("docs/grammar.md"), "# Grammar\n").unwrap();
        let one = validate(&plans.join("reads"));
        assert!(
            text(&one, &view).ends_with("\n  ✓ Ready to run\n\n  Next  roko run plans/reads"),
            "{}",
            text(&one, &view)
        );
        let all = validate(&plans);
        assert!(
            text(&all, &several).ends_with("\n  ✓ No problems in 2 plans"),
            "{}",
            text(&all, &several)
        );
    }

    /// gap-ae7243: a refusal lists each missing read prerequisite once, as
    /// the finding that refuses the run (`PLAN_CONTEXT_MISSING`, an error),
    /// and leaves out the lint's form of it for the same task and file: the
    /// PLAN_031 warning, or PLAN_030 for a file in a crate the workspace
    /// does not have. `plan validate` shows the lint's form alone, as before.
    #[test]
    fn a_refusal_lists_a_missing_read_once() {
        use roko_cli::term_style::Style;

        let temp = TempDir::new().unwrap();
        fs::create_dir_all(temp.path().join("crates/present")).unwrap();
        let plan_dir = temp.path().join("plans/reads");
        fs::create_dir_all(&plan_dir).unwrap();
        fs::write(
            plan_dir.join("tasks.toml"),
            "[meta]\nplan = \"reads\"\n\n[[task]]\nid = \"T1\"\ntitle = \"Summarize the grammar\"\n\
             role = \"implementer\"\nfiles = [\"summary.md\"]\n\
             verify = [{ phase = \"usage\", command = \"grep -q . summary.md\" }]\n\n\
             [task.context]\nread_files = [{ path = \"docs/grammar.md\" }, \
             { path = \"crates/absent/src/lib.rs\" }]\n",
        )
        .unwrap();
        let findings = |report: &ValidationReport| -> Vec<String> {
            report
                .plans
                .iter()
                .flat_map(|plan| &plan.diagnostics)
                .map(|diagnostic| format!("{:?} {diagnostic}", diagnostic.severity))
                .collect()
        };

        let report = validate_plans_dir_with_workdir(&plan_dir, None, Some(temp.path())).unwrap();
        assert_eq!(
            findings(&report),
            [
                "Warning PLAN_030 [T1]: task 'T1' requires prerequisite 'crates/absent/src/lib.rs' \
                 in crate 'absent' which does not exist in crates/",
                "Warning PLAN_031 [T1]: task 'T1' requires prerequisite 'docs/grammar.md' which \
                 does not exist on disk and is not created by a declared dependency",
            ]
        );
        assert_eq!(report.blocking().count(), 2, "{report:#?}");

        let refusal = report.as_refusal();
        assert_eq!(
            (refusal.totals.errors, refusal.totals.warnings),
            (2, 0),
            "{refusal:#?}"
        );
        // As `plan run` prints its refusal.
        let view = ValidateView {
            shown: "plans/reads".to_string(),
            plan: Some(CheckedPlan::read(&plan_dir.join("tasks.toml"), temp.path())),
            before_run: true,
            workdir: Some(temp.path()),
            ..ValidateView::default()
        };
        assert_eq!(
            view_lines(&refusal, &view, Style::plain()).join("\n"),
            "\
◆ roko  run reads
  plans/reads/tasks.toml · 1 task · 1 check

  T1  Summarize the grammar
    ✗ declared context file `crates/absent/src/lib.rs` does not exist and no dependency \
             produces it  PLAN_CONTEXT_MISSING
    ✗ declared context file `docs/grammar.md` does not exist and no dependency produces it  \
             PLAN_CONTEXT_MISSING

  ✗ 2 errors  fix them in plans/reads/tasks.toml, then run it again
  Nothing ran; your checkout is unchanged."
        );
    }

    /// gap-d3a273: plan `b` reads `b-input.md`, which plan `a`, beside it in
    /// `plans/`, writes, and `b` depends on `a`. Checked alone, as `plan run
    /// plans/b` and serve's run of `b` check it, `b` is still refused: the
    /// run would not run `a` first. The refusal, and the lint's warning for
    /// the same file, say the file comes from plan `a`, which this run or
    /// check leaves out, and how to run the set. The set checks clean.
    #[test]
    fn a_plan_run_alone_names_the_plan_that_writes_its_read() {
        let temp = TempDir::new().unwrap();
        let plans = temp.path().join("plans");
        for (plan, tasks) in [
            (
                "a",
                "[meta]\nplan = \"a\"\n\n[[task]]\nid = \"T1\"\ntitle = \"Write the input\"\n\
                 role = \"implementer\"\nfiles = [\"b-input.md\"]\n\
                 verify = [{ phase = \"usage\", command = \"test -f b-input.md\" }]\n",
            ),
            (
                "b",
                "[meta]\nplan = \"b\"\n\n[[task]]\nid = \"T1\"\ntitle = \"Summarize the input\"\n\
                 role = \"implementer\"\nfiles = [\"b-summary.md\"]\ndepends_on_plan = [\"a\"]\n\
                 verify = [{ phase = \"usage\", command = \"test -f b-summary.md\" }]\n\n\
                 [task.context]\nread_files = [{ path = \"b-input.md\", why = \"plan a writes it\" }]\n",
            ),
        ] {
            fs::create_dir_all(plans.join(plan)).unwrap();
            fs::write(plans.join(plan).join("tasks.toml"), tasks).unwrap();
        }
        let findings = |report: &ValidationReport| -> Vec<String> {
            report
                .plans
                .iter()
                .flat_map(|plan| &plan.diagnostics)
                .map(|diagnostic| format!("{:?} {diagnostic}", diagnostic.severity))
                .collect()
        };

        let alone =
            validate_plans_dir_with_workdir(&plans.join("b"), None, Some(temp.path())).unwrap();
        assert_eq!(
            findings(&alone),
            [
                "Warning PLAN_031 [T1]: task 'T1' requires prerequisite 'b-input.md', which plan \
                 'a' writes, and this check does not include plan 'a'; run 'a' first, or run the \
                 set: `roko plan run plans`"
            ]
        );
        assert_eq!(
            findings(&alone.as_refusal()),
            [
                "Error PLAN_CONTEXT_MISSING [T1]: declared context file `b-input.md` does not \
                 exist yet: plan `a`, which this task depends on, writes it, and this run does \
                 not include `a`; run `a` first, or run the set: `roko plan run plans`"
            ]
        );

        let set = validate_plans_dir_with_workdir(&plans, None, Some(temp.path())).unwrap();
        assert_eq!(findings(&set), Vec::<String>::new());
    }
}
