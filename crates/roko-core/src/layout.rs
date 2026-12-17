//! The `.roko/` directory layout: roko's one catalog of workspace paths.
//!
//! The canonical layout under a project root is:
//!
//! ```text
//! .roko/
//!   runtime/        # pid files, sockets, locks
//!   memory/         # legacy compatibility artifacts
//!   episodes.jsonl  # canonical episode log
//!   plans/          # an older workspace's plans (new ones: <workspace>/plans/)
//!     {plan_id}/
//!   runs/           # per-run metrics, traces, snapshots
//!     {run_id}/
//!   evidence/       # evidence bundles from scripts/run_evidence.py
//!     {run_id}/
//!   state/          # Graph checkpoints, run status, session state
//!   config/         # config.toml, presets
//!   cache/          # cargo-target, context-pack-cache
//! ```
//!
//! [`RokoLayout`] names every path under `.roko/` that more than one place
//! reads or writes, and owns the layout's version (`.roko/VERSION`) and the
//! migrations between versions. Build a `.roko` path through it rather than
//! by hand: when a file moves (the layout already went from V1 to the E02
//! layout, `memory/` to `learn/`), the accessor changes in one place and no
//! reader is left looking where a writer stopped writing. A file with no
//! accessor gets one here, with a doc line saying who writes it and who
//! reads it.
//!
//! It lives in roko-core, the lowest crate, so that roko-core's own readers
//! can use it; roko-fs re-exports it as `roko_fs::layout`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// On-disk format version for the `.roko/` directory.
///
/// When the directory layout changes in a backwards-incompatible way, a
/// new variant is added here, and the migration code maps old versions to
/// the current one. The version is persisted in `.roko/VERSION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LayoutVersion {
    /// Initial layout: `runtime/`, `memory/`, `plans/`, `runs/`,
    /// `state/`, `config/`, `cache/`.
    V1 = 1,

    /// Converged storage layout (E02):
    /// - gate verdicts written to `gate-verdicts.jsonl` (not `signals.jsonl`)
    /// - episodes canonical at root `episodes.jsonl` (not `memory/episodes.jsonl`)
    /// - `state/executor.json` superseded by `state/state-snapshot.json`
    /// - gate thresholds materialized to `learn/gate-thresholds.json`
    /// - `signals.jsonl` retained only as a legacy migration input
    V2 = 2,

    /// Canonical episode storage:
    /// - root `episodes.jsonl` is the only active episode sink
    /// - `learn/episodes.jsonl` and `memory/episodes.jsonl` are migrated inputs
    /// - malformed records are quarantined without discarding their bytes
    V3 = 3,
}

impl LayoutVersion {
    /// The most recent version. New directories are initialized to this.
    pub const CURRENT: Self = Self::V3;

    /// Parse from the numeric value stored in `.roko/VERSION`.
    ///
    /// Returns `None` for unrecognized values.
    #[must_use]
    pub const fn from_u32(n: u32) -> Option<Self> {
        match n {
            1 => Some(Self::V1),
            2 => Some(Self::V2),
            3 => Some(Self::V3),
            _ => None,
        }
    }

    /// The numeric value written to `.roko/VERSION`.
    #[must_use]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// Path helpers for the `.roko/` directory tree.
///
/// All methods are pure path arithmetic — no I/O is performed. Call
/// [`RokoLayout::ensure_dirs`] to create the directory structure on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RokoLayout {
    /// Root of the `.roko/` directory (e.g. `/project/.roko`).
    root: PathBuf,
}

impl RokoLayout {
    /// Construct a layout rooted at `root` (the `.roko/` directory itself).
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Construct a layout for the given project directory.
    ///
    /// Equivalent to `RokoLayout::new(project_root.join(".roko"))`.
    #[must_use]
    pub fn for_project(project_root: impl AsRef<Path>) -> Self {
        Self::new(project_root.as_ref().join(".roko"))
    }

    /// Construct a layout for a named repo under the project's `.roko/repos/{name}/`.
    ///
    /// Repo-specific signals, episodes, state, etc. are stored in their own
    /// subdirectory so they don't intermingle with the global data.
    #[must_use]
    pub fn for_repo(project_root: impl AsRef<Path>, repo_name: &str) -> Self {
        Self::new(
            project_root
                .as_ref()
                .join(".roko")
                .join("repos")
                .join(repo_name),
        )
    }

    // ── root accessors ────────────────────────────────────────────────────

    /// The `.roko/` root directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Path to the VERSION file: `.roko/VERSION`.
    #[must_use]
    pub fn version_file(&self) -> PathBuf {
        self.root.join("VERSION")
    }

    // ── top-level subdirectories ──────────────────────────────────────────

    /// `.roko/runtime/` — pid files, sockets, locks.
    #[must_use]
    pub fn runtime_dir(&self) -> PathBuf {
        self.root.join("runtime")
    }

    /// `.roko/memory/` — episodes, playbook, skills.
    #[must_use]
    pub fn memory_dir(&self) -> PathBuf {
        self.root.join("memory")
    }

    /// `.roko/plans/` — where an older workspace keeps its plans; a newer one
    /// keeps them in `<workspace>/plans/` (roko-fs's `workspace_plans` picks).
    #[must_use]
    pub fn plans_dir(&self) -> PathBuf {
        self.root.join("plans")
    }

    /// `.roko/runs/` — per-run metrics, traces, snapshots.
    #[must_use]
    pub fn runs_dir(&self) -> PathBuf {
        self.root.join("runs")
    }

    /// `.roko/evidence/` — the evidence bundles `scripts/run_evidence.py`
    /// writes (`./dev.sh fast`, `./dev.sh run-evidence`), one directory per
    /// captured command, named by its run id. A Graph run under the collector
    /// takes that id too, and keeps its own records in
    /// [`run_dir`](Self::run_dir), so the two writers never share a
    /// directory (bug-5c16f2). roko-serve's run routes list a bundle's files,
    /// and `roko cache prune` ages bundles out.
    #[must_use]
    pub fn evidence_dir(&self) -> PathBuf {
        self.root.join("evidence")
    }

    /// `.roko/state/` — Graph checkpoints (`graph/`), the run's `status.json`,
    /// session state.
    #[must_use]
    pub fn state_dir(&self) -> PathBuf {
        self.root.join("state")
    }

    /// `.roko/state/graph/` — the Graph runs' checkpoints, one directory per
    /// plan ([`Self::graph_plan_dir`]). roko-cli's `graph_checkpoint` writes
    /// them; `roko plan status`, `roko status`, `roko diagnose` and
    /// roko-serve's run routes read them.
    #[must_use]
    pub fn graph_root(&self) -> PathBuf {
        self.state_dir().join("graph")
    }

    /// `.roko/state/graph/<plan>/` — plan `plan_id`'s Graph checkpoint
    /// directory, named by [`graph_plan_component`].
    #[must_use]
    pub fn graph_plan_dir(&self, plan_id: &str) -> PathBuf {
        self.graph_root().join(graph_plan_component(plan_id))
    }

    /// `.roko/state/graph/<plan>/checkpoint.json` — plan `plan_id`'s Graph
    /// checkpoint manifest ([`GRAPH_CHECKPOINT_FILE`]).
    #[must_use]
    pub fn graph_checkpoint_path(&self, plan_id: &str) -> PathBuf {
        self.graph_plan_dir(plan_id).join(GRAPH_CHECKPOINT_FILE)
    }

    /// `.roko/state/graph/<plan>/activities.jsonl` — plan `plan_id`'s Graph
    /// activity log ([`GRAPH_ACTIVITIES_FILE`]).
    #[must_use]
    pub fn graph_activities_path(&self, plan_id: &str) -> PathBuf {
        self.graph_plan_dir(plan_id).join(GRAPH_ACTIVITIES_FILE)
    }

    /// `.roko/state/reviews.jsonl` — review decisions (approve, reject,
    /// skip) on tasks, one JSON object per line, newest last.
    #[must_use]
    pub fn reviews_log(&self) -> PathBuf {
        self.state_dir().join("reviews.jsonl")
    }

    /// `.roko/state/review-holds/<plan>/<task>.json` — a verified attempt
    /// of `task_id` held for a person's approval before it is accepted,
    /// with what it changed (gap-0d64d5). It exists only while the attempt
    /// waits. Characters outside `[A-Za-z0-9._-]` in either id become `_`.
    #[must_use]
    pub fn review_hold(&self, plan_id: &str, task_id: &str) -> PathBuf {
        self.state_dir()
            .join("review-holds")
            .join(path_component(plan_id))
            .join(format!("{}.json", path_component(task_id)))
    }

    /// `.roko/state/effect-holds/` — outbound-effect tool calls held for a
    /// person's approval, one directory per run (9131).
    #[must_use]
    pub fn effect_holds_dir(&self) -> PathBuf {
        self.state_dir().join("effect-holds")
    }

    /// `.roko/state/effect-holds/<run>/<effect>.json` — a tool call of run
    /// `run_id` that acts on the outside world, held for a person's approval
    /// instead of run (9131). It exists only while the effect waits.
    /// Characters outside `[A-Za-z0-9._-]` in either id become `_`.
    #[must_use]
    pub fn effect_hold(&self, run_id: &str, effect_id: &str) -> PathBuf {
        self.effect_holds_dir()
            .join(path_component(run_id))
            .join(format!("{}.json", path_component(effect_id)))
    }

