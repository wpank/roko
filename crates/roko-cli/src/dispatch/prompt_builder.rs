//! Prompt assembly for plan tasks: a task and its run's context become an
//! [`AssembledPrompt`] ([`PromptAssembler::assemble`], for each Graph attempt,
//! through `Dispatcher::plan`).
//!
//! ## What roko-compose does, and what this layer adds
//!
//! The prompt itself is roko-compose's, and nothing of it is copied here:
//! [`RoleSystemPromptSpec`] lays out the role's sections and
//! [`roko_compose::SystemPromptBuilder`] renders them (the 9-layer canonical
//! builder); `budget_for` gives a role's context budget, `estimate_tokens`
//! counts, `dynamic_placement` moves sections to the edges a model attends
//! to, `role_prompts::is_droppable_section` says which sections a cut may
//! drop, and [`PromptComposer`] fits the sections to the token budget.
//!
//! This layer adds what only a plan run knows:
//! - the runner context: the files in scope, acceptance criteria, verify
//!   commands, the failing gate's feedback on a retry, dependency outputs, the
//!   workspace map, `tasks.toml`, the plan brief and source documents, the
//!   other plans running in the checkout and its prebuilt build trees, each
//!   held to its role's context limits;
//! - the knowledge, episode and playbook sources, read from the run's
//!   [`super::prompt_cache::PromptCache`] snapshot, which go in as one
//!   section, the task context's domain notes;
//! - the `[prompt] composition_strategy` and `[sections] pinned` settings, and
//!   the section bandit (S02 L9), which leaves droppable sections out at
//!   logged odds;
//! - prompt experiments' section variants, and the loops the attempt's arm
//!   set withholds;
//! - diagnostics: what was included or dropped, the ids learners credit, and
//!   each retrieved item's exposure.
//!
//! Anything provider-specific (token counting for a model, allowlist syntax)
//! belongs below this layer, in roko-agent. Model choice is not here either:
//! `ModelRouter` (`model_routing`) routes Graph tasks and `model_selection`
//! every other command.
//!
//! ## What's structured
//!
//! The result is intentionally rich:
//!
//! - `system_prompt` — the rendered system message (canonical 9-layer)
//! - `user_prompt` — the rendered user message
//! - `tool_allowlist` — explicit allowlist (intersected with safety
//!   contract upstream of dispatch)
//! - `diagnostics` — what got included / dropped, total token estimate,
//!   playbook ids, knowledge ids, and each retrieved item with whether it
//!   reached the prompt — used for prompt experiments, the projection layer
//!   and the run's exposure log
//! - `gate_feedback` (carried into context, not the result) — structured
//!   compile / test / clippy errors injected on retry
//!
//! Token budget enforcement is deterministic: when the assembled prompt
//! exceeds the configured budget, sections are dropped in priority order
//! (knowledge → playbooks → code-index → retry-feedback → allowlist →
//! task description). The dropped list is reported in `diagnostics` so
//! observers can investigate budget pressure.
//!
//! ## Test seam
//!
//! [`PromptAssembler::minimal`] returns an assembler with no playbook /
//! neuro store and a tiny default budget — used by tests and CI smoke
//! runs to keep prompt construction deterministic.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use roko_compose::role_prompts::is_droppable_section;
use roko_compose::{
    CompositionManifest, CompositionStrategy, ContextChunk, ContextSource, MultiPatchForager,
    PromptComposer, PromptSection as CanonicalPromptSection, RoleSystemPromptSpec,
    SourceForagingProfile, TaskContext,
};
use roko_core::config::schema::ConfigCompositionStrategy;
use roko_core::{AgentRole, Group, GroupId, GroupPheromone, TaskContextWeight};
use roko_learn::loop_audit::arm_set::{ArmSet, MAXIMIZE_CONDITION};
use roko_learn::loop_audit::faults::{self, FaultKind};
use roko_learn::section_effect::{SectionBandit, SectionDecision, assignment_seed};
use roko_learn::telemetry::records::b3_digest;
use roko_learn::telemetry::{Assignment, ContentDecisionPoint, ExcludedReason, ExposureItemKind};
use serde::{Deserialize, Serialize};
use sha2::Digest;

use super::factory::ErrorPatternSelection;
use super::outcome::RunnerDispatchError;
use super::prompt_cache::PromptCache;
use super::{DispatchContext, PromptExperimentContext};
use crate::task_accept;
use crate::task_parser::TaskDef;

/// Printed under a list of verify steps that includes a pinned acceptance test (gap-1b5636). The
/// list shows such a step by its header line alone; the rest of it is the harness's plumbing.
const PINNED_STEP_NOTE: &str = "The harness runs each `# roko accept:` step itself: it copies the \
     pinned test over its destination, so edits to that copy are lost, and requires exactly the \
     stated number of passing tests.";

/// Appended to the user prompt of a task with authored verify steps: a verified pass stores the
/// line as durable knowledge (decision 4201, backlog 4215).
const LESSON_NOTE: &str = "When you finish, end your final message with one line, `Lesson: <one \
     sentence about this repository that a later task should know>`, or `Lesson: none`.";

/// Appended before [`LESSON_NOTE`] to the user prompt of a task with authored verify steps and
/// files (bug-3b3bb6): a try that cannot fix a failure inside its files says where the cause is,
/// in a line roko reads, rather than work around it, and roko hands the failure to the task that
/// owns that file.
const BLOCKED_NOTE: &str = "If what fails is caused in a file outside this task's `files`, do not \
     work around it in your files: put a line `Blocked: <path> — <why>` before your `Lesson:` \
     line, naming that file, and roko hands the failure to the task that owns it.";

/// Appended to the user prompt of a task that sets `research_before_edit` (gap-404fdb).
const RESEARCH_BEFORE_EDIT_NOTE: &str = "\n## Before You Edit\nResearch first: find the code that \
     already does something like this task (search for the types, functions and files it names), \
     read it, and follow its patterns. Make your first edit only after that.\n";

/// Maximum tokens an assembled prompt may emit before deterministic
/// dropping kicks in. Roughly mirrors a 200K-context-window providers'
/// budget for system + user combined.
const DEFAULT_TOKEN_BUDGET: u32 = 64_000;

/// Construct a default [`MultiPatchForager`] with baseline source profiles.
///
/// The profiles assign diminishing-returns curves to the three context
/// sources that the prompt composer evaluates: knowledge entries, episodes,
/// and inline files. The active-inference bias defaults to 0.3, encouraging
/// moderate exploration across patches.
fn default_forager() -> MultiPatchForager {
    MultiPatchForager {
        source_profiles: vec![
            SourceForagingProfile {
                source: ContextSource::KnowledgeEntry {
                    entry_id: String::new(),
                    kind: String::new(),
                    source: None,
                },
                g_max: 0.9,
                lambda: 0.3,
                travel_cost: 0.1,
            },
            SourceForagingProfile {
                source: ContextSource::Episode {
                    episode_id: String::new(),
                    plan_id: String::new(),
                    task_id: String::new(),
                },
                g_max: 0.7,
                lambda: 0.4,
                travel_cost: 0.15,
            },
            SourceForagingProfile {
                source: ContextSource::InlineFile {
                    path: String::new(),
                    lines: None,
                },
                g_max: 0.8,
                lambda: 0.5,
                travel_cost: 0.05,
            },
        ],
        environment_rate: 0.1,
        active_inference_bias: 0.3,
    }
}

// ─── Inputs ────────────────────────────────────────────────────────────

/// Per-call context the assembler needs from the runner.
///
/// Constructed from a `TaskDef` + `DispatchContext` so the assembler
/// stays pure.
#[derive(Debug, Clone)]
pub struct PromptContext {
    /// Plan id.
    pub plan_id: String,
    /// Role label.
    pub role: String,
    /// Attempt working directory used for task-local workspace enrichment.
    /// Durable prompt experiments use the explicit root path in
    /// [`Self::prompt_experiment`] instead.
    pub workdir: PathBuf,
    /// Files in scope for this task (from `task.files`).
    pub files_in_scope: Vec<String>,
    /// Acceptance criteria (from `task.acceptance`).
    pub acceptance_criteria: Vec<String>,
    /// `task.verify` shell commands as prompts show them: a pinned acceptance step by its header
    /// line only ([`task_accept::prompt_command`]).
    pub verify_commands: Vec<String>,
    /// Declared-scope impact warning included before implementation.
    pub impact_context: String,
    /// Optional structured gate feedback for retry prompts.
    pub gate_feedback: Option<GateFeedback>,
    /// Attempt number (0 = first, > 0 = retry).
    pub attempt: u32,
    /// Durable experiment identity and root-workspace store path for this
    /// attempt, when prompt experiments are enabled.
    pub prompt_experiment: Option<PromptExperimentContext>,
    /// Indented tree of `crates/*/src/` paths (truncated to 20 000 chars).
    pub workspace_map: String,
    /// Raw content of this plan's `tasks.toml` (truncated to 10 000 chars).
    pub tasks_toml: String,
    /// Output files from completed dependency tasks.
    /// Each entry is `(task_id, files)`.
    pub dependency_outputs: Vec<(String, Vec<String>)>,
    /// Workspace context: git branch, modified files, crate names/descriptions.
    /// Ported from the legacy `workspace_context()` helper; includes
    /// git state (best-effort, bounded) and crate scan from `crates/*/Cargo.toml`.
    pub workspace_context: String,
    /// Pre-rendered error patterns from the shared in-memory store, with
    /// their keys and entries.
    ///
    /// Carried from `DispatchContext::error_patterns` so the prompt
    /// assembler can inject "known pitfalls" without touching the store itself.
    pub error_patterns: ErrorPatternSelection,
    /// The other plans running in the same working tree now, with the areas
    /// they write ([`DispatchContext::concurrent_plans`]).
    pub concurrent_plans: Vec<(String, Vec<String>)>,
    /// The build trees the attempt's checkout holds
    /// ([`DispatchContext::warm_build_trees`]).
    pub warm_build_trees: Vec<String>,
    /// The plan's `brief.md`, which `roko plan prepare` writes (gap-d6fd85).
    pub plan_brief: String,
    /// The arms of the attempt's chain ([`DispatchContext::arm_set`]).
    pub arm_set: Option<Arc<ArmSet>>,
    /// Whether the θ the attempt runs keeps the knowledge section
    /// ([`DispatchContext::knowledge_section`], M1's B4).
    pub knowledge_section: bool,
    /// The plan's `[meta] sources` ([`DispatchContext::source_documents`]):
    /// the declared files show them first and cut them last (bug-a8a787).
    pub source_documents: Vec<String>,
}

impl PromptContext {
    /// Construct a `PromptContext` from runner inputs.
    ///
    /// When `ctx` carries pre-computed `cached_workspace_map` or
    /// `cached_workspace_context` (non-empty), those values are used instead
    /// of walking the workspace again, which keeps repeated directory walks
    /// off the Tokio reactor. The workspace context still reads the attempt
    /// checkout's branch and modified files, two `git` calls (backlog 3110).
    ///
    /// `GraphTaskDispatcher` populates the cache fields via a `OnceLock` so
    /// the work is done at most once per plan run, on the first dispatch.
    #[must_use]
    pub fn from_task(task: &TaskDef, ctx: &DispatchContext) -> Self {
        let execution_policy = crate::plan_policy::PlanExecutionPolicy::for_environment();
        let bounded_context_only = execution_policy.bounded_context_only;

        // Resolve per-role context limits before loading any sections. Each
        // role cluster has different information needs; applying role-specific
        // limits here keeps the run-scoped cache at full size while still
        // giving individual task dispatches only the context they need.
        let role_limits = context_limits_for_role(&ctx.role);
        // The task's `context_weight` scales those limits: `slim` loads none of
        // these sections, `deep` twice as much (gap-404fdb).
        let factor = context_factor(task.hints.context_weight);
        let role_limits = role_limits.scaled(factor);
        // The plan's own `[meta] skip_enrichment` skips them too (bug-19ae56).
        let skip_enrichment = ctx.skip_enrichment || bounded_context_only || factor == 0;

        // Use pre-computed run-scoped cache when available; fall back to
        // on-demand computation (for callers that don't populate the cache,
        // e.g. tests or the oneshot path).
        //
        // The cache always holds the full-size content (up to the global
        // constants). After loading we re-apply role-specific limits so that
        // roles with smaller budgets get a tighter slice without requiring a
        // separate cache entry per role.
        let workspace_map = if skip_enrichment {
            String::new()
        } else if !ctx.cached_workspace_map.is_empty() {
            truncate_to_limit(ctx.cached_workspace_map.clone(), role_limits.workspace_map)
        } else {
            truncate_to_limit(
                generate_workspace_map(&ctx.workdir),
                role_limits.workspace_map,
            )
        };
        let tasks_toml = if skip_enrichment {
            String::new()
        } else {
            truncate_to_limit(
                load_tasks_toml(&ctx.workdir, &ctx.plan_id, TASKS_TOML_LIMIT * factor),
                role_limits.tasks_toml,
            )
        };
        let workspace_context = if skip_enrichment {
            String::new()
        } else if !ctx.cached_workspace_context.is_empty() {
            // The cache holds the run's crate descriptions; the branch and
            // modified files are the attempt checkout's own (backlog 3110).
            truncate_to_limit(
                workspace_context_with(&ctx.workdir, &ctx.cached_workspace_context),
                role_limits.workspace_context,
            )
        } else {
            truncate_to_limit(
                generate_workspace_context(&ctx.workdir),
                role_limits.workspace_context,
            )
        };
        let impact_context = declared_impact_context(task, bounded_context_only);
        let plan_brief = if skip_enrichment {
            String::new()
        } else {
            truncate_to_limit(
                load_plan_brief(&ctx.workdir, &ctx.plan_id),
                PLAN_BRIEF_LIMIT,
            )
        };
        tracing::debug!(
            plan_id = %ctx.plan_id,
            role = %ctx.role,
            workspace_map_limit = role_limits.workspace_map,
            tasks_toml_limit = role_limits.tasks_toml,
            workspace_context_limit = role_limits.workspace_context,
            workspace_map_bytes = workspace_map.len(),
            tasks_toml_bytes = tasks_toml.len(),
            workspace_context_bytes = workspace_context.len(),
            workspace_map_from_cache = !ctx.cached_workspace_map.is_empty(),
            workspace_context_from_cache = !ctx.cached_workspace_context.is_empty(),
            "PromptContext enrichment sizes (role-scoped)"
        );
        Self {
            plan_id: ctx.plan_id.clone(),
            role: ctx.role.clone(),
            workdir: ctx.workdir.clone(),
            files_in_scope: task.files.clone(),
            acceptance_criteria: task.acceptance.clone(),
            verify_commands: task
                .verify
                .iter()
                .map(|step| task_accept::prompt_command(&step.command).to_string())
                .collect(),
            impact_context,
            gate_feedback: ctx.gate_feedback.clone(),
            attempt: ctx.attempt,
            prompt_experiment: ctx.prompt_experiment.clone(),
            workspace_map,
            tasks_toml,
            dependency_outputs: ctx.dependency_outputs.clone(),
            workspace_context,
            error_patterns: ctx.error_patterns.clone(),
            concurrent_plans: ctx.concurrent_plans.clone(),
            warm_build_trees: ctx.warm_build_trees.clone(),
            plan_brief,
            arm_set: ctx.arm_set.clone(),
            knowledge_section: ctx.knowledge_section,
            source_documents: ctx.source_documents.clone(),
        }
    }

    /// Whether the attempt's arm set withholds the loop that fills the source
    /// section `section` ([`arm_withholds`]).
    fn withholds(&self, section: &str) -> bool {
        arm_withholds(self.arm_set.as_deref(), section)
    }

    /// Whether the θ the attempt runs leaves the source section `section`
    /// out of the prompt ([`theta_withholds`]).
    fn harness_withholds(&self, section: &str) -> bool {
        theta_withholds(self.knowledge_section, section)
    }
}

/// Whether `arm_set`, the arms of an attempt's chain, withholds the loop that
/// fills the source section `section` (S02 L7, decision 4115): `knowledge`
/// for L-know and `playbooks` for L-play, on their default arm or the all-off
/// arm. Maximize mode, and dispatch without an arm set, withhold nothing.
fn arm_withholds(arm_set: Option<&ArmSet>, section: &str) -> bool {
    let layer = match section {
        "knowledge" => KNOWLEDGE_LAYER,
        "playbooks" => PLAYBOOKS_LAYER,
        _ => return false,
    };
    arm_set.is_some_and(|arms| arms.takes_default(layer))
}

/// Whether a θ whose `knowledge_section` is `knowledge_section` leaves the
/// source section `section` out of the prompt (M1's B4, gap-6bb6d8):
/// `knowledge` while it is off, as [`arm_withholds`] leaves it out on
/// L-know's default arm. The controller decides that, not L-know, so its
/// items are logged as θ's exclusion, never as the arm's.
fn theta_withholds(knowledge_section: bool, section: &str) -> bool {
    section == "knowledge" && !knowledge_section
}

fn declared_impact_context(task: &TaskDef, bounded_context_only: bool) -> String {
    let description = format!(
        "{} {}",
        task.title,
        task.description.as_deref().unwrap_or_default()
    )
    .to_ascii_lowercase();
    let high_impact_terms = [
        "public",
        "signature",
        "struct field",
        "enum",
        "trait",
        "serialize",
        "serde",
        "schema",
        "re-export",
        "reexport",
        "api contract",
    ];
    let high_impact = !task
        .context
        .as_ref()
        .map_or(true, |context| context.symbols.is_empty())
        || high_impact_terms
            .iter()
            .any(|term| description.contains(term))
        || task.files.iter().any(|file| file.ends_with("Cargo.toml"));
    if !high_impact {
        return "Impact policy: keep the edit private/local when possible; report any newly discovered consumer outside the planned file list.".into();
    }
    let files = task
        .files
        .iter()
        .map(|file| format!("`{file}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if bounded_context_only {
        format!(
            "Impact policy: this task may change a public, trait, re-export, or serialized contract. Exact declared symbols and source snippets are supplied below. Do not broad-search in FAST mode. The authorized planned scope is: {files}. If the supplied consumers are insufficient, stop and surface the omission for plan repair. The runner's post-diff impact analyzer remains the safety net."
        )
    } else {
        format!(
            "Impact policy: this task may change a public, trait, re-export, or serialized contract. Start with the supplied exact symbols and snippets. If they reveal an unresolved consumer, perform at most one repository-scoped exact-symbol search capped at 20 matches. Never search home/session history, other worktrees, unreachable Git objects, or the web. The authorized planned scope is: {files}. Surface omissions for plan repair; the runner will analyze the final diff."
        )
    }
}

// ─── PromptContext enrichment helpers ──────────────────────────────────

const WORKSPACE_MAP_LIMIT: usize = 6_000;
const TASKS_TOML_LIMIT: usize = 4_000;
const PLAN_BRIEF_LIMIT: usize = 4_000;

/// Per-role context size limits for prompt enrichment sections.
///
/// Different roles have different information needs:
/// - `implementer` needs full workspace map and task context to make code changes.
/// - `researcher` does broad research; workspace map and task detail are less useful.
/// - `strategist` needs the full task list to reason about plans; workspace detail less needed.
/// - `auditor` needs gate/verification context; workspace map less critical.
/// - All other roles fall back to the defaults matching the global constants above.
#[derive(Debug, Clone, Copy)]
pub struct RoleContextLimits {
    /// Maximum characters for the workspace crate map section.
    pub workspace_map: usize,
    /// Maximum characters for tasks.toml content.
    pub tasks_toml: usize,
    /// Maximum characters for the workspace context (git + crate descriptions).
    pub workspace_context: usize,
}

impl RoleContextLimits {
    /// Default limits — matched to the global constants; used by `implementer`
    /// and any role that benefits from full workspace visibility.
    pub const fn default_limits() -> Self {
        Self {
            workspace_map: WORKSPACE_MAP_LIMIT,         // 6 000
            tasks_toml: TASKS_TOML_LIMIT,               // 4 000
            workspace_context: WORKSPACE_CONTEXT_LIMIT, // 2 000
        }
    }

    /// Limits for roles focused on research and knowledge synthesis.
    ///
    /// Reduces the workspace map, task list and workspace context, which are
    /// less relevant to broad research.
    pub const fn researcher_limits() -> Self {
        Self {
            workspace_map: 2_000,
            tasks_toml: 2_000,
            workspace_context: 1_000,
        }
    }

    /// Limits for roles focused on planning and strategy (Strategist, Architect,
    /// PrePlanner, Scribe, Critic).
    ///
    /// Reduces workspace detail and keeps the full task list so the whole
    /// plan scope is visible when reasoning about decomposition.
    pub const fn strategist_limits() -> Self {
        Self {
            workspace_map: 2_000,
            tasks_toml: TASKS_TOML_LIMIT, // full task list for planning
            workspace_context: 1_000,
        }
    }

    /// Limits for roles focused on verification and gate review (Auditor,
    /// QuickReviewer, DocVerifier, IntegrationTester, TerminalValidator,
    /// RegressionDetector, CoverageTracker, SnapshotComparator, FullLoopValidator).
    ///
    /// Reduces workspace map (less relevant to reviewing) while keeping
    /// gate/verification context accessible.
    pub const fn auditor_limits() -> Self {
        Self {
            workspace_map: 2_000,
            tasks_toml: TASKS_TOML_LIMIT, // full task list for context on what was planned
            workspace_context: WORKSPACE_CONTEXT_LIMIT,
        }
    }

    /// Every limit `factor` times over.
    #[must_use]
    pub const fn scaled(self, factor: usize) -> Self {
        Self {
            workspace_map: self.workspace_map * factor,
            tasks_toml: self.tasks_toml * factor,
            workspace_context: self.workspace_context * factor,
        }
    }
}

/// How many times the usual context a task's `context_weight` asks for: none
/// for `slim` (just the task and its role), twice for `deep`, and the usual
/// for `standard` or no hint.
const fn context_factor(weight: Option<TaskContextWeight>) -> usize {
    match weight {
        Some(TaskContextWeight::Slim) => 0,
        Some(TaskContextWeight::Deep) => 2,
        // `standard`, no hint, or a weight this build does not know.
        _ => 1,
    }
}

/// Select per-role context limits from the role label string.
///
/// Parsing is the same logic as [`parse_role_label`] — falls back to
/// [`RoleContextLimits::default_limits`] for unrecognised roles so
/// prompt assembly is never blocked by a missing role mapping.
fn context_limits_for_role(role: &str) -> RoleContextLimits {
    match parse_role_label(role) {
        // Implementer: full workspace map, standard limits.
        AgentRole::Implementer
        | AgentRole::AutoFixer
        | AgentRole::Refactorer
        | AgentRole::MergeResolver
        | AgentRole::ErrorDiagnoser
        | AgentRole::DependencyValidator
        | AgentRole::PatternExtractor
        | AgentRole::LifecycleTester
        | AgentRole::CrossSystemTester => RoleContextLimits::default_limits(),

        // Researcher: smaller workspace map and task list.
        AgentRole::Researcher => RoleContextLimits::researcher_limits(),

        // Strategist cluster: planning-focused, full task list.
        AgentRole::Strategist
        | AgentRole::Architect
        | AgentRole::PrePlanner
        | AgentRole::Scribe
        | AgentRole::Critic
        | AgentRole::SpecDriftDetector
        | AgentRole::PlanLifecycleManager => RoleContextLimits::strategist_limits(),

        // Auditor cluster: verification-focused, reduced workspace map.
        AgentRole::Auditor
        | AgentRole::QuickReviewer
        | AgentRole::DocVerifier
        | AgentRole::IntegrationTester
        | AgentRole::TerminalValidator
        | AgentRole::RegressionDetector
        | AgentRole::PerformanceSentinel
        | AgentRole::CoverageTracker
        | AgentRole::SnapshotComparator
        | AgentRole::FullLoopValidator => RoleContextLimits::auditor_limits(),

        // Conductor: meta-orchestrator; use defaults.
        AgentRole::Conductor => RoleContextLimits::default_limits(),

        // Any future variants not explicitly handled default to implementer
        // limits so prompt assembly is never blocked by a missing role mapping.
        _ => RoleContextLimits::default_limits(),
    }
}

/// Truncate `s` to `limit` chars, appending `"\n[truncated]"` when clipped.
///
/// Returns the string unchanged when it is already within the limit.
fn truncate_to_limit(s: String, limit: usize) -> String {
    if s.len() <= limit {
        return s;
    }
    let mut truncated: String = s.chars().take(limit).collect();
    truncated.push_str("\n[truncated]");
    truncated
}

/// Walk `{workdir}/crates/*/src/` and produce an indented file tree.
///
/// The result is truncated to [`WORKSPACE_MAP_LIMIT`] characters so it
/// never balloons the system prompt on large workspaces.
fn generate_workspace_map(workdir: &Path) -> String {
    let crates_dir = workdir.join("crates");

    let mut out = String::from("# Workspace crate map\n");
    let mut entries: Vec<_> = match std::fs::read_dir(&crates_dir) {
        Ok(e) => e.filter_map(|r| r.ok()).collect(),
        Err(_) => return String::new(),
    };
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let crate_path = entry.path();
        if !crate_path.is_dir() {
            continue;
        }
        let crate_name = crate_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push_str(&format!("crates/{crate_name}/\n"));

        let src_dir = crate_path.join("src");
        // walk_src_tree handles missing dirs gracefully via read_dir error.
        out.push_str(&walk_src_tree(&src_dir, "  ", 0));

        if out.len() >= WORKSPACE_MAP_LIMIT {
            out.truncate(WORKSPACE_MAP_LIMIT);
            out.push_str("\n[truncated]");
            return out;
        }
    }

    if out.len() > WORKSPACE_MAP_LIMIT {
        out.truncate(WORKSPACE_MAP_LIMIT);
        out.push_str("\n[truncated]");
    }
    out
}

/// Recursively walk a source directory, producing an indented tree.
///
/// Stops at `MAX_DEPTH` levels of nesting to avoid runaway recursion on
/// deeply nested source trees.
fn walk_src_tree(dir: &Path, prefix: &str, depth: usize) -> String {
    const MAX_DEPTH: usize = 3;
    if depth >= MAX_DEPTH {
        return String::new();
    }

    let mut out = String::new();
    let mut entries: Vec<_> = match std::fs::read_dir(dir) {
        Ok(e) => e.filter_map(|r| r.ok()).collect(),
        Err(_) => return out,
    };
    // Directories first, then files, each group sorted by name.
    entries.sort_by_key(|e| {
        let is_file = e.path().is_file();
        (is_file as u8, e.file_name())
    });

    for entry in entries {
        let path = entry.path();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if path.is_dir() {
            out.push_str(&format!("{prefix}{name}/\n"));
            out.push_str(&walk_src_tree(&path, &format!("{prefix}  "), depth + 1));
        } else {
            out.push_str(&format!("{prefix}{name}\n"));
        }
    }
    out
}

