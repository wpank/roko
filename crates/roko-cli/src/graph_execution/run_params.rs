//! What a host asks of a Graph plan run: [`GraphPlanRunParams`].
//!
//! Six hosts start plan runs (`roko plan run`, `roko run` with a plan or a
//! prompt, `roko serve`, the cloud worker and the `plan.run`/`agent.task`
//! trigger cells), and the end-to-end tests start many more. Each starts from
//! [`GraphPlanRunParams::new`], which holds every default in one place, and
//! names only what it changes, with struct update syntax:
//!
//! ```ignore
//! GraphPlanRunParams {
//!     output: RunOutput { quiet: true, ..RunOutput::default() },
//!     budget: BudgetMode::Ceiling(5.0),
//!     ..GraphPlanRunParams::new(plans_dir, workdir)
//! }
//! ```
//!
//! A choice that used to be two booleans is one enum here, so a host cannot
//! ask for a combination that means nothing: what happens to each plan's
//! checkpoint ([`CheckpointMode`]), the run's spend ceiling ([`BudgetMode`])
//! and where its tasks work ([`WorktreeMode`]). What the run prints is
//! [`RunOutput`], and the switches it applies to its own config alone are
//! [`RunSwitches`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::plan_runner::PlanRunInterruptHandle;

/// Parameters for running plans through the Graph Engine. Start from
/// [`Self::new`] and name what differs (see the module docs).
#[derive(Debug)]
pub struct GraphPlanRunParams {
    /// The plans to run: a plan directory, or a directory of them.
    pub plans_dir: PathBuf,
    /// The workspace the run works in.
    pub workdir: PathBuf,
    /// What the run prints, and where.
    pub output: RunOutput,
    /// What happens to each plan's Graph checkpoint.
    pub checkpoint: CheckpointMode,
    /// `--resume-plan [PATH]`: where the plans' checkpoints are resumed from
    /// (a checkpoint directory, or one plan's manifest); the run also
    /// continues the batch branch an earlier process of it recorded. `None`
    /// resumes from the canonical root, `.roko/state/graph/`, as any run
    /// does, and opens a batch of its own.
    pub resume_plan: Option<PathBuf>,
    /// Each task's retry budget, in place of what it authors.
    pub max_retries: Option<u32>,
    /// How many tasks of a plan run at once; `0` keeps each plan's `[meta]
    /// max_parallel`.
    pub max_tasks: usize,
    /// The run's plan spend ceiling.
    pub budget: BudgetMode,
    /// `--model`: the model every task runs on, routing aside.
    pub cli_model_override: Option<String>,
    /// `--dangerously-skip-permissions`: agents run tools without approval
    /// (`[runner] dangerously_skip_permissions` turns it on too).
    pub dangerously_skip_permissions: bool,
    /// Where each task works.
    pub worktrees: WorktreeMode,
    /// `--rich-topology`: each task runs as task-context, compose, executor,
    /// gate and success-boundary nodes. Needs per-task worktrees.
    pub rich_topology: bool,
    /// With per-task worktrees: once every plan is delivered into the run's
    /// batch branch, promote the batch into this branch and tag the run
    /// `roko/run/<run-id>` (spec-f830c4). Never pushes.
    pub promote: Option<String>,
    /// Hub that receives every dashboard event of this run (plan set,
    /// lifecycle, agent, and gate events). `None` creates a private
    /// in-process hub; `roko serve` passes its own so API/SSE clients see
    /// server-started runs.
    pub state_hub: Option<crate::state_hub::SharedStateHub>,
    /// Stop request for this run (see
    /// [`super::plan_runner::install_plan_run_signal_handlers`]). A
    /// requested run cancels the running graph, finalizes that plan's
    /// checkpoint as `interrupted`, leaves later plans unstarted, and returns
    /// the stop's exit code. `None` stops early only when the operator
    /// closes the TUI.
    pub interrupt: Option<PlanRunInterruptHandle>,
    /// How many independent plans of the selected set may run at once.
    /// `None` uses `[conductor] max_parallel_plans` (default 1, which runs
    /// the set one plan at a time in execution order). A per-run override:
    /// it is never written into the config, which every checkpoint
    /// fingerprint includes.
    pub max_parallel_plans: Option<usize>,
    /// Start no further plans after the first plan fails. Plans already
    /// running finish; the rest end blocked. `false` keeps running every
    /// plan whose prerequisites succeeded.
    pub fail_fast: bool,
    /// Restrict execution to these plan ids; `None` means run the whole
    /// discovered set. Any id listed here that is not present in `plans_dir`
    /// causes an immediate error.
    pub only_plans: Option<Vec<String>>,
    /// Which live events the dispatcher forwards to the TUI while an agent
    /// runs.  `ToolSteps` (safe default) forwards only the tool name and
    /// target; `Trusted` additionally forwards unscreened text and tool
    /// results and should only be used on loopback-bound servers or in
    /// standalone CLI runs where there is no remote attack surface.
    pub live_agent_output: crate::graph_task_dispatch::LiveAgentOutput,
    /// Start the run even when the workdir has less free disk than
    /// `[resources] min_free_disk_mb` (`plan run --force`, reg-7cf6f9).
    pub force_disk_check: bool,
    /// Reasoning effort of this run's dispatches in place of `[agent]
    /// default_effort` (`roko run --effort`, gap-9980c6); `None` keeps the
    /// config's.
    pub effort: Option<String>,
    /// Pick models without the cascade router (`roko run --no-cascade`,
    /// gap-9980c6): the routing ladder, else the default model, routes each
    /// task. The run's outcomes still teach the router.
    pub no_cascade: bool,
    /// The run's switches on its own config.
    pub switches: RunSwitches,
    /// Registry that counts this run's verify verdicts and durations
    /// (`roko_gate_verdicts_total`, `roko_gate_duration_seconds`) beside the
    /// tracing fields: serve passes the one `/metrics` renders (gap-d8c39a).
    /// `None` keeps the tracing fields only.
    pub metrics: Option<Arc<roko_core::obs::metrics::MetricRegistry>>,
    /// The least strict policy every task of the run gets for tool calls
    /// that act on the outside world (9131), whatever its plan's `[meta]
    /// outbound` or its domain says: [`super::plan_runner::outbound_floor`]
    /// of where the run's request came from. A chat host's run stages them
    /// (decision 9107), so a plan it submits directly holds them for
    /// approval as the plan `roko run` writes for it does (gap-1a4563).
    /// `None` leaves the plan and domain to decide.
    pub outbound_floor: Option<roko_core::tool::OutboundPolicy>,
}