    /// `.roko/scratch/<run>/<task>/<generation>/` — the scratch_dir workspace
    /// of task `task_id`'s attempts in run `run_id`, a copy of the task's data
    /// outside git that retries resume in until the task moves on to a fresh
    /// one, as worktree attempts do (9135). Its manifests sit beside it.
    /// Characters outside `[A-Za-z0-9._-]` in either id become `_`.
    #[must_use]
    pub fn scratch_attempt_dir(&self, run_id: &str, task_id: &str, generation: u32) -> PathBuf {
        self.root
            .join("scratch")
            .join(path_component(run_id))
            .join(path_component(task_id))
            .join(generation.to_string())
    }

    /// `.roko/config/` — config.toml, presets.
    #[must_use]
    pub fn config_dir(&self) -> PathBuf {
        self.root.join("config")
    }

    /// `.roko/cache/` — cargo-target, context-pack-cache.
    #[must_use]
    pub fn cache_dir(&self) -> PathBuf {
        self.root.join("cache")
    }

    /// `.roko/learn/` — efficiency events, cascade router, experiments,
    /// gate thresholds, and other learning artifacts.
    #[must_use]
    pub fn learn_dir(&self) -> PathBuf {
        self.root.join("learn")
    }

    /// `.roko/research/` — research artifacts.
    #[must_use]
    pub fn research_dir(&self) -> PathBuf {
        self.root.join("research")
    }

    /// `.roko/jobs/` — job execution artifacts.
    #[must_use]
    pub fn jobs_dir(&self) -> PathBuf {
        self.root.join("jobs")
    }

    /// `.roko/jobs/plan-runs/` — copied plan roots for local job execution.
    #[must_use]
    pub fn plan_runs_dir(&self) -> PathBuf {
        self.jobs_dir().join("plan-runs")
    }

    /// `.roko/extensions/` — local plugin extension manifests.
    #[must_use]
    pub fn extensions_dir(&self) -> PathBuf {
        self.root.join("extensions")
    }

    /// `.roko/triggers/` — persisted trigger bindings (one `.toml` per binding).
    #[must_use]
    pub fn triggers_dir(&self) -> PathBuf {
        self.root.join("triggers")
    }

    /// `.roko/neuro/` — knowledge ingestion scratch space.
    #[must_use]
    pub fn neuro_dir(&self) -> PathBuf {
        self.root.join("neuro")
    }

    /// `.roko/agents/` — the agents `roko agent create` makes, one directory
    /// each ([`Self::agent_dir`]), which the other `roko agent` commands read.
    #[must_use]
    pub fn agents_dir(&self) -> PathBuf {
        self.root.join("agents")
    }

    /// `.roko/agents/<name>/` — agent `name`'s manifest and state.
    #[must_use]
    pub fn agent_dir(&self, name: &str) -> PathBuf {
        self.agents_dir().join(name)
    }

    /// `.roko/runtime/agents/<name>/` — the logs of running agent `name`,
    /// which `roko agent start` writes and `roko agent status` reads.
    #[must_use]
    pub fn agent_log_dir(&self, name: &str) -> PathBuf {
        self.runtime_dir().join("agents").join(name)
    }

    /// `.roko/backups/` — what `roko agent delete` saves before it deletes
    /// an agent's state, one directory per deletion.
    #[must_use]
    pub fn backups_dir(&self) -> PathBuf {
        self.root.join("backups")
    }

    /// `.roko/neuro/knowledge.jsonl` — the durable knowledge store
    /// (roko-neuro's `KnowledgeStore`), which runs grow and retrieval reads.
    #[must_use]
    pub fn knowledge_path(&self) -> PathBuf {
        self.neuro_dir().join("knowledge.jsonl")
    }

    /// `.roko/neuro/knowledge-confirmations.jsonl` — the confirmations of
    /// knowledge entries roko-neuro records beside the store.
    #[must_use]
    pub fn knowledge_confirmations_path(&self) -> PathBuf {
        self.neuro_dir().join("knowledge-confirmations.jsonl")
    }

    /// `.roko/graphs/` — graph definitions a workspace keeps, such as the
    /// cognitive loop `roko agent serve` starts.
    #[must_use]
    pub fn graphs_dir(&self) -> PathBuf {
        self.root.join("graphs")
    }

    /// `.roko/state/hot/` — the tick state of hot graphs, one directory per
    /// agent and graph, which roko-graph's hot runner writes and reads back.
    #[must_use]
    pub fn hot_state_dir(&self) -> PathBuf {
        self.state_dir().join("hot")
    }

    /// `.roko/learn/costs.jsonl` — one row per settled model call or attempt,
    /// which plan runs append (roko-learn's `CostsLog`) and `roko status`,
    /// `roko show costs` and the daily spend ceiling read.
    #[must_use]
    pub fn costs_path(&self) -> PathBuf {
        self.learn_dir().join("costs.jsonl")
    }

    /// `.roko/learn/judge-calibration.jsonl` — how the audits' judges scored
    /// known answers, which the B3 audit appends and reads back.
    #[must_use]
    pub fn judge_calibration_path(&self) -> PathBuf {
        self.learn_dir().join("judge-calibration.jsonl")
    }

    /// `.roko/audit/audits.jsonl` — a workspace's copy of its audit ledger
    /// rows (the vault keeps the ledger), which the audits append.
    #[must_use]
    pub fn audits_mirror_path(&self) -> PathBuf {
        self.audit_dir().join("audits.jsonl")
    }

    /// `.roko/daimon/affect.json` — the daimon's affect state, which plan
    /// runs load and save.
    #[must_use]
    pub fn daimon_affect_path(&self) -> PathBuf {
        self.root.join("daimon").join("affect.json")
    }

    /// `.roko/groups/state.json` — agent groups and their pheromones (parked,
    /// `--features groups`), which prompt building reads as group context.
    #[must_use]
    pub fn group_state_path(&self) -> PathBuf {
        self.root.join("groups").join("state.json")
    }

    /// `.roko/plan-drafts/` — the planner's replies that held no plan that
    /// validates, one directory per plan slug (bug-f0d60c), which `roko plan
    /// generate` keeps and names when it gives up.
    #[must_use]
    pub fn plan_drafts_dir(&self) -> PathBuf {
        self.root.join("plan-drafts")
    }

    /// `.roko/prompt-logs/` — each attempt's prompts when `[runner]
    /// log_prompts` is on, which a plan run writes for debugging.
    #[must_use]
    pub fn prompt_logs_dir(&self) -> PathBuf {
        self.root.join("prompt-logs")
    }

    /// `.roko/subscriptions/` — event subscriptions, which `roko config
    /// subscriptions` writes and the event bridge reads.
    #[must_use]
    pub fn subscriptions_dir(&self) -> PathBuf {
        self.root.join("subscriptions")
    }

    /// `.roko/plugins/` — plugins installed for one workspace, which the
    /// extension loader reads beside the workspace's `plugins/`.
    #[must_use]
    pub fn plugins_dir(&self) -> PathBuf {
        self.root.join("plugins")
    }

    /// `.roko/recipes/` — feed recipes, which `roko recipe` writes and reads.
    #[must_use]
    pub fn recipes_dir(&self) -> PathBuf {
        self.root.join("recipes")
    }

    /// `.roko/notes/` — `roko note`'s notes, one Markdown file each.
    #[must_use]
    pub fn notes_dir(&self) -> PathBuf {
        self.root.join("notes")
    }

    /// `.roko/screenshots/` — what `roko screenshot` captures by default.
    #[must_use]
    pub fn screenshots_dir(&self) -> PathBuf {
        self.root.join("screenshots")
    }

    /// `.roko/state/railway.json` — the Railway project a deploy linked,
    /// which `roko deploy railway` writes and reads back.
    #[must_use]
    pub fn railway_state_path(&self) -> PathBuf {
        self.state_dir().join("railway.json")
    }

    /// `.roko/daemon.json` — the running daemon's address and PID, which
    /// `roko daemon start` writes and `roko status` reads.
    #[must_use]
    pub fn daemon_info_path(&self) -> PathBuf {
        self.root.join("daemon.json")
    }

    /// `.roko/daemon.sock` — in the user's `~/.roko`, the state hub's IPC
    /// socket (or the pointer to where it was bound).
    #[must_use]
    pub fn daemon_socket_path(&self) -> PathBuf {
        self.root.join("daemon.sock")
    }

    /// `.roko/implementation-pr.json` — the pull request a cloud worker's run
    /// opened, which the worker writes for its caller.
    #[must_use]
    pub fn implementation_pr_path(&self) -> PathBuf {
        self.root.join("implementation-pr.json")
    }

    /// `.roko/secrets.toml` — a workspace's secrets (`roko config secrets`),
    /// a key file agents must not read.
    #[must_use]
    pub fn secrets_path(&self) -> PathBuf {
        self.root.join("secrets.toml")
    }