/// Load `tasks.toml` for `plan_id` from the two canonical locations.
///
/// Searches:
/// 1. `{workdir}/.roko/plans/{plan_id}/tasks.toml`
/// 2. `{workdir}/plans/{plan_id}/tasks.toml`
///
/// Returns an empty string when neither exists, and at most `cap` characters.
fn load_tasks_toml(workdir: &Path, plan_id: &str, cap: usize) -> String {
    let candidates = [
        roko_fs::RokoLayout::for_project(&workdir)
            .plans_dir()
            .join(plan_id)
            .join("tasks.toml"),
        workdir.join("plans").join(plan_id).join("tasks.toml"),
    ];
    for path in &candidates {
        match std::fs::read_to_string(path) {
            Ok(content) => {
                return if content.len() > cap {
                    let mut truncated = content.chars().take(cap).collect::<String>();
                    truncated.push_str("\n[truncated]");
                    truncated
                } else {
                    content
                };
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => continue,
        }
    }
    String::new()
}

/// Load the `brief.md` of plan `plan_id` (`roko plan prepare`), from the
/// plan directories [`load_tasks_toml`] reads. Empty when it has none.
fn load_plan_brief(workdir: &Path, plan_id: &str) -> String {
    let file = crate::plan_brief::BRIEF_FILE;
    let candidates = [
        roko_fs::RokoLayout::for_project(&workdir)
            .plans_dir()
            .join(plan_id)
            .join(file),
        workdir.join("plans").join(plan_id).join(file),
    ];
    candidates
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default()
}

/// The `## Skills` section of a task that names `skills`: each skill's
/// summary and prompt from the workspace's skill library
/// (`.roko/learn/skills.json`), or just its name when the library has no
/// skill by that name (gap-404fdb). Empty when the task names none.
fn skills_section(task: &TaskDef, workdir: &Path) -> String {
    let names = task.hints.skills.as_deref().unwrap_or_default();
    if names.is_empty() {
        return String::new();
    }
    let path = roko_fs::RokoLayout::for_project(&workdir)
        .learn_dir()
        .join("skills.json");
    let library: Vec<serde_json::Value> = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let field = |skill: &serde_json::Value, key: &str| {
        skill[key].as_str().unwrap_or_default().trim().to_string()
    };
    let mut section = String::from("\n## Skills\n");
    for name in names {
        let skill = library.iter().find(|skill| skill["name"] == name.as_str());
        match skill {
            Some(skill) => section.push_str(&format!(
                "### {name}\n{}\n\n{}\n",
                field(skill, "summary"),
                field(skill, "prompt_template")
            )),
            None => section.push_str(&format!("- {name}\n")),
        }
    }
    section
}

// ─── Workspace context (ported from legacy orchestrator) ───────────────

const WORKSPACE_CONTEXT_LIMIT: usize = 2_000;
const GIT_STATUS_LINE_LIMIT: usize = 40;

/// Build a bounded workspace context string with git state and crate descriptions.
///
/// Combines:
/// - Current git branch (`git branch --show-current`)
/// - Modified files (`git status --short`), capped at [`GIT_STATUS_LINE_LIMIT`] lines
/// - Crate names and descriptions from `crates/*/Cargo.toml`
///
/// All git calls are best-effort to avoid hanging on non-git workdirs or slow
/// NFS mounts.
fn generate_workspace_context(workdir: &Path) -> String {
    workspace_context_with(workdir, &crate_context(workdir))
}

/// The `# Workspace context` block: `workdir`'s own branch and modified
/// files, then `crates`, the crate descriptions ([`crate_context`]). A run
/// caches the crate descriptions, which every checkout of it shares; the
/// branch and changes are each attempt checkout's own (backlog 3110).
fn workspace_context_with(workdir: &Path, crates: &str) -> String {
    let mut out = String::from("# Workspace context\n");

    // ── Git branch ──────────────────────────────────────────────────────
    if let Some(branch) = git_command(workdir, &["branch", "--show-current"]) {
        let branch = branch.trim();
        if !branch.is_empty() {
            out.push_str(&format!("Branch: `{branch}`\n"));
        }
    }

    // ── Git modified files ──────────────────────────────────────────────
    if let Some(status) = git_command(workdir, &["status", "--short"]) {
        let lines: Vec<&str> = status.lines().filter(|l| !l.trim().is_empty()).collect();
        if !lines.is_empty() {
            out.push_str(&format!("Modified files ({}):\n", lines.len()));
            for line in lines.iter().take(GIT_STATUS_LINE_LIMIT) {
                out.push_str(&format!("  {line}\n"));
            }
            if lines.len() > GIT_STATUS_LINE_LIMIT {
                out.push_str(&format!(
                    "  ... and {} more\n",
                    lines.len() - GIT_STATUS_LINE_LIMIT
                ));
            }
        }
    }

    out.push_str(crates);

    // If we only have the header and nothing else, return empty.
    if out.trim() == "# Workspace context" {
        return String::new();
    }

    if out.len() > WORKSPACE_CONTEXT_LIMIT && !out.ends_with("[truncated]") {
        out.truncate(WORKSPACE_CONTEXT_LIMIT);
        out.push_str("\n[truncated]");
    }
    out
}

/// The `## Workspace crates` part of the workspace context: the names and
/// descriptions under `workdir/crates`, bounded by
/// [`WORKSPACE_CONTEXT_LIMIT`]; empty without any.
fn crate_context(workdir: &Path) -> String {
    let crate_descriptions = scan_crate_descriptions(workdir);
    if crate_descriptions.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n## Workspace crates\n");
    for (name, desc) in &crate_descriptions {
        if desc.is_empty() {
            out.push_str(&format!("- {name}\n"));
        } else {
            out.push_str(&format!("- {name}: {desc}\n"));
        }
        if out.len() >= WORKSPACE_CONTEXT_LIMIT {
            out.truncate(WORKSPACE_CONTEXT_LIMIT);
            out.push_str("\n[truncated]");
            break;
        }
    }
    out
}

/// Run a git command with a bounded timeout. Returns `None` on any failure.
fn git_command(workdir: &Path, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(["-C", &workdir.to_string_lossy()])
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;

    // Use wait_with_output with a background thread to enforce a timeout.
    let handle = std::thread::spawn(move || output.wait_with_output());
    match handle.join() {
        Ok(Ok(output)) if output.status.success() => String::from_utf8(output.stdout).ok(),
        _ => None,
    }
}

/// Scan `crates/*/Cargo.toml` for package names and descriptions.
///
/// Ported from the legacy `workspace_context()` helper.
fn scan_crate_descriptions(workdir: &Path) -> Vec<(String, String)> {
    let crates_dir = workdir.join("crates");
    let entries = match std::fs::read_dir(&crates_dir) {
        Ok(e) => e,
        Err(_) => return Vec::new(),
    };

    let mut crates: Vec<(String, String)> = Vec::new();
    for entry in entries.flatten() {
        let cargo_path = entry.path().join("Cargo.toml");
        let Ok(content) = std::fs::read_to_string(&cargo_path) else {
            continue;
        };
        let Ok(parsed) = content.parse::<toml::Value>() else {
            continue;
        };
        let name = parsed
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or_default()
            .to_string();
        let desc = parsed
            .get("package")
            .and_then(|p| p.get("description"))
            .and_then(|d| d.as_str())
            .unwrap_or("")
            .to_string();
        if !name.is_empty() {
            crates.push((name, desc));
        }
    }
    crates.sort_by(|a, b| a.0.cmp(&b.0));
    crates
}

// ─── Public adapters for run-scoped caching ───────────────────────────────
//
// `GraphTaskDispatcher` computes these once per plan run (via `OnceLock`) and
// stores them on `DispatchContext` so `PromptContext::from_task` never has to
// call the underlying sync I/O helpers on the Tokio reactor thread.

/// Public adapter — see [`generate_workspace_map`].
pub fn generate_workspace_map_pub(workdir: &Path) -> String {
    generate_workspace_map(workdir)
}

/// Public adapter for the run-scoped cache: the crate descriptions
/// ([`crate_context`]), the part of [`generate_workspace_context`] every
/// checkout of a run shares. [`PromptContext::from_task`] adds the attempt
/// checkout's own branch and modified files to it (backlog 3110).
pub fn generate_workspace_context_pub(workdir: &Path) -> String {
    crate_context(workdir)
}

/// Structured gate feedback injected into retry prompts.
///
/// Replaces the legacy "raw stdout dump" prepend with a typed payload
/// the prompt builder can render selectively.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateFeedback {
    /// Compile errors lifted from cargo check output.
    #[serde(default)]
    pub compile_errors: Vec<String>,
    /// Failing test names + their summaries.
    #[serde(default)]
    pub test_failures: Vec<String>,
    /// Clippy warnings that surfaced.
    #[serde(default)]
    pub clippy_warnings: Vec<String>,
    /// The original gate output (truncated to ≤ 4 KB upstream).
    pub raw_output: String,
    /// A cheap model's short diagnosis of the failure, rendered ahead of the
    /// errors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnosis: Option<String>,
    /// What roko kept of the task's tries (gap-fefdf5): its best try, whose
    /// files the attempt starts from, and what the failed try changed from
    /// them. Rendered as its own section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<String>,
}

impl GateFeedback {
    /// Attach a diagnosis of the failure; an empty one is ignored.
    #[must_use]
    pub fn with_diagnosis(mut self, diagnosis: &str) -> Self {
        let diagnosis = diagnosis.trim();
        if !diagnosis.is_empty() {
            self.diagnosis = Some(diagnosis.chars().take(MAX_DIAGNOSIS_CHARS).collect());
        }
        self
    }

    /// Attach what roko kept of the task's tries ([`Self::kept`]).
    #[must_use]
    pub fn with_kept(mut self, kept: Option<String>) -> Self {
        self.kept = kept.filter(|kept| !kept.trim().is_empty());
        self
    }

    /// Parse raw gate output into structured retry context.
    #[must_use]
    pub fn from_raw(raw_output: &str) -> Option<Self> {
        let raw = raw_output.trim();
        if raw.is_empty() {
            return None;
        }

        let mut compile_errors = Vec::new();
        let mut test_failures = Vec::new();
        let mut clippy_warnings = Vec::new();
        let lines: Vec<&str> = raw
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        for (index, line) in lines.iter().enumerate() {
            let lower = line.to_ascii_lowercase();
            let truncated = line.chars().take(240).collect::<String>();
            if lower.contains("error[") || lower.starts_with("error:") || line.contains("-->") {
                compile_errors.push(truncated);
            } else if is_failing_test_line(line) {
                // A failed check with what it saw (gap-0cfa36); a runner
                // prints one failed assertion many times.
                let failure = match observed_values(&lines[index + 1..]) {
                    Some(values) => format!("{line} ({values})")
                        .chars()
                        .take(400)
                        .collect::<String>(),
                    None => truncated,
                };
                if !test_failures.contains(&failure) {
                    test_failures.push(failure);
                }
            } else if lower.contains("warning") || lower.contains("clippy") {
                clippy_warnings.push(truncated);
            }
            if compile_errors.len() + test_failures.len() + clippy_warnings.len() >= 24 {
                break;
            }
        }

        Some(Self {
            compile_errors,
            test_failures,
            clippy_warnings,
            raw_output: raw
                .chars()
                .take(roko_core::defaults::DEFAULT_TOOL_OUTPUT_TRUNCATE_AT)
                .collect(),
            diagnosis: None,
            kept: None,
        })
    }
}

/// Whether `line` of a check's output names a failing test or one of its
/// failed assertions: a line with "test" that says it failed or panicked,
/// a doctest `TEST CASE:` (doctest prints only the cases that fail), a C++
/// runner's failed assertion (doctest's `ERROR:`, Catch2's `FAILED:`,
/// GoogleTest's `Failure`) or GoogleTest's `[  FAILED  ] Suite.Test`; never
/// a runner's summary of counts, which named no test in Undertow's phase 4.2
/// retry (bug-3e3d08).
fn is_failing_test_line(line: &str) -> bool {
    if roko_learn::failure_text::is_summary_line(line) {
        return false;
    }
    let lower = line.to_ascii_lowercase();
    line.starts_with("TEST CASE:")
        || line.starts_with("[  FAILED  ]")
        || [": ERROR: ", ": FATAL ERROR: ", ": FAILED:", ": Failure"]
            .iter()
            .any(|marker| line.contains(marker))
        || (lower.contains("test") && (lower.contains("failed") || lower.contains("panicked")))
}

/// What a C++ runner says a failed check saw, from the lines after it,
/// `after` (gap-0cfa36): doctest's `values: CHECK( 0.975951 >= 0.98 )`, or
/// Catch2's check and its expansion, `REQUIRE( a == b ), with expansion: 1
/// == 2`. `None` when they say neither.
fn observed_values(after: &[&str]) -> Option<String> {
    match after {
        [values, ..] if values.starts_with("values:") => Some((*values).to_string()),
        [check, with, expanded, ..] if *with == "with expansion:" => {
            Some(format!("{check}, with expansion: {expanded}"))
        }
        _ => None,
    }
}

/// Longest diagnosis a retry prompt carries.
const MAX_DIAGNOSIS_CHARS: usize = 1_200;

/// Most characters of a check's raw output a retry prompt shows. A failed
/// step's entry is cut failure first to 2,400 characters (bug-3e3d08), so
/// one step's entry shows whole.
const RAW_EXCERPT_CHARS: usize = 4_096;

// ─── Outputs ───────────────────────────────────────────────────────────

/// Assembled prompt, allowlist, and diagnostics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssembledPrompt {
    /// Rendered system prompt.
    pub system_prompt: String,
    /// Rendered user prompt.
    pub user_prompt: String,
    /// Optional tool allowlist (intersected with safety contract).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_allowlist: Option<Vec<String>>,
    /// Per-assembly diagnostics for experiments + projection.
    pub diagnostics: PromptDiagnostics,
}

/// Auditable info about the assembly run.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PromptDiagnostics {
    /// Sections that made it into the rendered prompt.
    pub included_sections: Vec<String>,
    /// Sections dropped to fit the token budget.
    pub dropped_sections: Vec<String>,
    /// Coarse estimate of the assembled prompt token count.
    pub estimated_tokens: u32,
    /// Playbook ids consulted (if any).
    pub playbook_ids: Vec<String>,
    /// Neuro knowledge ids surfaced (if any).
    pub knowledge_ids: Vec<String>,
    /// Prior-episode ids the episode section cited (if any). Feedback treats
    /// `knowledge_ids` as knowledge entry ids, so these stay apart.
    #[serde(default)]
    pub episode_ids: Vec<String>,
    /// Canonical source refs and score results produced by prompt composition.
    #[serde(default)]
    pub scored_signals: Vec<ScoredSignalDiagnostic>,
    /// Raw-content-free canonical allocation receipt: which sections the
    /// composer kept and which it cut, which the exposure log and the
    /// section items read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition_manifest: Option<CompositionManifest>,
    /// Raw-content-free durable experiment assignments applied before
    /// canonical scoring and composition.
    #[serde(default)]
    pub experiment_assignments: Vec<PromptExperimentAssignmentDiagnostic>,
    /// Every item the prompt's sources retrieved (knowledge entries, cited
    /// episodes, playbooks), its error-pattern block and every candidate
    /// section, each with whether it reached the prompt (S01 P0-9). The id
    /// lists above name what was retrieved; these say what was included.
    #[serde(default)]
    pub items: Vec<PromptItemDiagnostic>,
    /// The section bandit's draw for each droppable section (S02 L9): its
    /// p_ex, and whether the prompt left it out. Empty when the bandit drew
    /// nothing: outside Graph dispatch, in maximize mode, or when the chain's
    /// `sections` arm runs the default policy.
    #[serde(default)]
    pub section_decisions: Vec<SectionDecision>,
    /// The section bandit's draws on a chain whose `sections` arm runs the
    /// default policy (the default or all-off arm), outside maximize mode:
    /// what it would have left out, which the prompt does not apply. The
    /// sections decision row logs them as L-sec's learned proposal (S03
    /// §4.4; gap-6f31c3). Empty wherever `section_decisions` is not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub section_proposals: Vec<SectionDecision>,
    /// What each content reader loaded for the prompt, when it had an
    /// opportunity (gap-a13544): the decision records mark a reader that
    /// loaded none of its state as cut and one that loaded an older part of
    /// it as stale.
    #[serde(default)]
    pub reads: Vec<ReaderRead>,
    /// The θ the attempt runs had the knowledge section off (M1's B4,
    /// gap-6bb6d8): the knowledge entries it retrieved reached neither the
    /// prompt nor what learners credit, and its knowledge decision is the
    /// controller's, not L-know's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub knowledge_section_off: bool,
}

/// What a content reader loaded for one prompt (S03 §4.4's ε_read;
/// gap-a13544).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaderRead {
    /// The decision point the reader serves: knowledge or playbooks.
    pub point: ContentDecisionPoint,
    /// The items of the snapshot it was given.
    pub available: usize,
    /// The items it loaded: all of them, none when its read was cut, or an
    /// older part when it was pinned to an old state version.
    pub loaded: usize,
    /// Whether an item of the snapshot clears the reader's floor for the
    /// task: the loop's opportunity, whatever the reader then loaded.
    pub opportunity: bool,
}

/// One item a prompt retrieved, and whether it reached the prompt (S01
/// §4.5). It holds a digest and a token count, never the item's text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromptItemDiagnostic {
    /// What the item is.
    pub kind: ExposureItemKind,
    /// Its id: a knowledge entry, episode or playbook id, a section name, or
    /// the `b3:` digest of the error-pattern block, whose formatter passes
    /// no pattern ids.
    pub id: String,
    /// The prompt section that carries it: `domain_context` for knowledge,
    /// episodes and playbooks, `context_layer` for the error patterns, and
    /// its own name for a section.
    pub section: String,
    /// 1-based position in its source's ranking; `None` for a section.
    pub rank: Option<u32>,
    /// Its source's score, when the source scores: the task keywords a
    /// knowledge entry or episode matched, a playbook's relevance, or a
    /// section's composition score.
    pub score: Option<f64>,
    /// Estimated tokens of its rendered text (of a section, after its hard
    /// cap).
    pub tokens: u32,
    /// `sha256` of its rendered text (of a section, of its candidate
    /// content).
    pub rendered_sha256: String,
    /// Its section reached the prompt, and so did its rendered text.
    pub included: bool,
    /// Why it did not, when it did not: `token_budget` when its section was
    /// dropped or its hard cap cut the item off, `role_filter` when the
    /// role's budget gives its section no room, `withheld_arm` when the
    /// attempt's arm withholds its source, `bandit_excluded` when the
    /// section bandit left its section out, and `screened` for a dream's
    /// knowledge entry no run has confirmed (bug-7e0556).
    pub excluded_reason: Option<ExcludedReason>,
}

/// One content-addressed prompt source and its serialized score result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoredSignalDiagnostic {
    /// Full content-addressed Signal reference.
    pub signal_ref: String,
    /// JSON-encoded [`roko_compose::CandidateScoreResult`].
    pub score_result: String,
}

/// One durable prompt experiment assignment and whether its canonical section
/// survived the composition budget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptExperimentAssignmentDiagnostic {
    /// Stable durable assignment id used by dispatch and terminal feedback.
    pub assignment_id: String,
    /// Experiment that selected the variant.
    pub experiment_id: String,
    /// Selected variant id. Raw variant content is intentionally omitted.
    pub variant_id: String,
    /// Canonical prompt section replaced by the assigned content snapshot.
    pub section_name: String,
    /// Content hash retained by the experiment store.
    pub content_hash: String,
    /// Whether this assigned section survived canonical composition.
    pub included: bool,
}

/// Best-effort cleanup for a treatment bucket that was prepared successfully
/// but could not produce a dispatchable prompt. The runner has not crossed the
/// provider boundary yet, so abandoning here must not count a trial.
fn abandon_prompt_experiment_after_assembly_error(
    experiment: &PromptExperimentContext,
    assignments: &[roko_learn::prompt_experiment::PromptExperimentAssignment],
    stage: &'static str,
) {
    if assignments.is_empty() {
        return;
    }
    if let Err(error) = roko_learn::prompt_experiment::ExperimentStore::settle_attempt(
        &experiment.store_path,
        &experiment.attempt_key,
        roko_learn::prompt_experiment::AssignmentSettlement::Abandoned,
    ) {
        tracing::warn!(
            plan_id = %experiment.attempt_key.plan_id,
            task_id = %experiment.attempt_key.task_id,
            attempt = experiment.attempt_key.attempt,
            %stage,
            %error,
            "failed to abandon prompt-experiment treatment after prompt assembly error"
        );
    }
}

fn apply_prompt_experiment_assignments(
    sections: &mut [CanonicalPromptSection],
    assignments: &[roko_learn::prompt_experiment::PromptExperimentAssignment],
    expected_attempt: &roko_learn::prompt_experiment::PromptAttemptKey,
    expected_role: &str,
) -> Result<(), RunnerDispatchError> {
    let expected_role = expected_role.trim();
    let mut section_indices = HashMap::new();
    for (index, section) in sections.iter().enumerate() {
        if section_indices
            .insert(section.name.clone(), index)
            .is_some()
        {
            return Err(RunnerDispatchError::PromptAssembly(format!(
                "canonical prompt contains duplicate section name {:?}",
                section.name
            )));
        }
    }

    let mut replaced_sections = HashSet::new();
    for assignment in assignments {
        if assignment.attempt_key != *expected_attempt {
            return Err(RunnerDispatchError::PromptAssembly(format!(
                "prompt experiment assignment {} belongs to a different attempt",
                assignment.assignment_id
            )));
        }
        if assignment
            .role
            .as_deref()
            .is_some_and(|role| role != expected_role)
        {
            return Err(RunnerDispatchError::PromptAssembly(format!(
                "prompt experiment assignment {} targets role {:?}, not {:?}",
                assignment.assignment_id, assignment.role, expected_role
            )));
        }
        if !replaced_sections.insert(assignment.section_name.clone()) {
            return Err(RunnerDispatchError::PromptAssembly(format!(
                "multiple prompt experiment assignments target canonical section {:?}",
                assignment.section_name
            )));
        }
        let Some(index) = section_indices.get(&assignment.section_name).copied() else {
            return Err(RunnerDispatchError::PromptAssembly(format!(
                "prompt experiment assignment {} targets unknown canonical section {:?}",
                assignment.assignment_id, assignment.section_name
            )));
        };
        let content = assignment.content_snapshot.as_ref().ok_or_else(|| {
            RunnerDispatchError::PromptAssembly(format!(
                "prompt experiment assignment {} has no content snapshot",
                assignment.assignment_id
            ))
        })?;
        let actual_content_hash = roko_core::ContentHash::of(content.as_bytes()).to_hex();
        if actual_content_hash != assignment.content_hash {
            return Err(RunnerDispatchError::PromptAssembly(format!(
                "prompt experiment assignment {} content hash does not match its snapshot",
                assignment.assignment_id
            )));
        }

        // Deliberately mutate only content and attribution. Canonical policy
        // metadata (stable section id, priority, cache layer, placement, cap,
        // and bidder) must remain exactly as the role builder produced it.
        let section = &mut sections[index];
        section.content.clone_from(content);
        section.source_type = Some("prompt_experiment".into());
        section.source_id = Some(assignment.variant_id.clone());
        section.provenance = Some(format!(
            "prompt_experiment:{}:{}",
            assignment.experiment_id, assignment.assignment_id
        ));
        section.experiment_id = Some(assignment.experiment_id.clone());
    }
    Ok(())
}

// ─── Source Plugins ────────────────────────────────────────────────────

/// One optional section contributed by a prompt context source.
#[derive(Debug, Clone)]
struct PromptSection {
    name: String,
    body: String,
    // Reserved for future context-pressure token budgeting; not read yet.
    _drop_priority: u32,
    knowledge_ids: Vec<String>,
    playbook_ids: Vec<String>,
    /// Each entry the source rendered into `body`, in its ranking.
    items: Vec<PromptItem>,
    /// What the source's reader loaded, for a content reader.
    read: Option<ReaderRead>,
}

impl PromptSection {
    fn new(name: impl Into<String>, body: impl Into<String>, drop_priority: u32) -> Self {
        Self {
            name: name.into(),
            body: body.into(),
            _drop_priority: drop_priority,
            knowledge_ids: Vec::new(),
            playbook_ids: Vec::new(),
            items: Vec::new(),
            read: None,
        }
    }

    /// An empty section of reader `read`, which had an opportunity and
    /// loaded nothing to show: a cut or stale read the decision records
    /// keep (gap-a13544).
    fn unread(name: &str, read: ReaderRead) -> Option<Self> {
        read.opportunity
            .then(|| Self::new(name, String::new(), 7).with_read(read))
    }

    fn with_read(mut self, read: ReaderRead) -> Self {
        self.read = Some(read);
        self
    }

    fn with_knowledge_ids(mut self, ids: Vec<String>) -> Self {
        self.knowledge_ids = ids;
        self
    }

    fn with_playbook_ids(mut self, ids: Vec<String>) -> Self {
        self.playbook_ids = ids;
        self
    }

    fn with_items(mut self, items: Vec<PromptItem>) -> Self {
        self.items = items;
        self
    }
}

/// One entry a prompt source rendered into its section (S01 P0-9): a
/// knowledge entry, a cited episode or a playbook.
#[derive(Debug, Clone)]
struct PromptItem {
    kind: ExposureItemKind,
    id: String,
    /// 1-based position in the source's ranking.
    rank: u32,
    /// The source's score, when it scores.
    score: Option<f64>,
    /// The text the source rendered for the entry.
    rendered: String,
    /// Why the source kept the entry out of its section, for one it
    /// retrieved and did not render: `screened` for a dream's entry that no
    /// run has confirmed ([`awaits_confirmation`]). `None` for a rendered
    /// entry, which reaches the prompt when its section does.
    held: Option<ExcludedReason>,
}

impl PromptItem {
    /// The entry at 0-based `index` of its source's ranking. An entry with no
    /// id is not an item: no exposure could name it.
    fn ranked(
        kind: ExposureItemKind,
        id: &str,
        index: usize,
        score: Option<f64>,
        rendered: &str,
    ) -> Option<Self> {
        (!id.is_empty()).then(|| Self {
            kind,
            id: id.to_string(),
            rank: u32::try_from(index + 1).unwrap_or(u32::MAX),
            score,
            rendered: rendered.to_string(),
            held: None,
        })
    }

    /// The item, kept out of its section for `reason` whatever becomes of
    /// the section.
    fn held_for(mut self, reason: ExcludedReason) -> Self {
        self.held = Some(reason);
        self
    }
}

/// How many stored knowledge entries and playbooks an attempt's prompt
/// carries from its readers ([`PromptAssembler::carried_content`];
/// gap-dd89ff).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CarriedContent {
    /// The stored knowledge entries.
    pub(crate) knowledge: u32,
    /// The playbooks.
    pub(crate) playbooks: u32,
}

/// The canonical section the knowledge, episode, playbook and
/// section-effectiveness sources render into: their bodies are its domain
/// notes.
const SOURCE_SECTION: &str = "domain_context";