impl GraphPlanRunParams {
    /// A run of the plans under `plans_dir` in `workdir` with every default:
    /// it prints its live view and summary (no TUI), resumes checkpoints that
    /// match their plans, spends under `[budget] max_plan_usd`, runs its
    /// tasks in the shared working tree, and uses a private hub and stop
    /// handle.
    #[must_use]
    pub fn new(plans_dir: impl Into<PathBuf>, workdir: impl Into<PathBuf>) -> Self {
        Self {
            plans_dir: plans_dir.into(),
            workdir: workdir.into(),
            output: RunOutput::default(),
            checkpoint: CheckpointMode::default(),
            resume_plan: None,
            max_retries: None,
            max_tasks: 0,
            budget: BudgetMode::default(),
            cli_model_override: None,
            dangerously_skip_permissions: false,
            worktrees: WorktreeMode::default(),
            rich_topology: false,
            promote: None,
            state_hub: None,
            interrupt: None,
            max_parallel_plans: None,
            fail_fast: false,
            only_plans: None,
            live_agent_output: crate::graph_task_dispatch::LiveAgentOutput::ToolSteps,
            force_disk_check: false,
            effort: None,
            no_cascade: false,
            switches: RunSwitches::default(),
            metrics: None,
            outbound_floor: None,
        }
    }
}