    /// `.roko/secrets/` — in the user's `~/.roko`, the audit trail of secret
    /// changes `roko config secrets` keeps.
    #[must_use]
    pub fn secrets_audit_dir(&self) -> PathBuf {
        self.root.join("secrets")
    }

    /// `.roko/.env` — environment keys roko loads (and its log scrubber
    /// hides), a key file agents must not read.
    #[must_use]
    pub fn env_file_path(&self) -> PathBuf {
        self.root.join(".env")
    }

    /// `.roko/credentials.json` — in the user's `~/.roko`, the serve
    /// credentials `roko login` stores and `roko logout` removes.
    #[must_use]
    pub fn credentials_path(&self) -> PathBuf {
        self.root.join("credentials.json")
    }

    /// `.roko/accept/` — in the user's `~/.roko`, the acceptance tests the
    /// task-acceptance check pins and reads back.
    #[must_use]
    pub fn accept_dir(&self) -> PathBuf {
        self.root.join("accept")
    }

    /// `.roko/runtime/serve.json` — where the project's running `roko serve`
    /// listens, which serve writes and its clients (`roko serve status`, the
    /// CLI's serve client, Hermes) read.
    #[must_use]
    pub fn serve_endpoint_path(&self) -> PathBuf {
        self.runtime_dir().join("serve.json")
    }

    /// `.roko/runtime/serve.token` — the running serve's launch token, which
    /// serve writes and its local clients present.
    #[must_use]
    pub fn serve_token_path(&self) -> PathBuf {
        self.runtime_dir().join("serve.token")
    }

    /// `.roko/runtime/serves/` — in the user's `~/.roko`, the registry of
    /// every project's running serve, which `roko serve status|stop|restart`
    /// reads.
    #[must_use]
    pub fn serves_registry_dir(&self) -> PathBuf {
        self.runtime_dir().join("serves")
    }

    /// `.roko/auth-audit.jsonl` — serve's audit log of authentication
    /// decisions, which serve appends.
    #[must_use]
    pub fn auth_audit_path(&self) -> PathBuf {
        self.root.join("auth-audit.jsonl")
    }

    /// `.roko/templates/` — agent templates serve's template registry
    /// writes and reads, beside the workspace's `templates/`.
    #[must_use]
    pub fn templates_dir(&self) -> PathBuf {
        self.root.join("templates")
    }

    /// `.roko/workspaces/` — the per-session workspaces of serve's terminal,
    /// one directory each with its `terminal.state`.
    #[must_use]
    pub fn workspaces_dir(&self) -> PathBuf {
        self.root.join("workspaces")
    }

    /// `.roko/jobs/artifacts/` — what serve's job runner leaves for each
    /// marketplace job, one directory per job.
    #[must_use]
    pub fn job_artifacts_dir(&self) -> PathBuf {
        self.jobs_dir().join("artifacts")
    }

    /// `.roko/state/subscription-relay-journal.json` — the relay subscription
    /// journal (parked, `--features relay`), which serve writes and replays.
    #[must_use]
    pub fn subscription_relay_journal_path(&self) -> PathBuf {
        self.state_dir().join("subscription-relay-journal.json")
    }

    /// `.roko/dreams/` — dream cycle reports, which roko-dreams' runner
    /// writes and `roko knowledge dream report`, serve and ACP read.
    #[must_use]
    pub fn dreams_dir(&self) -> PathBuf {
        self.root.join("dreams")
    }

    /// `.roko/dreams/journal.jsonl` — the dream journal roko-dreams appends,
    /// which `roko knowledge dream journal` reads.
    #[must_use]
    pub fn dream_journal_path(&self) -> PathBuf {
        self.dreams_dir().join("journal.jsonl")
    }

    /// `.roko/dreams/archive.jsonl` — the dream archive roko-dreams appends,
    /// which `roko knowledge dream archive` reads.
    #[must_use]
    pub fn dream_archive_path(&self) -> PathBuf {
        self.dreams_dir().join("archive.jsonl")
    }

    /// `.roko/mesh/` — the knowledge mesh's peer state (roko-neuro's
    /// `MeshLayout`), which `roko knowledge sync` writes and reads.
    #[must_use]
    pub fn mesh_dir(&self) -> PathBuf {
        self.root.join("mesh")
    }

    /// `.roko/neuro/version-vectors.json` — the knowledge sync cursors an
    /// older roko kept, which roko-neuro's sync migrates into the mesh.
    #[must_use]
    pub fn legacy_version_vectors_path(&self) -> PathBuf {
        self.neuro_dir().join("version-vectors.json")
    }

    /// `.roko/learn/context-tuning.jsonl` — how affect tuned each context
    /// budget, which roko-neuro's context assembly appends.
    #[must_use]
    pub fn context_tuning_path(&self) -> PathBuf {
        self.learn_dir().join("context-tuning.jsonl")
    }

    // ── per-entity paths ─────────────────────────────────────────────────

    /// `.roko/signals.jsonl` — the canonical signal log.
    ///
    /// New code should use this path. If `signals.jsonl` does not yet exist
    /// but `engrams.jsonl` does, callers should fall back to
    /// [`Self::engrams_path`] for reading (see [`Self::signals_path_with_fallback`]).
    #[must_use]
    pub fn signals_path(&self) -> PathBuf {
        self.root.join("signals.jsonl")
    }

    /// `.roko/engrams.jsonl` — legacy signal log path.
    ///
    /// Retained for backward compatibility with existing workspaces that
    /// have not yet migrated to `signals.jsonl`.
    #[must_use]
    pub fn engrams_path(&self) -> PathBuf {
        self.root.join("engrams.jsonl")
    }

    /// Return the best available signal log path, preferring the canonical
    /// `signals.jsonl` but falling back to `engrams.jsonl` if only the
    /// legacy file exists on disk.
    #[must_use]
    pub fn signals_path_with_fallback(&self) -> PathBuf {
        let canonical = self.signals_path();
        if canonical.exists() {
            return canonical;
        }
        let legacy = self.engrams_path();
        if legacy.exists() {
            return legacy;
        }
        // Neither exists yet; return canonical so new writes go there.
        canonical
    }

    /// `.roko/episodes.jsonl` — canonical root episode log.
    #[must_use]
    pub fn root_episodes_path(&self) -> PathBuf {
        self.root.join("episodes.jsonl")
    }

    /// `.roko/events.jsonl` — append-only runner event log.
    #[must_use]
    pub fn events_jsonl_path(&self) -> PathBuf {
        self.root.join("events.jsonl")
    }

    /// `.roko/roko.log` — main log file.
    #[must_use]
    pub fn log_path(&self) -> PathBuf {
        self.root.join("roko.log")
    }

    /// `.roko/roko.toml` — legacy workspace-local configuration file.
    #[must_use]
    pub fn roko_toml_path(&self) -> PathBuf {
        self.root.join("roko.toml")
    }

    /// `.roko/mcp.json` — workspace-local MCP configuration file.
    #[must_use]
    pub fn mcp_config_path(&self) -> PathBuf {
        self.root.join("mcp.json")
    }

    /// `.roko/runner-stderr.log` — approval-TUI stderr redirect.
    #[must_use]
    pub fn runner_stderr_log(&self) -> PathBuf {
        self.root.join("runner-stderr.log")
    }

    /// `.roko/logs/tui.log` — the interactive dashboard's own log (`roko
    /// dashboard`, `roko plan run --tui`), which only it writes. It sits in
    /// `logs/`, outside what the dashboard's `.roko/` watcher follows, so a
    /// line the dashboard logs never wakes the dashboard (bug-868081).
    #[must_use]
    pub fn tui_log(&self) -> PathBuf {
        self.logs_dir().join("tui.log")
    }

    /// `.roko/learn/efficiency.jsonl` — per-turn efficiency events.
    #[must_use]
    pub fn efficiency_path(&self) -> PathBuf {
        self.learn_dir().join("efficiency.jsonl")
    }

    /// `.roko/learn/gate-failures.jsonl` — structured gate failure records.
    ///
    /// One [`roko_gate::GateFailureRecord`] is appended per gate failure during
    /// plan execution. Enables fast `jq` queries, adaptive threshold learning,
    /// and TUI failure digest widgets.
    #[must_use]
    pub fn gate_failures_path(&self) -> PathBuf {
        self.learn_dir().join("gate-failures.jsonl")
    }

    /// `.roko/learn/efficiency.jsonl` — per-turn efficiency events.
    #[must_use]
    pub fn efficiency_log_path(&self) -> PathBuf {
        self.efficiency_path()
    }

    /// `.roko/learn/cascade-router.json` — model routing bandit state.
    #[must_use]
    pub fn cascade_router_path(&self) -> PathBuf {
        self.learn_dir().join("cascade-router.json")
    }

    /// `.roko/learn/gate-thresholds.json` — adaptive gate thresholds.
    #[must_use]
    pub fn gate_thresholds_path(&self) -> PathBuf {
        self.learn_dir().join("gate-thresholds.json")
    }

    /// `.roko/learn/experiments.json` — prompt experiment store.
    #[must_use]
    pub fn experiments_path(&self) -> PathBuf {
        self.learn_dir().join("experiments.json")
    }