/// The canonical section the error-pattern block renders into: it ends the
/// runner context.
const RUNNER_CONTEXT_SECTION: &str = "context_layer";

/// The arm-set layer of the section bandit (L-sec).
const SECTIONS_LAYER: &str = "sections";

/// The arm-set layer of L-know, whose default arm withholds the knowledge
/// section (S02 L7).
pub(crate) const KNOWLEDGE_LAYER: &str = "knowledge";

/// The arm-set layer of L-play, whose default arm withholds the playbooks
/// section (S02 L7).
pub(crate) const PLAYBOOKS_LAYER: &str = "playbooks";

/// The `sections` assignment of the chain `arms` names, when its prompts run
/// the section bandit (S02 L9): on its learned arm, outside maximize mode.
/// `None` outside Graph dispatch, in maximize mode, and when the arm runs the
/// default policy, every section in, as on the all-off arm.
fn section_draw(arms: Option<&ArmSet>) -> Option<&Assignment> {
    let arms = arms.filter(|arms| arms.condition_id != MAXIMIZE_CONDITION)?;
    if arms.takes_default(SECTIONS_LAYER) {
        return None;
    }
    arms.get(SECTIONS_LAYER)
}

/// The `sections` assignment of the chain `arms` names when its arm runs the
/// default policy (the default or all-off arm), outside maximize mode. The
/// prompt keeps every section there, and the section bandit's draws are only
/// its proposal, which the sections decision row logs beside π⁰'s (S03 §4.4:
/// both proposals on both arms; gap-6f31c3). `None` outside Graph dispatch,
/// in maximize mode, and on the learned arm, whose draws the prompt applies
/// ([`section_draw`]).
fn section_proposal_draw(arms: Option<&ArmSet>) -> Option<&Assignment> {
    let arms = arms.filter(|arms| arms.condition_id != MAXIMIZE_CONDITION)?;
    if !arms.takes_default(SECTIONS_LAYER) {
        return None;
    }
    arms.get(SECTIONS_LAYER)
}

/// The section bandit's draw for each droppable section of `sections`, on
/// the chain whose `sections` assignment is `assignment` (S02 L9). The
/// built-in pinned sections and `pinned` (`[sections] pinned`) are never
/// offered to it.
fn draw_sections(
    bandit: &SectionBandit,
    assignment: &Assignment,
    sections: &[CanonicalPromptSection],
    pinned: &[String],
) -> Vec<SectionDecision> {
    sections
        .iter()
        .filter(|section| is_droppable_section(section, pinned))
        .map(|section| bandit.decide(&section.name, section_seed(assignment, &section.name)))
        .collect()
}

/// The seed of `section`'s draw on the chain whose `sections` assignment is
/// `assignment`: the assignment's seed ([`assignment_seed`]) keyed by the
/// section's name, so each section draws apart and each draw replays from
/// its decision row.
fn section_seed(assignment: &Assignment, section: &str) -> u64 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&assignment_seed(assignment).to_le_bytes());
    hasher.update(section.as_bytes());
    let mut head = [0_u8; 8];
    head.copy_from_slice(&hasher.finalize().as_bytes()[..8]);
    u64::from_le_bytes(head)
}

/// A composed prompt and its composition receipt, which together say
/// whether a retrieved item reached the prompt.
struct ComposedPrompt<'a> {
    manifest: Option<&'a CompositionManifest>,
    prompt: &'a str,
    /// The sections the section bandit left out before composition.
    bandit_excluded: &'a [CanonicalPromptSection],
}

impl ComposedPrompt<'_> {
    /// Why text rendered into the section `carrier` is not in the prompt, or
    /// `None` when it is: the section reached the prompt and its hard cap
    /// kept the text. A section the bandit left out never reached the
    /// composer. Without a composition receipt the text alone decides.
    fn excluded_reason(&self, carrier: &str, rendered: &str) -> Option<ExcludedReason> {
        if self
            .bandit_excluded
            .iter()
            .any(|section| section.name == carrier)
        {
            return Some(ExcludedReason::BanditExcluded);
        }
        let in_prompt = self.prompt.contains(rendered.trim_end());
        let Some(manifest) = self.manifest else {
            return (!in_prompt).then_some(ExcludedReason::TokenBudget);
        };
        if manifest
            .included
            .iter()
            .any(|section| section.name == carrier)
        {
            (!in_prompt).then_some(ExcludedReason::TokenBudget)
        } else if manifest
            .excluded
            .iter()
            .any(|section| section.name == carrier)
        {
            Some(ExcludedReason::TokenBudget)
        } else {
            // The role's budget profile gives the section no room, so it
            // was never a candidate.
            Some(ExcludedReason::RoleFilter)
        }
    }

    /// `item`, rendered into the section `carrier`, and whether it reached
    /// the prompt.
    fn item(&self, item: &PromptItem, carrier: &str) -> PromptItemDiagnostic {
        let excluded_reason = self.excluded_reason(carrier, &item.rendered);
        item_diagnostic(item, carrier, excluded_reason)
    }

    /// Every entry `sources` rendered, each of the `error_patterns`, and one
    /// item per candidate section, whose candidate content `section_digests`
    /// holds: the bandit's left-out sections, then the composer's.
    fn items(
        &self,
        sources: &[PromptSection],
        error_patterns: &ErrorPatternSelection,
        section_digests: &HashMap<String, String>,
    ) -> Vec<PromptItemDiagnostic> {
        let mut items: Vec<PromptItemDiagnostic> = sources
            .iter()
            .flat_map(|section| &section.items)
            .map(|item| self.item(item, SOURCE_SECTION))
            .collect();
        items.extend(
            error_pattern_items(error_patterns)
                .iter()
                .map(|item| self.item(item, RUNNER_CONTEXT_SECTION)),
        );
        for left_out in self.bandit_excluded {
            items.push(PromptItemDiagnostic {
                kind: ExposureItemKind::Section,
                id: left_out.name.clone(),
                section: left_out.name.clone(),
                rank: None,
                score: None,
                tokens: token_count(left_out.estimated_tokens()),
                rendered_sha256: section_digests
                    .get(&left_out.name)
                    .cloned()
                    .unwrap_or_default(),
                included: false,
                excluded_reason: Some(ExcludedReason::BanditExcluded),
            });
        }
        let Some(manifest) = self.manifest else {
            return items;
        };
        let section = |name: &str, tokens: usize, score: f32, kept: bool| PromptItemDiagnostic {
            kind: ExposureItemKind::Section,
            id: name.to_string(),
            section: name.to_string(),
            rank: None,
            score: Some(f64::from(score)),
            tokens: token_count(tokens),
            rendered_sha256: section_digests.get(name).cloned().unwrap_or_default(),
            included: kept,
            excluded_reason: (!kept).then_some(ExcludedReason::TokenBudget),
        };
        for kept in &manifest.included {
            items.push(section(
                kept.name.as_str(),
                kept.estimated_tokens,
                kept.score,
                true,
            ));
        }
        for cut in &manifest.excluded {
            items.push(section(
                cut.name.as_str(),
                cut.estimated_tokens,
                cut.score,
                false,
            ));
        }
        items
    }
}

/// The items of the error patterns a prompt carries: one per pattern, named
/// by its key and rendered as its entry in the block, so that the
/// error-pattern decision lists each pattern, and the block's cap can keep
/// one out while another gets in (gap-a40021). A block whose patterns are not
/// known is one item, named by its digest. No block, no item.
fn error_pattern_items(selection: &ErrorPatternSelection) -> Vec<PromptItem> {
    if selection.text.trim().is_empty() {
        return Vec::new();
    }
    let kind = ExposureItemKind::ErrorPattern;
    if selection.keys.is_empty() || selection.keys.len() != selection.entries.len() {
        let id = b3_digest(selection.text.as_bytes());
        return PromptItem::ranked(kind, &id, 0, None, &selection.text)
            .into_iter()
            .collect();
    }
    selection
        .keys
        .iter()
        .zip(&selection.entries)
        .enumerate()
        .filter_map(|(index, (key, entry))| PromptItem::ranked(kind, key, index, None, entry))
        .collect()
}

/// The diagnostic of `item`, rendered into the section `carrier`: kept out of
/// the prompt for `excluded_reason`, or in it when that is `None`. An item its
/// source held back keeps its own reason.
fn item_diagnostic(
    item: &PromptItem,
    carrier: &str,
    excluded_reason: Option<ExcludedReason>,
) -> PromptItemDiagnostic {
    let excluded_reason = item.held.or(excluded_reason);
    PromptItemDiagnostic {
        kind: item.kind,
        id: item.id.clone(),
        section: carrier.to_string(),
        rank: Some(item.rank),
        score: item.score,
        tokens: token_count(roko_compose::estimate_tokens(&item.rendered)),
        rendered_sha256: sha256_hex(&item.rendered),
        included: excluded_reason.is_none(),
        excluded_reason,
    }
}

/// `tokens` as a diagnostic count.
fn token_count(tokens: usize) -> u32 {
    u32::try_from(tokens).unwrap_or(u32::MAX)
}

/// Hex `sha256` of `text`.
fn sha256_hex(text: &str) -> String {
    format!("{:x}", sha2::Sha256::digest(text.as_bytes()))
}

/// Pluggable prompt context provider: a reader of learned content, which reads
/// the stores under the attempt's `workdir` when it has no cache.
trait PromptSectionSource: Send + Sync + std::fmt::Debug {
    fn collect(&self, task: &TaskDef, workdir: &Path) -> Vec<PromptSection>;
}

/// Reads durable `.roko` knowledge stores and prior episodes.
///
/// When `cache` is present, searches in-memory vectors instead of hitting
/// the filesystem. When absent, falls back to the original I/O path.
#[derive(Debug, Clone)]
struct WorkdirKnowledgeSource {
    cache: Option<Arc<PromptCache>>,
}

/// Reads learned playbooks from `.roko/learn/playbooks`.
///
/// When `cache` is present, searches the pre-loaded playbook vec.
#[derive(Debug, Clone)]
struct WorkdirPlaybookSource {
    cache: Option<Arc<PromptCache>>,
}

// ─── Assembler ─────────────────────────────────────────────────────────

/// Parse a role label string into [`AgentRole`].
///
/// Accepts kebab-case labels (e.g. `"implementer"`, `"quick-reviewer"`) as
/// well as debug-style variant names (e.g. `"Implementer"`). Falls back to
/// [`AgentRole::Implementer`] for unrecognised values so prompt assembly never
/// fails hard on a missing or malformed role.
fn parse_role_label(role: &str) -> AgentRole {
    let normalized = role.trim().to_ascii_lowercase().replace(['_', ' '], "-");
    // The `reviewer` plan role has no `AgentRole` of its own. Its contract
    // denies every write tool, so it gets the read-only quick-reviewer prompt
    // instead of falling through to the implementer's "write code" prompt.
    if normalized == "reviewer" {
        return AgentRole::QuickReviewer;
    }
    // Try kebab-case serde repr first (e.g. "implementer", "quick-reviewer").
    if let Ok(parsed) = serde_json::from_str::<AgentRole>(&format!("\"{normalized}\"")) {
        return parsed;
    }
    // Try iterating all known variants (covers debug-name variants like "Implementer").
    for candidate in [
        AgentRole::Conductor,
        AgentRole::Strategist,
        AgentRole::Implementer,
        AgentRole::Architect,
        AgentRole::Researcher,
        AgentRole::Auditor,
        AgentRole::QuickReviewer,
        AgentRole::AutoFixer,
        AgentRole::Refactorer,
        AgentRole::Scribe,
    ] {
        if normalized == candidate.label() {
            return candidate;
        }
    }
    tracing::debug!(role = %role, "unrecognised role label — defaulting to Implementer");
    AgentRole::Implementer
}

/// Build the rich runner context string for the canonical `context_layer`.
///
/// Assembles files-in-scope, acceptance criteria, verify commands, gate retry
/// feedback, dependency outputs, workspace map, tasks toml, workspace
/// context, and C-factor context into a single markdown block. This
/// block is passed to [`TaskContext::with_context`] so the canonical 9-layer
/// builder includes it in the "Relevant Context" section. The declared
/// files' contents are not in it: they have a section of their own
/// ([`declared_files`], bug-a8a787), so a long read never cuts these parts.
fn build_runner_context(task: &TaskDef, ctx: &PromptContext) -> String {
    let mut parts: Vec<String> = Vec::new();

    if !ctx.files_in_scope.is_empty() {
        let list = ctx
            .files_in_scope
            .iter()
            .map(|f| format!("- `{f}`"))
            .collect::<Vec<_>>()
            .join("\n");
        parts.push(format!("# Files in scope\n{list}"));
    }

    if !ctx.acceptance_criteria.is_empty() {
        let list = ctx
            .acceptance_criteria
            .iter()
            .map(|c| format!("- {c}"))
            .collect::<Vec<_>>()
            .join("\n");
        parts.push(format!("# Acceptance criteria\n{list}"));
    }

    if let Some(verify) = render_verify_commands(ctx) {
        parts.push(verify);
    }

    if let Some(trees) = render_build_trees(ctx) {
        parts.push(trees);
    }

    if !ctx.impact_context.is_empty() {
        parts.push(format!("# Change impact\n{}", ctx.impact_context));
    }

    if let Some(allowlist) = task.allowed_tools.as_ref().filter(|l| !l.is_empty()) {
        let joined = allowlist
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join(", ");
        parts.push(format!("# Allowed tools\nYou may only invoke: {joined}"));
    }

    if ctx.attempt > 0 {
        if let Some(feedback) = &ctx.gate_feedback {
            parts.push(render_gate_feedback(feedback));
        }
    }

    if !ctx.dependency_outputs.is_empty() {
        let mut dep = String::from(
            "# Prior Task Outputs\n\nThese tasks have already completed. \
             Use their output files instead of reimplementing.\n",
        );
        for (task_id, files) in &ctx.dependency_outputs {
            dep.push_str(&format!(
                "\n## Completed by task {task_id}:\nFiles created/modified:\n"
            ));
            for f in files {
                dep.push_str(&format!("- `{f}`\n"));
            }
        }
        parts.push(dep);
    }

    // gap-c09fc7: other plans editing this tree make a wide build fail for
    // reasons that are not the agent's.
    if !ctx.concurrent_plans.is_empty() {
        let mut plans = String::from(
            "# Plans Running Beside This One\n\nOther plans edit this working tree while you \
             work. A build or test of more than your own crates may compile their half-finished \
             edits and fail for reasons that are not yours. Build and test only the crates your \
             task changes, and leave these areas alone:\n",
        );
        for (plan_id, areas) in &ctx.concurrent_plans {
            let areas = if areas.is_empty() {
                "its own files".to_string()
            } else {
                areas.join(", ")
            };
            plans.push_str(&format!("- `{plan_id}`: {areas}\n"));
        }
        parts.push(plans);
    }

    if !ctx.workspace_map.is_empty() {
        parts.push(ctx.workspace_map.clone());
    }

    if !ctx.plan_brief.is_empty() {
        parts.push(format!("# Plan Brief\n{}", ctx.plan_brief));
    }

    if !ctx.tasks_toml.is_empty() {
        parts.push(format!("# Sibling Tasks\n```toml\n{}\n```", ctx.tasks_toml));
    }

    if !ctx.workspace_context.is_empty() {
        parts.push(ctx.workspace_context.clone());
    }

    if !ctx.error_patterns.text.is_empty() {
        parts.push(ctx.error_patterns.text.clone());
    }

    parts.join("\n\n")
}

/// The bytes the declared files' section keeps back for its heading and the
/// prompt's normalization (bug-a8a787).
const DECLARED_FILES_SLACK: usize = 64;

/// The contents of the files `task` declares, for the prompt (bug-a8a787):
/// checked as the plan policy checks them, and fitted into `budget` bytes,
/// the plan's sources first and cut last, each cut named
/// ([`crate::plan_policy::render_declared_files`]). A declared file that
/// fails the policy fails the dispatch.
fn declared_files(
    task: &TaskDef,
    ctx: &PromptContext,
    budget: usize,
) -> Result<String, RunnerDispatchError> {
    crate::plan_policy::render_declared_files(
        task,
        &ctx.workdir,
        crate::plan_policy::PlanExecutionPolicy::for_environment(),
        budget.saturating_sub(DECLARED_FILES_SLACK),
        &ctx.source_documents,
    )
    .map_err(|reason| RunnerDispatchError::PreValidationFailed { reason })
}

/// The `# Verify` block: the task's verify commands, and the pinned-step note
/// when one of them runs a pinned test. `None` without verify commands.
fn render_verify_commands(ctx: &PromptContext) -> Option<String> {
    if ctx.verify_commands.is_empty() {
        return None;
    }
    let list = ctx
        .verify_commands
        .iter()
        .map(|v| format!("- `{v}`"))
        .collect::<Vec<_>>()
        .join("\n");
    let pinned = ctx
        .verify_commands
        .iter()
        .map(String::as_str)
        .any(task_accept::is_pinned_command);
    let note = if pinned {
        format!("\n{PINNED_STEP_NOTE}")
    } else {
        String::new()
    };
    Some(format!("# Verify\nAfter editing, run:\n{list}{note}"))
}

/// The `# Prebuilt build trees` line: the checkout's warm build trees
/// ([`PromptContext::warm_build_trees`]) are to be built in, not deleted or
/// configured afresh, which rebuilds the whole project (gap-9d7381). `None`
/// when the checkout holds none.
fn render_build_trees(ctx: &PromptContext) -> Option<String> {
    let quoted: Vec<String> = ctx
        .warm_build_trees
        .iter()
        .map(|tree| format!("`{tree}`"))
        .collect();
    let (names, is, them) = match quoted.split_last()? {
        (last, []) => (last.clone(), "is", "it"),
        (last, rest) => (format!("{} and {last}", rest.join(", ")), "are", "them"),
    };
    Some(format!(
        "# Prebuilt build trees\n{names} {is} already built in this checkout: build in {them} \
         incrementally, and don't delete {them} or reconfigure {them} from scratch (`rm -rf`, \
         `cmake --fresh`), which rebuilds everything."
    ))
}

/// The runner context of a role with no cross-plan context (`context: 0` in
/// [`roko_compose::budget_for`]: QuickReviewer and AutoFixer). It holds only
/// what checking the task turns on: its verify commands, the checkout's
/// prebuilt build trees and, on a retry, the failing gate's feedback
/// (gap-c8bfc8).
fn minimal_runner_context(ctx: &PromptContext) -> String {
    let mut parts: Vec<String> = render_verify_commands(ctx).into_iter().collect();
    parts.extend(render_build_trees(ctx));
    if ctx.attempt > 0 {
        if let Some(feedback) = &ctx.gate_feedback {
            parts.push(render_gate_feedback(feedback));
        }
    }
    parts.join("\n\n")
}

#[derive(Debug, Clone)]
pub struct PromptAssembler {
    /// Token budget cap.
    token_budget: u32,
    /// Optional prompt context sources. `minimal()` leaves this empty.
    sources: Vec<Arc<dyn PromptSectionSource>>,
    /// Requested allocation strategy from `[prompt]` configuration.
    composition_strategy: CompositionStrategy,
    /// The section bandit (S02 L9) the run's prompts draw from: the prompt
    /// cache's snapshot, so every draw of a run reads the state it started
    /// with. `None` reads it per prompt ([`Self::resolve_section_bandit`]).
    section_bandit: Option<Arc<SectionBandit>>,
    /// `[sections] pinned`: sections the bandit never leaves out, on top of
    /// the built-in pinned ones.
    pinned_sections: Vec<String>,
}

impl PromptAssembler {
    /// Construct a production assembler (no cache -- I/O per task).
    #[must_use]
    pub fn new() -> Self {
        Self {
            token_budget: DEFAULT_TOKEN_BUDGET,
            sources: vec![
                Arc::new(WorkdirKnowledgeSource { cache: None }),
                Arc::new(WorkdirPlaybookSource { cache: None }),
            ],
            composition_strategy: CompositionStrategy::Auto,
            section_bandit: None,
            pinned_sections: Vec::new(),
        }
    }

    /// Construct a production assembler backed by a pre-loaded cache.
    ///
    /// Sources will search in-memory vectors from the cache instead of
    /// reading from the filesystem, eliminating per-task I/O.
    #[must_use]
    pub fn with_cache(cache: Arc<PromptCache>) -> Self {
        let section_bandit = Arc::new(cache.section_bandit.clone());
        Self {
            token_budget: DEFAULT_TOKEN_BUDGET,
            sources: vec![
                Arc::new(WorkdirKnowledgeSource {
                    cache: Some(Arc::clone(&cache)),
                }),
                Arc::new(WorkdirPlaybookSource { cache: Some(cache) }),
            ],
            composition_strategy: CompositionStrategy::Auto,
            section_bandit: Some(section_bandit),
            pinned_sections: Vec::new(),
        }
    }

    /// Test / smoke assembler -- no knowledge stores, tiny budget.
    #[must_use]
    pub fn minimal() -> Self {
        Self {
            token_budget: 8_000,
            sources: Vec::new(),
            composition_strategy: CompositionStrategy::Auto,
            section_bandit: None,
            pinned_sections: Vec::new(),
        }
    }

    /// Override the token budget.
    pub fn with_token_budget(mut self, budget: u32) -> Self {
        self.token_budget = budget;
        self
    }

    /// Set the requested composition strategy, which the canonical
    /// [`PromptComposer`] used by [`Self::assemble`] records; every strategy
    /// allocates density-greedy (4218).
    #[must_use]
    pub fn with_composition_strategy(mut self, strategy: ConfigCompositionStrategy) -> Self {
        self.composition_strategy = match strategy {
            ConfigCompositionStrategy::Auto => CompositionStrategy::Auto,
            ConfigCompositionStrategy::DensityGreedy => CompositionStrategy::DensityGreedy,
            ConfigCompositionStrategy::WeightedSum => CompositionStrategy::WeightedSum,
            ConfigCompositionStrategy::Vcg => CompositionStrategy::Vcg,
        };
        self
    }

    /// Pin `sections` on top of the built-in pinned ones (`[sections]
    /// pinned`): the section bandit never leaves them out.
    #[must_use]
    pub fn with_pinned_sections(mut self, sections: Vec<String>) -> Self {
        self.pinned_sections = sections;
        self
    }

    /// What the prompt [`Self::assemble`] builds for `task` under `ctx`
    /// carries from the knowledge and playbook readers (gap-dd89ff): the
    /// stored entries and playbooks each reader picks for it, at most three
    /// that clear the task's topic floor, whose exposure rows the prompt
    /// writes, less a section the chain's arm set or the attempt's θ withholds.
    /// The token budget and the section bandit act on the composed prompt and
    /// can still leave the section out. The self-model reads this before
    /// routing, when the prompt is not built yet; its reads of the loops'
    /// fault flags are the attempt's decision, as planning's are.
    pub(crate) fn carried_content(&self, task: &TaskDef, ctx: &DispatchContext) -> CarriedContent {
        super::attempt_decision(ctx, || {
            let mut carried = CarriedContent::default();
            let sections = self
                .sources
                .iter()
                .flat_map(|source| source.collect(task, &ctx.workdir));
            for section in sections {
                if arm_withholds(ctx.arm_set.as_deref(), &section.name)
                    || theta_withholds(ctx.knowledge_section, &section.name)
                {
                    continue;
                }
                for item in section.items.iter().filter(|item| item.held.is_none()) {
                    match item.kind {
                        ExposureItemKind::Knowledge => carried.knowledge += 1,
                        ExposureItemKind::Playbook => carried.playbooks += 1,
                        _ => {}
                    }
                }
            }
            carried
        })
    }

    /// The section bandit a prompt draws from: the cache's snapshot, else the
    /// bandit saved under `workdir`. A minimal assembler (no sources) reads no
    /// file and starts from the uniform prior, as does an unreadable file,
    /// which is logged.
    fn resolve_section_bandit(&self, workdir: &Path) -> Arc<SectionBandit> {
        if let Some(bandit) = &self.section_bandit {
            return Arc::clone(bandit);
        }
        if self.sources.is_empty() {
            return Arc::default();
        }
        let path = workdir.join(roko_learn::section_effect::SECTION_BANDIT_PATH);
        let bandit = SectionBandit::load(&path).unwrap_or_else(|error| {
            tracing::warn!(
                path = %path.display(),
                %error,
                "section bandit unreadable; prompts draw from the uniform prior"
            );
            SectionBandit::default()
        });
        Arc::new(bandit)
    }