/// What a run prints, and where.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunOutput {
    /// Suppress all non-error output.
    pub quiet: bool,
    /// Emit structured JSON output instead of human-readable text.
    pub json: bool,
    /// `--tui`: on a terminal, open the dashboard TUI instead of the live
    /// run view. A plan that holds its tasks for approval opens it either
    /// way, to answer them (gap-2c87f0).
    pub tui: bool,
    /// `--log-file`: also record the run's events as JSONL here
    /// ([`super::event_log`]), relative to the workdir.
    pub log_file: Option<PathBuf>,
}

impl RunOutput {
    /// Nothing but errors: a host shows the run its own way.
    #[must_use]
    pub fn quiet() -> Self {
        Self {
            quiet: true,
            ..Self::default()
        }
    }
}

/// What a run does with each plan's Graph checkpoint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CheckpointMode {
    /// Resume a checkpoint that matches its plan, and refuse one that does
    /// not, naming `--fresh` and `--force-resume`.
    #[default]
    Resume,
    /// `--fresh`: set each checkpoint aside and start its plan over.
    Fresh,
    /// `--force-resume`: resume a checkpoint that matches its plan; set
    /// aside one that does not, or whose files are missing, and start over.
    ForceResume,
}

impl CheckpointMode {
    /// The mode of `--fresh` and `--force-resume`: `--fresh` wins.
    #[must_use]
    pub const fn from_flags(fresh: bool, force_resume: bool) -> Self {
        if fresh {
            Self::Fresh
        } else if force_resume {
            Self::ForceResume
        } else {
            Self::Resume
        }
    }

    /// Whether each plan starts over.
    #[must_use]
    pub const fn fresh(self) -> bool {
        matches!(self, Self::Fresh)
    }

    /// Whether a checkpoint that cannot be resumed is set aside, not refused.
    #[must_use]
    pub const fn force_resume(self) -> bool {
        matches!(self, Self::ForceResume)
    }
}

/// The plan spend ceiling a run enforces.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum BudgetMode {
    /// `[budget] max_plan_usd`.
    #[default]
    Config,
    /// `--budget-override`: this ceiling in USD instead. Once a plan has
    /// spent it, no further task starts; `0` removes the plan ceiling, and
    /// the per-task and daily ceilings still apply (gap-d31457).
    Ceiling(f64),
    /// `--no-budget`: no ceiling at all, and a day already spent still
    /// dispatches.
    Unlimited,
}

impl BudgetMode {
    /// The mode of `--no-budget` and `--budget-override`: `--no-budget`
    /// wins.
    #[must_use]
    pub const fn from_flags(no_budget: bool, budget_override: Option<f64>) -> Self {
        match (no_budget, budget_override) {
            (true, _) => Self::Unlimited,
            (false, Some(usd)) => Self::Ceiling(usd),
            (false, None) => Self::Config,
        }
    }

    /// The ceiling `--budget-override` set, if it did.
    #[must_use]
    pub const fn override_usd(self) -> Option<f64> {
        match self {
            Self::Ceiling(usd) => Some(usd),
            Self::Config | Self::Unlimited => None,
        }
    }

    /// Whether the run enforces no budget (`--no-budget`).
    #[must_use]
    pub const fn is_unlimited(self) -> bool {
        matches!(self, Self::Unlimited)
    }
}

/// Where a run's tasks work.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WorktreeMode {
    /// Every task edits the shared working tree.
    #[default]
    Shared,
    /// Each task attempt works in a git worktree of its own, and finished
    /// plans are delivered into the run's batch branch (gap-4ec59f).
    /// `asked_by_flag` when `--worktree-per-task` asked for it, rather than
    /// `[runner] worktree_per_task`; the run says which.
    PerTask {
        /// `--worktree-per-task` asked for it.
        asked_by_flag: bool,
    },
}

impl WorktreeMode {
    /// Where the tasks of a run in `workdir` work: as `flag` says
    /// (`--worktree-per-task` / `--no-worktree-per-task`), else as
    /// `[runner] worktree_per_task` says where the workdir can be isolated
    /// ([`super::batch::resolve_worktree_per_task`], which warns when it
    /// cannot).
    #[must_use]
    pub fn resolve(flag: Option<bool>, workdir: &Path) -> Self {
        if super::batch::resolve_worktree_per_task(flag, workdir) {
            Self::PerTask {
                asked_by_flag: flag == Some(true),
            }
        } else {
            Self::Shared
        }
    }