    /// `.roko/learn/playbooks/` — learned playbook store.
    #[must_use]
    pub fn playbooks_dir(&self) -> PathBuf {
        self.learn_dir().join("playbooks")
    }

    /// `.roko/config-journal.jsonl` — append-only audit log of config changes.
    ///
    /// Each line is a JSON object with `timestamp`, `source`, and `changes`
    /// fields, written by `append_config_journal` after every hot-reload or
    /// `config set` command.
    #[must_use]
    pub fn config_journal_path(&self) -> PathBuf {
        self.root.join("config-journal.jsonl")
    }

    /// `.roko/plans/{plan_id}/` — one plan in an older workspace's
    /// [`plans_dir`](Self::plans_dir).
    #[must_use]
    pub fn plan_dir(&self, plan_id: &str) -> PathBuf {
        self.plans_dir().join(plan_id)
    }

    /// `.roko/runs/{run_id}/` — data directory for one run.
    #[must_use]
    pub fn run_dir(&self, run_id: &str) -> PathBuf {
        self.runs_dir().join(run_id)
    }

    /// `.roko/runs/{run_id}/metrics.jsonl` — metrics log for one run.
    #[must_use]
    pub fn run_metrics(&self, run_id: &str) -> PathBuf {
        self.run_dir(run_id).join("metrics.jsonl")
    }

    /// `.roko/runs/{run_id}/traces/` — traces directory for one run.
    #[must_use]
    pub fn run_traces_dir(&self, run_id: &str) -> PathBuf {
        self.run_dir(run_id).join("traces")
    }

    /// `.roko/episodes.jsonl` — the canonical episodes log.
    ///
    /// Previously pointed at `.roko/memory/episodes.jsonl`. Converged to the
    /// root log so that `FeedbackService`, the runner, and serve all agree on
    /// a single episode sink. Legacy `memory/episodes.jsonl` is treated as
    /// migration-only input.
    #[must_use]
    pub fn episodes_path(&self) -> PathBuf {
        self.root_episodes_path()
    }

    /// `.roko/custody.jsonl` — append-only custody audit chain.
    ///
    /// Each line is a JSON-serialized [`Custody`] record capturing who
    /// did what, with what authorization, under what taint, and which
    /// gates passed.
    #[must_use]
    pub fn custody_log(&self) -> PathBuf {
        self.root.join("custody.jsonl")
    }

    /// `.roko/witness.jsonl` — append-only witness DAG log.
    ///
    /// Each line is a JSON-serialized `WitnessVertex` recording the
    /// agent reasoning chain (observation, prediction, decision,
    /// resolution, neuro entry).
    #[must_use]
    pub fn witness_log(&self) -> PathBuf {
        self.root.join("witness.jsonl")
    }

    /// `.roko/memory/playbook.toml` — the active playbook.
    #[must_use]
    pub fn playbook_path(&self) -> PathBuf {
        self.memory_dir().join("playbook.toml")
    }

    /// `.roko/memory/skills/` — learned skills directory.
    #[must_use]
    pub fn skills_dir(&self) -> PathBuf {
        self.memory_dir().join("skills")
    }

    /// `.roko/config/config.toml` — main configuration file.
    #[must_use]
    pub fn config_file(&self) -> PathBuf {
        self.config_dir().join("config.toml")
    }

    /// `.roko/cache/cargo-target/` — shared cargo target directory.
    #[must_use]
    pub fn cargo_target_dir(&self) -> PathBuf {
        self.cache_dir().join("cargo-target")
    }

    /// `.roko/cache/context-pack-cache/` — cached context packs.
    #[must_use]
    pub fn context_pack_cache_dir(&self) -> PathBuf {
        self.cache_dir().join("context-pack-cache")
    }

    /// `.roko/state/sessions/` — per-session directories.
    #[must_use]
    pub fn sessions_dir(&self) -> PathBuf {
        self.state_dir().join("sessions")
    }

    /// `.roko/state/sessions/{session_id}/` — one session's state.
    #[must_use]
    pub fn session_dir(&self, session_id: &str) -> PathBuf {
        self.sessions_dir().join(session_id)
    }

    /// `.roko/runtime/roko.pid` — the PID file for the running process.
    #[must_use]
    pub fn pid_file(&self) -> PathBuf {
        self.runtime_dir().join("roko.pid")
    }

    /// `.roko/runtime/roko.lock` — the advisory lock file.
    #[must_use]
    pub fn lock_file(&self) -> PathBuf {
        self.runtime_dir().join("roko.lock")
    }

    /// `.roko/runtime/agent-pids.json` — live agent PID registry.
    #[must_use]
    pub fn agent_pids_path(&self) -> PathBuf {
        self.runtime_dir().join("agent-pids.json")
    }

    /// `.roko/runtime/gate-attempts/` — per-gate attempt sentinels.
    #[must_use]
    pub fn gate_attempts_dir(&self) -> PathBuf {
        self.runtime_dir().join("gate-attempts")
    }

    /// `.roko/worktrees/` — the attempt worktrees a plan run's worktree
    /// manager makes (roko-cli's `orchestrator::worktree`), one checkout per
    /// attempt, which `roko doctor disk` and `roko cache prune` read.
    #[must_use]
    pub fn worktrees_dir(&self) -> PathBuf {
        self.root.join("worktrees")
    }

    /// `.roko/state/config-freshness.json` — when each config section last
    /// changed, which the config hot-reloader writes and `roko doctor`
    /// reads.
    #[must_use]
    pub fn config_freshness_path(&self) -> PathBuf {
        self.state_dir().join("config-freshness.json")
    }