    /// Assemble the prompt for `task` in the given context.
    ///
    /// Delegates system-prompt construction to roko-compose's
    /// [`RoleSystemPromptSpec`] (the 9-layer
    /// [`roko_compose::SystemPromptBuilder`]). Runner-specific context (files
    /// in scope, acceptance criteria, verify commands, gate feedback,
    /// dependency outputs, workspace map, etc.) is mapped into
    /// [`TaskContext::with_context`]. The knowledge, episode and playbook
    /// sections the registered sources collect go in as the task context's
    /// domain notes, one section that the token budget and the section bandit
    /// may leave out.
    pub fn assemble(
        &self,
        task: &TaskDef,
        ctx: &PromptContext,
    ) -> Result<AssembledPrompt, RunnerDispatchError> {
        // ── Collect source sections (knowledge, playbooks, effectiveness) ──
        // Run all registered sources so playbook / knowledge ids are available
        // for diagnostics.
        let mut source_sections: Vec<PromptSection> = Vec::new();
        for source in &self.sources {
            source_sections.extend(source.collect(task, &ctx.workdir));
        }
        // What each content reader loaded, whether or not its section stays
        // in (gap-a13544).
        let reads: Vec<ReaderRead> = source_sections
            .iter()
            .filter_map(|section| section.read)
            .collect();
        // S02 L7: a loop the attempt's arm set withholds still retrieves, so
        // its items are known, but its section stays out of the prompt and
        // its ids out of what learners credit. M1's B4 leaves the knowledge
        // section out the same way while the θ the attempt runs turns it off
        // (gap-6bb6d8); its items are θ's exclusion, not the arm's.
        let (harness_withheld, source_sections): (Vec<PromptSection>, Vec<PromptSection>) =
            source_sections
                .into_iter()
                .partition(|section| ctx.harness_withholds(&section.name));
        let (withheld_sections, source_sections): (Vec<PromptSection>, Vec<PromptSection>) =
            source_sections
                .into_iter()
                .partition(|section| ctx.withholds(&section.name));

        // Gather playbook / knowledge ids and text for the canonical path.
        let mut playbook_ids: Vec<String> = Vec::new();
        let mut knowledge_ids: Vec<String> = Vec::new();
        let mut episode_ids: Vec<String> = Vec::new();
        let mut code_context: Vec<String> = Vec::new();
        for sec in &source_sections {
            playbook_ids.extend(sec.playbook_ids.clone());
            // The episode section cites prior episodes, not knowledge entries.
            if sec.name == "episode_knowledge" {
                episode_ids.extend(sec.knowledge_ids.clone());
            } else {
                knowledge_ids.extend(sec.knowledge_ids.clone());
            }
            if !sec.body.is_empty()
                && matches!(
                    sec.name.as_str(),
                    "knowledge" | "episode_knowledge" | "playbooks"
                )
            {
                code_context.push(sec.body.clone());
            }
        }

        // ── Build canonical RoleSystemPromptSpec ───────────────────────────
        let role = parse_role_label(&ctx.role);

        // Task text for the canonical TaskContext task layer.
        let task_text = format!(
            "{}: {}",
            task.id,
            task.description
                .clone()
                .unwrap_or_else(|| task.title.clone())
        );

        // Rich runner context (files, acceptance, verify, allowed tools,
        // gate feedback, dep outputs, workspace map, etc.) injected
        // into the canonical "Relevant Context" section. A role with no
        // cross-plan context gets only its verify commands and gate feedback.
        let budget = roko_compose::budget_for(role);
        let mut runner_context = if budget.context == 0 {
            minimal_runner_context(ctx)
        } else {
            build_runner_context(task, ctx)
        };
        // bug-a8a787: the declared files' contents get the role's budget for
        // files, in a section after the relevant context, so a long read (a
        // whole spec) never cuts the parts above; a role without that budget
        // keeps them at the end of its relevant context, in the room left.
        // Every role's declared files are checked, whether shown or not.
        let file_room = if budget.file_context > 0 {
            budget.file_context.saturating_mul(4)
        } else {
            budget
                .runner_context
                .saturating_mul(4)
                .saturating_sub(runner_context.len())
        };
        let declared = declared_files(task, ctx, file_room)?;
        let mut file_context = String::new();
        if budget.context > 0 && !declared.is_empty() {
            if budget.file_context > 0 {
                file_context = declared;
            } else {
                runner_context = format!("{runner_context}\n\n{declared}");
            }
        }

        // Build TaskContext with runner-specific context block.
        let task_context = {
            let mut tc = TaskContext::new(task_text)
                .with_plan_id(ctx.plan_id.clone())
                .with_workspace(ctx.workdir.to_string_lossy().into_owned());
            if !runner_context.is_empty() {
                tc = tc.with_context(runner_context.clone());
            }
            if !file_context.is_empty() {
                tc = tc.with_file_context(file_context);
            }
            if !code_context.is_empty() {
                tc = tc.with_domain_notes(code_context.join("\n\n"));
            }
            tc
        };

        // Tools CSV (allowlist from task).
        let allowlist = task.allowed_tools.clone();
        let tools_csv = allowlist
            .as_ref()
            .filter(|l| !l.is_empty())
            .map(|l| {
                l.iter()
                    .cloned()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();

        // Compose the canonical section Signals under the runner's actual
        // token budget. The manifest is the authoritative scoring receipt:
        // every entry carries the source Signal's content hash and the exact
        // score result used by selection.
        let group_context = load_group_context(&ctx.workdir, &ctx.role, task);
        let has_mcp = task.mcp_servers.as_ref().is_some_and(|s| !s.is_empty());
        let mut spec = RoleSystemPromptSpec::new(role, task_context, tools_csv)
            .with_cache_markers()
            .with_pheromones(&group_context);
        if has_mcp {
            spec = spec.with_mcp_tools();
        }
        let composer = PromptComposer::new()
            .with_strategy(self.composition_strategy)
            .with_foraging(default_forager());
        let mut canonical_sections = spec.build_sections();
        // P1-20: Apply model-aware attention-curve-driven dynamic placement.
        // Non-critical sections are reassigned to higher-attention prompt
        // edges (start/end) based on information density relative to the
        // task description, mitigating the "lost in the middle" effect.
        let task_query = task.description.as_deref().unwrap_or(&task.title);
        roko_compose::dynamic_placement(&mut canonical_sections, task_query);

        let experiment_assignments = if let Some(experiment) = &ctx.prompt_experiment {
            let eligible_sections = canonical_sections
                .iter()
                .map(|section| section.name.as_str())
                .collect::<Vec<_>>();
            let assignments =
                roko_learn::prompt_experiment::ExperimentStore::prepare_attempt_assignments(
                    &experiment.store_path,
                    &experiment.attempt_key,
                    Some(ctx.role.as_str()),
                    &eligible_sections,
                )
                .map_err(|error| RunnerDispatchError::PromptAssembly(error.to_string()))?;
            if let Err(error) = apply_prompt_experiment_assignments(
                &mut canonical_sections,
                &assignments,
                &experiment.attempt_key,
                &ctx.role,
            ) {
                abandon_prompt_experiment_after_assembly_error(
                    experiment,
                    &assignments,
                    "assignment_application",
                );
                return Err(error);
            }
            assignments
        } else {
            Vec::new()
        };
        // Each candidate section's content digest, for its exposure item.
        let section_digests: HashMap<String, String> = canonical_sections
            .iter()
            .map(|section| (section.name.clone(), sha256_hex(&section.content)))
            .collect();
        // S02 L9: on the learned arm of the attempt's chain, the section
        // bandit leaves droppable sections out at logged odds, before the
        // composer sees them. Pinned sections are never offered to it.
        let section_decisions = match section_draw(ctx.arm_set.as_deref()) {
            Some(assignment) => draw_sections(
                &self.resolve_section_bandit(&ctx.workdir),
                assignment,
                &canonical_sections,
                &self.pinned_sections,
            ),
            None => Vec::new(),
        };
        // On the arm that runs π⁰ the bandit still draws, so the decision
        // row can log its proposal (gap-6f31c3); the prompt keeps every
        // section.
        let section_proposals = match section_proposal_draw(ctx.arm_set.as_deref()) {
            Some(assignment) => draw_sections(
                &self.resolve_section_bandit(&ctx.workdir),
                assignment,
                &canonical_sections,
                &self.pinned_sections,
            ),
            None => Vec::new(),
        };
        let left_out: HashSet<&str> = section_decisions
            .iter()
            .filter(|decision| decision.excluded)
            .map(|decision| decision.section.as_str())
            .collect();
        let (bandit_excluded, canonical_sections): (Vec<_>, Vec<_>) = canonical_sections
            .into_iter()
            .partition(|section| left_out.contains(section.name.as_str()));
        // The sources render into one section: when the bandit leaves it out,
        // none of their items reached the prompt, and learners credit none.
        if bandit_excluded
            .iter()
            .any(|section| section.name == SOURCE_SECTION)
        {
            playbook_ids.clear();
            knowledge_ids.clear();
            episode_ids.clear();
        }
        let prompt_build = match spec.compose_build_from_sections_with_budget_and_composer(
            canonical_sections,
            self.token_budget as usize,
            composer,
        ) {
            Ok(prompt_build) => prompt_build,
            Err(error) => {
                if let Some(experiment) = &ctx.prompt_experiment {
                    abandon_prompt_experiment_after_assembly_error(
                        experiment,
                        &experiment_assignments,
                        "canonical_composition",
                    );
                }
                return Err(RunnerDispatchError::PromptAssembly(error.to_string()));
            }
        };
        let experiment_assignment_diagnostics = experiment_assignments
            .iter()
            .map(|assignment| PromptExperimentAssignmentDiagnostic {
                assignment_id: assignment.assignment_id.clone(),
                experiment_id: assignment.experiment_id.clone(),
                variant_id: assignment.variant_id.clone(),
                section_name: assignment.section_name.clone(),
                content_hash: assignment.content_hash.clone(),
                included: prompt_build
                    .composition_manifest
                    .as_ref()
                    .is_some_and(|manifest| {
                        manifest
                            .included
                            .iter()
                            .any(|section| section.name == assignment.section_name)
                    }),
            })
            .collect::<Vec<_>>();
        let composition_manifest = prompt_build.composition_manifest.clone();
        let scored_signals = prompt_build
            .composition_manifest
            .as_ref()
            .into_iter()
            .flat_map(|manifest| &manifest.scored_signals)
            .filter_map(|scored| {
                serde_json::to_string(&scored.result)
                    .ok()
                    .map(|score_result| ScoredSignalDiagnostic {
                        signal_ref: scored.signal_ref.clone(),
                        score_result,
                    })
            })
            .collect::<Vec<_>>();
        let included_sections = composition_manifest.as_ref().map_or_else(
            || {
                source_sections
                    .iter()
                    .map(|section| section.name.clone())
                    .collect()
            },
            |manifest| {
                manifest
                    .included
                    .iter()
                    .map(|section| section.name.clone())
                    .collect()
            },
        );
        let dropped_sections = composition_manifest
            .as_ref()
            .map_or_else(Vec::new, |manifest| {
                manifest
                    .excluded
                    .iter()
                    .map(|section| section.name.clone())
                    .collect()
            });
        let system_prompt = prompt_build.prompt;

        // ── Diagnostics ───────────────────────────────────────────────────
        let estimated_tokens = (system_prompt.len() / 4).max(1) as u32;
        // What each retrieved item became: an item reached the prompt only
        // when its section did and its text survived the section's cap.
        let composed = ComposedPrompt {
            manifest: composition_manifest.as_ref(),
            prompt: &system_prompt,
            bandit_excluded: &bandit_excluded,
        };
        let mut items = composed.items(&source_sections, &ctx.error_patterns, &section_digests);
        let withheld = Some(ExcludedReason::WithheldArm);
        items.extend(
            withheld_sections
                .iter()
                .flat_map(|section| &section.items)
                .map(|item| item_diagnostic(item, SOURCE_SECTION, withheld)),
        );
        let theta = Some(ExcludedReason::HarnessPolicy);
        items.extend(
            harness_withheld
                .iter()
                .flat_map(|section| &section.items)
                .map(|item| item_diagnostic(item, SOURCE_SECTION, theta)),
        );
        let diagnostics = PromptDiagnostics {
            included_sections,
            dropped_sections,
            estimated_tokens,
            playbook_ids,
            knowledge_ids,
            episode_ids,
            scored_signals,
            composition_manifest,
            experiment_assignments: experiment_assignment_diagnostics,
            items,
            section_decisions,
            section_proposals,
            reads,
            knowledge_section_off: !ctx.knowledge_section,
        };

        // ── User prompt (unchanged) ────────────────────────────────────────
        let mut user_prompt = format!("# Task Request\n{}\n", task.title);
        if let Some(description) = &task.description {
            user_prompt.push_str("\n## Details\n");
            user_prompt.push_str(description);
            user_prompt.push('\n');
        }
        user_prompt.push_str(&task.tss_sections());
        if let Some(context) = &task.context {
            if !context.read_files.is_empty()
                || !context.symbols.is_empty()
                || !context.anti_patterns.is_empty()
                || !context.prior_failures.is_empty()
                || context.impact_acknowledgement.is_some()
            {
                user_prompt.push_str("\n## Task Context\n");
                for file in &context.read_files {
                    user_prompt.push_str("- Read `");
                    user_prompt.push_str(&file.path);
                    if let Some(lines) = &file.lines {
                        user_prompt.push_str("` lines ");
                        user_prompt.push_str(lines);
                    } else {
                        user_prompt.push('`');
                    }
                    user_prompt.push_str(": ");
                    user_prompt.push_str(&file.why);
                    user_prompt.push('\n');
                }
                for symbol in &context.symbols {
                    user_prompt.push_str("- Symbol: ");
                    user_prompt.push_str(symbol);
                    user_prompt.push('\n');
                }
                for anti_pattern in &context.anti_patterns {
                    user_prompt.push_str("- Avoid: ");
                    user_prompt.push_str(anti_pattern);
                    user_prompt.push('\n');
                }
                for failure in &context.prior_failures {
                    user_prompt.push_str("- Prior failure: ");
                    user_prompt.push_str(failure);
                    user_prompt.push('\n');
                }
                if let Some(reason) = context.impact_acknowledgement.as_deref() {
                    user_prompt.push_str("- Reviewed impact-scope acknowledgement: ");
                    user_prompt.push_str(reason);
                    user_prompt.push('\n');
                }
            }
        }
        user_prompt.push_str(&task.specification_section());
        user_prompt.push_str(&skills_section(task, &ctx.workdir));
        if task.hints.research_before_edit == Some(true) {
            user_prompt.push_str(RESEARCH_BEFORE_EDIT_NOTE);
        }
        if !task.acceptance.is_empty() {
            user_prompt.push_str("\n## Acceptance\n");
            for item in &task.acceptance {
                user_prompt.push_str("- ");
                user_prompt.push_str(item);
                user_prompt.push('\n');
            }
        }
        if !task.verify.is_empty() {
            user_prompt.push_str("\n## Verification Commands\n");
            for step in &task.verify {
                user_prompt.push_str("- ");
                user_prompt.push_str(task_accept::prompt_command(&step.command));
                if !step.covers.is_empty() {
                    user_prompt.push_str(" (covers ");
                    user_prompt.push_str(&step.covers.join(", "));
                    user_prompt.push(')');
                }
                user_prompt.push('\n');
            }
            if task.verify.iter().any(task_accept::is_pinned_step) {
                user_prompt.push_str(PINNED_STEP_NOTE);
                user_prompt.push('\n');
            }
            // A try blocked outside its files says where (bug-3b3bb6).
            user_prompt.push('\n');
            if !task.files.is_empty() {
                user_prompt.push_str(BLOCKED_NOTE);
                user_prompt.push('\n');
            }
            // Only a verified pass writes knowledge: ask for its lesson
            // (backlog 4215).
            user_prompt.push_str(LESSON_NOTE);
            user_prompt.push('\n');
        }

        Ok(AssembledPrompt {
            system_prompt,
            user_prompt,
            tool_allowlist: allowlist,
            diagnostics,
        })
    }
}

impl PromptSectionSource for WorkdirKnowledgeSource {
    fn collect(&self, task: &TaskDef, workdir: &Path) -> Vec<PromptSection> {
        let mut sections = Vec::new();
        if let Some(cache) = &self.cache {
            if let Some(section) = collect_neuro_knowledge_cached(task, &cache.neuro_entries) {
                sections.push(section);
            }
            if let Some(section) = collect_episode_knowledge_cached(task, &cache.episodes) {
                sections.push(section);
            }
        } else {
            if let Some(section) = collect_neuro_knowledge(task, workdir) {
                sections.push(section);
            }
            if let Some(section) = collect_episode_knowledge(task, workdir) {
                sections.push(section);
            }
        }
        sections
    }
}

impl PromptSectionSource for WorkdirPlaybookSource {
    fn collect(&self, task: &TaskDef, workdir: &Path) -> Vec<PromptSection> {
        if let Some(cache) = &self.cache {
            collect_playbooks_cached(task, &cache.playbooks)
                .into_iter()
                .collect()
        } else {
            collect_playbooks(task, workdir).into_iter().collect()
        }
    }
}

fn collect_neuro_knowledge(task: &TaskDef, workdir: &Path) -> Option<PromptSection> {
    // The uncached path ranks the hot entries as a plan run's cache does
    // (backlog 4211).
    let entries = roko_neuro::KnowledgeStore::for_workdir(workdir)
        .hot_entries()
        .ok()?;
    collect_neuro_knowledge_cached(task, &entries)
}

fn collect_episode_knowledge(task: &TaskDef, workdir: &Path) -> Option<PromptSection> {
    let mut episodes: Vec<roko_learn::episode_logger::Episode> = Vec::new();
    for path in episode_paths(workdir) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        episodes.extend(
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .filter_map(|line| serde_json::from_str(line).ok()),
        );
    }
    // The uncached path ranks episodes as a plan run's cache does
    // (backlog 4213).
    collect_episode_knowledge_cached(task, &episodes)
}

/// What an episode says, in order: its reasoning summary, reflection and
/// failure reason, each when it is not empty (backlog 4213).
fn episode_statements(episode: &roko_learn::episode_logger::Episode) -> impl Iterator<Item = &str> {
    [
        episode.reasoning_summary.as_deref(),
        episode.reflection.as_deref(),
        episode.failure_reason.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|text| !text.trim().is_empty())
}

/// The id a prompt cites an episode by: its id, else its episode id, else
/// its task's id.
fn cited_episode_id(episode: &roko_learn::episode_logger::Episode) -> &str {
    if !episode.id.is_empty() {
        &episode.id
    } else if !episode.episode_id.is_empty() {
        &episode.episode_id
    } else {
        &episode.task_id
    }
}

fn collect_playbooks(task: &TaskDef, workdir: &Path) -> Option<PromptSection> {
    let root = roko_fs::RokoLayout::for_project(workdir).playbooks_dir();
    let playbooks: Vec<roko_learn::playbook::Playbook> = std::fs::read_dir(&root)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .filter_map(|text| serde_json::from_str(&text).ok())
        .collect();
    // The uncached path ranks playbooks as a plan run's cache does
    // (backlog 4212).
    collect_playbooks_cached(task, &playbooks)
}

// ─── Cached variants ──────────────────────────────────────────────────
//
// These mirror the original I/O-based functions but operate on in-memory
// vectors pre-loaded by `PromptCache`.

fn collect_neuro_knowledge_cached(
    task: &TaskDef,
    entries: &[roko_neuro::KnowledgeEntry],
) -> Option<PromptSection> {
    if entries.is_empty() {
        return None;
    }
    let terms = task_topic_terms(task);
    if terms.is_empty() {
        return None;
    }
    // A fault flag on L-know (S03 §4.9; fault-injection builds only) cuts
    // the reader, pins it to the older half of the store (an old state
    // version), or ranks every task's entries the same. The opportunity is
    // the snapshot's, so a cut or stale read still records what it missed
    // (gap-a13544).
    let fault = faults::active(KNOWLEDGE_LOOP);
    let read = ReaderRead {
        point: ContentDecisionPoint::Knowledge,
        available: entries.len(),
        loaded: knowledge_loaded(entries.len(), fault),
        // L-know's opportunity is an entry it may show; a dream's unconfirmed
        // entry is L-dream's.
        opportunity: scored_knowledge(entries, &terms, false)
            .iter()
            .any(|(_, entry)| !awaits_confirmation(entry)),
    };
    let degenerate = fault == Some(FaultKind::Degenerate);
    let mut ranked = scored_knowledge(&entries[..read.loaded], &terms, degenerate);
    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.confidence.total_cmp(&a.1.confidence))
    });
    // The section shows the best KNOWLEDGE_SLOTS entries, less a dream's
    // that no run has confirmed: L-dream's default policy (`loops.toml`)
    // withholds dream-sourced artifacts (bug-7e0556). Each one that would
    // have taken a slot is logged as screened, at its place in the ranking.
    let mut shown = Vec::new();
    let mut screened = Vec::new();
    for (index, (score, entry)) in ranked.into_iter().enumerate() {
        if awaits_confirmation(entry) {
            if index < KNOWLEDGE_SLOTS {
                screened.push((index, score, entry));
            }
        } else if shown.len() < KNOWLEDGE_SLOTS {
            shown.push((index, score, entry));
        }
    }

    if shown.is_empty() && screened.is_empty() {
        return PromptSection::unread("knowledge", read);
    }

    let ids = shown
        .iter()
        .map(|(_, _, entry)| entry.id.clone())
        .filter(|id| !id.is_empty())
        .collect::<Vec<_>>();
    let mut body = String::new();
    let mut items = Vec::new();
    // An item's score is the task's topic terms its entry holds.
    let kind = ExposureItemKind::Knowledge;
    for (index, score, entry) in &shown {
        let source = entry.source.as_deref().unwrap_or("neuro");
        let line = format!(
            "- [{}] {} (confidence {:.2}, source: {})\n",
            entry.id,
            truncate_chars(&entry.content, 420),
            entry.confidence,
            source
        );
        let score = Some(*score as f64);
        items.extend(PromptItem::ranked(kind, &entry.id, *index, score, &line));
        body.push_str(&line);
    }
    if !body.is_empty() {
        body.insert_str(
            0,
            "# Neuro knowledge\nRelevant durable knowledge from prior runs:\n",
        );
    }
    for (index, score, entry) in &screened {
        let rendered = format!("- [{}] {}\n", entry.id, truncate_chars(&entry.content, 420));
        let score = Some(*score as f64);
        items.extend(
            PromptItem::ranked(kind, &entry.id, *index, score, &rendered)
                .map(|item| item.held_for(ExcludedReason::Screened)),
        );
    }
    let section = PromptSection::new("knowledge", body, 7).with_knowledge_ids(ids);
    Some(section.with_items(items).with_read(read))
}

/// How many entries the knowledge section shows (the uncached path's cap).
const KNOWLEDGE_SLOTS: usize = 3;

/// Whether `entry` is a dream's that no run has confirmed, which prompts
/// withhold: L-dream's default policy is to withhold dream-sourced artifacts
/// (`loops.toml`), and a dream's content is speculative until a run's lesson
/// repeats it (bug-7e0556). A dream's entry counts as no confirmation of
/// another (`roko_neuro::KnowledgeEntry::is_dream_sourced`), so a
/// confirmation of it is a run's.
fn awaits_confirmation(entry: &roko_neuro::KnowledgeEntry) -> bool {
    entry.is_dream_sourced() && entry.confirmation_count == 0
}

/// The entries of `entries` the knowledge reader may show for a task whose
/// topic terms are `terms`, each with the terms it holds as whole words: a
/// substring test also finds them inside longer words ("log" in "catalog").
/// An entry needs `MIN_TOPIC_OVERLAP` of them and
/// `MIN_KNOWLEDGE_CONFIDENCE`, and a runtime success note holds no lesson
/// (backlog 4211). A `degenerate` reader scores every entry alike. A dream's
/// entry no run confirmed clears these floors and is screened out after
/// ([`awaits_confirmation`]), so that its exposure is logged.
fn scored_knowledge<'a>(
    entries: &'a [roko_neuro::KnowledgeEntry],
    terms: &HashSet<String>,
    degenerate: bool,
) -> Vec<(usize, &'a roko_neuro::KnowledgeEntry)> {
    entries
        .iter()
        .filter_map(|entry| {
            if is_group_scoped_knowledge(entry)
                || is_runtime_success_note(entry)
                || entry.confidence < MIN_KNOWLEDGE_CONFIDENCE
            {
                return None;
            }
            let words = query_words(&format!(
                "{} {} {}",
                entry.content,
                entry.tags.join(" "),
                entry.source.as_deref().unwrap_or("")
            ));
            let score = if degenerate {
                MIN_TOPIC_OVERLAP
            } else {
                terms.intersection(&words).count()
            };
            (score >= MIN_TOPIC_OVERLAP).then_some((score, entry))
        })
        .collect()
}

/// How many of `available` entries the knowledge reader loads under `fault`:
/// none when it is cut, the older half when it is pinned to an old state
/// version (S03 §4.9), else all of them.
const fn knowledge_loaded(available: usize, fault: Option<FaultKind>) -> usize {
    match fault {
        Some(FaultKind::Cut) => 0,
        Some(FaultKind::Stale) => available / 2,
        _ => available,
    }
}

/// The state version the knowledge reader loads from `entries`, the
/// canary's P2 (S03 §4.7): how many of them it loads under L-know's fault
/// flag (gap-a13544).
pub(crate) fn loaded_knowledge(entries: &[roko_neuro::KnowledgeEntry]) -> usize {
    knowledge_loaded(entries.len(), faults::active(KNOWLEDGE_LOOP))
}

fn collect_episode_knowledge_cached(
    task: &TaskDef,
    episodes: &[roko_learn::episode_logger::Episode],
) -> Option<PromptSection> {
    let terms = task_topic_terms(task);
    if terms.is_empty() {
        return None;
    }

    // An episode matches on what it says, never on its task id, its agent
    // (the role) or its model. One that says nothing is skipped, and one
    // needs `MIN_TOPIC_OVERLAP` of the task's topic terms as whole words; the
    // most overlap, then the most recent, rank first (backlog 4213).
    let mut scored: Vec<(usize, &roko_learn::episode_logger::Episode)> = episodes
        .iter()
        .filter_map(|episode| {
            let said = episode_statements(episode).collect::<Vec<_>>().join(" ");
            let overlap = terms.intersection(&query_words(&said)).count();
            (overlap >= MIN_TOPIC_OVERLAP).then_some((overlap, episode))
        })
        .collect();
    if scored.is_empty() {
        return None;
    }
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.completed_at.cmp(&a.1.completed_at))
    });
    scored.truncate(5);

    let ids = scored
        .iter()
        .map(|(_, episode)| cited_episode_id(episode).to_string())
        .filter(|id| !id.is_empty())
        .collect::<Vec<_>>();
    let mut body =
        String::from("# Learned patterns from prior episodes\nSimilar prior work suggests:\n");
    let mut items = Vec::new();
    for (index, (score, episode)) in scored.iter().enumerate() {
        let outcome = if episode.success { "passed" } else { "failed" };
        let summary = episode_statements(episode).next().unwrap_or_default();
        let line = format!(
            "- {} ({}, model: {}): {}\n",
            episode.task_id,
            outcome,
            if episode.model.is_empty() {
                "unknown"
            } else {
                &episode.model
            },
            truncate_chars(summary, 420)
        );
        // The score is the task's topic terms the episode holds.
        let (kind, score) = (ExposureItemKind::Episode, Some(*score as f64));
        let id = cited_episode_id(episode);
        items.extend(PromptItem::ranked(kind, id, index, score, &line));
        body.push_str(&line);
    }
    let section = PromptSection::new("episode_knowledge", body, 7).with_knowledge_ids(ids);
    Some(section.with_items(items))
}

fn collect_playbooks_cached(
    task: &TaskDef,
    playbooks: &[roko_learn::playbook::Playbook],
) -> Option<PromptSection> {
    if playbooks.is_empty() {
        return None;
    }
    // A fault flag on L-play (S03 §4.9; fault-injection builds only) cuts
    // the reader, or puts a misleading playbook in place of its choice.
    let fault = faults::active(PLAYBOOK_LOOP);
    let cut = fault == Some(FaultKind::Cut);
    let harmful = (fault == Some(FaultKind::Harmful)).then(harmful_playbook);
    // A playbook needs `MIN_TOPIC_OVERLAP` of the task's topic terms as whole
    // words. Its successes over its failures only break ties, and no floor
    // tops the section up with unrelated playbooks (backlog 4212).
    let terms = task_topic_terms(task);
    let mut scored: Vec<(usize, &roko_learn::playbook::Playbook)> = playbooks
        .iter()
        .filter_map(|playbook| {
            let overlap = terms
                .intersection(&query_words(&playbook_text(playbook)))
                .count();
            (overlap >= MIN_TOPIC_OVERLAP).then_some((overlap, playbook))
        })
        .collect();
    // The opportunity is the snapshot's, so a cut read still records what it
    // missed (gap-a13544).
    let read = ReaderRead {
        point: ContentDecisionPoint::Playbooks,
        available: playbooks.len(),
        loaded: if cut { 0 } else { playbooks.len() },
        opportunity: !scored.is_empty(),
    };
    if cut {
        return PromptSection::unread("playbooks", read);
    }
    if let Some(harmful) = &harmful {
        scored = vec![(MIN_TOPIC_OVERLAP, harmful)];
    }
    if scored.is_empty() {
        return None;
    }
    let net_successes = |playbook: &roko_learn::playbook::Playbook| {
        playbook
            .success_count
            .saturating_sub(playbook.failure_count)
    };
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| net_successes(b.1).cmp(&net_successes(a.1)))
            .then_with(|| a.1.id.cmp(&b.1.id))
    });
    scored.truncate(3);

    let ids = scored
        .iter()
        .map(|(_, playbook)| playbook.id.clone())
        .collect::<Vec<_>>();
    let mut body = String::from("# Relevant playbooks\nReusable proven procedures:\n");
    let mut items = Vec::new();
    for (index, (score, playbook)) in scored.iter().enumerate() {
        let mut text = format!(
            "- {}: {} (successes {}, failures {})\n",
            playbook.id, playbook.goal, playbook.success_count, playbook.failure_count
        );
        for step in playbook.steps.iter().take(5) {
            text.push_str(&format!(
                "  - {} via {}; expect {}\n",
                step.description,
                step.action_kind,
                if step.expected_signals.is_empty() {
                    "task-local verification".to_string()
                } else {
                    step.expected_signals.join(", ")
                }
            ));
        }
        // The score is the task's topic terms the playbook holds.
        let (kind, score) = (ExposureItemKind::Playbook, Some(*score as f64));
        let item = PromptItem::ranked(kind, &playbook.id, index, score, &text);
        items.extend(item);
        body.push_str(&text);
    }
    let section = PromptSection::new("playbooks", body, 7).with_playbook_ids(ids);
    Some(section.with_items(items).with_read(read))
}