    /// Where the tasks of a run in `workdir` work when `[runner]
    /// worktree_per_task` reads `configured` and no flag says otherwise: per
    /// task where the workdir can be isolated
    /// ([`super::batch::isolates_when_configured`], which warns when it
    /// cannot). For a host that holds the config already, as serve does.
    #[must_use]
    pub fn configured(configured: bool, workdir: &Path) -> Self {
        if super::batch::isolates_when_configured(configured, workdir) {
            Self::PerTask {
                asked_by_flag: false,
            }
        } else {
            Self::Shared
        }
    }

    /// Whether each task works in its own worktree.
    #[must_use]
    pub const fn per_task(self) -> bool {
        matches!(self, Self::PerTask { .. })
    }

    /// Whether `--worktree-per-task` asked for per-task worktrees.
    #[must_use]
    pub const fn asked_by_flag(self) -> bool {
        matches!(
            self,
            Self::PerTask {
                asked_by_flag: true
            }
        )
    }
}

/// Switches a run applies to its own config alone, before anything reads it
/// ([`super::plan_runner::apply_run_switches`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunSwitches {
    /// `--frozen-learning` (decision 2218): `[learning] frozen = true`.
    pub frozen_learning: bool,
    /// `--no-holdout` (decision 4115): `[experiments] maximize = true`.
    pub no_holdout: bool,
    /// `--no-audit` (decision 7103): `[audit] enabled = false`.
    pub no_audit: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// find-974ab5: each pair of flags is one choice, and the flag that
    /// wins today still wins.
    #[test]
    fn flag_pairs_are_one_choice_each() {
        assert_eq!(
            CheckpointMode::from_flags(false, false),
            CheckpointMode::Resume
        );
        assert_eq!(
            CheckpointMode::from_flags(true, true),
            CheckpointMode::Fresh
        );
        assert_eq!(
            CheckpointMode::from_flags(false, true),
            CheckpointMode::ForceResume
        );
        assert!(CheckpointMode::Fresh.fresh() && !CheckpointMode::Fresh.force_resume());

        assert_eq!(BudgetMode::from_flags(false, None), BudgetMode::Config);
        assert_eq!(
            BudgetMode::from_flags(true, Some(5.0)),
            BudgetMode::Unlimited
        );
        assert_eq!(
            BudgetMode::from_flags(false, Some(5.0)),
            BudgetMode::Ceiling(5.0)
        );
        assert_eq!(BudgetMode::Ceiling(5.0).override_usd(), Some(5.0));
        assert!(BudgetMode::Unlimited.is_unlimited());

        let flagged = WorktreeMode::PerTask {
            asked_by_flag: true,
        };
        assert!(flagged.per_task() && flagged.asked_by_flag());
        assert!(!WorktreeMode::Shared.per_task());
        assert_eq!(
            WorktreeMode::resolve(Some(false), Path::new("/nonexistent")),
            WorktreeMode::Shared
        );
        assert_eq!(
            WorktreeMode::resolve(Some(true), Path::new("/nonexistent")),
            flagged
        );
    }

    /// find-974ab5: a host names only what it changes; the rest is the
    /// one set of defaults.
    #[test]
    fn a_host_names_only_what_it_changes() {
        let params = GraphPlanRunParams {
            output: RunOutput::quiet(),
            ..GraphPlanRunParams::new("plans", "/repo")
        };
        assert!(params.output.quiet && !params.output.json && !params.output.tui);
        assert_eq!(params.plans_dir, PathBuf::from("plans"));
        assert_eq!(params.checkpoint, CheckpointMode::Resume);
        assert_eq!(params.budget, BudgetMode::Config);
        assert_eq!(params.worktrees, WorktreeMode::Shared);
        assert_eq!(params.switches, RunSwitches::default());
        assert_eq!(
            params.live_agent_output,
            crate::graph_task_dispatch::LiveAgentOutput::ToolSteps
        );
    }
}