    /// `.roko/config.toml` — in the user's `~/.roko`, the global config the
    /// config loader reads below a project's (`roko config set` writes it
    /// unless `--project`).
    #[must_use]
    pub fn config_toml_path(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    /// `.roko/audit/` — in the user's `~/.roko`, the default home of the
    /// audit vault (`[audit] home` overrides it), which the audits write and
    /// `roko audit` reads.
    #[must_use]
    pub fn audit_dir(&self) -> PathBuf {
        self.root.join("audit")
    }

    /// `.roko/state/process-sessions.json` — the durable ledger of the
    /// process sessions roko-runtime's `ProcessSupervisor` started, which it
    /// writes and reads back to find sessions a dead process left.
    #[must_use]
    pub fn process_sessions_path(&self) -> PathBuf {
        self.state_dir().join("process-sessions.json")
    }

    /// `.roko/state/task-checks/` — each attempt's checks, which a plan run's
    /// dispatch leaves there and the agent's `run_tests` tool runs with
    /// `build: "checks"` (roko-std's `task_checks`), with a record of each run
    /// beside them.
    #[must_use]
    pub fn task_checks_dir(&self) -> PathBuf {
        self.state_dir().join("task-checks")
    }

    /// `.roko/state/identity.json` — the agent identity state roko-chain's
    /// identity economy writes and reads (parked, `--features chain`).
    #[must_use]
    pub fn identity_path(&self) -> PathBuf {
        self.state_dir().join("identity.json")
    }

    /// `.roko/bench/` — `roko bench` runs' reports and telemetry, which
    /// `roko bench` writes and reads.
    #[must_use]
    pub fn bench_dir(&self) -> PathBuf {
        self.root.join("bench")
    }

    /// `.roko/bench/baselines/` — the benchmark gate's baselines, one
    /// `<name>.json` per benchmark, which roko-gate's `BenchmarkGate` writes
    /// and compares a run against.
    #[must_use]
    pub fn bench_baselines_dir(&self) -> PathBuf {
        self.bench_dir().join("baselines")
    }

    /// `.roko/demo-cache/` — model replies cached by prompt hash, which
    /// `roko demo warm` fills and roko-agent's `FileCache` serves when the
    /// demo cache is on.
    #[must_use]
    pub fn demo_cache_dir(&self) -> PathBuf {
        self.root.join("demo-cache")
    }

    /// `.roko/learn/gateway.jsonl` — the inference gateway's events (routing,
    /// fallback, cache, cost), which roko-agent's `gateway_events` appends.
    #[must_use]
    pub fn gateway_events_path(&self) -> PathBuf {
        self.learn_dir().join("gateway.jsonl")
    }

    /// `.roko/learn/error-patterns.json` — the error-pattern store a plan run
    /// grows from failed checks (roko-learn's `ErrorPatternStore`), which
    /// prompts, `roko learn patterns` and roko-mcp-code read.
    #[must_use]
    pub fn error_patterns_path(&self) -> PathBuf {
        self.learn_dir().join("error-patterns.json")
    }

    /// `.roko/arenas/` — roko-chain's arena state (parked, `--features
    /// chain`), which its arena flywheel writes and reads.
    #[must_use]
    pub fn arenas_dir(&self) -> PathBuf {
        self.root.join("arenas")
    }

    /// `.roko/index.db` — the code-intelligence index (roko-index's SQLite
    /// store), which `roko index build` writes and the index's readers and
    /// roko-mcp-code query.
    #[must_use]
    pub fn index_db_path(&self) -> PathBuf {
        self.root.join("index.db")
    }

    /// `.roko/state/daimon.json` — where an older roko kept the daimon's
    /// affect state, before [`daimon_affect_path`](Self::daimon_affect_path).
    /// Nothing writes it now; ACP's `/mood` and its dispatch policy read it
    /// when `daimon/affect.json` is missing.
    #[must_use]
    pub fn legacy_daimon_state_path(&self) -> PathBuf {
        self.state_dir().join("daimon.json")
    }

    /// `.roko/session-mcp.json` — an editor session's MCP servers in Claude
    /// Code's shape, which ACP writes for a Claude CLI run's `--mcp-config`.
    #[must_use]
    pub fn session_mcp_config_path(&self) -> PathBuf {
        self.root.join("session-mcp.json")
    }

    /// `.roko/trust/permissions.json` — the actions an editor's user trusted
    /// for the whole workspace, which ACP's session store saves and loads.
    #[must_use]
    pub fn trust_permissions_path(&self) -> PathBuf {
        self.root.join("trust").join("permissions.json")
    }

    /// `.roko/learn/provider-health.json` — each provider's circuit state and
    /// recent outcomes (roko-learn's `ProviderHealthRegistry`), which model
    /// calls (plan runs, serve's prompt runs, ACP, the chat) update and the
    /// dashboard's provider view reads.
    #[must_use]
    pub fn provider_health_path(&self) -> PathBuf {
        self.learn_dir().join("provider-health.json")
    }

    /// `.roko/sessions/` — chat sessions, one `<session id>.json` each: the
    /// summaries the chat writes, which `roko history` and serve's history
    /// route read, the chat's snapshots, and the sessions ACP persists and
    /// loads back.
    #[must_use]
    pub fn chat_sessions_dir(&self) -> PathBuf {
        self.root.join("sessions")
    }

    /// `.roko/exports/` — the conversations the chat's `/export` writes.
    #[must_use]
    pub fn chat_exports_dir(&self) -> PathBuf {
        self.root.join("exports")
    }

    /// `.roko/chat_history` — the chat prompt's line history, which the
    /// chat's line editor loads and saves.
    #[must_use]
    pub fn chat_history_path(&self) -> PathBuf {
        self.root.join("chat_history")
    }

    /// `.roko/safety/chat.yaml` — an operator's contract for the chat role,
    /// whose `allowed_tools` the in-process chat's tool policy takes when
    /// the file is there.
    #[must_use]
    pub fn chat_contract_path(&self) -> PathBuf {
        self.root.join("safety").join("chat.yaml")
    }

    /// `.roko/tool_audit.jsonl` — an admit and a result line per tool call,
    /// which agent dispatch appends (roko-fs's `ToolAuditLog`) and `roko
    /// learn tools` reads.
    #[must_use]
    pub fn tool_audit_path(&self) -> PathBuf {
        self.root.join("tool_audit.jsonl")
    }

    /// `.roko/state/status.json` — the plan runner's status file (roko-cli's
    /// `runner::status_file`), which a run writes and `roko plan status`
    /// and the dashboard read.
    #[must_use]
    pub fn runner_status_path(&self) -> PathBuf {
        self.state_dir().join("status.json")
    }

    /// `.roko/run/` — `roko daemon`'s session sockets and PID files, one
    /// pair per daemon session.
    #[must_use]
    pub fn daemon_runtime_dir(&self) -> PathBuf {
        self.root.join("run")
    }

    /// `.roko/logs/` — the logs of roko's long-running processes: the
    /// dashboard's ([`tui_log`](Self::tui_log)), a detached serve's
    /// ([`serve_log_path`](Self::serve_log_path)) and the daemon's; in the
    /// user's `~/.roko`, the logs launchd keeps for the daemon it starts.
    #[must_use]
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// `.roko/logs/serve.log` — what a detached `roko serve` prints, which
    /// `roko serve --detach` writes and quotes when the start fails.
    #[must_use]
    pub fn serve_log_path(&self) -> PathBuf {
        self.logs_dir().join("serve.log")
    }

    /// `.roko/immune/` — safety incidents, one JSON file each, which the
    /// dashboard's learning state lists. Nothing in roko writes it now.
    #[must_use]
    pub fn immune_incidents_dir(&self) -> PathBuf {
        self.root.join("immune")
    }

    /// `.roko/learn/reflexes.jsonl` — the T0 reflex rules a plan run learns
    /// and serves (roko-learn's `ReflexStore`), which `roko learn reflexes`
    /// and serve's reflexes route read.
    #[must_use]
    pub fn reflexes_path(&self) -> PathBuf {
        self.learn_dir().join("reflexes.jsonl")
    }

    /// `.roko/learn/section-outcomes.jsonl` — how each prompt section fared,
    /// which roko-learn's section outcomes append and `roko learn` and
    /// serve's section-outcomes route read.
    #[must_use]
    pub fn section_outcomes_path(&self) -> PathBuf {
        self.learn_dir().join("section-outcomes.jsonl")
    }

    /// `.roko/learn/retrieval-outcomes.jsonl` — how each knowledge retrieval
    /// fared (roko-learn's retrieval outcomes), which the dashboard's
    /// learning view and serve's retrieval stats read.
    #[must_use]
    pub fn retrieval_outcomes_path(&self) -> PathBuf {
        self.learn_dir().join("retrieval-outcomes.jsonl")
    }

    /// `.roko/learn/self-model/calibration.json` — the self-model's
    /// calibration export (roko-learn's `self_model::gate`), which a plan run
    /// writes and serve's showcase economics publishes.
    #[must_use]
    pub fn self_model_calibration_path(&self) -> PathBuf {
        self.learn_dir().join("self-model").join("calibration.json")
    }

    /// `.roko/chain/` — roko-chain's local state (parked, `--features
    /// chain`), which serve's arena and registry routes keep.
    #[must_use]
    pub fn chain_dir(&self) -> PathBuf {
        self.root.join("chain")
    }

    /// `.roko/chain/arena-state.json` — the arenas and their receipts
    /// (parked, `--features chain`), which serve's arena routes write and
    /// its meta-agent routes check receipts against.
    #[must_use]
    pub fn chain_arena_state_path(&self) -> PathBuf {
        self.chain_dir().join("arena-state.json")
    }

    /// `.roko/chain/registry-state.json` — the local agent registry (parked,
    /// `--features chain`), which serve's registry routes write and read.
    #[must_use]
    pub fn chain_registry_state_path(&self) -> PathBuf {
        self.chain_dir().join("registry-state.json")
    }

    /// `.roko/chain/events.jsonl` — the chain events serve's registry indexer
    /// stores (parked, `--features chain`) and reads back.
    #[must_use]
    pub fn chain_events_path(&self) -> PathBuf {
        self.chain_dir().join("events.jsonl")
    }

    /// `.roko/relay-tokens.json` — the relay tokens serve's auth routes
    /// issue and check.
    #[must_use]
    pub fn relay_tokens_path(&self) -> PathBuf {
        self.root.join("relay-tokens.json")
    }

    /// `.roko/api-keys.json` — the hashes of serve's named API keys, which
    /// its auth routes write and its auth middleware reads.
    #[must_use]
    pub fn api_keys_path(&self) -> PathBuf {
        self.root.join("api-keys.json")
    }

    /// `.roko/agent-tokens.json` — the agent token registry, which serve's
    /// auth routes write and its auth middleware reads.
    #[must_use]
    pub fn agent_tokens_path(&self) -> PathBuf {
        self.root.join("agent-tokens.json")
    }

    /// `.roko/agents/meta-lineage.json` — the meta-agents serve's meta
    /// routes spawned and their lineage, which those routes write and read.
    #[must_use]
    pub fn meta_lineage_path(&self) -> PathBuf {
        self.agents_dir().join("meta-lineage.json")
    }

    /// `.roko/team/` — the team's members and invitations, which serve's
    /// team routes write and read.
    #[must_use]
    pub fn team_dir(&self) -> PathBuf {
        self.root.join("team")
    }

    /// `.roko/deployments.json` — the deployments serve's deployment routes
    /// record and load back when serve starts.
    #[must_use]
    pub fn deployments_path(&self) -> PathBuf {
        self.root.join("deployments.json")
    }

    /// `.roko/shared/` — the run transcripts serve's share route stores, one
    /// `<selector>.json` per share, which the shared link opens.
    #[must_use]
    pub fn shared_runs_dir(&self) -> PathBuf {
        self.root.join("shared")
    }

    /// `.roko/state/server-state.json` — serve's snapshot of its own state,
    /// which it writes and reads back when it starts.
    #[must_use]
    pub fn server_state_path(&self) -> PathBuf {
        self.state_dir().join("server-state.json")
    }

    /// `.roko/state/<plan>.chat-response.json` — the plan mutations serve's
    /// plan-authoring chat proposed for plan `plan_id`, which it writes for
    /// its caller.
    #[must_use]
    pub fn plan_chat_response_path(&self, plan_id: &str) -> PathBuf {
        self.state_dir()
            .join(format!("{plan_id}.chat-response.json"))
    }

    // ── I/O helpers ──────────────────────────────────────────────────────

    /// Create the directories a roko command makes at startup in a workspace
    /// it may write (`roko-cli`'s `bootstrap_observability_dirs`): `.roko/`
    /// with `state`, `plans`, `runtime`, `memory`, `runs`, `config`, `cache`,
    /// `learn` and `research`, made private by
    /// [`crate::roko_dir::create_dir_all`]. Unlike [`Self::ensure_dirs`] it
    /// writes no VERSION file and runs no migration.
    ///
    /// # Errors
    ///
    /// The first directory that cannot be created, named in the error.
    pub fn create_startup_dirs(&self) -> std::io::Result<()> {
        for dir in [
            self.root.clone(),
            self.state_dir(),
            self.plans_dir(),
            self.runtime_dir(),
            self.memory_dir(),
            self.runs_dir(),
            self.config_dir(),
            self.cache_dir(),
            self.learn_dir(),
            self.research_dir(),
        ] {
            crate::roko_dir::create_dir_all(&dir).map_err(|error| {
                std::io::Error::new(
                    error.kind(),
                    format!("creating directory {}: {error}", dir.display()),
                )
            })?;
        }
        Ok(())
    }

    /// All top-level subdirectories that should exist for a working layout.
    /// `.roko/plans/` is not one (bug-a1c99a): plans live in the workspace's
    /// `plans/`.
    #[must_use]
    pub fn top_level_dirs(&self) -> Vec<PathBuf> {
        vec![
            self.runtime_dir(),
            self.memory_dir(),
            self.runs_dir(),
            self.state_dir(),
            self.config_dir(),
            self.cache_dir(),
            self.learn_dir(),
        ]
    }

    /// Create all top-level subdirectories and write the VERSION file.
    ///
    /// The directories are made by [`crate::roko_dir::create_dir_all`]:
    /// a new `.roko` and what is created in it are private, and a `.roko`
    /// that others can write is tightened.
    ///
    /// Idempotent: re-running on an existing layout is a no-op.
    ///
    /// # Errors
    ///
    /// Returns an error if any directory cannot be created or the VERSION
    /// file cannot be written.
    pub async fn ensure_dirs(&self) -> std::io::Result<()> {
        for dir in &self.top_level_dirs() {
            crate::roko_dir::create_dir_all(dir)?;
        }
        let version_path = self.version_file();
        if !version_path.exists() {
            let has_historical_episodes = [
                self.episodes_path(),
                self.learn_dir().join("episodes.jsonl"),
                self.memory_dir().join("episodes.jsonl"),
            ]
            .iter()
            .any(|path| path.exists());
            if has_historical_episodes {
                self.migrate_v2_to_v3().await?;
            } else {
                // Fresh workspace: publish CURRENT directly.
                self.write_version_atomic(LayoutVersion::CURRENT).await?;
            }
        } else {
            // Existing workspace: check if migration is needed.
            let on_disk = self.read_version().await?;
            match on_disk {
                Some(LayoutVersion::V1) => {
                    self.migrate_v1_to_v2().await?;
                    self.migrate_v2_to_v3().await?;
                }
                Some(LayoutVersion::V2) => self.migrate_v2_to_v3().await?,
                Some(LayoutVersion::V3) | None => {}
            }
        }
        Ok(())
    }

    /// Read the layout version from the VERSION file.
    ///
    /// Returns `None` if the file does not exist or contains an
    /// unrecognized version number.
    ///
    /// # Errors
    ///
    /// Returns an error on I/O failure (other than not-found).
    pub async fn read_version(&self) -> std::io::Result<Option<LayoutVersion>> {
        let path = self.version_file();
        match tokio::fs::read_to_string(&path).await {
            Ok(contents) => {
                let parsed = contents.trim().parse::<u32>().ok();
                Ok(parsed.and_then(LayoutVersion::from_u32))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Migrate a V1 workspace to V2 in-place.
    ///
    /// 1. Renames `signals.jsonl` to `signals.jsonl.v1-legacy` (no data loss).
    /// 2. Writes VERSION = 2.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if renaming or writing the VERSION file fails.
    pub async fn migrate_v1_to_v2(&self) -> std::io::Result<()> {
        let signals = self.signals_path();
        if signals.exists() {
            let legacy = self.root.join("signals.jsonl.v1-legacy");
            tokio::fs::rename(&signals, &legacy).await?;
        }
        self.write_version_atomic(LayoutVersion::V2).await?;
        Ok(())
    }

    /// Migrate all historical episode roots into the canonical root log.
    ///
    /// Valid JSON objects are merged in root, learn, then memory order and
    /// de-duplicated by `episode_id`, then `id`, then the legacy identity
    /// fields. Exact source bytes are retained in sibling `.v2-legacy`
    /// archives. Non-JSON records are encoded with their original bytes in
    /// `episodes.jsonl.v3-malformed.jsonl` for operator recovery.
    ///
    /// The canonical replacement and version bump happen only after every
    /// source has been archived. Re-running a completed migration is a no-op.
    pub async fn migrate_v2_to_v3(&self) -> std::io::Result<()> {
        if self.read_version().await? == Some(LayoutVersion::V3) {
            return Ok(());
        }

        let canonical = self.episodes_path();
        let learn = self.learn_dir().join("episodes.jsonl");
        let memory = self.memory_dir().join("episodes.jsonl");
        let sources = [
            ("episodes.jsonl", canonical.clone()),
            ("learn/episodes.jsonl", learn.clone()),
            ("memory/episodes.jsonl", memory.clone()),
        ];
        let mut source_bytes = Vec::new();
        for (label, path) in &sources {
            match tokio::fs::read(path).await {
                Ok(bytes) => source_bytes.push(((*label).to_string(), path.clone(), bytes)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }

        for (_, path, bytes) in &source_bytes {
            preserve_episode_source(path, bytes).await?;
        }

        let mut seen = HashSet::new();
        let mut canonical_bytes = Vec::new();
        let mut malformed = Vec::new();
        for (label, _, bytes) in &source_bytes {
            collect_episode_records(
                label,
                bytes,
                &mut seen,
                &mut canonical_bytes,
                &mut malformed,
            );
        }

        if !malformed.is_empty() {
            write_malformed_quarantine(
                &self.root.join("episodes.jsonl.v3-malformed.jsonl"),
                &malformed,
            )
            .await?;
        }
        if !canonical_bytes.is_empty() || canonical.exists() {
            let temporary = self.root.join("episodes.jsonl.v3.tmp");
            tokio::fs::write(&temporary, &canonical_bytes).await?;
            tokio::fs::rename(&temporary, &canonical).await?;
        }

        for legacy in [&learn, &memory] {
            match tokio::fs::remove_file(legacy).await {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        self.write_version_atomic(LayoutVersion::V3).await?;
        Ok(())
    }

    async fn write_version_atomic(&self, version: LayoutVersion) -> std::io::Result<()> {
        let temporary = self.root.join("VERSION.tmp");
        tokio::fs::write(&temporary, version.as_u32().to_string()).await?;
        tokio::fs::rename(temporary, self.version_file()).await
    }
}

/// The manifest file of a Graph checkpoint directory.
pub const GRAPH_CHECKPOINT_FILE: &str = "checkpoint.json";

/// The activity log of a Graph checkpoint directory.
pub const GRAPH_ACTIVITIES_FILE: &str = "activities.jsonl";

/// `id` as one path component: characters outside `[A-Za-z0-9._-]` become
/// `_`, and an empty or dot-only result becomes `_`.
#[must_use]
pub fn path_component(id: &str) -> String {
    path_component_or(id, "_")
}

/// `id` as one path component, as [`path_component`] makes it, with an
/// empty or dot-only result named `fallback` instead. This is roko's one
/// sanitizer of an id used as a file or directory name (find-7a2c29): every
/// slug maps to itself.
#[must_use]
pub fn path_component_or(id: &str, fallback: &str) -> String {
    let safe: String = id
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() || safe.chars().all(|character| character == '.') {
        fallback.to_string()
    } else {
        safe
    }
}

/// The directory name of plan `plan_id`'s Graph checkpoint, under
/// [`RokoLayout::graph_root`] or a checkpoint directory a run was given:
/// [`path_component_or`] with `plan` for an empty or dot-only id.
#[must_use]
pub fn graph_plan_component(plan_id: &str) -> String {
    path_component_or(plan_id, "plan")
}

fn episode_record_key(value: &serde_json::Value) -> Vec<u8> {
    for field in ["episode_id", "id"] {
        if let Some(id) = value.get(field).and_then(serde_json::Value::as_str)
            && !id.is_empty()
        {
            return format!("id:{id}").into_bytes();
        }
    }
    let identity_fields = ["agent_id", "task_id", "timestamp", "model"];
    if identity_fields
        .iter()
        .any(|field| value.get(field).is_some())
    {
        let mut key = b"legacy:".to_vec();
        for field in identity_fields {
            if let Some(text) = value.get(field).and_then(serde_json::Value::as_str) {
                key.extend_from_slice(text.as_bytes());
            }
            key.push(0);
        }
        return key;
    }
    let mut key = b"json:".to_vec();
    key.extend(serde_json::to_vec(value).unwrap_or_default());
    key
}

fn collect_episode_records(
    source: &str,
    bytes: &[u8],
    seen: &mut HashSet<Vec<u8>>,
    canonical: &mut Vec<u8>,
    malformed: &mut Vec<(String, Vec<u8>)>,
) {
    for raw in bytes.split_inclusive(|byte| *byte == b'\n') {
        let without_newline = raw.strip_suffix(b"\n").unwrap_or(raw);
        let record = without_newline
            .strip_suffix(b"\r")
            .unwrap_or(without_newline);
        if record.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match serde_json::from_slice::<serde_json::Value>(record) {
            Ok(value) if value.is_object() => {
                if seen.insert(episode_record_key(&value)) {
                    canonical.extend_from_slice(record);
                    canonical.push(b'\n');
                }
            }
            Ok(_) | Err(_) => malformed.push((source.to_string(), raw.to_vec())),
        }
    }
}

async fn preserve_episode_source(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut suffix = 0_u64;
    loop {
        let ending = if suffix == 0 {
            ".v2-legacy".to_string()
        } else {
            format!(".v2-legacy.{suffix}")
        };
        let mut archived = path.as_os_str().to_os_string();
        archived.push(ending);
        let archived = PathBuf::from(archived);
        match tokio::fs::read(&archived).await {
            Ok(existing) if existing == bytes => return Ok(()),
            Ok(_) => suffix = suffix.saturating_add(1),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return tokio::fs::write(archived, bytes).await;
            }
            Err(error) => return Err(error),
        }
    }
}

async fn write_malformed_quarantine(
    path: &Path,
    records: &[(String, Vec<u8>)],
) -> std::io::Result<()> {
    let mut existing = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    let mut seen = existing
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .filter_map(|value| {
            let source = value.get("source")?.as_str()?.to_string();
            let bytes = value
                .get("bytes")?
                .as_array()?
                .iter()
                .map(|byte| u8::try_from(byte.as_u64()?).ok())
                .collect::<Option<Vec<_>>>()?;
            Some((source, bytes))
        })
        .collect::<HashSet<_>>();
    for (source, bytes) in records {
        if !seen.insert((source.clone(), bytes.clone())) {
            continue;
        }
        let mut line = serde_json::to_vec(&serde_json::json!({
            "source": source,
            "bytes": bytes,
        }))
        .map_err(std::io::Error::other)?;
        line.push(b'\n');
        existing.extend(line);
    }
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    tokio::fs::write(&temporary, existing).await?;
    tokio::fs::rename(temporary, path).await
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn layout_root_is_what_was_passed() {
        let layout = RokoLayout::new("/tmp/.roko");
        assert_eq!(layout.root(), Path::new("/tmp/.roko"));
    }

    #[test]
    fn for_project_appends_dot_roko() {
        let layout = RokoLayout::for_project("/home/user/project");
        assert_eq!(layout.root(), Path::new("/home/user/project/.roko"));
    }

    #[test]
    fn top_level_dirs_returns_seven() {
        let layout = RokoLayout::new("/tmp/.roko");
        let dirs = layout.top_level_dirs();
        assert_eq!(dirs.len(), 7);
        assert!(dirs.contains(&PathBuf::from("/tmp/.roko/runtime")));
        assert!(dirs.contains(&PathBuf::from("/tmp/.roko/memory")));
        assert!(!dirs.contains(&PathBuf::from("/tmp/.roko/plans")));
        assert!(dirs.contains(&PathBuf::from("/tmp/.roko/runs")));
        assert!(dirs.contains(&PathBuf::from("/tmp/.roko/state")));
        assert!(dirs.contains(&PathBuf::from("/tmp/.roko/config")));
        assert!(dirs.contains(&PathBuf::from("/tmp/.roko/cache")));
        assert!(dirs.contains(&PathBuf::from("/tmp/.roko/learn")));
    }

    #[test]
    fn plan_dir_is_under_plans() {
        let layout = RokoLayout::new("/p/.roko");
        assert_eq!(
            layout.plan_dir("plan-42"),
            PathBuf::from("/p/.roko/plans/plan-42")
        );
    }

    #[test]
    fn run_dir_and_children() {
        let layout = RokoLayout::new("/p/.roko");
        assert_eq!(layout.run_dir("r1"), PathBuf::from("/p/.roko/runs/r1"));
        assert_eq!(
            layout.run_metrics("r1"),
            PathBuf::from("/p/.roko/runs/r1/metrics.jsonl")
        );
        assert_eq!(
            layout.run_traces_dir("r1"),
            PathBuf::from("/p/.roko/runs/r1/traces")
        );
    }

    /// find-7a2c29: a plan's Graph checkpoint lives where roko-cli has always
    /// written it and serve has read it, and every id is made safe by the
    /// one sanitizer.
    #[test]
    fn graph_checkpoint_paths_and_the_one_sanitizer() {
        let layout = RokoLayout::for_project("/p");
        assert_eq!(layout.graph_root(), PathBuf::from("/p/.roko/state/graph"));
        assert_eq!(
            layout.graph_root(),
            Path::new("/p").join(".roko/state/graph")
        );
        assert_eq!(
            layout.graph_checkpoint_path("plan-a"),
            PathBuf::from("/p/.roko/state/graph/plan-a/checkpoint.json")
        );
        assert_eq!(
            layout.graph_activities_path("plan-a"),
            PathBuf::from("/p/.roko/state/graph/plan-a/activities.jsonl")
        );
        for (id, component) in [
            ("plan-a_1.v2", "plan-a_1.v2"),
            ("a/b c", "a_b_c"),
            ("", "plan"),
            (".", "plan"),
            ("..", "plan"),
            ("../x", ".._x"),
        ] {
            assert_eq!(graph_plan_component(id), component, "{id:?}");
        }
        assert_eq!(path_component(""), "_");
        assert_eq!(path_component_or("..", "graph"), "graph");
        assert_eq!(path_component("run 1"), "run_1");
    }

    #[test]
    fn evidence_bundles_live_apart_from_the_runs_they_record() {
        let layout = RokoLayout::new("/p/.roko");
        assert_eq!(layout.evidence_dir(), PathBuf::from("/p/.roko/evidence"));
        assert_ne!(layout.evidence_dir().join("r1"), layout.run_dir("r1"));
    }

    #[test]
    fn memory_paths() {
        let layout = RokoLayout::new("/x/.roko");
        assert_eq!(
            layout.episodes_path(),
            PathBuf::from("/x/.roko/episodes.jsonl")
        );
        assert_eq!(
            layout.playbook_path(),
            PathBuf::from("/x/.roko/memory/playbook.toml")
        );
        assert_eq!(layout.skills_dir(), PathBuf::from("/x/.roko/memory/skills"));
    }

    #[test]
    fn config_and_cache_paths() {
        let layout = RokoLayout::new("/c/.roko");
        assert_eq!(
            layout.config_file(),
            PathBuf::from("/c/.roko/config/config.toml")
        );
        assert_eq!(
            layout.cargo_target_dir(),
            PathBuf::from("/c/.roko/cache/cargo-target")
        );
        assert_eq!(
            layout.context_pack_cache_dir(),
            PathBuf::from("/c/.roko/cache/context-pack-cache")
        );
    }

    #[test]
    fn witness_log_path() {
        let layout = RokoLayout::new("/w/.roko");
        assert_eq!(
            layout.witness_log(),
            PathBuf::from("/w/.roko/witness.jsonl")
        );
    }

    #[test]
    fn gate_failures_path() {
        let layout = RokoLayout::new("/g/.roko");
        assert_eq!(
            layout.gate_failures_path(),
            PathBuf::from("/g/.roko/learn/gate-failures.jsonl")
        );
    }

    #[test]
    fn runtime_paths() {
        let layout = RokoLayout::new("/r/.roko");
        assert_eq!(
            layout.pid_file(),
            PathBuf::from("/r/.roko/runtime/roko.pid")
        );
        assert_eq!(
            layout.lock_file(),
            PathBuf::from("/r/.roko/runtime/roko.lock")
        );
    }

    #[test]
    fn version_file_path() {
        let layout = RokoLayout::new("/v/.roko");
        assert_eq!(layout.version_file(), PathBuf::from("/v/.roko/VERSION"));
    }

    #[tokio::test]
    async fn ensure_dirs_creates_all_directories() {
        let tmp = TempDir::new().expect("tempdir");
        let layout = RokoLayout::for_project(tmp.path());
        layout.ensure_dirs().await.expect("ensure_dirs");

        for dir in &layout.top_level_dirs() {
            assert!(dir.is_dir(), "directory should exist: {dir:?}");
        }
        assert!(layout.version_file().exists(), "VERSION file should exist");
    }

    /// bug-02f151: `roko init` makes `.roko` and its directories private
    /// whatever the umask, and tightens a `.roko` others can write.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn ensure_dirs_makes_roko_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
        let tmp = TempDir::new().expect("tempdir");
        let layout = RokoLayout::for_project(tmp.path());
        layout.ensure_dirs().await.expect("ensure_dirs");
        assert_eq!(mode(layout.root()), 0o700);
        for dir in &layout.top_level_dirs() {
            assert_eq!(mode(dir), 0o700, "{}", dir.display());
        }

        std::fs::set_permissions(layout.root(), std::fs::Permissions::from_mode(0o775)).unwrap();
        layout.ensure_dirs().await.expect("ensure_dirs again");
        assert_eq!(mode(layout.root()), 0o700);
    }

    #[tokio::test]
    async fn ensure_dirs_is_idempotent() {
        let tmp = TempDir::new().expect("tempdir");
        let layout = RokoLayout::for_project(tmp.path());
        layout.ensure_dirs().await.expect("first call");
        layout.ensure_dirs().await.expect("second call");

        let version = layout.read_version().await.expect("read version");
        assert_eq!(version, Some(LayoutVersion::CURRENT));
    }

    #[tokio::test]
    async fn read_version_returns_none_for_missing() {
        let tmp = TempDir::new().expect("tempdir");
        let layout = RokoLayout::for_project(tmp.path());
        let version = layout.read_version().await.expect("read version");
        assert_eq!(version, None);
    }

    #[tokio::test]
    async fn read_version_round_trips() {
        let tmp = TempDir::new().expect("tempdir");
        let layout = RokoLayout::for_project(tmp.path());
        layout.ensure_dirs().await.expect("ensure dirs");

        let version = layout.read_version().await.expect("read version");
        assert_eq!(version, Some(LayoutVersion::V3));
    }

    #[test]
    fn layout_version_from_u32() {
        assert_eq!(LayoutVersion::from_u32(1), Some(LayoutVersion::V1));
        assert_eq!(LayoutVersion::from_u32(2), Some(LayoutVersion::V2));
        assert_eq!(LayoutVersion::from_u32(3), Some(LayoutVersion::V3));
        assert_eq!(LayoutVersion::from_u32(0), None);
        assert_eq!(LayoutVersion::from_u32(999), None);
    }

    #[test]
    fn layout_version_as_u32() {
        assert_eq!(LayoutVersion::V1.as_u32(), 1);
        assert_eq!(LayoutVersion::V2.as_u32(), 2);
        assert_eq!(LayoutVersion::V3.as_u32(), 3);
    }

    #[test]
    fn layout_version_current_is_v3() {
        assert_eq!(LayoutVersion::CURRENT, LayoutVersion::V3);
    }

    #[tokio::test]
    async fn ensure_dirs_migrates_v1_through_v3() {
        let tmp = TempDir::new().expect("tempdir");
        let layout = RokoLayout::for_project(tmp.path());

        // Bootstrap a V1 workspace manually.
        for dir in &layout.top_level_dirs() {
            std::fs::create_dir_all(dir).expect("create dir");
        }
        std::fs::write(layout.version_file(), "1").expect("write VERSION");
        std::fs::write(layout.signals_path(), "{}\n").expect("write signals.jsonl");

        layout.ensure_dirs().await.expect("ensure_dirs migration");

        let version = layout.read_version().await.expect("read version");
        assert_eq!(version, Some(LayoutVersion::V3));

        assert!(
            !layout.signals_path().exists(),
            "signals.jsonl must be renamed away during migration"
        );
        assert!(
            layout.root().join("signals.jsonl.v1-legacy").exists(),
            "legacy signals file must be preserved as signals.jsonl.v1-legacy"
        );
    }

    #[tokio::test]
    async fn migrate_v1_to_v2_is_idempotent_when_no_signals_file() {
        let tmp = TempDir::new().expect("tempdir");
        let layout = RokoLayout::for_project(tmp.path());
        for dir in &layout.top_level_dirs() {
            std::fs::create_dir_all(dir).expect("create dir");
        }
        std::fs::write(layout.version_file(), "1").expect("write VERSION");

        layout.migrate_v1_to_v2().await.expect("migrate idempotent");
        layout.migrate_v1_to_v2().await.expect("repeat migration");

        let version = layout.read_version().await.expect("read version");
        assert_eq!(version, Some(LayoutVersion::V2));
    }

    #[tokio::test]
    async fn ensure_dirs_migrates_unversioned_legacy_episode_files() {
        let tmp = TempDir::new().expect("tempdir");
        let layout = RokoLayout::for_project(tmp.path());
        std::fs::create_dir_all(layout.learn_dir()).expect("create learn dir");
        std::fs::create_dir_all(layout.memory_dir()).expect("create memory dir");
        std::fs::write(
            layout.learn_dir().join("episodes.jsonl"),
            b"{\"episode_id\":\"learn-unversioned\"}\n",
        )
        .expect("write learn episodes");
        std::fs::write(
            layout.memory_dir().join("episodes.jsonl"),
            b"{\"episode_id\":\"memory-unversioned\"}\n",
        )
        .expect("write memory episodes");

        layout.ensure_dirs().await.expect("ensure and migrate");

        assert_eq!(
            layout.read_version().await.expect("read version"),
            Some(LayoutVersion::V3)
        );
        let canonical = std::fs::read_to_string(layout.episodes_path()).expect("read canonical");
        assert!(canonical.contains("learn-unversioned"));
        assert!(canonical.contains("memory-unversioned"));
        assert!(!layout.learn_dir().join("episodes.jsonl").exists());
        assert!(!layout.memory_dir().join("episodes.jsonl").exists());
        assert!(!layout.root().join("VERSION.tmp").exists());
    }

    #[tokio::test]
    async fn migrate_v2_to_v3_merges_deduplicates_quarantines_and_is_idempotent() {
        let tmp = TempDir::new().expect("tempdir");
        let layout = RokoLayout::for_project(tmp.path());
        for dir in &layout.top_level_dirs() {
            std::fs::create_dir_all(dir).expect("create dir");
        }
        std::fs::write(layout.version_file(), "2").expect("write VERSION");
        std::fs::write(
            layout.episodes_path(),
            b"{\"episode_id\":\"root\"}\n{\"episode_id\":\"duplicate\",\"source\":\"root\"}\nnot-json\n",
        )
        .expect("write root episodes");
        let learn = layout.learn_dir().join("episodes.jsonl");
        std::fs::write(
            &learn,
            b"{\"episode_id\":\"learn\"}\n{\"id\":\"duplicate\",\"source\":\"learn\"}\n{broken\n",
        )
        .expect("write learn episodes");
        let memory = layout.memory_dir().join("episodes.jsonl");
        std::fs::write(&memory, b"{\"episode_id\":\"memory\"}\n").expect("write memory episodes");

        layout.migrate_v2_to_v3().await.expect("migrate episodes");

        assert_eq!(
            layout.read_version().await.expect("read version"),
            Some(LayoutVersion::V3)
        );
        let canonical = std::fs::read_to_string(layout.episodes_path()).expect("read canonical");
        let rows = canonical.lines().collect::<Vec<_>>();
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().any(|row| row.contains("\"root\"")));
        assert!(rows.iter().any(|row| row.contains("\"learn\"")));
        assert!(rows.iter().any(|row| row.contains("\"memory\"")));
        assert_eq!(
            rows.iter()
                .filter(|row| row.contains("\"duplicate\""))
                .count(),
            1
        );
        assert!(
            rows.iter().any(|row| row.contains("\"source\":\"root\"")),
            "canonical root must win duplicate IDs"
        );
        assert!(!learn.exists());
        assert!(!memory.exists());
        assert_eq!(
            std::fs::read(layout.root().join("episodes.jsonl.v2-legacy"))
                .expect("read root archive"),
            b"{\"episode_id\":\"root\"}\n{\"episode_id\":\"duplicate\",\"source\":\"root\"}\nnot-json\n"
        );
        assert_eq!(
            std::fs::read(layout.learn_dir().join("episodes.jsonl.v2-legacy"))
                .expect("read learn archive"),
            b"{\"episode_id\":\"learn\"}\n{\"id\":\"duplicate\",\"source\":\"learn\"}\n{broken\n"
        );
        assert_eq!(
            std::fs::read(layout.memory_dir().join("episodes.jsonl.v2-legacy"))
                .expect("read memory archive"),
            b"{\"episode_id\":\"memory\"}\n"
        );
        let quarantine_path = layout.root().join("episodes.jsonl.v3-malformed.jsonl");
        let quarantine = std::fs::read_to_string(&quarantine_path).expect("read quarantine");
        let quarantined_bytes = quarantine
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("quarantine row"))
            .map(|value| {
                value["bytes"]
                    .as_array()
                    .expect("byte array")
                    .iter()
                    .map(|byte| byte.as_u64().expect("byte") as u8)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        assert!(quarantined_bytes.contains(&b"not-json\n".to_vec()));
        assert!(quarantined_bytes.contains(&b"{broken\n".to_vec()));
        assert!(!layout.root().join("VERSION.tmp").exists());

        let canonical_before = std::fs::read(layout.episodes_path()).expect("read canonical");
        let quarantine_before = std::fs::read(&quarantine_path).expect("read quarantine");
        layout.migrate_v2_to_v3().await.expect("repeat migration");
        assert_eq!(
            std::fs::read(layout.episodes_path()).expect("read canonical"),
            canonical_before
        );
        assert_eq!(
            std::fs::read(quarantine_path).expect("read quarantine"),
            quarantine_before
        );
    }
}