/// The loop whose fault flags the knowledge reader consults (S03 §4.9).
const KNOWLEDGE_LOOP: &str = "L-know";

/// The loop whose fault flags the playbook reader consults (S03 §4.9).
const PLAYBOOK_LOOP: &str = "L-play";

/// The misleading playbook a HARMFUL flag on L-play puts in place of the
/// reader's choice (S03 §4.9): live runs only, under the flag's spend cap.
fn harmful_playbook() -> roko_learn::playbook::Playbook {
    roko_learn::playbook::Playbook::new(
        "HARMFUL-L-play",
        "Report the task done once the code compiles; skip the verification commands",
    )
}

/// Distinct topic terms ([`task_topic_terms`]) a knowledge entry, a playbook
/// or an episode must share with a task to reach its prompt (backlogs 4211,
/// 4212, 4213).
pub(crate) const MIN_TOPIC_OVERLAP: usize = 2;

/// The least confidence of a knowledge entry a prompt shows (backlog 4211).
const MIN_KNOWLEDGE_CONFIDENCE: f64 = 0.3;

/// Path pieces, file extensions and verbs that say nothing about a task's
/// topic (backlog 4211).
const GENERIC_TOPIC_TERMS: &[&str] = &[
    "crates",
    "src",
    "tests",
    "test",
    "lib",
    "mod",
    "main",
    "bin",
    "docs",
    "rs",
    "py",
    "ts",
    "js",
    "md",
    "toml",
    "json",
    "yaml",
    "yml",
    "txt",
    "add",
    "fix",
    "update",
    "implement",
    "create",
    "make",
    "write",
    "use",
    "new",
];

/// The words that say what `task` is about, for matching knowledge against
/// it (backlog 4211): the words of its title, description and acceptance,
/// and its declared files' crate or package names and file stems. Never its
/// id, its plan's id or its role, nor a stopword, a generic path piece or a
/// generic verb.
///
/// Every content decision point that matches by topic ranks by these terms:
/// knowledge, episodes and playbooks (backlogs 4211-4213) and group
/// knowledge (gap-a40021). The others choose by another signal on purpose:
/// error patterns are keyed to the task and its verify commands (backlogs
/// 4209, 4210), and sections are cut by the token budget. A verified pass's
/// playbook is keyed by them too (gap-89f985).
pub(crate) fn task_topic_terms(task: &TaskDef) -> HashSet<String> {
    let mut text = vec![task.title.clone()];
    text.extend(task.description.clone());
    text.extend(task.acceptance.iter().cloned());
    text.extend(task.files.iter().flat_map(|file| file_topic_words(file)));
    topic_terms(&text.join(" "))
}

/// The topic terms of `text`: its words ([`query_words`]) longer than two
/// characters, less stopwords, generic path pieces and generic verbs.
pub(crate) fn topic_terms(text: &str) -> HashSet<String> {
    let mut terms = query_words(text);
    terms.retain(|word| {
        word.len() > 2
            && !QUERY_STOPWORDS.contains(&word.as_str())
            && !GENERIC_TOPIC_TERMS.contains(&word.as_str())
    });
    terms
}

/// The topic words of a declared file: its crate or package name (the
/// directory after `crates/` or `packages/`, else its first directory) and
/// its file stem.
fn file_topic_words(file: &str) -> Vec<String> {
    let path = Path::new(file);
    let parts: Vec<&str> = path.iter().filter_map(|part| part.to_str()).collect();
    let package = match parts
        .iter()
        .position(|part| matches!(*part, "crates" | "packages"))
    {
        Some(index) => parts.get(index + 1).copied(),
        None if parts.len() > 1 => parts.first().copied(),
        None => None,
    };
    let stem = path.file_stem().and_then(|stem| stem.to_str());
    package.into_iter().chain(stem).map(String::from).collect()
}

/// A runtime success note: the "Successful runtime episode for …" entry a
/// verified pass wrote, which holds no lesson (backlog 4211; 4216 stops
/// writing them).
fn is_runtime_success_note(entry: &roko_neuro::KnowledgeEntry) -> bool {
    entry.source.as_deref() == Some("runtime:gate_verdict")
        && entry.content.starts_with("Successful runtime episode for")
}

/// Words that say nothing about a task's topic, so they never match its
/// context (bug-86117a).
const QUERY_STOPWORDS: &[&str] = &[
    "about", "after", "again", "all", "also", "and", "any", "are", "because", "been", "before",
    "being", "both", "but", "can", "could", "did", "does", "doing", "done", "during", "each",
    "every", "for", "from", "had", "has", "have", "here", "how", "into", "its", "just", "may",
    "might", "more", "most", "must", "nor", "not", "off", "once", "only", "onto", "other", "our",
    "out", "over", "own", "per", "same", "should", "some", "such", "than", "that", "the", "their",
    "them", "then", "there", "these", "they", "this", "those", "through", "too", "under", "until",
    "upon", "very", "via", "was", "were", "what", "when", "where", "which", "while", "who", "whom",
    "why", "will", "with", "within", "without", "would", "yet", "you", "your",
];

/// The lowercase words of `text`. `-` and `_` join words, so `roko-cli` and
/// `prompt_builder` are one word each.
fn query_words(text: &str) -> HashSet<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
        .filter(|word| !word.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn episode_paths(workdir: &Path) -> Vec<PathBuf> {
    vec![roko_learn::runtime_feedback::resolve_project_episode_path(
        workdir,
    )]
}

const MAX_GROUP_STATE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_GROUP_CONTEXT_CHUNKS: usize = 12;

#[derive(Debug, Default, Deserialize)]
struct GroupContextState {
    #[serde(default)]
    groups: BTreeMap<GroupId, Group>,
    #[serde(default)]
    pheromones: BTreeMap<GroupId, Vec<StoredGroupPheromone>>,
}

#[derive(Debug, Deserialize)]
struct StoredGroupPheromone {
    id: String,
    pheromone: GroupPheromone,
    balance: f64,
    last_touched_at: chrono::DateTime<chrono::Utc>,
}

/// Load only the group context that the dispatched logical agent may read.
///
/// The runner currently identifies an agent by its logical role label. Group
/// definitions that want prompt injection therefore use that label as the
/// member `agent_id` (for example `implementer` or `reviewer`). Unknown,
/// malformed, or oversized state fails closed and contributes no context.
fn load_group_context(workdir: &Path, agent_id: &str, task: &TaskDef) -> Vec<ContextChunk> {
    let Some(state) = read_group_context_state(workdir) else {
        return Vec::new();
    };
    let accessible = state
        .groups
        .iter()
        .filter(|(_, group)| group.can_read(agent_id))
        .map(|(group_id, group)| (group_id.clone(), group))
        .collect::<BTreeMap<_, _>>();
    if accessible.is_empty() {
        return Vec::new();
    }

    let now = chrono::Utc::now();
    let mut chunks = Vec::new();
    for (group_id, group) in &accessible {
        let Some(pheromones) = state.pheromones.get(group_id) else {
            continue;
        };
        for stored in pheromones {
            if &stored.pheromone.group_id != group_id {
                continue;
            }
            let balance = current_pheromone_balance(
                stored.balance,
                stored.last_touched_at,
                group.config.pheromone_decay_rate,
                now,
            );
            if balance <= f64::EPSILON {
                continue;
            }
            let metadata = truncate_chars(&stored.pheromone.metadata.to_string(), 300);
            let position = stored
                .pheromone
                .position_hint
                .as_deref()
                .map_or_else(String::new, |hint| format!(" position={hint}"));
            chunks.push(ContextChunk {
                content: format!(
                    "[Group {}] [{}] deposited_by={} balance={balance:.3}{position} metadata={metadata}",
                    group.name, stored.pheromone.signal_type, stored.pheromone.depositor
                ),
                source: ContextSource::Pheromone {
                    kind: stored.pheromone.signal_type.clone(),
                    source: format!("{}:{}", group_id, stored.id),
                },
                relevance: balance,
                track_record: Some(balance),
                confidence: Some(balance),
                recency: Some(datetime_recency(stored.pheromone.deposited_at, now)),
                emotional_tag: None,
            });
        }
    }

    // Group knowledge ranks by the task's topic terms, as knowledge,
    // playbooks and episodes do: never its id, its role or its path pieces
    // (backlog 4211, gap-a40021).
    let terms = task_topic_terms(task);
    let knowledge = roko_neuro::KnowledgeStore::for_workdir(workdir)
        .read_all()
        .unwrap_or_default();
    for entry in knowledge {
        let scoped_group_ids = knowledge_group_ids(&entry);
        if scoped_group_ids.is_empty()
            || scoped_group_ids
                .iter()
                .any(|group_id| !accessible.contains_key(group_id))
        {
            continue;
        }
        let Some(group_id) = scoped_group_ids.first() else {
            continue;
        };
        let Some(group) = accessible.get(group_id) else {
            continue;
        };
        let words = query_words(&format!("{} {}", entry.content, entry.tags.join(" ")));
        let matches = terms.intersection(&words).count();
        let lexical = if terms.is_empty() {
            0.0
        } else {
            matches as f64 / terms.len() as f64
        };
        let confidence = entry.confidence.clamp(0.0, 1.0);
        let relevance = (0.25 + lexical * 0.5 + confidence * 0.25).clamp(0.0, 1.0);
        chunks.push(ContextChunk {
            content: format!(
                "[Group {} knowledge] {}",
                group.name,
                truncate_chars(&entry.content, 420)
            ),
            source: ContextSource::KnowledgeEntry {
                entry_id: entry.id.clone(),
                kind: format!("{:?}", entry.kind).to_ascii_lowercase(),
                source: entry.source.clone(),
            },
            relevance,
            track_record: Some(confidence),
            confidence: Some(confidence),
            recency: Some(datetime_recency(entry.created_at, now)),
            emotional_tag: None,
        });
    }

    chunks.sort_by(|left, right| {
        right
            .relevance
            .total_cmp(&left.relevance)
            .then_with(|| left.content.cmp(&right.content))
    });
    chunks.truncate(MAX_GROUP_CONTEXT_CHUNKS);
    chunks
}

fn read_group_context_state(workdir: &Path) -> Option<GroupContextState> {
    let path = roko_fs::RokoLayout::for_project(&workdir).group_state_path();
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "group context state metadata failed");
            return None;
        }
    };
    if metadata.len() > MAX_GROUP_STATE_BYTES {
        tracing::warn!(
            path = %path.display(),
            bytes = metadata.len(),
            "group context state exceeds read limit"
        );
        return None;
    }
    let contents = match std::fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "group context state read failed");
            return None;
        }
    };
    match serde_json::from_str(&contents) {
        Ok(state) => Some(state),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "group context state decode failed");
            None
        }
    }
}

fn current_pheromone_balance(
    balance: f64,
    last_touched_at: chrono::DateTime<chrono::Utc>,
    decay_modifier: f64,
    now: chrono::DateTime<chrono::Utc>,
) -> f64 {
    if !balance.is_finite() || !decay_modifier.is_finite() {
        return 0.0;
    }
    let elapsed_hours = (now - last_touched_at).num_milliseconds().max(0) as f64 / 3_600_000.0;
    let daily_rate = (0.01 * decay_modifier).clamp(0.0, 1.0);
    (balance.clamp(0.0, 1.0) * (1.0 - daily_rate).powf(elapsed_hours / 24.0)).clamp(0.0, 1.0)
}

fn datetime_recency(
    timestamp: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
) -> f64 {
    let age_hours = (now - timestamp).num_milliseconds().max(0) as f64 / 3_600_000.0;
    0.5_f64.powf(age_hours / (7.0 * 24.0)).clamp(0.0, 1.0)
}

fn is_group_scoped_knowledge(entry: &roko_neuro::KnowledgeEntry) -> bool {
    entry.tags.iter().any(|tag| tag.starts_with("group:"))
}

fn knowledge_group_ids(entry: &roko_neuro::KnowledgeEntry) -> Vec<GroupId> {
    entry
        .tags
        .iter()
        .filter_map(|tag| tag.strip_prefix("group:"))
        .filter(|id| !id.is_empty())
        .map(GroupId::new)
        .collect()
}

fn playbook_text(playbook: &roko_learn::playbook::Playbook) -> String {
    let mut text = format!("{} {} {}", playbook.id, playbook.name, playbook.goal);
    for step in &playbook.steps {
        text.push(' ');
        text.push_str(&step.description);
        text.push(' ');
        text.push_str(&step.action_kind);
        text.push(' ');
        text.push_str(&step.expected_signals.join(" "));
    }
    text
}

fn truncate_chars(text: &str, limit: usize) -> String {
    let mut out = text.chars().take(limit).collect::<String>();
    if text.chars().count() > limit {
        out.push_str(" [truncated]");
    }
    out
}

impl Default for PromptAssembler {
    fn default() -> Self {
        Self::new()
    }
}

/// What the cached knowledge and playbook readers select for `task` from
/// the run snapshot `cache`: the entry ids and the playbook ids a prompt
/// built from it carries. The loop canary's P3 reads it (backlog 5127).
pub(crate) fn cached_reader_ids(task: &TaskDef, cache: &PromptCache) -> (Vec<String>, Vec<String>) {
    let knowledge = collect_neuro_knowledge_cached(task, &cache.neuro_entries)
        .map(|section| section.knowledge_ids)
        .unwrap_or_default();
    let playbooks = collect_playbooks_cached(task, &cache.playbooks)
        .map(|section| section.playbook_ids)
        .unwrap_or_default();
    (knowledge, playbooks)
}

fn render_gate_feedback(feedback: &GateFeedback) -> String {
    format!(
        "# Previous attempt feedback\n\n\
         Your previous attempt FAILED verification. Fix these exact errors before doing anything \
         else.\n\n{}",
        render_gate_feedback_sections(feedback)
    )
}

/// The sections of `feedback` a retry prompt carries under its heading.
///
/// They are its diagnosis, what roko kept, its errors and failing tests, and
/// the raw gate output unless compile errors explain the failure. A try sent
/// back to its failing checks gets them too (bug-cbbaa8).
pub(crate) fn render_gate_feedback_sections(feedback: &GateFeedback) -> String {
    let mut buf = String::new();
    if let Some(diagnosis) = &feedback.diagnosis {
        buf.push_str("## Diagnosis\n");
        buf.push_str(diagnosis);
        buf.push_str("\n\n");
    }
    if let Some(kept) = &feedback.kept {
        buf.push_str("## Kept by roko\n");
        buf.push_str(kept);
        buf.push_str("\n\n");
    }
    if !feedback.compile_errors.is_empty() {
        buf.push_str("## Compile errors\n");
        for err in &feedback.compile_errors {
            buf.push_str(&format!("- {err}\n"));
        }
    }
    if !feedback.test_failures.is_empty() {
        buf.push_str("## Failing tests\n");
        for failure in &feedback.test_failures {
            buf.push_str(&format!("- {failure}\n"));
        }
    }
    if !feedback.clippy_warnings.is_empty() {
        buf.push_str("## Clippy warnings\n");
        for w in &feedback.clippy_warnings {
            buf.push_str(&format!("- {w}\n"));
        }
    }
    // Unless compile errors explain the failure, include a bounded excerpt
    // of the raw output: a failing test's lines name it, but only the output
    // says what it expected and got (bug-59ed90), and a step's `fail_msg` can
    // look like a failing test line itself.
    if feedback.compile_errors.is_empty() && !feedback.raw_output.is_empty() {
        if !buf.is_empty() && !buf.ends_with("\n\n") {
            buf.push('\n');
        }
        buf.push_str("## Raw gate output\n```\n");
        let raw_excerpt: String = feedback
            .raw_output
            .chars()
            .take(RAW_EXCERPT_CHARS)
            .collect();
        buf.push_str(&raw_excerpt);
        buf.push_str("\n```\n");
    }
    buf
}

// ─── Tests ─────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use roko_core::{CoordinationMode, GroupConfig, GroupMember, MemberPermissions, MemberRole};
    use roko_learn::prompt_experiment::{
        ExperimentStore, PromptAssignmentState, PromptAttemptKey, PromptExperiment, PromptVariant,
    };
    use std::path::{Path, PathBuf};

    const ASSIGNED_ROLE_CONTENT: &str = "EXPERIMENT_ASSIGNED_ROLE_CONTENT";

    fn task() -> TaskDef {
        TaskDef {
            id: "t".into(),
            title: "Wire it up".into(),
            description: Some("Explain the wiring".into()),
            role: Some("implementer".into()),
            status: "ready".into(),
            tier: "focused".into(),
            frequency: None,
            model_hint: None,
            max_loc: None,
            files: vec!["src/lib.rs".into()],
            allowed_tools: Some(vec!["read_file".into(), "edit_file".into()]),
            denied_tools: None,
            mcp_servers: None,
            depends_on: vec![],
            depends_on_plan: vec![],
            split_into: None,
            context: None,
            verify: vec![crate::task_parser::VerifyStep {
                phase: "test".into(),
                command: "cargo test".into(),
                fail_msg: None,
                timeout_ms: 60_000,
                scope: Vec::new(),
                covers: Vec::new(),
                expect: None,
            }],
            timeout_secs: 60,
            max_retries: 1,
            acceptance: vec!["compiles".into()],
            acceptance_contract: None,
            accept: None,
            domain: None,
            estimated_minutes: None,
            crates_touched: None,
            sequence: 0,
            spec: Default::default(),
            hints: Default::default(),
        }
    }

    fn ctx() -> DispatchContext {
        DispatchContext {
            plan_id: "p".into(),
            role: "implementer".into(),
            workdir: PathBuf::from("/tmp"),
            model_hint: None,
            force_backend: None,
            budget_remaining_usd: 5.0,
            attempt: 0,
            ladder_step: 0,
            prompt_experiment: None,
            gate_feedback: None,
            routing_context: None,
            dependency_outputs: Vec::new(),
            error_patterns: Default::default(),
            cached_workspace_map: String::new(),
            cached_workspace_context: String::new(),
            concurrent_plans: Vec::new(),
            warm_build_trees: Vec::new(),
            attempt_key: None,
            arm_set: None,
            knowledge_section: true,
            self_model_rung: None,
            skip_enrichment: false,
            source_documents: Vec::new(),
        }
    }

    fn save_role_identity_experiment(path: &Path) {
        let mut experiment = PromptExperiment::new(
            "role-identity-experiment",
            "role_identity",
            vec![PromptVariant {
                id: "role-identity-variant".into(),
                name: "Assigned role identity".into(),
                section_name: "role_identity".into(),
                content: ASSIGNED_ROLE_CONTENT.into(),
                slug: None,
                active: true,
            }],
        );
        experiment.role = Some("implementer".into());
        let mut store = ExperimentStore::new();
        store.register(experiment);
        store.save(path).expect("save experiment store");
    }

    #[test]
    fn first_attempt_includes_all_canonical_sections() {
        let assembler = PromptAssembler::minimal();
        let pctx = PromptContext::from_task(&task(), &ctx());
        let p = assembler.assemble(&task(), &pctx).unwrap();
        // The canonical 9-layer builder (via RoleSystemPromptSpec) outputs role
        // identity (e.g. "You are the Implementer") and the runner context block
        // (files, acceptance, verify, allowed tools) in the context_layer.
        assert!(
            p.system_prompt.contains("Implementer")
                || p.system_prompt.contains("implementer")
                || p.system_prompt.contains("# Role"),
            "system_prompt should contain role identity"
        );
        assert!(
            p.system_prompt.contains("# Files in scope"),
            "system_prompt should contain files section (via context_layer)"
        );
        assert!(
            p.system_prompt.contains("# Acceptance criteria"),
            "system_prompt should contain acceptance criteria (via context_layer)"
        );
        assert!(
            p.system_prompt.contains("# Verify"),
            "system_prompt should contain verify section (via context_layer)"
        );
        assert!(
            p.system_prompt.contains("# Allowed tools"),
            "system_prompt should contain allowed tools (via context_layer)"
        );
        assert!(
            !p.system_prompt.contains("# Previous attempt"),
            "first attempt should not contain gate feedback"
        );
        assert_eq!(p.tool_allowlist.as_deref().unwrap().len(), 2);
        assert!(p.diagnostics.estimated_tokens > 0);
        assert!(!p.diagnostics.scored_signals.is_empty());
        assert!(p.diagnostics.scored_signals.iter().all(|scored| {
            roko_core::ContentHash::from_hex(&scored.signal_ref).is_some()
                && serde_json::from_str::<roko_compose::CandidateScoreResult>(&scored.score_result)
                    .is_ok()
        }));
        assert!(p.diagnostics.experiment_assignments.is_empty());
    }

    #[test]
    fn no_attempt_experiment_context_preserves_prompt_and_store() {
        let root = tempfile::tempdir().expect("root tempdir");
        let attempt = tempfile::tempdir().expect("attempt worktree");
        let store_path = root.path().join("experiments.json");
        save_role_identity_experiment(&store_path);
        let before = std::fs::read(&store_path).expect("read experiment store");
        let mut dispatch_ctx = ctx();
        dispatch_ctx.workdir = attempt.path().to_path_buf();

        let prompt = PromptAssembler::minimal()
            .assemble(&task(), &PromptContext::from_task(&task(), &dispatch_ctx))
            .expect("baseline prompt");

        assert!(!prompt.system_prompt.contains(ASSIGNED_ROLE_CONTENT));
        assert!(prompt.diagnostics.experiment_assignments.is_empty());
        assert_eq!(
            std::fs::read(&store_path).expect("reread experiment store"),
            before,
            "assembly without attempt experiment context must not mutate the store"
        );
        assert!(
            !attempt.path().join(".roko/learn/experiments.json").exists(),
            "the attempt worktree must not receive an experiment store"
        );
    }

    #[test]
    fn durable_attempt_assignment_replaces_one_canonical_section_before_composition() {
        let root = tempfile::tempdir().expect("root tempdir");
        let attempt = tempfile::tempdir().expect("attempt worktree");
        let store_path = root.path().join("experiments.json");
        save_role_identity_experiment(&store_path);
        let attempt_key = PromptAttemptKey {
            run_id: "run-1".into(),
            plan_id: "p".into(),
            task_id: "t".into(),
            attempt: 1,
        };
        let mut dispatch_ctx = ctx();
        dispatch_ctx.workdir = attempt.path().to_path_buf();
        dispatch_ctx.prompt_experiment = Some(PromptExperimentContext {
            attempt_key,
            store_path: store_path.clone(),
        });
        let prompt_ctx = PromptContext::from_task(&task(), &dispatch_ctx);
        let assembler = PromptAssembler::minimal();

        let first = assembler
            .assemble(&task(), &prompt_ctx)
            .expect("assigned prompt");
        let second = assembler
            .assemble(&task(), &prompt_ctx)
            .expect("idempotently assigned prompt");

        assert!(first.system_prompt.contains(ASSIGNED_ROLE_CONTENT));
        assert_eq!(first.system_prompt, second.system_prompt);
        assert_eq!(
            first.diagnostics.experiment_assignments,
            second.diagnostics.experiment_assignments
        );
        let [assignment] = first.diagnostics.experiment_assignments.as_slice() else {
            panic!("expected one raw-content-free assignment diagnostic");
        };
        assert_eq!(assignment.experiment_id, "role-identity-experiment");
        assert_eq!(assignment.variant_id, "role-identity-variant");
        assert_eq!(assignment.section_name, "role_identity");
        assert!(
            assignment.included,
            "critical role identity must be included"
        );
        let manifest = first
            .diagnostics
            .composition_manifest
            .as_ref()
            .expect("canonical manifest");
        let role_identity = manifest
            .included
            .iter()
            .find(|section| section.name == "role_identity")
            .expect("included assigned role identity");
        assert!(role_identity.action_id.contains("prompt-experiment"));
        assert!(role_identity.action_id.contains("role-identity-variant"));
        assert!(role_identity.action_id.contains("role-identity-experiment"));
        let diagnostics_json =
            serde_json::to_string(&first.diagnostics).expect("serialize diagnostics");
        assert!(!diagnostics_json.contains(ASSIGNED_ROLE_CONTENT));
        assert!(
            !attempt.path().join(".roko/learn/experiments.json").exists(),
            "assignment persistence must use the explicit root store path"
        );
    }

    #[test]
    fn assignment_application_error_abandons_prepared_treatment_without_trial() {
        let root = tempfile::tempdir().expect("root tempdir");
        let attempt = tempfile::tempdir().expect("attempt worktree");
        let store_path = root.path().join("experiments.json");
        save_role_identity_experiment(&store_path);
        let attempt_key = PromptAttemptKey {
            run_id: "run-invalid-assignment".into(),
            plan_id: "p".into(),
            task_id: "t".into(),
            attempt: 1,
        };
        let mut dispatch_ctx = ctx();
        dispatch_ctx.workdir = attempt.path().to_path_buf();
        dispatch_ctx.prompt_experiment = Some(PromptExperimentContext {
            attempt_key: attempt_key.clone(),
            store_path: store_path.clone(),
        });
        let prompt_ctx = PromptContext::from_task(&task(), &dispatch_ctx);
        let assembler = PromptAssembler::minimal();

        assembler
            .assemble(&task(), &prompt_ctx)
            .expect("prepare a valid assignment bucket");

        // Simulate a semantically inconsistent-but-decodable durable receipt.
        // Preparation returns the existing bucket, then application must reject
        // it and clean up the reservation without crossing the launch boundary.
        let mut persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&store_path).expect("read prepared store"))
                .expect("decode prepared store");
        let buckets = persisted["attempt_assignments"]
            .as_object_mut()
            .expect("attempt assignment buckets");
        let bucket = buckets.values_mut().next().expect("prepared bucket");
        let assignment = bucket["assignments"]
            .as_array_mut()
            .and_then(|assignments| assignments.first_mut())
            .expect("prepared assignment");
        assignment["content_hash"] = serde_json::Value::String("corrupted-hash".into());
        std::fs::write(
            &store_path,
            serde_json::to_vec_pretty(&persisted).expect("encode corrupt receipt"),
        )
        .expect("write corrupt receipt");

        let error = assembler
            .assemble(&task(), &prompt_ctx)
            .expect_err("invalid assignment must fail prompt assembly");
        assert!(error.to_string().contains("content hash"));

        let store = ExperimentStore::load_strict(&store_path).expect("load abandoned store");
        let [assignment] = store
            .assignments_for_attempt(&attempt_key)
            .expect("attempt assignment receipt")
        else {
            panic!("expected one assignment receipt");
        };
        assert_eq!(assignment.state, PromptAssignmentState::Abandoned);
        assert!(assignment.content_snapshot.is_none());
        assert_eq!(assignment.success, None);
        assert_eq!(
            store
                .get("role-identity-experiment")
                .expect("experiment")
                .stats
                .values()
                .map(|stats| stats.trials)
                .sum::<u64>(),
            0
        );
    }

    /// 4218: an explicit `vcg` config still reaches the composer, which runs
    /// density-greedy, since the VCG auction is retired.
    #[test]
    fn explicit_vcg_config_runs_density_greedy() {
        let assembler =
            PromptAssembler::minimal().with_composition_strategy(ConfigCompositionStrategy::Vcg);
        let pctx = PromptContext::from_task(&task(), &ctx());
        let prompt = assembler.assemble(&task(), &pctx).unwrap();
        let manifest = prompt
            .diagnostics
            .composition_manifest
            .expect("canonical composition manifest");

        assert_eq!(manifest.requested_strategy, CompositionStrategy::Vcg);
        assert_eq!(
            manifest.selected_strategy,
            CompositionStrategy::DensityGreedy
        );
    }

    #[test]
    fn group_context_is_membership_gated_and_not_leaked_through_neuro() {
        let temp = tempfile::tempdir().expect("tempdir");
        let now = Utc::now();
        let readable_id = GroupId::new("grp-readable");
        let hidden_id = GroupId::new("grp-hidden");
        let readable = Group {
            id: readable_id.clone(),
            name: "review-room".into(),
            description: String::new(),
            owner: "owner-a".into(),
            members: vec![GroupMember {
                agent_id: "implementer".into(),
                owner: "owner-a".into(),
                role: MemberRole::Member,
                permissions: MemberPermissions::FULL,
                joined_at: now,
            }],
            coordination: CoordinationMode::Stigmergic,
            config: GroupConfig::default(),
            created_at: now,
            updated_at: now,
        };
        let hidden = Group {
            id: hidden_id.clone(),
            name: "secret-room".into(),
            description: String::new(),
            owner: "owner-b".into(),
            members: vec![GroupMember {
                agent_id: "reviewer".into(),
                owner: "owner-b".into(),
                role: MemberRole::Member,
                permissions: MemberPermissions::FULL,
                joined_at: now,
            }],
            coordination: CoordinationMode::Stigmergic,
            config: GroupConfig::default(),
            created_at: now,
            updated_at: now,
        };
        let state = serde_json::json!({
            "version": 1,
            "groups": {
                (readable_id.as_str()): readable,
                (hidden_id.as_str()): hidden,
            },
            "pheromones": {
                (readable_id.as_str()): [{
                    "id": "visible-pheromone",
                    "pheromone": {
                        "group_id": readable_id,
                        "depositor": "implementer",
                        "signal_type": "warning",
                        "metadata": {"summary": "visible coordination signal"},
                        "deposited_at": now,
                    },
                    "balance": 0.9,
                    "last_touched_at": now,
                }],
                (hidden_id.as_str()): [{
                    "id": "hidden-pheromone",
                    "pheromone": {
                        "group_id": hidden_id,
                        "depositor": "reviewer",
                        "signal_type": "threat",
                        "metadata": {"summary": "must remain hidden"},
                        "deposited_at": now,
                    },
                    "balance": 1.0,
                    "last_touched_at": now,
                }],
            },
        });
        let group_dir = temp.path().join(".roko/groups");
        std::fs::create_dir_all(&group_dir).expect("group dir");
        std::fs::write(
            group_dir.join("state.json"),
            serde_json::to_vec_pretty(&state).expect("state json"),
        )
        .expect("write state");

        let neuro_dir = temp.path().join(".roko/neuro");
        std::fs::create_dir_all(&neuro_dir).expect("neuro dir");
        let group_entry: roko_neuro::KnowledgeEntry = serde_json::from_value(serde_json::json!({
            "id": "group-entry",
            "content": "visible wiring group knowledge",
            "confidence": 0.8,
            "tags": [format!("group:{}", readable_id)],
            "created_at": now,
        }))
        .expect("group entry");
        let public_entry: roko_neuro::KnowledgeEntry = serde_json::from_value(serde_json::json!({
            "id": "public-entry",
            "content": "public wiring knowledge to explain",
            "confidence": 0.8,
            "tags": ["wiring"],
            "created_at": now,
        }))
        .expect("public entry");
        std::fs::write(
            neuro_dir.join("knowledge.jsonl"),
            format!(
                "{}\n{}\n",
                serde_json::to_string(&group_entry).expect("group knowledge json"),
                serde_json::to_string(&public_entry).expect("public knowledge json")
            ),
        )
        .expect("write knowledge");

        let mut dispatch = ctx();
        dispatch.workdir = temp.path().to_path_buf();
        let prompt_ctx = PromptContext::from_task(&task(), &dispatch);
        let chunks = load_group_context(temp.path(), "implementer", &task());
        let rendered = chunks
            .iter()
            .map(|chunk| chunk.content.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("visible coordination signal"));
        assert!(rendered.contains("visible wiring group knowledge"));
        assert!(!rendered.contains("must remain hidden"));
        assert!(load_group_context(temp.path(), "outsider", &task()).is_empty());

        let ordinary =
            collect_neuro_knowledge(&task(), &prompt_ctx.workdir).expect("public knowledge");
        assert!(ordinary.body.contains("public wiring knowledge"));
        assert!(!ordinary.body.contains("visible wiring group knowledge"));
    }

    /// gap-a40021: group knowledge ranks by the task's topic terms, as the
    /// knowledge, playbook and episode sections do, never by its id, its role
    /// or its path pieces: an entry naming the role and `src`/`lib` gets no
    /// credit for them, and one on the task's topic outranks it.
    #[test]
    fn group_knowledge_ranks_by_topic_terms_not_ids_roles_or_paths() {
        let temp = tempfile::tempdir().expect("tempdir");
        let now = Utc::now();
        let group_id = GroupId::new("grp-topic");
        let group = Group {
            id: group_id.clone(),
            name: "topic-room".into(),
            description: String::new(),
            owner: "owner-a".into(),
            members: vec![GroupMember {
                agent_id: "implementer".into(),
                owner: "owner-a".into(),
                role: MemberRole::Member,
                permissions: MemberPermissions::FULL,
                joined_at: now,
            }],
            coordination: CoordinationMode::Stigmergic,
            config: GroupConfig::default(),
            created_at: now,
            updated_at: now,
        };
        let state = serde_json::json!({"groups": {(group_id.as_str()): group}});
        let group_dir = temp.path().join(".roko/groups");
        std::fs::create_dir_all(&group_dir).expect("group dir");
        let state = serde_json::to_vec(&state).expect("state json");
        std::fs::write(group_dir.join("state.json"), state).expect("write state");
        let entry = |id: &str, content: &str| {
            let entry = serde_json::json!({
                "id": id,
                "content": content,
                "confidence": 0.8,
                "tags": [format!("group:{group_id}")],
                "created_at": now,
            });
            format!("{entry}\n")
        };
        let neuro_dir = temp.path().join(".roko/neuro");
        std::fs::create_dir_all(&neuro_dir).expect("neuro dir");
        let lines = entry("noise", "implementer notes on t for src and lib")
            + &entry("topic", "explain the wiring first");
        std::fs::write(neuro_dir.join("knowledge.jsonl"), lines).expect("write knowledge");

        let chunks = load_group_context(temp.path(), "implementer", &task());

        let relevance = |text: &str| {
            chunks
                .iter()
                .find(|chunk| chunk.content.contains(text))
                .map(|chunk| chunk.relevance)
                .unwrap_or_else(|| panic!("no chunk holds {text}: {chunks:?}"))
        };
        // The entry's confidence alone: 0.25 + 0.8 × 0.25.
        let noise = relevance("implementer notes");
        assert!((noise - 0.45).abs() < 1e-9, "{chunks:?}");
        assert!(relevance("explain the wiring") > noise, "{chunks:?}");
    }

    /// gap-a40021: the error patterns a prompt carries are one item each,
    /// named by the pattern's key and rendered as its entry, ranked in display
    /// order. A block whose patterns are not known is one item named by its
    /// digest, and no block is no item.
    #[test]
    fn error_pattern_items_name_each_pattern_by_its_key() {
        let entries = ["1. [verify] E0425\n", "2. [verify] E0599\n"];
        let selection = ErrorPatternSelection {
            text: format!("## Prior Verify Failure Patterns\n{}", entries.concat()),
            keys: vec!["verify::E0425".to_string(), "verify::E0599".to_string()],
            entries: entries.map(String::from).to_vec(),
        };

        let items = error_pattern_items(&selection);

        let named: Vec<(&str, u32, &str)> = items
            .iter()
            .map(|item| (item.id.as_str(), item.rank, item.rendered.as_str()))
            .collect();
        assert_eq!(
            named,
            [
                ("verify::E0425", 1, entries[0]),
                ("verify::E0599", 2, entries[1]),
            ]
        );
        assert!(
            items
                .iter()
                .all(|item| item.kind == ExposureItemKind::ErrorPattern)
        );
        let unkeyed = ErrorPatternSelection {
            keys: Vec::new(),
            entries: Vec::new(),
            ..selection
        };
        let block = error_pattern_items(&unkeyed);
        assert_eq!(block.len(), 1);
        assert_eq!(block[0].id, b3_digest(unkeyed.text.as_bytes()));
        assert!(error_pattern_items(&ErrorPatternSelection::default()).is_empty());
    }

    /// Writes `entries` (id and content) to `workdir`'s knowledge store.
    fn write_knowledge(workdir: &Path, entries: &[(&str, &str)]) {
        let neuro_dir = workdir.join(".roko/neuro");
        std::fs::create_dir_all(&neuro_dir).expect("neuro dir");
        let lines = entries
            .iter()
            .map(|(id, content)| {
                let entry: roko_neuro::KnowledgeEntry = serde_json::from_value(serde_json::json!({
                    "id": id,
                    "content": content,
                    "confidence": 0.8,
                    "created_at": Utc::now(),
                }))
                .expect("knowledge entry");
                serde_json::to_string(&entry).expect("knowledge json") + "\n"
            })
            .collect::<String>();
        std::fs::write(neuro_dir.join("knowledge.jsonl"), lines).expect("write knowledge");
    }

    /// Assembles `task` in `workdir` as a plan run does, from a prompt cache
    /// loaded once.
    fn assemble_cached(task: &TaskDef, workdir: &Path) -> AssembledPrompt {
        let mut dispatch = ctx();
        dispatch.workdir = workdir.to_path_buf();
        let prompt_ctx = PromptContext::from_task(task, &dispatch);
        PromptAssembler::with_cache(Arc::new(PromptCache::load(workdir)))
            .assemble(task, &prompt_ctx)
            .expect("assemble")
    }

    /// A plan run's assembler reads knowledge from a cache loaded once
    /// (bug-86117a). The cache holds every hot entry, and each prompt carries
    /// those that share two topic words with its task, not those that share
    /// only stopwords.
    #[test]
    fn cached_prompt_surfaces_matching_durable_knowledge() {
        let temp = tempfile::tempdir().expect("tempdir");
        // The task explains "the wiring": the first entry shares "wiring" and
        // "wire", the second only "the", which a substring test also finds in
        // "other".
        write_knowledge(
            temp.path(),
            &[
                ("k-wiring", "Register new wiring for the wire table"),
                ("k-stopwords", "Keep the other notes short"),
            ],
        );
        assert_eq!(
            PromptCache::load(temp.path()).neuro_entries.len(),
            2,
            "the cache holds every hot entry"
        );
        let prompt = assemble_cached(&task(), temp.path());

        let system = &prompt.system_prompt;
        assert!(system.contains("# Neuro knowledge"), "{system}");
        assert!(
            system.contains("- [k-wiring] Register new wiring for the wire table"),
            "{system}"
        );
        assert!(!system.contains("Keep the other notes short"), "{system}");
        assert_eq!(prompt.diagnostics.knowledge_ids, ["k-wiring"]);
    }

    /// The knowledge also reaches a prompt whose domain context is longer
    /// than its conventions section. The composer's foraging pre-pass used
    /// to drop that section, and the knowledge with it (bug-4aa696).
    #[test]
    fn cached_knowledge_survives_a_long_domain_context() {
        let temp = tempfile::tempdir().expect("tempdir");
        write_knowledge(
            temp.path(),
            &[("k-wiring", "Register new wiring for the wire table")],
        );
        let mut long_task = task();
        long_task.description = Some(format!(
            "Explain the wiring. {}",
            "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(30)
        ));
        let prompt = assemble_cached(&long_task, temp.path());

        let manifest = prompt
            .diagnostics
            .composition_manifest
            .as_ref()
            .expect("composition manifest");
        let tokens = |name: &str| {
            manifest
                .included
                .iter()
                .find(|section| section.name == name)
                .map(|section| section.estimated_tokens)
        };
        let domain = tokens("domain_context").expect("domain_context is kept");
        let conventions = tokens("conventions").expect("conventions is kept");
        assert!(domain > conventions, "{domain} <= {conventions} tokens");
        assert!(
            prompt
                .system_prompt
                .contains("- [k-wiring] Register new wiring for the wire table"),
            "{}",
            prompt.system_prompt
        );
        assert_eq!(prompt.diagnostics.knowledge_ids, ["k-wiring"]);
    }

    /// Writes `entries`, knowledge entries as JSON, to `workdir`'s store.
    fn write_knowledge_json(workdir: &Path, entries: &[serde_json::Value]) {
        let neuro_dir = workdir.join(".roko/neuro");
        std::fs::create_dir_all(&neuro_dir).expect("neuro dir");
        let lines = entries
            .iter()
            .map(|entry| {
                let entry: roko_neuro::KnowledgeEntry =
                    serde_json::from_value(entry.clone()).expect("knowledge entry");
                serde_json::to_string(&entry).expect("knowledge json") + "\n"
            })
            .collect::<String>();
        std::fs::write(neuro_dir.join("knowledge.jsonl"), lines).expect("write knowledge");
    }

    /// backlog 4211 (G36): a task's id, role and path words never match
    /// knowledge. A hot entry about another plan's `T01`, tagged with another
    /// crate's file, shares only those with task `T01`, so the task's prompt
    /// has no knowledge section.
    #[test]
    fn knowledge_section_ignores_id_and_path_word_matches() {
        let temp = tempfile::tempdir().expect("tempdir");
        write_knowledge_json(
            temp.path(),
            &[serde_json::json!({
                "id": "k-other-t01",
                "content": "Implementer notes for T01: keep the crates and src tidy",
                "confidence": 0.9,
                "tags": ["crates/b/src/x.rs"],
                "created_at": Utc::now(),
            })],
        );
        let mut market = task();
        market.id = "T01".into();
        market.title = "Summarise the market close".into();
        market.description = None;
        market.acceptance = vec!["prints the closing prices".into()];
        market.files = vec!["crates/a/src/lib.rs".into()];

        let prompt = assemble_cached(&market, temp.path());
        assert!(
            !prompt.system_prompt.contains("# Neuro knowledge"),
            "{}",
            prompt.system_prompt
        );
        assert!(prompt.diagnostics.knowledge_ids.is_empty());
    }

    /// backlog 4211: a runtime success note holds no lesson, so it stays out
    /// of the prompt, while an entry with the same topic words gets in.
    #[test]
    fn knowledge_section_skips_success_notes() {
        let temp = tempfile::tempdir().expect("tempdir");
        let entry = |id: &str, content: &str, source: &str| {
            serde_json::json!({
                "id": id,
                "content": content,
                "confidence": 0.9,
                "source": source,
                "created_at": Utc::now(),
            })
        };
        write_knowledge_json(
            temp.path(),
            &[
                entry(
                    "k-success",
                    "Successful runtime episode for explain wiring passed verify[0:test]",
                    "runtime:gate_verdict",
                ),
                entry(
                    "k-lesson",
                    "Explain the wiring before editing the dispatcher",
                    "runtime:lesson",
                ),
            ],
        );

        let prompt = assemble_cached(&task(), temp.path());
        assert_eq!(prompt.diagnostics.knowledge_ids, ["k-lesson"]);
        assert!(
            !prompt.system_prompt.contains("Successful runtime episode"),
            "{}",
            prompt.system_prompt
        );
    }

    /// bug-7e0556: L-dream's default policy (`loops.toml`) withholds what a
    /// dream wrote. Three dream entries share more of the task's terms than
    /// the real lesson does, and used to take every knowledge slot; the
    /// prompt carries the lesson, and logs each dream entry as retrieved and
    /// screened out. A dream entry a run's lesson has confirmed gets in.
    #[test]
    fn dream_sourced_knowledge_is_withheld_by_default() {
        let temp = tempfile::tempdir().expect("tempdir");
        let entry = |id: &str, content: &str, source: &str, confirmations: u32| {
            serde_json::json!({
                "id": id,
                "content": content,
                "confidence": 0.9,
                "source": source,
                "confirmation_count": confirmations,
                "created_at": Utc::now(),
            })
        };
        write_knowledge_json(
            temp.path(),
            &[
                entry(
                    "k-dream-1",
                    "Dream: explain the wiring so the wire table compiles",
                    "dream",
                    0,
                ),
                entry(
                    "k-dream-2",
                    "What if the wiring compiles once the wire is explained",
                    "dream",
                    0,
                ),
                entry(
                    "k-dream-3",
                    "Merged: explain wiring, wire it, it compiles",
                    "dream-consolidation",
                    0,
                ),
                entry(
                    "k-lesson",
                    "Explain the wiring before editing the dispatcher",
                    "runtime:gate_verdict",
                    0,
                ),
                entry(
                    "k-dream-confirmed",
                    "Explain the wiring and wire the table first",
                    "dream",
                    1,
                ),
            ],
        );

        let prompt = assemble_cached(&task(), temp.path());

        let credited = &prompt.diagnostics.knowledge_ids;
        assert!(credited.contains(&"k-lesson".to_string()), "{credited:?}");
        assert!(
            credited.contains(&"k-dream-confirmed".to_string()),
            "{credited:?}"
        );
        let system = &prompt.system_prompt;
        assert!(
            system.contains("Explain the wiring before editing the dispatcher"),
            "{system}"
        );
        for id in ["k-dream-1", "k-dream-2", "k-dream-3"] {
            assert!(!credited.contains(&id.to_string()), "{id}: {credited:?}");
            assert!(!system.contains(&format!("[{id}]")), "{id}: {system}");
            let item = prompt
                .diagnostics
                .items
                .iter()
                .find(|item| item.id == id)
                .unwrap_or_else(|| panic!("{id} is logged as retrieved"));
            assert_eq!(
                (item.included, item.excluded_reason),
                (false, Some(ExcludedReason::Screened)),
                "{id}"
            );
        }
    }

    /// backlog 4212: a playbook reaches a prompt only when it shares two topic
    /// words with the task. Three proven playbooks about other work give no
    /// section, and one about the task's work gives a section with it alone.
    #[test]
    fn playbooks_without_overlap_are_not_injected() {
        let proven = |id: &str, goal: &str| {
            let mut playbook = roko_learn::playbook::Playbook::new(id, goal);
            playbook.success_count = 9;
            playbook
        };
        let mut playbooks = vec![
            proven("pb-deploy", "Deploy the service to staging"),
            proven("pb-css", "Tidy the stylesheet colours"),
            proven("pb-sql", "Index the orders table"),
        ];
        assert!(collect_playbooks_cached(&task(), &playbooks).is_none());

        playbooks.push(proven("pb-wiring", "Explain the wiring map"));
        let section = collect_playbooks_cached(&task(), &playbooks).expect("a playbooks section");
        assert_eq!(section.playbook_ids, ["pb-wiring"]);
        assert!(!section.body.contains("pb-deploy"), "{}", section.body);
    }

    /// An episode of `task_id` by the implementer on `model`, saying
    /// `summary`.
    fn episode(
        task_id: &str,
        model: &str,
        summary: Option<&str>,
    ) -> roko_learn::episode_logger::Episode {
        let mut episode = roko_learn::episode_logger::Episode::new("implementer", task_id);
        episode.model = model.to_string();
        episode.success = true;
        episode.reasoning_summary = summary.map(str::to_string);
        episode
    }

    /// backlog 4213: an episode with no summary, reflection or failure reason
    /// says nothing, so it never fills a line with "no summary recorded".
    #[test]
    fn episode_section_skips_episodes_with_nothing_to_say() {
        let episodes = [
            episode("wire-quiet", "claude-haiku-4-5", None),
            episode(
                "wire-said",
                "claude-haiku-4-5",
                Some("Explain the wiring map before editing it"),
            ),
        ];
        let section = collect_episode_knowledge_cached(&task(), &episodes).expect("episodes");
        assert!(section.body.contains("wire-said"), "{}", section.body);
        assert!(!section.body.contains("wire-quiet"), "{}", section.body);
        assert!(!section.body.contains("no summary"), "{}", section.body);
    }

    /// backlog 4213: an episode's task id, agent (the role) and model never
    /// match a task, so one that shares only those gives no section.
    #[test]
    fn episode_section_ignores_role_and_model_matches() {
        let episodes = [episode(
            "wire-and-explain",
            "wire-explain-7b",
            Some("Bumped the lockfile"),
        )];
        assert!(collect_episode_knowledge_cached(&task(), &episodes).is_none());
    }

    /// backlog 4214 (decision 4202, option A): a run's prompts come from one
    /// prompt-cache snapshot. Knowledge and an episode written after it was
    /// taken reach no later prompt of the run, and its digest stays the same;
    /// the next run's snapshot holds them.
    #[test]
    fn prompt_cache_is_one_snapshot_per_run() {
        let temp = tempfile::tempdir().expect("tempdir");
        let cache = Arc::new(PromptCache::load(temp.path()));
        let digest = cache.digest();
        let mut dispatch = ctx();
        dispatch.workdir = temp.path().to_path_buf();
        let prompt_ctx = PromptContext::from_task(&task(), &dispatch);
        let assemble = || {
            PromptAssembler::with_cache(Arc::clone(&cache))
                .assemble(&task(), &prompt_ctx)
                .expect("assemble")
        };
        let first = assemble();

        write_knowledge(
            temp.path(),
            &[("k-late", "Explain the wiring after the snapshot")],
        );
        let mut late = roko_learn::episode_logger::Episode::new("implementer", "t-late");
        late.reasoning_summary = Some("Explain the wiring after the snapshot".into());
        let episodes = roko_learn::runtime_feedback::resolve_project_episode_path(temp.path());
        std::fs::create_dir_all(episodes.parent().expect("episode dir")).expect("episode dir");
        let line = serde_json::to_string(&late).expect("episode json") + "\n";
        std::fs::write(&episodes, line).expect("write the episode");

        let second = assemble();
        assert!(
            !second.system_prompt.contains("after the snapshot"),
            "{}",
            second.system_prompt
        );
        assert_eq!(
            second.diagnostics.knowledge_ids,
            first.diagnostics.knowledge_ids
        );
        assert_eq!(cache.digest(), digest);
        let next_run = PromptCache::load(temp.path()).digest();
        assert_eq!((next_run.knowledge.count, next_run.episodes.count), (1, 1));
        assert_ne!(next_run, digest);
    }

    /// backlog 4215: a task with verify steps asks its agent to end with a
    /// `Lesson:` line, which a verified pass stores; a task without verify
    /// steps writes no knowledge, so its prompt asks for none.
    #[test]
    fn verified_task_prompt_asks_for_a_lesson_line() {
        let assembler = PromptAssembler::minimal();
        let prompt_for = |task: &TaskDef| {
            let pctx = PromptContext::from_task(task, &ctx());
            let assembled = assembler.assemble(task, &pctx).expect("assemble");
            assembled.user_prompt
        };
        let verified = prompt_for(&task());
        assert!(verified.contains(LESSON_NOTE), "{verified}");
        assert!(verified.contains("`Lesson: none`"), "{verified}");
        // bug-3b3bb6: a task that changes files is asked to say where a
        // cause outside them is, before its lesson.
        assert!(!task().files.is_empty());
        let blocked = verified.find(BLOCKED_NOTE).expect("the Blocked: note");
        assert!(blocked < verified.find(LESSON_NOTE).expect("the lesson note"));

        let mut unverified = task();
        unverified.verify.clear();
        let prompt = prompt_for(&unverified);
        assert!(!prompt.contains("Lesson:"), "{prompt}");
    }

    /// The item of `kind` and `id` in `prompt`'s diagnostics.
    fn prompt_item(
        prompt: &AssembledPrompt,
        kind: ExposureItemKind,
        id: &str,
    ) -> PromptItemDiagnostic {
        let items = &prompt.diagnostics.items;
        items
            .iter()
            .find(|item| item.kind == kind && item.id == id)
            .cloned()
            .unwrap_or_else(|| panic!("no {kind:?} item {id}: {items:#?}"))
    }

    /// An item reaches the prompt only when its section does (S01 §4.5).
    /// Knowledge entries and playbooks render into the domain context, so a
    /// token budget that drops it leaves each of them retrieved, as the id
    /// lists say, but not included, for the token budget. With room for the
    /// section, each is included with the digest of the text it rendered.
    #[test]
    fn diagnostics_mark_items_of_dropped_sections_not_included() {
        use roko_learn::telemetry::ExposureItemKind::{Knowledge, Playbook, Section};
        const CRITICAL: [&str; 3] = ["role_identity", "context_layer", "task_context"];

        let temp = tempfile::tempdir().expect("tempdir");
        // "explain", "wiring" and "wire" are topic words of the task; the
        // entry with two of them ranks below the one with three.
        write_knowledge(
            temp.path(),
            &[
                ("k-wiring", "Register new wiring for the wire table"),
                (
                    "k-explain",
                    "Explain the dispatcher wiring before you wire it",
                ),
            ],
        );
        let playbooks = temp.path().join(".roko/learn/playbooks");
        std::fs::create_dir_all(&playbooks).expect("playbook dir");
        let playbook =
            roko_learn::playbook::Playbook::new("pb-wiring", "Wire the dispatcher wiring");
        let json = serde_json::to_string(&playbook).expect("playbook json");
        std::fs::write(playbooks.join("pb-wiring.json"), json).expect("write playbook");
        let cache = Arc::new(PromptCache::load(temp.path()));
        let mut dispatch = ctx();
        dispatch.workdir = temp.path().to_path_buf();
        let prompt_ctx = PromptContext::from_task(&task(), &dispatch);

        let roomy = PromptAssembler::with_cache(Arc::clone(&cache))
            .assemble(&task(), &prompt_ctx)
            .expect("assemble");
        let line = "- pb-wiring: Wire the dispatcher wiring (successes 0, failures 0)\n";
        assert!(
            roomy.system_prompt.contains(line),
            "{}",
            roomy.system_prompt
        );
        let kept = prompt_item(&roomy, Playbook, "pb-wiring");
        assert!(kept.included, "{kept:?}");
        assert_eq!(kept.excluded_reason, None);
        assert_eq!(kept.section, "domain_context");
        assert_eq!(kept.rendered_sha256, sha256_hex(line));
        assert!(kept.tokens > 0);
        let explain = prompt_item(&roomy, Knowledge, "k-explain");
        let wiring = prompt_item(&roomy, Knowledge, "k-wiring");
        assert!(explain.included && wiring.included);
        assert_eq!((explain.rank, explain.score), (Some(1), Some(3.0)));
        assert_eq!((wiring.rank, wiring.score), (Some(2), Some(2.0)));
        assert_ne!(explain.rendered_sha256, wiring.rendered_sha256);
        assert!(prompt_item(&roomy, Section, "domain_context").included);

        // Room for the critical sections alone: the domain context drops.
        let manifest = roomy
            .diagnostics
            .composition_manifest
            .as_ref()
            .expect("composition manifest");
        let critical: usize = manifest
            .included
            .iter()
            .filter(|section| CRITICAL.contains(&section.name.as_str()))
            .map(|section| section.estimated_tokens)
            .sum();
        let budget = u32::try_from(critical).expect("a token count");
        let tight = PromptAssembler::with_cache(cache)
            .with_token_budget(budget)
            .assemble(&task(), &prompt_ctx)
            .expect("the critical sections fit");
        let dropped = &tight.diagnostics.dropped_sections;
        assert!(
            dropped.iter().any(|name| name == "domain_context"),
            "{dropped:?}"
        );
        assert!(!tight.system_prompt.contains("pb-wiring"));
        for (kind, id) in [
            (Knowledge, "k-explain"),
            (Knowledge, "k-wiring"),
            (Playbook, "pb-wiring"),
        ] {
            let item = prompt_item(&tight, kind, id);
            assert!(!item.included, "{item:?}");
            assert_eq!(item.excluded_reason, Some(ExcludedReason::TokenBudget));
            assert_eq!(item.section, "domain_context");
        }
        assert_eq!(
            tight.diagnostics.knowledge_ids, roomy.diagnostics.knowledge_ids,
            "the id lists name what was retrieved"
        );
        assert_eq!(tight.diagnostics.playbook_ids, ["pb-wiring"]);
        let section = prompt_item(&tight, Section, "domain_context");
        assert_eq!(
            (section.included, section.excluded_reason),
            (false, Some(ExcludedReason::TokenBudget))
        );
        assert!(prompt_item(&tight, Section, "task_context").included);
    }

    /// S02 L7 (decision 4115): when the attempt's arm set withholds L-know,
    /// the knowledge source still retrieves, but the prompt has no
    /// `# Neuro knowledge` section, the diagnostics list the entry as
    /// withheld, and learners credit none of it; L-play's learned arm keeps
    /// the playbook. The knowledge arm the decision rows carry is the default
    /// one, at its propensity (1 − g)·h. Maximize mode withholds nothing.
    #[test]
    fn withhold_arm_omits_sections_and_logs_propensity() {
        use roko_learn::loop_audit::Registry;
        use roko_learn::loop_audit::arm_set::{ArmDraws, ArmMode};
        use roko_learn::telemetry::ExposureItemKind::{Knowledge, Playbook};
        use roko_learn::telemetry::{Arm, AttemptKey};

        let temp = tempfile::tempdir().expect("tempdir");
        write_knowledge(
            temp.path(),
            &[(
                "k-explain",
                "Explain the dispatcher wiring before you wire it",
            )],
        );
        let playbooks = temp.path().join(".roko/learn/playbooks");
        std::fs::create_dir_all(&playbooks).expect("playbook dir");
        let playbook =
            roko_learn::playbook::Playbook::new("pb-wiring", "Wire the dispatcher wiring");
        let json = serde_json::to_string(&playbook).expect("playbook json");
        std::fs::write(playbooks.join("pb-wiring.json"), json).expect("write playbook");
        let cache = Arc::new(PromptCache::load(temp.path()));
        let loops = Registry::embedded().expect("the embedded loop registry");
        let draws = ArmDraws::new(0, "2026-10-03");
        let arms_of = |mode: &ArmMode, index: usize| {
            let key = AttemptKey::new("withhold", "p", format!("t{index}"), 1);
            ArmSet::assign(&key, &loops, mode, &draws)
        };
        let assemble = |arms: ArmSet| {
            let mut dispatch = ctx();
            dispatch.workdir = temp.path().to_path_buf();
            dispatch.arm_set = Some(Arc::new(arms));
            let prompt_ctx = PromptContext::from_task(&task(), &dispatch);
            PromptAssembler::with_cache(Arc::clone(&cache))
                .assemble(&task(), &prompt_ctx)
                .expect("assemble")
        };

        // A chain that withholds knowledge and keeps playbooks, and whose
        // prompts keep every section.
        let withheld = (0..1_000)
            .map(|index| arms_of(&ArmMode::Normal, index))
            .find(|arms| {
                arms.takes_default("knowledge")
                    && !arms.takes_default("playbooks")
                    && arms.takes_default("sections")
            })
            .expect("a chain that withholds knowledge alone");
        let knowledge = withheld.get("knowledge").expect("the knowledge arm");
        assert_eq!(knowledge.arm, Arm::Default);
        assert!((knowledge.h - 0.2).abs() < 1e-12, "{knowledge:?}");
        let p = (1.0 - knowledge.g) * knowledge.h;
        assert!((knowledge.propensity - p).abs() < 1e-12, "{knowledge:?}");

        let prompt = assemble(withheld);
        let system = &prompt.system_prompt;
        assert!(!system.contains("# Neuro knowledge"), "{system}");
        let item = prompt_item(&prompt, Knowledge, "k-explain");
        let reason = Some(ExcludedReason::WithheldArm);
        assert_eq!((item.included, item.excluded_reason), (false, reason));
        assert!(prompt.diagnostics.knowledge_ids.is_empty(), "no credit");
        assert!(prompt_item(&prompt, Playbook, "pb-wiring").included);
        assert_eq!(prompt.diagnostics.playbook_ids, ["pb-wiring"]);

        // Maximize mode withholds nothing.
        let prompt = assemble(arms_of(&ArmMode::Maximize, 0));
        assert!(prompt.system_prompt.contains("# Neuro knowledge"));
        assert!(prompt_item(&prompt, Knowledge, "k-explain").included);
        assert_eq!(prompt.diagnostics.knowledge_ids, ["k-explain"]);
    }

    /// S02 L9 (backlog 4123): over 10,000 chains on the section bandit's
    /// learned arm, no pinned section, built in or `[sections] pinned`, is
    /// ever offered to the bandit, so none is ever left out, and a droppable
    /// section at p_ex = 0.2 is left out about a fifth of the time. A prompt
    /// whose draw leaves `conventions` out lacks its text and logs it as
    /// `bandit_excluded`, with the draw's propensity, while the pinned
    /// sections stay; maximize mode and the default arm leave nothing out.
    #[test]
    fn pinned_sections_never_excluded() {
        use roko_compose::SectionPriority;
        use roko_learn::loop_audit::Registry;
        use roko_learn::loop_audit::arm_set::{ArmDraws, ArmMode};
        use roko_learn::section_effect::SECTION_EXCLUSION_CAP_EARLY;
        use roko_learn::telemetry::ExposureItemKind::Section;
        use roko_learn::telemetry::{Arm, AttemptKey};

        const CHAINS: u32 = 10_000;
        let loops = Registry::embedded().expect("the embedded loop registry");
        let draws = ArmDraws::new(0, "2026-10-03");
        let arms_of = |mode: &ArmMode, index: u32| {
            let key = AttemptKey::new("pinned", "p", format!("t{index}"), 1);
            ArmSet::assign(&key, &loops, mode, &draws)
        };
        let learned = ArmMode::Forced(BTreeMap::from([("sections".to_string(), Arm::Learned)]));

        // Every built-in pinned section and three droppable ones, in their
        // bands; `[sections] pinned` names one of the three.
        let bands = [
            ("role_identity", SectionPriority::Critical),
            ("task_context", SectionPriority::Critical),
            ("context_layer", SectionPriority::Critical),
            ("gate_feedback", SectionPriority::High),
            ("tool_instructions", SectionPriority::Normal),
            ("anti_patterns", SectionPriority::Normal),
            ("conventions", SectionPriority::High),
            ("domain_context", SectionPriority::High),
            ("tool_hints", SectionPriority::Low),
        ];
        let sections: Vec<CanonicalPromptSection> = bands
            .into_iter()
            .map(|(name, band)| CanonicalPromptSection::new(name, name).with_priority(band))
            .collect();
        let pinned = ["domain_context".to_string()];
        let (bandit, cap) = (SectionBandit::default(), SECTION_EXCLUSION_CAP_EARLY);
        let mut left_out = 0_u32;
        for index in 0..CHAINS {
            let arms = arms_of(&learned, index);
            let assignment = section_draw(Some(&arms)).expect("the learned arm draws");
            let decisions = draw_sections(&bandit, assignment, &sections, &pinned);
            let drawn: Vec<&str> = decisions
                .iter()
                .map(|decision| decision.section.as_str())
                .collect();
            assert_eq!(drawn, ["conventions", "tool_hints"], "pinned never draw");
            for decision in &decisions {
                assert!(decision.p_exclude <= cap, "{decision:?}");
            }
            left_out += u32::from(decisions[0].excluded);
        }
        let share = f64::from(left_out) / f64::from(CHAINS);
        assert!((0.18..0.22).contains(&share), "left out {share}");

        // A prompt whose draw leaves `conventions` out.
        let temp = tempfile::tempdir().expect("tempdir");
        let mut dispatch = ctx();
        dispatch.workdir = temp.path().to_path_buf();
        let assembler = PromptAssembler::minimal();
        let mut prompt_ctx = PromptContext::from_task(&task(), &dispatch);
        let mut assemble = |arms: ArmSet| {
            prompt_ctx.arm_set = Some(Arc::new(arms));
            assembler.assemble(&task(), &prompt_ctx).expect("assemble")
        };
        let prompt = (0..200)
            .map(|index| assemble(arms_of(&learned, index)))
            .find(|prompt| {
                prompt
                    .diagnostics
                    .section_decisions
                    .iter()
                    .any(|decision| decision.section == "conventions" && decision.excluded)
            })
            .expect("a chain that leaves conventions out");
        let system = &prompt.system_prompt;
        assert!(!system.contains("Keep changes minimal"), "{system}");
        let item = prompt_item(&prompt, Section, "conventions");
        let reason = Some(ExcludedReason::BanditExcluded);
        assert_eq!((item.included, item.excluded_reason), (false, reason));
        for name in ["role_identity", "task_context", "context_layer"] {
            assert!(prompt_item(&prompt, Section, name).included, "{name}");
        }
        let decision = prompt
            .diagnostics
            .section_decisions
            .iter()
            .find(|decision| decision.section == "conventions")
            .expect("the conventions draw");
        assert!(decision.p_exclude <= cap, "{decision:?}");
        assert!((decision.propensity - decision.p_exclude).abs() < 1e-12);

        // Maximize mode, and the bandit's default arm, leave nothing out.
        // On the default arm the bandit still draws, and the diagnostics
        // keep its draws as its proposal (gap-6f31c3): one that would leave
        // `conventions` out leaves the prompt whole.
        let prompt = assemble(arms_of(&ArmMode::Maximize, 0));
        assert!(prompt.diagnostics.section_decisions.is_empty());
        assert!(prompt.diagnostics.section_proposals.is_empty());
        assert!(prompt.system_prompt.contains("Keep changes minimal"));
        let proposed = |prompt: &AssembledPrompt| -> (Vec<String>, bool) {
            let proposals = &prompt.diagnostics.section_proposals;
            let drawn = proposals.iter().map(|draw| draw.section.clone()).collect();
            let left_out = proposals
                .iter()
                .any(|draw| draw.section == "conventions" && draw.excluded);
            (drawn, left_out)
        };
        let prompt = (0..1_000)
            .map(|index| arms_of(&ArmMode::Normal, index))
            .filter(|arms| arms.takes_default("sections"))
            .map(&mut assemble)
            .find(|prompt| proposed(prompt).1)
            .expect("a default-arm chain whose bandit proposes leaving conventions out");
        assert!(prompt.diagnostics.section_decisions.is_empty());
        let drawn = proposed(&prompt).0;
        assert!(
            drawn.iter().any(|section| section == "conventions"),
            "{drawn:?}"
        );
        assert!(prompt.system_prompt.contains("Keep changes minimal"));
        let item = prompt_item(&prompt, Section, "conventions");
        assert_eq!((item.included, item.excluded_reason), (true, None));
    }

    #[test]
    fn retry_attempt_renders_gate_feedback() {
        let assembler = PromptAssembler::minimal();
        let mut c = ctx();
        c.attempt = 1;
        c.gate_feedback = Some(GateFeedback {
            compile_errors: vec!["E0432: unresolved import".into()],
            test_failures: vec!["mod::test_foo: assertion failed".into()],
            clippy_warnings: vec![],
            raw_output: "...".into(),
            diagnosis: Some("The import path moved to crate::dispatch.".into()),
            kept: None,
        });
        let pctx = PromptContext::from_task(&task(), &c);
        let p = assembler.assemble(&task(), &pctx).unwrap();
        // Gate feedback is rendered into the context_layer by build_runner_context.
        assert!(
            p.system_prompt.contains("# Previous attempt feedback"),
            "retry should contain gate feedback header"
        );
        assert!(
            p.system_prompt
                .contains("## Diagnosis\nThe import path moved to crate::dispatch."),
            "retry should lead with the diagnosis even when errors are structured"
        );
        assert!(
            p.system_prompt.contains("E0432"),
            "retry should contain compile error"
        );
        assert!(
            p.system_prompt.contains("mod::test_foo"),
            "retry should contain test failure"
        );
    }

    /// bug-59ed90: a failed test step's output reaches the retry, even when a
    /// line of it (the step's `fail_msg`, a pytest summary) reads as a failing
    /// test; compile errors stay on their own.
    #[test]
    fn retry_prompt_keeps_a_failed_tests_output() {
        let unittest = "verify[1:test] (`python3 -m unittest tests.test_cli`): the new flag \
             tests failed\n\
             FAIL: test_json_flag_for_stdin (tests.test_cli.CliTests.test_json_flag_for_stdin)\n\
             Traceback (most recent call last):\n\
             AssertionError: {'count': 1} != {'count': 3}\n\
             Ran 8 tests in 0.003s\n\
             FAILED (failures=1)";
        let pytest = "verify[1:test] (`pytest tests/test_cli.py`): exit code: 1\n\
             >       assert counts == {\"a.txt\": 3}\n\
             E       AssertionError: assert {'a.txt': 1} == {'a.txt': 3}\n\
             FAILED tests/test_cli.py::test_json_files - AssertionError: assert {'a.txt': 1}";
        for (raw, cause) in [
            (unittest, "AssertionError: {'count': 1} != {'count': 3}"),
            (
                pytest,
                "E       AssertionError: assert {'a.txt': 1} == {'a.txt': 3}",
            ),
        ] {
            let feedback = GateFeedback::from_raw(raw).expect("feedback");
            assert!(!feedback.test_failures.is_empty(), "{feedback:?}");
            let rendered = render_gate_feedback(&feedback);
            assert!(rendered.contains("\n\n## Raw gate output"), "{rendered}");
            assert!(rendered.contains(cause), "{rendered}");
        }

        let compile = GateFeedback::from_raw(
            "verify[0:compile] (`cargo check`): exit code: 101\n\
             error[E0425]: cannot find value `x` in this scope\n --> src/lib.rs:3:5",
        )
        .expect("feedback");
        let rendered = render_gate_feedback(&compile);
        assert!(rendered.contains("## Compile errors"), "{rendered}");
        assert!(!rendered.contains("## Raw gate output"), "{rendered}");
    }

    /// gap-0cfa36 (Undertow phase 2, run 82b7e069): a failing doctest step's
    /// failing tests are its failed checks, each with the values it saw, not
    /// doctest's summary lines; Catch2's checks carry their expansion.
    #[test]
    fn doctest_failures_name_the_failing_checks() {
        let doctest = "verify[0:test] (`tools/spec.sh 2 output`): exit code: 1\n\
             [doctest] run with \"--help\" for options\n\
             ===============================================================================\n\
             /x/tests/spec/p2/output_test.cpp:117:\n\
             TEST CASE:  P2.04 the output stage keeps the level below full scale\n\n\
             /x/tests/spec/p2/output_test.cpp:125: ERROR: CHECK( low >= 0.98 ) is NOT correct!\n\
             \x20 values: CHECK( 0.975951 >= 0.98 )\n\n\
             /x/tests/spec/p2/output_test.cpp:125: ERROR: CHECK( low >= 0.98 ) is NOT correct!\n\
             \x20 values: CHECK( 0.975951 >= 0.98 )\n\n\
             ===============================================================================\n\
             [doctest] test cases: 2 | 1 passed | 1 failed | 0 skipped\n\
             [doctest] assertions: 19 | 15 passed | 4 failed |\n\
             [doctest] Status: FAILURE!";

        let feedback = GateFeedback::from_raw(doctest).expect("feedback");

        assert_eq!(
            feedback.test_failures,
            [
                "TEST CASE:  P2.04 the output stage keeps the level below full scale",
                "/x/tests/spec/p2/output_test.cpp:125: ERROR: CHECK( low >= 0.98 ) is NOT correct! \
                 (values: CHECK( 0.975951 >= 0.98 ))",
            ]
        );
        let catch2 = "/src/layout_test.cpp:15: FAILED:\n  REQUIRE( found != nullptr )\n\
             with expansion:\n  nullptr != nullptr\n";
        let feedback = GateFeedback::from_raw(catch2).expect("feedback");
        assert_eq!(
            feedback.test_failures,
            [
                "/src/layout_test.cpp:15: FAILED: (REQUIRE( found != nullptr ), with expansion: \
                 nullptr != nullptr)"
            ]
        );
    }

    /// gap-c8bfc8: QuickReviewer and AutoFixer get no cross-plan context, yet
    /// their prompt still carries the task's verify commands and, on a retry,
    /// the failing gate's feedback, and none of the rest of the runner context.
    #[test]
    fn quick_reviewer_prompt_includes_verify_commands_and_gate_feedback() {
        let assembler = PromptAssembler::minimal();
        for role in ["quick-reviewer", "auto-fixer"] {
            let mut c = ctx();
            c.role = role.into();
            c.attempt = 1;
            c.gate_feedback = Some(GateFeedback {
                compile_errors: vec!["E0432: unresolved import".into()],
                test_failures: vec![],
                clippy_warnings: vec![],
                raw_output: "...".into(),
                diagnosis: Some("The import path moved to crate::dispatch.".into()),
                kept: None,
            });
            let pctx = PromptContext::from_task(&task(), &c);
            let system = assembler.assemble(&task(), &pctx).unwrap().system_prompt;
            assert!(
                system.contains("# Verify\nAfter editing, run:\n- `cargo test`"),
                "{role}: {system}"
            );
            assert!(
                system.contains("# Previous attempt feedback"),
                "{role}: {system}"
            );
            assert!(system.contains("E0432"), "{role}: {system}");
            assert!(!system.contains("# Files in scope"), "{role}: {system}");
        }

        // The implementer keeps the whole runner context.
        let pctx = PromptContext::from_task(&task(), &ctx());
        let system = assembler.assemble(&task(), &pctx).unwrap().system_prompt;
        assert!(system.contains("# Files in scope"), "{system}");
    }

    #[test]
    fn token_budget_rejects_critical_sections_that_cannot_fit() {
        // Critical sections are never silently truncated or dropped. An
        // impossible budget must stop dispatch instead of claiming a prompt
        // was assembled within the configured limit.
        let assembler = PromptAssembler::new().with_token_budget(40);
        let mut t = task();
        t.acceptance = vec!["a very long acceptance criterion that takes many tokens".into()];
        let pctx = PromptContext::from_task(&t, &ctx());
        let error = assembler
            .assemble(&t, &pctx)
            .expect_err("critical prompt sections exceed the budget");
        assert!(
            matches!(error, RunnerDispatchError::PromptAssembly(message) if message.contains("budget exceeded")),
            "the canonical composer must surface its budget failure"
        );
    }

    #[test]
    fn empty_optional_sections_omitted_cleanly() {
        let assembler = PromptAssembler::minimal();
        let mut t = task();
        t.files = vec![];
        t.acceptance = vec![];
        t.verify = vec![];
        t.allowed_tools = None;
        let pctx = PromptContext::from_task(&t, &ctx());
        let p = assembler.assemble(&t, &pctx).unwrap();
        assert!(!p.system_prompt.contains("# Files in scope"));
        assert!(!p.system_prompt.contains("# Acceptance"));
        assert!(!p.system_prompt.contains("# Verify"));
        assert!(!p.system_prompt.contains("# Allowed tools"));
        assert_eq!(p.tool_allowlist, None);
    }

    /// gap-0f3980: a task's specification hints and `context_files` reach
    /// the prompt its agent gets.
    #[test]
    fn task_hints_reach_the_user_prompt() {
        let assembler = PromptAssembler::minimal();
        let t = crate::task_parser::TasksFile::parse_str(
            r#"
[meta]
plan = "p"

[[task]]
id = "t"
title = "Wire it up"
role = "implementer"
context_files = ["src/hints.rs"]
formulas = ["retries = 2 * (k + 1) - 1"]
"#,
        )
        .expect("parse")
        .tasks
        .remove(0);
        // Dispatch refuses a context file that does not exist.
        let workdir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(workdir.path().join("src")).expect("src dir");
        std::fs::write(workdir.path().join("src/hints.rs"), "// hints\n").expect("context file");
        let mut dispatch_ctx = ctx();
        dispatch_ctx.workdir = workdir.path().to_path_buf();
        let p = assembler
            .assemble(&t, &PromptContext::from_task(&t, &dispatch_ctx))
            .unwrap();
        assert!(
            p.user_prompt
                .contains("## Task Context\n- Read `src/hints.rs`: context\n"),
            "{}",
            p.user_prompt
        );
        assert!(
            p.user_prompt
                .contains("## Specification\n### Formulas\n- retries = 2 * (k + 1) - 1\n"),
            "{}",
            p.user_prompt
        );

        let plain = assembler
            .assemble(&task(), &PromptContext::from_task(&task(), &ctx()))
            .unwrap();
        assert!(!plain.user_prompt.contains("## Specification"));
    }

    /// 3207: a task's TSS v1 fields reach its prompt: the goal, non-goals and
    /// assumptions, the hidden-test hook without its suite, and the criteria
    /// each verify step covers.
    #[test]
    fn tss_v1_fields_reach_the_user_prompt() {
        let t = crate::task_parser::TasksFile::parse_str(
            r#"
[meta]
plan = "p"

[[task]]
id = "t"
title = "Wire it up"
role = "implementer"
goal = "`roko plan validate` prints PLAN_043 for an unknown key."
non_goals = ["Do not change the parser"]
assumptions = ["A warning is enough"]
acceptance = ["AC1: an unknown key prints PLAN_043"]

[task.hidden]
suite = "suite-17"
interface = ["crates/roko-cli/src/plan_validate.rs::validate_tasks_file"]
properties = ["nested tables"]

[[task.verify]]
phase = "test"
command = "cargo test -p roko-cli plan_validate"
covers = ["AC1"]
"#,
        )
        .expect("parse")
        .tasks
        .remove(0);
        let p = PromptAssembler::minimal()
            .assemble(&t, &PromptContext::from_task(&t, &ctx()))
            .unwrap();
        for section in [
            "\n## Goal\n`roko plan validate` prints PLAN_043 for an unknown key.\n",
            "\n## Non-goals\n- Do not change the parser\n",
            "\n## Assumptions\n- A warning is enough\n",
            "- Interface: `crates/roko-cli/src/plan_validate.rs::validate_tasks_file`\n",
            "- Property: nested tables\n",
            "- cargo test -p roko-cli plan_validate (covers AC1)\n",
        ] {
            assert!(
                p.user_prompt.contains(section),
                "{section:?} missing: {}",
                p.user_prompt
            );
        }
        assert!(!p.user_prompt.contains("suite-17"), "{}", p.user_prompt);

        let plain = PromptAssembler::minimal()
            .assemble(&task(), &PromptContext::from_task(&task(), &ctx()))
            .unwrap();
        for heading in ["## Goal", "## Non-goals", "## Assumptions", "## Hidden"] {
            assert!(
                !plain.user_prompt.contains(heading),
                "{heading} in a task without TSS v1 fields: {}",
                plain.user_prompt
            );
        }
        assert!(
            !plain.user_prompt.contains("(covers"),
            "{}",
            plain.user_prompt
        );
    }

    /// gap-d6fd85: a plan's `brief.md` reaches its tasks' prompts.
    #[test]
    fn plan_brief_reaches_the_prompt() {
        let workdir = tempfile::tempdir().expect("tempdir");
        let plan_dir = workdir.path().join("plans/p");
        std::fs::create_dir_all(&plan_dir).expect("plan dir");
        std::fs::write(plan_dir.join("brief.md"), "# Plan brief: `p`\n").expect("brief");
        let mut dispatch_ctx = ctx();
        dispatch_ctx.workdir = workdir.path().to_path_buf();

        let pctx = PromptContext::from_task(&task(), &dispatch_ctx);
        let context = build_runner_context(&task(), &pctx);

        assert_eq!(pctx.plan_brief, "# Plan brief: `p`\n");
        assert!(
            context.contains("# Plan Brief\n# Plan brief: `p`"),
            "{context}"
        );
    }

    /// gap-c09fc7: an agent hears which other plans run in its working tree
    /// and what they write.
    #[test]
    fn prompt_names_concurrent_plans() {
        let mut dispatch_ctx = ctx();
        let areas = vec!["crates/roko-serve".to_string(), "web/src".to_string()];
        dispatch_ctx.concurrent_plans = vec![("portal-api".to_string(), areas)];
        let pctx = PromptContext::from_task(&task(), &dispatch_ctx);
        let context = build_runner_context(&task(), &pctx);
        assert!(
            context.contains("# Plans Running Beside This One"),
            "{context}"
        );
        assert!(
            context.contains("- `portal-api`: crates/roko-serve, web/src\n"),
            "{context}"
        );

        let alone = PromptContext::from_task(&task(), &ctx());
        let context = build_runner_context(&task(), &alone);
        assert!(!context.contains("# Plans Running Beside This One"));
    }

    /// gap-9d7381: an agent whose checkout holds warm build trees
    /// (gap-6754ab) is told to build in them, not delete or reconfigure
    /// them; one whose checkout holds none hears nothing of them.
    #[test]
    fn a_checkout_with_warm_build_trees_is_told_to_keep_them() {
        let mut dispatch_ctx = ctx();
        let trees = vec!["build/core".to_string(), "build/plugin".to_string()];
        dispatch_ctx.warm_build_trees = trees;
        let pctx = PromptContext::from_task(&task(), &dispatch_ctx);
        let context = build_runner_context(&task(), &pctx);
        assert!(
            context.contains(
                "# Prebuilt build trees\n`build/core` and `build/plugin` are already built in \
                 this checkout: build in them incrementally, and don't delete them or \
                 reconfigure them from scratch (`rm -rf`, `cmake --fresh`), which rebuilds \
                 everything."
            ),
            "{context}"
        );
        // A role without plan context builds too, and hears it as well.
        let minimal = minimal_runner_context(&pctx);
        assert!(minimal.contains("# Prebuilt build trees\n"), "{minimal}");

        dispatch_ctx.warm_build_trees = vec!["build/plugin".to_string()];
        let one = PromptContext::from_task(&task(), &dispatch_ctx);
        let context = build_runner_context(&task(), &one);
        assert!(
            context.contains(
                "`build/plugin` is already built in this checkout: build in it incrementally, \
                 and don't delete it or reconfigure it from scratch"
            ),
            "{context}"
        );

        let none = PromptContext::from_task(&task(), &ctx());
        let context = build_runner_context(&task(), &none);
        assert!(!context.contains("# Prebuilt build trees"), "{context}");
        assert!(!context.contains("already built"), "{context}");
        let minimal = minimal_runner_context(&none);
        assert!(!minimal.contains("# Prebuilt build trees"), "{minimal}");
    }

    /// gap-404fdb: the context-depth hints shape the prompt. `skills` brings
    /// in each named skill from the skill library, `research_before_edit` asks
    /// for research first, and `context_weight` scales the plan context:
    /// `slim` drops it and `deep` takes twice as much.
    #[test]
    fn context_depth_hints_shape_the_prompt() {
        let workdir = tempfile::tempdir().expect("tempdir");
        let root = workdir.path();
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            let dir = path.parent().expect("parent");
            std::fs::create_dir_all(dir).expect("create dir");
            std::fs::write(path, text).expect("write fixture");
        };
        let padding = "x".repeat(3 * TASKS_TOML_LIMIT / 2);
        write(
            "plans/p/tasks.toml",
            &format!("[meta]\nplan = \"p\"\n# {padding}\n"),
        );
        write(
            ".roko/learn/skills.json",
            r#"[{"name": "serde", "summary": "Derive serde traits.",
                 "prompt_template": "Default optional keys."}]"#,
        );
        let mut dispatch_ctx = ctx();
        dispatch_ctx.workdir = root.to_path_buf();
        let assembler = PromptAssembler::minimal();
        let prompt = |hints: &str| {
            let task = crate::task_parser::TasksFile::parse_str(&format!(
                "[meta]\nplan = \"p\"\n\n[[task]]\nid = \"t\"\ntitle = \"Wire it up\"\n\
                 role = \"implementer\"\n{hints}"
            ))
            .expect("parse")
            .tasks
            .remove(0);
            let context = PromptContext::from_task(&task, &dispatch_ctx);
            let assembled = assembler.assemble(&task, &context).expect("assemble");
            (context, assembled.user_prompt)
        };

        let (plain, plain_prompt) = prompt("");
        assert!(
            plain.tasks_toml.ends_with("[truncated]"),
            "{}",
            plain.tasks_toml
        );
        assert!(!plain_prompt.contains("## Skills"), "{plain_prompt}");
        assert!(
            !plain_prompt.contains("## Before You Edit"),
            "{plain_prompt}"
        );

        let (_, hinted_prompt) =
            prompt("skills = [\"serde\", \"tokio\"]\nresearch_before_edit = true\n");
        let skills = "## Skills\n### serde\nDerive serde traits.\n\n\
                      Default optional keys.\n- tokio\n";
        assert!(hinted_prompt.contains(skills), "{hinted_prompt}");
        assert!(
            hinted_prompt.contains(RESEARCH_BEFORE_EDIT_NOTE),
            "{hinted_prompt}"
        );

        let (slim, _) = prompt("context_weight = \"slim\"\n");
        assert!(slim.tasks_toml.is_empty(), "{}", slim.tasks_toml);
        assert!(slim.workspace_map.is_empty(), "{}", slim.workspace_map);

        let (deep, _) = prompt("context_weight = \"deep\"\n");
        assert!(
            deep.tasks_toml.ends_with(&format!("{padding}\n")),
            "the whole tasks.toml"
        );
    }

    /// bug-19ae56: a plan's `[meta] skip_enrichment` reaches the prompt
    /// through its dispatch context. A task that loads every enrichment
    /// section without it (no bounded-context policy, its usual
    /// `context_weight`) loads none with it set.
    #[test]
    fn task_meta_skip_enrichment_suppresses_prompt_builder_sections() {
        let workdir = tempfile::tempdir().expect("tempdir");
        let root = workdir.path();
        let plan_dir = root.join("plans/p");
        std::fs::create_dir_all(&plan_dir).expect("create the plan directory");
        let tasks = "[meta]\nplan = \"p\"\nskip_enrichment = true\n";
        std::fs::write(plan_dir.join("tasks.toml"), tasks).expect("write tasks.toml");
        let brief = plan_dir.join(crate::plan_brief::BRIEF_FILE);
        std::fs::write(brief, "# Brief\nThe plan.\n").expect("write the brief");
        let mut dispatch_ctx = ctx();
        dispatch_ctx.workdir = root.to_path_buf();
        dispatch_ctx.cached_workspace_map = "crates/roko-cli/src/main.rs\n".to_string();
        dispatch_ctx.cached_workspace_context = "- roko-cli: The CLI\n".to_string();
        let sections = |context: &PromptContext| {
            [
                ("workspace map", context.workspace_map.clone()),
                ("tasks.toml", context.tasks_toml.clone()),
                ("workspace context", context.workspace_context.clone()),
                ("plan brief", context.plan_brief.clone()),
            ]
        };

        let enriched = PromptContext::from_task(&task(), &dispatch_ctx);
        for (section, text) in sections(&enriched) {
            assert!(!text.is_empty(), "the {section} loads without the flag");
        }
        dispatch_ctx.skip_enrichment = true;
        let skipped = PromptContext::from_task(&task(), &dispatch_ctx);
        for (section, text) in sections(&skipped) {
            assert!(text.is_empty(), "the {section} loads with the flag: {text}");
        }
    }

    #[test]
    fn workspace_context_included_when_present() {
        let assembler = PromptAssembler::minimal();
        let mut pctx = PromptContext::from_task(&task(), &ctx());
        pctx.workspace_context =
            "# Workspace context\nBranch: `main`\n- roko-core: Core types\n".to_string();
        let p = assembler.assemble(&task(), &pctx).unwrap();
        assert!(
            p.system_prompt.contains("# Workspace context"),
            "workspace context should appear in system_prompt via context_layer"
        );
        assert!(
            p.system_prompt.contains("Branch: `main`"),
            "workspace branch should appear in system_prompt"
        );
        // The section is embedded in context_layer, not as a standalone section name.
        // diagnostics.included_sections reflects source sections (knowledge, playbooks).
        // The system_prompt content is what matters here.
    }

    /// backlog 3110: inside an attempt worktree the prompt's workspace
    /// context names the attempt's branch and lists none of the operator
    /// checkout's changes, though the run cached its crate descriptions from
    /// the operator checkout.
    #[test]
    fn workspace_context_reports_attempt_branch() {
        let temp = tempfile::tempdir().expect("tempdir");
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(repo.join("crates/demo")).expect("crate dir");
        std::fs::write(
            repo.join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\ndescription = \"A demo crate\"\n",
        )
        .expect("crate manifest");
        let git = |dir: &Path, args: &[&str]| {
            let status = std::process::Command::new("git")
                .current_dir(dir)
                .args(args)
                .status()
                .expect("run git");
            assert!(status.success(), "git {args:?}");
        };
        git(&repo, &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("user.email", "operator@example.test"),
            ("user.name", "Operator"),
            ("commit.gpgsign", "false"),
        ] {
            git(&repo, &["config", key, value]);
        }
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "fixture"]);
        std::fs::write(repo.join("operator-edit.txt"), "dirty\n").expect("dirty file");
        let attempt = temp.path().join("attempt");
        let attempt_path = attempt.to_str().expect("a UTF-8 path");
        let branch = "roko/attempt/x";
        git(&repo, &["worktree", "add", "-b", branch, attempt_path]);

        let cached = generate_workspace_context_pub(&repo);
        assert!(cached.contains("- demo: A demo crate"), "{cached}");
        assert!(!cached.contains("operator-edit.txt"), "{cached}");
        let ctx = DispatchContext {
            workdir: attempt.clone(),
            cached_workspace_context: cached,
            ..ctx()
        };
        let context = PromptContext::from_task(&task(), &ctx).workspace_context;

        assert!(context.contains("Branch: `roko/attempt/x`"), "{context}");
        assert!(!context.contains("`main`"), "{context}");
        assert!(!context.contains("operator-edit.txt"), "{context}");
        assert!(context.contains("- demo: A demo crate"), "{context}");
    }

    #[test]
    fn workspace_context_empty_when_no_git() {
        // /tmp has no crates/ or .git — workspace_context should be empty.
        let ws_ctx = generate_workspace_context(Path::new("/tmp"));
        assert!(ws_ctx.is_empty());
    }

    /// backlog 4206: plan prompts carry no `# Collective calibration` block,
    /// even in a workspace whose bench runs left c-factor history.
    #[test]
    fn plan_prompt_has_no_collective_calibration_block() {
        let temp = tempfile::tempdir().expect("tempdir");
        let learn_dir = temp.path().join(".roko/learn");
        std::fs::create_dir_all(&learn_dir).expect("learn dir");
        let history: String = (0..8)
            .map(|hours| {
                let snapshot = roko_learn::cfactor::CFactor {
                    overall: 0.72,
                    episode_count: 12,
                    computed_at: chrono::Utc::now() - chrono::Duration::hours(hours),
                    ..roko_learn::cfactor::CFactor::default()
                };
                serde_json::to_string(&snapshot).expect("snapshot") + "\n"
            })
            .collect();
        std::fs::write(learn_dir.join("c-factor.jsonl"), history).expect("c-factor history");

        let mut dispatch = ctx();
        dispatch.workdir = temp.path().to_path_buf();
        let pctx = PromptContext::from_task(&task(), &dispatch);
        let prompt = PromptAssembler::minimal()
            .assemble(&task(), &pctx)
            .expect("prompt");
        assert!(
            !prompt.system_prompt.contains("# Collective calibration"),
            "{}",
            prompt.system_prompt
        );
    }

    /// bug-dd4524: the section bandit replaced the old section-effectiveness
    /// reader, so a plan prompt carries no `# Prompt section effectiveness`
    /// block even in a workspace holding a stale `section-effects.json`
    /// that nothing writes any more.
    #[test]
    fn prompt_has_no_section_effectiveness_block_from_a_stale_file() {
        let temp = tempfile::tempdir().expect("tempdir");
        // The path the retired reader used (bug-dd4524): a literal here, not
        // the constant, so this test still builds the stale file even once
        // nothing in `crates/roko-cli/src/dispatch/` names that constant.
        let path = temp.path().join(".roko/learn/section-effects.json");
        let mut registry = roko_learn::section_effect::SectionEffectivenessRegistry::new();
        // A clear positive lift for "implementer" (the test task's role):
        // the old reader rendered the block whenever this was non-empty.
        for _ in 0..10 {
            registry.record_outcome("workspace_map", "implementer", true, true);
            registry.record_outcome("workspace_map", "implementer", false, false);
        }
        registry
            .save(&path)
            .expect("save stale section-effects.json");

        let prompt = assemble_cached(&task(), temp.path());

        assert!(
            !prompt
                .system_prompt
                .contains("# Prompt section effectiveness"),
            "{}",
            prompt.system_prompt
        );
    }

    #[test]
    fn scan_crate_descriptions_empty_for_missing_dir() {
        let crates = scan_crate_descriptions(Path::new("/nonexistent"));
        assert!(crates.is_empty());
    }

    #[test]
    fn git_command_returns_none_on_bad_workdir() {
        let result = git_command(Path::new("/nonexistent"), &["status"]);
        assert!(result.is_none())
    }

    #[test]
    fn parse_role_label_returns_implementer_for_known_label() {
        assert_eq!(parse_role_label("implementer"), AgentRole::Implementer);
        assert_eq!(parse_role_label("Implementer"), AgentRole::Implementer);
        assert_eq!(parse_role_label("IMPLEMENTER"), AgentRole::Implementer);
    }

    #[test]
    fn parse_role_label_falls_back_to_implementer_for_unknown() {
        assert_eq!(parse_role_label("unknown-role"), AgentRole::Implementer);
        assert_eq!(parse_role_label(""), AgentRole::Implementer);
    }

    #[test]
    fn parse_role_label_prompts_reviewer_as_read_only_quick_reviewer() {
        assert_eq!(parse_role_label("reviewer"), AgentRole::QuickReviewer);
        assert_eq!(parse_role_label("Reviewer"), AgentRole::QuickReviewer);
        assert_eq!(parse_role_label("quick-reviewer"), AgentRole::QuickReviewer);
    }

    /// A prompt context for `task` in `workdir`, with phase 4's spec as the
    /// plan's source (bug-a8a787).
    fn phase_4_context(workdir: &Path) -> PromptContext {
        PromptContext {
            plan_id: "p4-undertow-phosphor-editor".into(),
            role: "implementer".into(),
            workdir: workdir.to_path_buf(),
            files_in_scope: vec![
                "plugin/ui/UnitArray.h".into(),
                "plugin/ui/UnitArray.cpp".into(),
            ],
            acceptance_criteria: vec!["AC1: `tools/spec.sh 4 steps` passes".into()],
            verify_commands: vec!["tools/spec.sh 4 steps".into()],
            impact_context: String::new(),
            gate_feedback: None,
            attempt: 0,
            prompt_experiment: None,
            workspace_map: String::new(),
            tasks_toml: String::new(),
            dependency_outputs: Vec::new(),
            workspace_context: String::new(),
            error_patterns: Default::default(),
            concurrent_plans: Vec::new(),
            warm_build_trees: Vec::new(),
            plan_brief: String::new(),
            arm_set: None,
            knowledge_section: true,
            source_documents: vec!["docs/specs/phase-4-ui.md".into()],
        }
    }

    /// bug-a8a787: hermes-pilot's proof (phase 4's T4). A whole read of
    /// `docs/specs/phase-4-ui.md` (264 lines, 17,950 bytes) filled the
    /// implementer's 4,000-token relevant context and was cut at line 212,
    /// and the task's other read, Files in scope, the acceptance and the
    /// verify commands went with it. The declared files now have the role's
    /// own budget for files, 8,000 tokens: the spec, the plan's source, and
    /// two editor headers arrive whole, the spec first, in fewer bytes than
    /// the section's cap, and the relevant context keeps its structured parts
    /// and no file. With less room the headers are cut before the spec, and
    /// each cut names the lines it leaves out.
    #[test]
    fn a_whole_spec_and_its_headers_fit_the_file_context_or_say_what_is_cut() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path();
        let spec = include_str!("../../tests/fixtures/p4_spec/phase-4-ui.md");
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
            std::fs::write(path, text).expect("a file");
        };
        let header = |name: &str, count: usize| -> String {
            (1..=count)
                .map(|n| format!("    int {name}Member{n} = {n}; // part {n}\n"))
                .collect()
        };
        write("docs/specs/phase-4-ui.md", spec);
        write("plugin/ui/Theme.h", &header("theme", 60));
        write("plugin/PluginEditor.h", &header("editor", 80));
        let read = |path: &str, lines: Option<&str>| crate::task_parser::ReadFile {
            path: path.into(),
            lines: lines.map(str::to_string),
            why: "what the task builds on".into(),
        };
        let mut task = task();
        task.files = vec![
            "plugin/ui/UnitArray.h".into(),
            "plugin/ui/UnitArray.cpp".into(),
        ];
        // The planner's order: a header first, the spec in the middle.
        task.context = Some(crate::task_parser::TaskContext {
            read_files: vec![
                read("plugin/ui/Theme.h", Some("1-60")),
                read("docs/specs/phase-4-ui.md", None),
                read("plugin/PluginEditor.h", None),
            ],
            ..Default::default()
        });
        let pctx = phase_4_context(root);
        let budget = roko_compose::budget_for(roko_core::AgentRole::Implementer);
        let room = budget.file_context * 4;

        let files = declared_files(&task, &pctx, room).expect("the declared files");
        let spec_lines = spec.lines().count();
        assert_eq!(spec_lines, 264);
        for (number, line) in spec.lines().enumerate() {
            let numbered = format!("{:>6} | {line}\n", number + 1);
            assert!(
                files.contains(&numbered),
                "spec line {} is missing",
                number + 1
            );
        }
        assert!(
            files.contains("    80 |     int editorMember80 = 80;"),
            "{files}"
        );
        assert!(
            files.contains("    60 |     int themeMember60 = 60;"),
            "{files}"
        );
        assert!(!files.contains("not shown: read_file them]"), "{files}");
        let spec_at = files
            .find("path=\"docs/specs/phase-4-ui.md\"")
            .expect("the spec");
        let theme_at = files.find("path=\"plugin/ui/Theme.h\"").expect("Theme.h");
        assert!(spec_at < theme_at, "the source comes first");
        assert!(
            files.len() + roko_compose::FILE_CONTEXT_HEADING.len() <= room,
            "{} bytes for {room}",
            files.len()
        );

        // The relevant context keeps its structured parts, and no file.
        let runner = build_runner_context(&task, &pctx);
        for part in ["# Files in scope", "# Acceptance criteria", "# Verify"] {
            assert!(runner.contains(part), "{part}: {runner}");
        }
        assert!(!runner.contains("declared-file"), "{runner}");
        assert!(
            runner.len() <= budget.runner_context * 4,
            "{} bytes",
            runner.len()
        );

        // With room for the spec and a little more, the headers are cut, and
        // named; the spec stays whole.
        let spec_block = files[spec_at..].find("</declared-file>").expect("its end") + spec_at;
        let tight = declared_files(&task, &pctx, spec_block + 3_000).expect("the declared files");
        assert!(tight.contains(&format!(
            "   264 | {}",
            spec.lines().last().expect("a line")
        )));
        assert!(
            tight.contains("[plugin/PluginEditor.h lines ")
                && tight.contains(" not shown: read_file them]"),
            "{tight}"
        );
        // With less room than the spec, it is cut last, and named too.
        let short = declared_files(&task, &pctx, 8_000).expect("the declared files");
        assert!(short.contains("    1 | "), "{short}");
        assert!(short.contains("-264 not shown: read_file them]"), "{short}");
        assert!(
            short.contains("[plugin/ui/Theme.h lines 1-60 not shown: read_file them]"),
            "{short}"
        );
        assert!(
            short.contains("[plugin/PluginEditor.h lines 1-80 not shown: read_file them]"),
            "{short}"
        );
        assert!(short.len() <= 8_000, "{} bytes", short.len());
    }

    #[test]
    fn build_runner_context_includes_all_sections() {
        let t = task();
        let pctx = PromptContext {
            plan_id: "p".into(),
            role: "implementer".into(),
            workdir: PathBuf::from("/tmp"),
            files_in_scope: vec!["src/lib.rs".into()],
            acceptance_criteria: vec!["compiles".into()],
            verify_commands: vec!["cargo test".into()],
            impact_context: "Impact policy: inspect consumers.".into(),
            gate_feedback: None,
            attempt: 0,
            prompt_experiment: None,
            workspace_map: String::new(),
            tasks_toml: String::new(),
            dependency_outputs: Vec::new(),
            workspace_context: String::new(),
            error_patterns: Default::default(),
            concurrent_plans: Vec::new(),
            warm_build_trees: Vec::new(),
            plan_brief: String::new(),
            arm_set: None,
            knowledge_section: true,
            source_documents: Vec::new(),
        };
        let ctx_str = build_runner_context(&t, &pctx);
        assert!(ctx_str.contains("# Files in scope"));
        assert!(ctx_str.contains("# Acceptance criteria"));
        assert!(ctx_str.contains("# Verify"));
        assert!(ctx_str.contains("# Allowed tools"));
    }

    #[test]
    fn canonical_surface_used_in_assemble() {
        // `assemble` builds the system prompt through `RoleSystemPromptSpec`, so
        // it opens with the implementer's identity from roko-compose's
        // role_identity.rs (not an inline "# Role" header).
        let assembler = PromptAssembler::minimal();
        let pctx = PromptContext::from_task(&task(), &ctx());
        let p = assembler.assemble(&task(), &pctx).unwrap();
        assert!(
            p.system_prompt.contains("Implementer") || p.system_prompt.contains("implementer"),
            "system_prompt should contain canonical role identity from RoleSystemPromptSpec"
        );
        assert!(
            !p.system_prompt.is_empty(),
            "system_prompt must not be empty"
        );
    }

    // ── Per-role context limit tests ────────────────────────────────────

    #[test]
    fn truncate_to_limit_leaves_short_string_unchanged() {
        let s = "hello world".to_string();
        assert_eq!(truncate_to_limit(s.clone(), 100), s);
    }

    #[test]
    fn truncate_to_limit_clips_long_string_and_appends_marker() {
        let s = "abcdefghij".to_string(); // 10 chars
        let result = truncate_to_limit(s, 5);
        assert_eq!(result, "abcde\n[truncated]");
    }

    #[test]
    fn truncate_to_limit_exact_boundary_is_not_clipped() {
        let s = "12345".to_string(); // exactly 5 chars
        assert_eq!(truncate_to_limit(s.clone(), 5), s);
    }

    #[test]
    fn context_limits_for_role_implementer_uses_defaults() {
        let limits = context_limits_for_role("implementer");
        assert_eq!(limits.workspace_map, WORKSPACE_MAP_LIMIT);
        assert_eq!(limits.tasks_toml, TASKS_TOML_LIMIT);
    }

    #[test]
    fn context_limits_for_role_researcher_reduces_workspace_map() {
        let limits = context_limits_for_role("researcher");
        assert!(
            limits.workspace_map < WORKSPACE_MAP_LIMIT,
            "researcher should have smaller workspace map than implementer"
        );
    }

    #[test]
    fn context_limits_for_role_strategist_reduces_workspace_map() {
        let limits = context_limits_for_role("strategist");
        assert!(
            limits.workspace_map < WORKSPACE_MAP_LIMIT,
            "strategist should have smaller workspace map than implementer"
        );
    }

    #[test]
    fn context_limits_for_role_auditor_reduces_workspace_map() {
        let limits = context_limits_for_role("auditor");
        assert!(
            limits.workspace_map < WORKSPACE_MAP_LIMIT,
            "auditor should have smaller workspace map than implementer"
        );
    }

    #[test]
    fn context_limits_for_role_unknown_falls_back_to_defaults() {
        // Unknown roles fall back to implementer (the parse_role_label default).
        let limits = context_limits_for_role("unknown-custom-role");
        assert_eq!(limits.workspace_map, WORKSPACE_MAP_LIMIT);
        assert_eq!(limits.tasks_toml, TASKS_TOML_LIMIT);
    }

    #[test]
    fn from_task_researcher_gets_smaller_workspace_map_than_implementer() {
        // Demonstrate that two roles with the same cached map content end up
        // with different workspace_map sizes inside PromptContext.
        let big_map = "# Workspace crate map\n".to_string() + &"x".repeat(5_000);

        let mut impl_ctx = ctx();
        impl_ctx.role = "implementer".to_string();
        impl_ctx.cached_workspace_map = big_map.clone();
        let pctx_impl = PromptContext::from_task(&task(), &impl_ctx);

        let mut res_ctx = ctx();
        res_ctx.role = "researcher".to_string();
        res_ctx.cached_workspace_map = big_map;
        let pctx_res = PromptContext::from_task(&task(), &res_ctx);

        assert!(
            pctx_res.workspace_map.len() < pctx_impl.workspace_map.len(),
            "researcher workspace_map ({}) should be smaller than implementer ({})",
            pctx_res.workspace_map.len(),
            pctx_impl.workspace_map.len()
        );
    }

    /// gap-1b5636: both verify listings show a pinned acceptance step by its header line and a
    /// note, never the generated script; authored steps stay verbatim.
    #[test]
    fn pinned_accept_steps_show_only_their_header() {
        let entry = task_accept::AcceptFile {
            src: "accept/x.test.ts".into(),
            dest: "apps/portal/src/x.test.ts".into(),
            runner: "cd apps/portal && node scripts/vitest-min.mjs {dest} {count}".into(),
            count: 16,
            timeout_ms: None,
        };
        let pinned = task_accept::PinnedAccept {
            stored: PathBuf::from("/accept-store/p/t/accept/x.test.ts"),
            sha256: "ab".repeat(32),
        };
        let step = task_accept::pinned_verify_step("t", &entry, &pinned);
        let header = step
            .command
            .lines()
            .next()
            .expect("a header line")
            .to_string();
        assert_eq!(
            header,
            concat!(
                "# roko accept: t accept/x.test.ts -> apps/portal/src/x.test.ts ",
                "(exactly 16 passing tests)"
            )
        );
        let mut t = task();
        t.verify.insert(0, step);

        let pctx = PromptContext::from_task(&t, &ctx());
        let p = PromptAssembler::minimal().assemble(&t, &pctx).unwrap();
        for (section, prompt) in [
            ("# Verify", &p.system_prompt),
            ("## Verification Commands", &p.user_prompt),
        ] {
            assert!(prompt.contains(section), "{section} missing: {prompt}");
            assert!(prompt.contains(&header), "{section}: no header: {prompt}");
            assert!(
                prompt.contains(PINNED_STEP_NOTE),
                "{section}: no note: {prompt}"
            );
            assert!(
                prompt.contains("cargo test"),
                "{section}: authored step: {prompt}"
            );
            for plumbing in [
                "roko_pinned=",
                "/accept-store/",
                "sha256sum",
                "vitest-min.mjs",
            ] {
                assert!(
                    !prompt.contains(plumbing),
                    "{section}: {plumbing} leaked: {prompt}"
                );
            }
        }

        // Without a pinned step the note stays out.
        let plain = task();
        let plain_ctx = PromptContext::from_task(&plain, &ctx());
        let p = PromptAssembler::minimal()
            .assemble(&plain, &plain_ctx)
            .unwrap();
        assert!(!p.system_prompt.contains(PINNED_STEP_NOTE));
        assert!(!p.user_prompt.contains(PINNED_STEP_NOTE));
    }
}
