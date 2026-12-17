//! The role system prompt: [`RoleSystemPromptSpec`], the one typed constructor
//! of the system prompts roko sends: a plan task's, an editor session's
//! (`roko acp`) and `roko chat`'s.
//!
//! The spec drives [`SystemPromptBuilder`] layer by layer: the role's identity
//! ([`crate::role_identity`]), the project conventions, the tool allowlist, the
//! anti-patterns, the task's domain, context, files and task text, a retry's
//! gate feedback, and the learned extras (skills, playbooks, pheromones,
//! affect guidance). [`RoleSystemPromptSpec::compose_build_with_budget`] and
//! its variants then fit the sections to a token budget with
//! [`PromptComposer`]. roko-cli's `dispatch/prompt_builder.rs` builds the spec
//! for every plan task; roko-acp's `AcpSession::build_system_prompt` and
//! roko-cli's chat session build it for their surfaces
//! ([`PromptSurface`]). The module also holds the built-in role policies
//! (`RoleProfile`, `PromptPolicy`) loaded from the bundled manifest.

use crate::ContextChunk;
use crate::GateFeedback;
use crate::PadState;
use crate::budget::{Complexity, REFERENCE_CONTEXT_WINDOW_TOKENS, adjusted_adaptive_budget_for};
use crate::prompt::estimate_tokens;
use crate::prompt::{
    COMPOSITION_MANIFEST_TAG, CompositionManifest, ContextStrategy, PromptBuild, PromptComposer,
    PromptSection, SectionPriority,
};
pub use crate::role_identity::role_identity_for;
use crate::role_identity::{PromptSurface, surface_identity_for};
use crate::scorer::{GoalDirectedHeuristicScorer, SectionScorer};
use crate::system_prompt_builder::SystemPromptBuilder;
use crate::token_counter::TokenCounter;
use roko_core::error::{Result, RokoError};
use roko_core::traits::Score as ScoreFn;
use roko_core::{AgentRole, Budget, Compose, Context, ManifestError};
use roko_core::{PolicyProvenance, PromptPolicy, PromptSectionSource, RolePolicyManifest};
use roko_learn::playbook::Playbook;
use roko_learn::section_effect::SectionEffectivenessRegistry;
use roko_learn::skill_library::Skill;
use tracing::warn;

/// Default conventions appended to every constructed system prompt.
pub const DEFAULT_CONVENTIONS_SUFFIX: &str = "\
- Keep changes minimal and prefer wiring existing modules over reimplementation.
- Use the repo's existing patterns before inventing new ones.";

const DEFAULT_ANTI_PATTERNS: [&str; 3] = [
    "Do not reimplement existing modules when wiring existing code will do.",
    "Do not use git checkout, git switch, or git branch -m.",
    "Do not push branches directly.",
];

/// The canonical sections no randomisation leaves out of a prompt (S02
/// §4.4, L9).
///
/// They are the role's identity, the task spec, the runner context that
/// carries the verify commands, the gate's feedback on a retry, the tool
/// policy, and the safety rules (never check out, never push). `[sections]
/// pinned` adds to them.
pub const PINNED_SECTIONS: [&str; 6] = [
    "role_identity",
    "task_context",
    "context_layer",
    "gate_feedback",
    "tool_instructions",
    "anti_patterns",
];

/// The canonical sections the section bandit may leave out of a prompt (S02
/// L9): those the builder puts in the High, Normal or Low band, less the
/// pinned ones. A section in neither list is never left out.
pub const DROPPABLE_SECTIONS: [&str; 7] = [
    "conventions",
    "model_format",
    "domain_context",
    "pheromone_signals",
    "relevant_techniques",
    "tool_hints",
    "affect_guidance",
];

// The safety line holds at build time: no pinned section is droppable.
const _: () = assert!(
    names_disjoint(&PINNED_SECTIONS, &DROPPABLE_SECTIONS),
    "a pinned prompt section is in DROPPABLE_SECTIONS"
);

/// Whether no name is in both `left` and `right`.
const fn names_disjoint(left: &[&str], right: &[&str]) -> bool {
    let mut i = 0;
    while i < left.len() {
        let mut j = 0;
        while j < right.len() {
            if names_equal(left[i], right[j]) {
                return false;
            }
            j += 1;
        }
        i += 1;
    }
    true
}

/// `left == right`, in a const context.
const fn names_equal(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut i = 0;
    while i < left.len() {
        if left[i] != right[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether the section bandit may leave `section` out of a prompt (S02 L9):
/// it is one of [`DROPPABLE_SECTIONS`], it sits below the Critical band, and
/// `pinned` (`[sections] pinned`) does not name it.
#[must_use]
pub fn is_droppable_section(section: &PromptSection, pinned: &[String]) -> bool {
    DROPPABLE_SECTIONS.contains(&section.name.as_str())
        && section.priority < SectionPriority::Critical
        && !pinned.contains(&section.name)
}

/// Runtime source metadata for a built-in role prompt.
///
/// This is deliberately small and static: callers can record where role text
/// came from without inspecting prompt bytes or relying on historical comments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RolePromptSource {
    /// Stable source identifier for logs and workspace audit records.
    pub source_id: &'static str,
    /// Module or manifest path that owns the runtime prompt content.
    pub location: &'static str,
    /// Whether this source is owned by Roko runtime policy rather than a legacy import.
    pub roko_owned: bool,
}

/// Core built-in roles whose `RoleProfile` and `PromptPolicy` are loaded from
/// the bundled manifest before falling back to generated compatibility policy.
pub const MANIFEST_BACKED_CORE_ROLES: [AgentRole; 6] = [
    AgentRole::Strategist,
    AgentRole::Implementer,
    AgentRole::Architect,
    AgentRole::Auditor,
    AgentRole::QuickReviewer,
    AgentRole::Scribe,
];

/// Loaded manifest policy for one built-in role.
#[derive(Clone, Debug, PartialEq)]
pub struct BuiltinRolePolicy {
    /// Versioned role profile.
    pub role_profile: roko_core::RoleProfile,
    /// Prompt policy referenced by `role_profile.default_prompt_policy`.
    pub prompt_policy: PromptPolicy,
}

/// Return the manifest-backed built-in roles migrated so far.
#[must_use]
pub const fn manifest_backed_core_roles() -> &'static [AgentRole] {
    &MANIFEST_BACKED_CORE_ROLES
}

/// Load a role from the bundled manifest, returning `None` only for roles that
/// have not been migrated yet.
///
/// Broken manifests return an error so callers can fail closed rather than
/// silently using legacy generated policy.
pub fn builtin_role_policy_from_manifest(
    role: AgentRole,
) -> std::result::Result<Option<BuiltinRolePolicy>, ManifestError> {
    let manifest = RolePolicyManifest::builtin_manifest()?;
    if manifest.role_profile(role.label()).is_none() {
        return Ok(None);
    }

    let (role_profile, prompt_policy) = match manifest.role_with_default_prompt_policy(role.label())
    {
        Ok(pair) => pair,
        Err(_) => return Ok(None),
    };
    Ok(Some(BuiltinRolePolicy {
        role_profile: role_profile.clone(),
        prompt_policy: prompt_policy.clone(),
    }))
}

/// Typed task/domain context for role prompts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskContext {
    /// The current task description.
    pub task: String,
    /// Optional plan id associated with the task.
    pub plan_id: Option<String>,
    /// Optional goal guiding prompt composition and section scoring.
    pub goal: Option<String>,
    /// Optional workspace label/path.
    pub workspace: Option<String>,
    /// Optional structured context assembled for this task.
    pub context_layer: Option<String>,
    /// The contents of the files the task declares, already fitted to the
    /// role's budget for files (bug-a8a787): a section of their own, so a
    /// long read never cuts the structured context.
    pub file_layer: Option<String>,
    /// Optional extra domain notes.
    pub domain_notes: Option<String>,
}

impl TaskContext {
    /// Create a new context from the required task text.
    #[must_use]
    pub fn new(task: impl Into<String>) -> Self {
        Self {
            task: task.into(),
            ..Self::default()
        }
    }

    /// Attach a plan id.
    #[must_use]
    pub fn with_plan_id(mut self, plan_id: impl Into<String>) -> Self {
        self.plan_id = Some(plan_id.into());
        self
    }

    /// Attach a goal for active-inference scoring.
    #[must_use]
    pub fn with_goal(mut self, goal: impl Into<String>) -> Self {
        self.goal = Some(goal.into());
        self
    }

    /// Attach a workspace label/path.
    #[must_use]
    pub fn with_workspace(mut self, workspace: impl Into<String>) -> Self {
        self.workspace = Some(workspace.into());
        self
    }

    /// Attach a structured relevant-context section.
    #[must_use]
    pub fn with_context(mut self, context: impl Into<String>) -> Self {
        self.context_layer = Some(context.into());
        self
    }

    /// Attach the declared files' contents, fitted to the role's budget for
    /// files (bug-a8a787).
    #[must_use]
    pub fn with_file_context(mut self, files: impl Into<String>) -> Self {
        self.file_layer = Some(files.into());
        self
    }

    /// Attach extra domain notes.
    #[must_use]
    pub fn with_domain_notes(mut self, notes: impl Into<String>) -> Self {
        self.domain_notes = Some(notes.into());
        self
    }

    fn goal_text(&self) -> Option<&str> {
        self.goal.as_deref().filter(|goal| !goal.trim().is_empty())
    }

    fn task_layer(&self) -> String {
        self.plan_id.as_ref().map_or_else(
            || {
                self.goal.as_ref().map_or_else(
                    || self.task.clone(),
                    |goal| format!("Goal: {goal}\nTask: {}", self.task),
                )
            },
            |plan_id| {
                let mut parts = vec![format!("Plan: {plan_id}")];
                if let Some(goal) = &self.goal {
                    parts.push(format!("Goal: {goal}"));
                }
                parts.push(format!("Task: {}", self.task));
                parts.join("\n")
            },
        )
    }

    fn domain_layer(&self) -> String {
        let mut parts = Vec::new();
        if let Some(plan_id) = &self.plan_id {
            parts.push(format!("Plan: {plan_id}"));
        }
        if !self.task.is_empty() {
            parts.push(format!("Task: {}", self.task));
        }
        if let Some(goal) = &self.goal {
            parts.push(format!("Goal: {goal}"));
        }
        if let Some(workspace) = &self.workspace {
            parts.push(format!("Workspace: {workspace}"));
        }
        if let Some(notes) = &self.domain_notes {
            parts.push(notes.clone());
        }
        parts.join("\n")
    }

    fn context_layer(&self) -> Option<&str> {
        self.context_layer
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    }
}

/// Typed specification for building a role-scoped system prompt.
#[derive(Clone, Debug, PartialEq)]
pub struct RoleSystemPromptSpec {
    /// Role/persona that will run the task.
    pub role: AgentRole,
    /// Where the prompt is used: it picks the identity text, and an
    /// interactive surface (an editor or chat session) keeps its sections
    /// whole and names no tools when no allowlist is supplied (see
    /// [`RoleSystemPromptSpec::with_surface`]).
    pub surface: PromptSurface,
    /// Task/domain context.
    pub task_context: TaskContext,
    /// Comma-separated runtime tool allowlist.
    pub tool_allowlist_csv: String,
    /// Optional model slug hint for future model-specific prompt formatting.
    pub model_hint: Option<String>,
    /// Optional extra conventions appended after defaults.
    pub extra_conventions: Option<String>,
    /// Optional extra anti-patterns appended after defaults.
    pub extra_anti_patterns: Vec<String>,
    /// Optional relevant skills injected into the system prompt.
    pub relevant_skills: Vec<Skill>,
    /// Optional relevant playbooks injected into the system prompt.
    pub relevant_playbooks: Vec<Playbook>,
    /// Optional pheromone / active-signal chunks injected into the prompt.
    pub pheromones: Vec<ContextChunk>,
    /// Optional affect state used to tune tone and focus.
    pub affect_state: Option<PadState>,
    /// Optional structured retry feedback from previous gate failures.
    pub gate_feedback: Vec<GateFeedback>,
    /// Complexity band used for static per-layer budget shaping.
    pub complexity: Complexity,
    /// Context window for the selected model, in tokens.
    pub context_window_tokens: usize,
    /// Whether to include cache markers between stability tiers.
    pub cache_markers: bool,
    /// Whether MCP server tools are actually available for this dispatch.
    ///
    /// When `false` (the default), the MCP tools stanza is omitted from the
    /// rendered system prompt so agents are not told to use tools that do not
    /// exist.
    pub has_mcp_tools: bool,
}

impl RoleSystemPromptSpec {
    /// Create a new spec with required role/task/tool context.
    #[must_use]
    pub fn new(role: AgentRole, task_context: TaskContext, tool_csv: impl Into<String>) -> Self {
        Self {
            role,
            surface: PromptSurface::PlanTask,
            task_context,
            tool_allowlist_csv: tool_csv.into(),
            model_hint: None,
            extra_conventions: None,
            extra_anti_patterns: Vec::new(),
            relevant_skills: Vec::new(),
            relevant_playbooks: Vec::new(),
            pheromones: Vec::new(),
            affect_state: None,
            gate_feedback: Vec::new(),
            complexity: Complexity::Standard,
            context_window_tokens: REFERENCE_CONTEXT_WINDOW_TOKENS,
            cache_markers: false,
            has_mcp_tools: false,
        }
    }

    /// Build the prompt for `surface` instead of a plan task.
    ///
    /// An editor or chat session differs from a plan task in three ways:
    /// its identity ([`surface_identity_for`]); no per-role section caps,
    /// since those are tuned for plan inputs (plan, brief, workspace map)
    /// and the session bounds its own (ACP caps each pinned file, chat fits
    /// the whole prompt to its token budget); and no tool section when no
    /// allowlist is supplied, since the session's provider request carries
    /// its tool definitions, while a plan task always states its allowlist
    /// because CLI providers read it from the prompt.
    #[must_use]
    pub const fn with_surface(mut self, surface: PromptSurface) -> Self {
        self.surface = surface;
        self
    }

    /// Append extra conventions text.
    #[must_use]
    pub fn with_extra_conventions(mut self, text: impl Into<String>) -> Self {
        self.extra_conventions = Some(text.into());
        self
    }

    /// Attach an optional model slug hint for future prompt adaptation.
    #[must_use]
    pub fn with_model_hint(mut self, model_hint: impl Into<String>) -> Self {
        self.model_hint = Some(model_hint.into());
        self
    }

    /// Append one anti-pattern rule.
    #[must_use]
    pub fn add_anti_pattern(mut self, rule: impl Into<String>) -> Self {
        self.extra_anti_patterns.push(rule.into());
        self
    }

    /// Attach relevant learned skills to the prompt.
    #[must_use]
    pub fn with_relevant_skills(mut self, skills: &[Skill]) -> Self {
        self.relevant_skills = skills.to_vec();
        self
    }

    /// Attach relevant playbooks to the prompt.
    #[must_use]
    pub fn with_relevant_playbooks(mut self, playbooks: &[Playbook]) -> Self {
        self.relevant_playbooks = playbooks.to_vec();
        self
    }

    /// Attach active pheromone/context signals to the prompt.
    #[must_use]
    pub fn with_pheromones(mut self, pheromones: &[ContextChunk]) -> Self {
        self.pheromones = pheromones.to_vec();
        self
    }

    /// Attach affect state for tone/focus guidance.
    #[must_use]
    pub const fn with_affect_state(mut self, affect_state: Option<PadState>) -> Self {
        self.affect_state = affect_state;
        self
    }

    /// Attach structured gate-failure feedback for a retry prompt.
    #[must_use]
    pub fn with_gate_feedback(mut self, feedback: GateFeedback) -> Self {
        self.gate_feedback.push(feedback);
        self
    }

    /// Parse and attach raw gate output for a retry prompt.
    #[must_use]
    pub fn with_raw_gate_feedback(mut self, raw_output: &str, rung: u32) -> Self {
        if let Some(feedback) = GateFeedback::from_raw(raw_output, rung) {
            self.gate_feedback.push(feedback);
        }
        self
    }

    /// Attach multiple structured gate-failure feedback entries.
    #[must_use]
    pub fn with_gate_feedback_entries(mut self, feedback: &[GateFeedback]) -> Self {
        self.gate_feedback.extend_from_slice(feedback);
        self
    }

    /// Apply one complexity band to the shared role-budget profile.
    #[must_use]
    pub const fn with_complexity(mut self, complexity: Complexity) -> Self {
        self.complexity = complexity;
        self
    }

    /// Apply the selected model's context window to prompt section caps.
    #[must_use]
    pub const fn with_context_window(mut self, context_window_tokens: usize) -> Self {
        self.context_window_tokens = context_window_tokens;
        self
    }

    /// Enable cache-marker emission in the underlying builder.
    #[must_use]
    pub const fn with_cache_markers(mut self) -> Self {
        self.cache_markers = true;
        self
    }

    /// Declare that MCP server tools are available for this dispatch.
    ///
    /// When set, the rendered system prompt includes the MCP tools guidance
    /// stanza so agents know they can use MCP tools instead of shelling out.
    /// When not set (the default), the stanza is omitted.
    #[must_use]
    pub const fn with_mcp_tools(mut self) -> Self {
        self.has_mcp_tools = true;
        self
    }

    /// The project conventions: the default rules, then the caller's own. They name no
    /// repository layout: the mori port's "Plans context layout" sent every agent to
    /// `.roko/plans/` files that exist in no workspace (bug-7ecea3).
    fn conventions_text(&self) -> String {
        let mut out = DEFAULT_CONVENTIONS_SUFFIX.to_string();
        if let Some(extra) = &self.extra_conventions {
            let trimmed = extra.trim();
            if !trimmed.is_empty() {
                out.push_str("\n\n");
                out.push_str(trimmed);
            }
        }
        out
    }

    fn anti_patterns(&self) -> Vec<String> {
        let mut out: Vec<String> = DEFAULT_ANTI_PATTERNS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        for rule in &self.extra_anti_patterns {
            if !out.iter().any(|seen| seen == rule) {
                out.push(rule.clone());
            }
        }
        out
    }

    fn builder_with_section_effectiveness(
        &self,
        section_effectiveness: Option<&SectionEffectivenessRegistry>,
    ) -> SystemPromptBuilder {
        let plan_task = self.surface == PromptSurface::PlanTask;
        let mut builder = SystemPromptBuilder::new(surface_identity_for(self.surface, self.role))
            .with_conventions(self.conventions_text())
            .with_anti_patterns(self.anti_patterns())
            .with_affect_state(self.affect_state);
        if plan_task || self.has_mcp_tools || !self.tool_allowlist_csv.trim().is_empty() {
            builder = builder.with_tools(tool_allowlist_instructions(
                &self.tool_allowlist_csv,
                self.has_mcp_tools,
            ));
        }
        if plan_task {
            builder = builder.with_budget_profile(
                adjusted_adaptive_budget_for(
                    self.role,
                    self.complexity,
                    self.context_window_tokens,
                )
                .budget,
            );
        }

        if let Some(ref hint) = self.model_hint {
            builder = builder.with_model_hint(hint);
        }

        if let Some(registry) = section_effectiveness {
            builder = builder.with_section_effectiveness(format!("{:?}", self.role), registry);
        }
        if !self.relevant_skills.is_empty() {
            builder = builder.with_skills(&self.relevant_skills);
        }
        if !self.relevant_playbooks.is_empty() {
            builder = builder.with_playbooks(&self.relevant_playbooks);
        }
        if !self.pheromones.is_empty() {
            builder = builder.with_pheromones(&self.pheromones);
        }
        if !self.gate_feedback.is_empty() {
            builder = builder.with_gate_feedback_entries(&self.gate_feedback);
        }

        let domain = self.task_context.domain_layer();
        if !domain.is_empty() {
            builder = builder.with_domain(domain);
        }
        if let Some(context) = self.task_context.context_layer() {
            builder = builder.with_context(context);
        }
        if let Some(files) = self
            .task_context
            .file_layer
            .as_deref()
            .filter(|files| !files.trim().is_empty())
        {
            builder = builder.with_file_context(files);
        }
        let task = self.task_context.task_layer();
        if !task.is_empty() {
            builder = builder.with_task(task);
        }
        if self.cache_markers {
            builder = builder.with_cache_markers();
        }
        builder
    }

    /// Build the raw prompt text via [`SystemPromptBuilder`].
    #[must_use]
    pub fn build(&self) -> String {
        self.builder_with_section_effectiveness(None).build()
    }

    /// Build the prompt text fitted to `token_budget` tokens as `counter`
    /// counts them: whole sections are kept by priority, and a Critical one
    /// that does not fit is cut (`SystemPromptBuilder::build_with_counter`).
    #[must_use]
    pub fn build_with_token_budget(&self, token_budget: usize, counter: &TokenCounter) -> String {
        self.builder_with_section_effectiveness(None)
            .with_token_budget(token_budget)
            .build_with_counter(counter)
    }

    /// Build the raw prompt text with learned section-effectiveness applied.
    #[must_use]
    pub fn build_with_section_effectiveness(
        &self,
        section_effectiveness: &SectionEffectivenessRegistry,
    ) -> String {
        self.builder_with_section_effectiveness(Some(section_effectiveness))
            .build()
    }

    /// Build structured prompt sections via [`SystemPromptBuilder`].
    #[must_use]
    pub fn build_sections(&self) -> Vec<PromptSection> {
        self.builder_with_section_effectiveness(None)
            .build_sections()
    }

    /// Build structured prompt sections with learned section-effectiveness applied.
    #[must_use]
    pub fn build_sections_with_section_effectiveness(
        &self,
        section_effectiveness: &SectionEffectivenessRegistry,
    ) -> Vec<PromptSection> {
        self.builder_with_section_effectiveness(Some(section_effectiveness))
            .build_sections()
    }

    /// Compose the section form under a token budget using [`PromptComposer`].
    ///
    /// This is useful when callers want a budget-aware system prompt string
    /// while preserving the role/system/session/task layering semantics.
    pub fn compose_with_budget(&self, token_budget: usize) -> Result<String> {
        let scorer = self.composition_scorer();
        let ctx = self.composition_context();
        self.compose_with_budget_and_scorer(token_budget, scorer.as_ref(), &ctx)
    }

    /// Compose the section form under a token budget using an explicit scorer/context pair.
    pub fn compose_with_budget_and_scorer(
        &self,
        token_budget: usize,
        scorer: &dyn ScoreFn,
        ctx: &Context,
    ) -> Result<String> {
        let sections = self.build_sections();
        let signals = sections
            .into_iter()
            .map(PromptSection::into_signal)
            .collect::<Result<Vec<_>>>()?;
        let composed =
            PromptComposer::new().compose(&signals, &Budget::tokens(token_budget), scorer, ctx)?;
        composed.body.as_text().map(str::to_string)
    }

    /// Compose under a token budget and return prompt text plus selection metadata.
    pub fn compose_build_with_budget(&self, token_budget: usize) -> Result<PromptBuild> {
        self.compose_build_with_budget_and_composer(token_budget, PromptComposer::new())
    }

    /// Compose under a token budget with a caller-supplied composer.
    ///
    /// Use this when the runner has loaded learning bidders or wants an
    /// explicit [`crate::CompositionStrategy`].
    pub fn compose_build_with_budget_and_composer(
        &self,
        token_budget: usize,
        composer: PromptComposer,
    ) -> Result<PromptBuild> {
        let sections = self.build_sections();
        self.compose_build_from_sections_with_budget_and_composer(sections, token_budget, composer)
    }

    /// Compose with learned section-effectiveness and return selection metadata.
    pub fn compose_build_with_budget_and_section_effectiveness(
        &self,
        token_budget: usize,
        section_effectiveness: &SectionEffectivenessRegistry,
    ) -> Result<PromptBuild> {
        self.compose_build_with_budget_section_effectiveness_and_composer(
            token_budget,
            section_effectiveness,
            PromptComposer::new(),
        )
    }

    /// Compose with learned section-effectiveness and a caller-supplied composer.
    pub fn compose_build_with_budget_section_effectiveness_and_composer(
        &self,
        token_budget: usize,
        section_effectiveness: &SectionEffectivenessRegistry,
        composer: PromptComposer,
    ) -> Result<PromptBuild> {
        let sections = self.build_sections_with_section_effectiveness(section_effectiveness);
        self.compose_build_from_sections_with_budget_and_composer(sections, token_budget, composer)
    }

    /// Compose caller-supplied canonical sections under a token budget.
    ///
    /// The sections are scored with this role specification's canonical scorer
    /// and context, then passed through the supplied [`PromptComposer`]. This
    /// lets callers replace section content or attach attribution before
    /// scoring without reimplementing role prompt composition or introducing a
    /// dependency from `roko-compose` to the caller's policy store.
    pub fn compose_build_from_sections_with_budget_and_composer(
        &self,
        sections: Vec<PromptSection>,
        token_budget: usize,
        composer: PromptComposer,
    ) -> Result<PromptBuild> {
        let scorer = self.composition_scorer();
        let ctx = self.composition_context();
        self.compose_sections_to_build(sections, token_budget, composer, scorer.as_ref(), &ctx)
    }

    /// Build the prompt and validate it against a model context window.
    ///
    /// If the composed prompt exceeds 30% of the available window, the
    /// builder re-runs composition with a tighter budget to drop lower-value
    /// sections. If it exceeds 50% of the window, the prompt is rejected.
    pub fn build_with_context_window(&self, context_window_tokens: usize) -> Result<String> {
        self.build_with_context_window_and_section_effectiveness(context_window_tokens, None)
    }

    /// Build the prompt and validate it against a model context window,
    /// optionally applying learned section-effectiveness.
    pub fn build_with_context_window_and_section_effectiveness(
        &self,
        context_window_tokens: usize,
        section_effectiveness: Option<&SectionEffectivenessRegistry>,
    ) -> Result<String> {
        let spec = self.clone().with_context_window(context_window_tokens);
        let prompt = spec
            .builder_with_section_effectiveness(section_effectiveness)
            .build();
        let prompt_tokens = estimate_tokens(&prompt);
        let soft_limit = context_window_tokens.saturating_mul(3) / 10;
        let hard_limit = context_window_tokens / 2;
        let soft_limit = soft_limit.max(1);
        let hard_limit = hard_limit.max(1);

        if prompt_tokens > hard_limit {
            return Err(RokoError::BudgetExceeded {
                dimension: "system_prompt_tokens",
                used: prompt_tokens,
                limit: hard_limit,
            });
        }

        if prompt_tokens > soft_limit {
            warn!(
                role = %self.role.label(),
                prompt_tokens,
                soft_limit,
                hard_limit,
                "system prompt exceeds the soft context-window budget; recomposing with tighter budget"
            );

            let sections = if let Some(registry) = section_effectiveness {
                spec.build_sections_with_section_effectiveness(registry)
            } else {
                spec.build_sections()
            };
            let scorer = spec.composition_scorer();
            let ctx = spec.composition_context();
            let prompt = spec.compose_sections_with_budget_and_scorer(
                sections,
                soft_limit,
                scorer.as_ref(),
                &ctx,
            )?;
            let prompt_tokens = estimate_tokens(&prompt);

            if prompt_tokens > hard_limit {
                return Err(RokoError::BudgetExceeded {
                    dimension: "system_prompt_tokens",
                    used: prompt_tokens,
                    limit: hard_limit,
                });
            }

            return Ok(prompt);
        }

        Ok(prompt)
    }

    fn compose_sections_with_budget_and_scorer(
        &self,
        sections: Vec<PromptSection>,
        token_budget: usize,
        scorer: &dyn ScoreFn,
        ctx: &Context,
    ) -> Result<String> {
        let signals = sections
            .into_iter()
            .map(PromptSection::into_signal)
            .collect::<Result<Vec<_>>>()?;
        let composed =
            PromptComposer::new().compose(&signals, &Budget::tokens(token_budget), scorer, ctx)?;
        composed.body.as_text().map(str::to_string)
    }

    fn compose_sections_to_build(
        &self,
        sections: Vec<PromptSection>,
        token_budget: usize,
        composer: PromptComposer,
        scorer: &dyn ScoreFn,
        ctx: &Context,
    ) -> Result<PromptBuild> {
        let signals = sections
            .into_iter()
            .map(PromptSection::into_signal)
            .collect::<Result<Vec<_>>>()?;
        let composed = composer.compose(&signals, &Budget::tokens(token_budget), scorer, ctx)?;
        let prompt = composed.body.as_text().map(str::to_string)?;
        let sections_kept = composed
            .tag("sections")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        let sections_dropped = composed
            .tag("sections_dropped")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        let manifest = composed
            .tag(COMPOSITION_MANIFEST_TAG)
            .and_then(CompositionManifest::from_tag_value);

        let mut build = PromptBuild::new(prompt)
            .with_strategy(if self.gate_feedback.is_empty() {
                ContextStrategy::Full
            } else {
                ContextStrategy::Retry
            })
            .with_playbook_hits(self.relevant_playbooks.len())
            .with_section_counts(sections_kept, sections_dropped);
        if let Some(manifest) = manifest {
            build = build.with_composition_manifest(manifest);
        }
        Ok(build)
    }

    fn composition_context(&self) -> Context {
        let mut ctx = Context::now();
        if let Some(goal) = self.task_context.goal_text() {
            ctx = ctx.with_goal(goal);
        }
        ctx
    }

    fn composition_scorer(&self) -> Box<dyn ScoreFn> {
        if let Some(goal) = self.task_context.goal_text() {
            Box::new(GoalDirectedHeuristicScorer::new(goal))
        } else {
            Box::new(SectionScorer::new())
        }
    }
}

/// The MCP tools stanza: tells agents to prefer the free MCP tools over
/// shelling out. [`tool_allowlist_instructions`] adds it when the dispatch has
/// MCP servers.
pub const MCP_TOOLS_STANZA: &str = "\
## MCP Tools (free, instant)

You have MCP server tools. Use them for file reading, searching, and navigation \
instead of shelling out. They are faster and do not consume subprocess budget.
";

/// Render the tool allowlist guidance block from a comma-separated list.
///
/// The MCP tools stanza is included only when `has_mcp_tools` is `true` so
/// agents are not instructed to use tools that are not actually registered.
#[must_use]
pub fn tool_allowlist_instructions(tools_csv: &str, has_mcp_tools: bool) -> String {
    let csv = tools_csv.trim();
    let mcp_prefix = if has_mcp_tools {
        format!("{MCP_TOOLS_STANZA}\n")
    } else {
        String::new()
    };
    if csv.is_empty() {
        format!(
            "{mcp_prefix}No runtime tool allowlist was supplied. Use only the minimum tools required for the role."
        )
    } else {
        format!(
            "{mcp_prefix}Runtime tool allowlist: {csv}\n\nUse only the tools granted to your role."
        )
    }
}

/// Resolve prompt source metadata for a built-in role.
#[must_use]
pub fn role_prompt_source_for(role: AgentRole) -> RolePromptSource {
    match role {
        AgentRole::Strategist => RolePromptSource {
            source_id: "roko.builtin.role.strategist",
            location: "crates/roko-compose/src/role_identity.rs",
            roko_owned: true,
        },
        AgentRole::Implementer => RolePromptSource {
            source_id: "roko.builtin.role.implementer",
            location: "crates/roko-compose/src/role_identity.rs",
            roko_owned: true,
        },
        AgentRole::Architect => RolePromptSource {
            source_id: "roko.builtin.role.architect",
            location: "crates/roko-compose/src/role_identity.rs",
            roko_owned: true,
        },
        AgentRole::Auditor => RolePromptSource {
            source_id: "roko.builtin.role.auditor",
            location: "crates/roko-compose/src/role_identity.rs",
            roko_owned: true,
        },
        AgentRole::QuickReviewer => RolePromptSource {
            source_id: "roko.builtin.role.quick-reviewer",
            location: "crates/roko-compose/src/role_identity.rs",
            roko_owned: true,
        },
        AgentRole::Scribe => RolePromptSource {
            source_id: "roko.builtin.role.scribe",
            location: "crates/roko-compose/src/role_identity.rs",
            roko_owned: true,
        },
        AgentRole::Critic => RolePromptSource {
            source_id: "roko.builtin.role.critic",
            location: "crates/roko-compose/src/role_identity.rs",
            roko_owned: true,
        },
        AgentRole::AutoFixer => RolePromptSource {
            source_id: "roko.builtin.role.auto-fixer",
            location: "crates/roko-compose/src/role_identity.rs",
            roko_owned: true,
        },
        AgentRole::IntegrationTester => RolePromptSource {
            source_id: "roko.builtin.role.integration-tester",
            location: "crates/roko-compose/src/role_identity.rs",
            roko_owned: true,
        },
        AgentRole::Refactorer => RolePromptSource {
            source_id: "roko.builtin.role.refactorer",
            location: "crates/roko-compose/src/role_identity.rs",
            roko_owned: true,
        },
        AgentRole::Researcher => RolePromptSource {
            source_id: "roko.builtin.role.researcher",
            location: "crates/roko-compose/src/role_identity.rs",
            roko_owned: true,
        },
        AgentRole::Conductor => RolePromptSource {
            source_id: "roko.builtin.role.conductor",
            location: "crates/roko-compose/src/role_identity.rs",
            roko_owned: true,
        },
        other => RolePromptSource {
            source_id: "roko.builtin.role.generic",
            location: other.label(),
            roko_owned: true,
        },
    }
}

/// Build the manifest prompt-policy contract for an existing built-in role.
///
/// RT11 keeps current prompt rendering in code, but records the source and
/// section ids in the same typed contract future manifest-backed roles will use.
#[must_use]
pub fn builtin_prompt_policy_for(role: AgentRole) -> PromptPolicy {
    if let Ok(Some(loaded)) = builtin_role_policy_from_manifest(role) {
        return loaded.prompt_policy;
    }

    let source = role_prompt_source_for(role);
    let mut policy = PromptPolicy::builtin(role);
    policy.provenance = PolicyProvenance {
        source_id: source.source_id.to_string(),
        path: Some(source.location.to_string()),
        owner: Some("roko-compose".to_string()),
        generated_by: Some("RoleSystemPromptSpec".to_string()),
    };
    if let Some(section) = policy
        .sections
        .iter_mut()
        .find(|section| section.section_id == "role_identity")
    {
        section.source = PromptSectionSource::builtin(source.source_id);
        section.provenance = policy.provenance.clone();
    }
    policy
}

/// Build the manifest role-profile contract for an existing built-in role.
#[must_use]
pub fn builtin_role_profile_for(role: AgentRole) -> roko_core::RoleProfile {
    if let Ok(Some(loaded)) = builtin_role_policy_from_manifest(role) {
        return loaded.role_profile;
    }

    roko_core::RoleProfile::builtin(role, roko_agent::safety::role_permissions(role))
}

/// Build a manifest compatibility view for existing built-in roles.
#[must_use]
pub fn builtin_role_policy_manifest_for(
    roles: impl IntoIterator<Item = AgentRole>,
) -> RolePolicyManifest {
    let mut manifest = RolePolicyManifest {
        schema_version: roko_core::CURRENT_POLICY_MANIFEST_SCHEMA_VERSION,
        roles: Vec::new(),
        prompt_policies: Vec::new(),
    };
    for role in roles {
        manifest.roles.push(builtin_role_profile_for(role));
        manifest
            .prompt_policies
            .push(builtin_prompt_policy_for(role));
    }
    manifest
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt::SectionPriority;
    use roko_learn::playbook::Playbook;
    use roko_learn::skill_library::Skill;
    use std::collections::HashSet;

    fn surface_prompt(surface: PromptSurface, role: AgentRole, tools: &str) -> String {
        RoleSystemPromptSpec::new(role, TaskContext::new(""), tools)
            .with_surface(surface)
            .build()
    }

    #[test]
    fn each_surface_opens_with_its_identity() {
        use crate::role_identity::{CHAT, EDITOR_CODE, EDITOR_PLAN, EDITOR_RESEARCH, IMPLEMENTER};
        let first_line = |text: &str| text.lines().next().unwrap_or_default().to_owned();
        let cases = [
            (PromptSurface::PlanTask, AgentRole::Implementer, IMPLEMENTER),
            (PromptSurface::Editor, AgentRole::Strategist, EDITOR_PLAN),
            (
                PromptSurface::Editor,
                AgentRole::Researcher,
                EDITOR_RESEARCH,
            ),
            (PromptSurface::Editor, AgentRole::Implementer, EDITOR_CODE),
            (PromptSurface::Editor, AgentRole::Refactorer, EDITOR_CODE),
            (PromptSurface::Chat, AgentRole::Implementer, CHAT),
        ];
        for (surface, role, identity) in cases {
            let prompt = surface_prompt(surface, role, "read_file");
            assert!(
                prompt.starts_with(&first_line(identity)),
                "{surface:?}/{role:?} opens with:\n{prompt}"
            );
        }
    }

    #[test]
    fn an_interactive_surface_with_no_allowlist_names_no_tools() {
        let editor = surface_prompt(PromptSurface::Editor, AgentRole::Implementer, "");
        assert!(!editor.contains("tool allowlist"), "{editor}");
        let editor = surface_prompt(PromptSurface::Editor, AgentRole::Implementer, "read_file");
        assert!(
            editor.contains("Runtime tool allowlist: read_file"),
            "{editor}"
        );
        let task = surface_prompt(PromptSurface::PlanTask, AgentRole::Implementer, "");
        assert!(
            task.contains("No runtime tool allowlist was supplied"),
            "{task}"
        );
    }

    #[test]
    fn mcp_tools_stanza_mentions_mcp() {
        assert!(MCP_TOOLS_STANZA.contains("MCP"));
        assert!(MCP_TOOLS_STANZA.contains("free"));
    }

    #[test]
    fn role_identities_are_non_empty_and_distinct_for_core_roles() {
        let roles = [
            AgentRole::Strategist,
            AgentRole::Implementer,
            AgentRole::Architect,
            AgentRole::Auditor,
            AgentRole::QuickReviewer,
            AgentRole::Scribe,
            AgentRole::Critic,
            AgentRole::AutoFixer,
            AgentRole::IntegrationTester,
            AgentRole::Refactorer,
            AgentRole::Conductor,
        ];
        let ids: Vec<String> = roles.into_iter().map(role_identity_for).collect();
        assert!(ids.iter().all(|id| !id.trim().is_empty()));
        let unique: HashSet<String> = ids.into_iter().collect();
        assert_eq!(unique.len(), roles.len());
    }

    #[test]
    fn built_in_role_prompt_sources_are_roko_owned() {
        let roles = std::iter::once(AgentRole::Conductor).chain(AgentRole::ALL_AGENTS);
        for role in roles {
            let source = role_prompt_source_for(role);
            assert!(
                source.roko_owned,
                "{} source is not Roko-owned",
                role.label()
            );
            assert!(
                source.source_id.starts_with("roko.builtin.role."),
                "{} source id should be Roko-owned: {}",
                role.label(),
                source.source_id
            );
            assert!(
                !source.location.contains("mori") && !source.location.contains("bardo"),
                "{} source location leaks legacy project name: {}",
                role.label(),
                source.location
            );
        }
    }

    #[test]
    fn built_in_manifest_contracts_validate() {
        let manifest = builtin_role_policy_manifest_for([
            AgentRole::Implementer,
            AgentRole::Architect,
            AgentRole::QuickReviewer,
        ]);

        manifest.validate().expect("built-in manifest contracts");
        assert_eq!(manifest.roles[0].role_id, "implementer");
        assert_eq!(
            manifest.prompt_policies[0].provenance.source_id,
            "roko.builtin.role-manifest.core"
        );
        assert_eq!(
            manifest.prompt_policies[0].sections[0].source.id,
            "roko.builtin.role.implementer.identity"
        );
        assert_eq!(
            manifest.prompt_policies[0].sections[0].source.kind,
            "manifest"
        );
    }

    #[test]
    fn manifest_backed_core_roles_expose_profile_version_and_prompt_policy() {
        for role in manifest_backed_core_roles() {
            let loaded = builtin_role_policy_from_manifest(*role)
                .expect("built-in manifest validates")
                .expect("core role is manifest backed");

            assert_eq!(loaded.role_profile.role_id, role.label());
            assert_eq!(loaded.role_profile.version, "1.0.0");
            assert_eq!(
                loaded.role_profile.default_prompt_policy,
                loaded.prompt_policy.policy_id
            );
            assert!(
                loaded
                    .prompt_policy
                    .sections
                    .iter()
                    .any(|section| section.section_id == "role_identity"
                        && section.source.kind == "manifest"),
                "{} should have manifest role identity source",
                role.label()
            );
        }
    }

    #[test]
    fn manifest_backed_role_output_and_gate_expectations_are_structured() {
        let reviewer_roles = [
            AgentRole::Architect,
            AgentRole::Auditor,
            AgentRole::QuickReviewer,
        ];

        for role in reviewer_roles {
            let profile = builtin_role_profile_for(role);
            let schema = profile.output_schema.expect("review output schema");
            assert_eq!(schema.schema_id, "roko.review.verdict-v1");
            assert_eq!(schema.format, roko_core::OutputFormat::Toml);
            assert!(schema.required);
            assert!(profile.gate_expectations.iter().any(|gate| {
                gate.gate_id == "structured-review-verdict"
                    && gate.required
                    && gate.outcome == "passed"
            }));
        }
    }

    #[test]
    fn built_in_runtime_role_prompts_do_not_emit_legacy_project_tokens() {
        let roles = std::iter::once(AgentRole::Conductor).chain(AgentRole::ALL_AGENTS);
        for role in roles {
            let spec = RoleSystemPromptSpec::new(
                role,
                TaskContext::new("Check prompt provenance.").with_plan_id("RT10"),
                "Read,Edit,Bash",
            );
            let prompt = spec.build().to_lowercase();
            for forbidden in [".mori", "bardo", "mori"] {
                assert!(
                    !prompt.contains(forbidden),
                    "{} prompt leaked forbidden token {forbidden:?}",
                    role.label()
                );
            }
        }
    }

    #[test]
    fn built_prompt_includes_context_and_tool_guidance() {
        let ctx = TaskContext::new("Implement task wiring")
            .with_plan_id("042-agent-lifecycle")
            .with_goal("keep routing and prompt composition aligned")
            .with_workspace("roko-cli orchestration")
            .with_context(
                "## Relevant Context\n\n### Knowledge\n- [Heuristic] Keep the prompt compact.",
            )
            .with_domain_notes("Focus on runtime prompt-path parity.");
        let spec = RoleSystemPromptSpec::new(AgentRole::Implementer, ctx, "Read,Edit,Bash")
            .with_extra_conventions("Prefer additive changes.");
        let prompt = spec.build();
        assert!(prompt.contains("Plan: 042-agent-lifecycle"));
        assert!(prompt.contains("Goal: keep routing and prompt composition aligned"));
        assert!(prompt.contains("Task: Implement task wiring"));
        assert!(prompt.contains("Workspace: roko-cli orchestration"));
        assert!(prompt.contains("## Relevant Context"));
        assert!(prompt.contains("Runtime tool allowlist: Read,Edit,Bash"));
        assert!(prompt.contains("Prefer additive changes."));
    }

    /// bug-7ecea3: every system prompt's conventions opened with roko's own repository layout,
    /// a "Plans context layout" naming `.roko/plans/workspace-map.md` "instead of find/ls on
    /// crates/" and three more files that exist in no workspace. The conventions now carry the
    /// default rules and the caller's own, and no layout.
    #[test]
    fn conventions_carry_no_roko_repo_layout() {
        for role in [
            AgentRole::Implementer,
            AgentRole::Conductor,
            AgentRole::Researcher,
        ] {
            let spec = RoleSystemPromptSpec::new(role, TaskContext::new("Wire it"), "Read,Edit");
            let conventions = spec.conventions_text();
            assert!(!conventions.contains("crates/"), "{role:?}: {conventions}");
            assert!(
                !conventions.contains(".roko/plans/workspace-map.md"),
                "{role:?}: {conventions}"
            );
            assert!(
                conventions.starts_with(DEFAULT_CONVENTIONS_SUFFIX),
                "{conventions}"
            );
            let prompt = spec.build();
            assert!(!prompt.contains("workspace-map.md"), "{role:?}");
        }
    }

    #[test]
    fn built_prompt_includes_affect_guidance() {
        let ctx = TaskContext::new("Implement affect wiring");
        let spec = RoleSystemPromptSpec::new(AgentRole::Conductor, ctx, "Read,Edit")
            .with_affect_state(Some(PadState::new(0.0, 0.8, 0.0)));

        let prompt = spec.build();
        assert!(prompt.contains("You are under time pressure, focus on the most critical path."));
    }

    #[test]
    fn built_prompt_includes_bounded_gate_feedback_layer() {
        let ctx = TaskContext::new("Fix the retry failure");
        let spec = RoleSystemPromptSpec::new(AgentRole::Implementer, ctx, "Read,Edit")
            .with_raw_gate_feedback(
                "noise\nerror[E0308]: mismatched types\n --> src/lib.rs:4:1",
                2,
            );

        let prompt = spec.build();

        assert!(prompt.contains("## Previous Verify Failure"));
        assert!(prompt.contains("Gate rung: 2"));
        assert!(prompt.contains("error[E0308]"));
        assert!(!prompt.contains("noise"));
    }

    #[test]
    fn model_hint_adapts_prompt_for_known_models() {
        let ctx = TaskContext::new("Implement model hint adaptation");
        let baseline = RoleSystemPromptSpec::new(AgentRole::Implementer, ctx.clone(), "Read,Edit");
        let claude_hinted =
            RoleSystemPromptSpec::new(AgentRole::Implementer, ctx.clone(), "Read,Edit")
                .with_model_hint("claude-sonnet-4-20250514");
        let openai_hinted =
            RoleSystemPromptSpec::new(AgentRole::Implementer, ctx.clone(), "Read,Edit")
                .with_model_hint("gpt-4o");

        assert_eq!(
            claude_hinted.model_hint.as_deref(),
            Some("claude-sonnet-4-20250514")
        );

        // Known models produce different prompts than baseline.
        let baseline_prompt = baseline.build();
        let claude_prompt = claude_hinted.build();
        let openai_prompt = openai_hinted.build();
        assert_ne!(baseline_prompt, claude_prompt);
        assert_ne!(baseline_prompt, openai_prompt);
        assert!(claude_prompt.contains("XML"));
        assert!(openai_prompt.contains("JSON"));

        // Unknown model slug produces the same prompt as baseline.
        let unknown = RoleSystemPromptSpec::new(AgentRole::Implementer, ctx, "Read,Edit")
            .with_model_hint("glm-5.1");
        assert_eq!(baseline_prompt, unknown.build());
    }

    #[test]
    fn relevant_skills_are_forwarded_into_the_prompt_builder() {
        let ctx = TaskContext::new("Implement skill injection");
        let skill = Skill::new(
            "git_fixup",
            "Use fixup commits for focused rewrites.",
            "Use fixup commits and autosquash to keep history tidy.",
        );

        let prompt = RoleSystemPromptSpec::new(AgentRole::Implementer, ctx, "Read,Edit")
            .with_relevant_skills(&[skill])
            .build();

        assert!(prompt.contains("## Relevant Techniques"));
        assert!(prompt.contains("Use fixup commits"));
    }

    #[test]
    fn relevant_playbooks_are_forwarded_into_the_prompt_builder() {
        let ctx = TaskContext::new("Implement REST API");
        let mut playbook = Playbook::new("pb-implement-api", "Implement REST API");
        playbook.name = "implement-api".to_string();

        let prompt = RoleSystemPromptSpec::new(AgentRole::Implementer, ctx, "Read,Edit")
            .with_relevant_playbooks(&[playbook])
            .build();

        assert!(prompt.contains("## Relevant Techniques"));
        assert!(prompt.contains("Playbook: implement-api (pb-implement-api)"));
    }

    #[test]
    fn compose_with_budget_keeps_critical_sections() {
        let ctx = TaskContext::new("Implement prompt wiring")
            .with_plan_id("123")
            .with_workspace("workspace")
            .with_domain_notes(&"X".repeat(8_000));
        let spec = RoleSystemPromptSpec::new(AgentRole::Conductor, ctx, "Read,Edit")
            .with_extra_conventions("Y".repeat(8_000))
            .add_anti_pattern("Z".repeat(8_000));

        let sections = spec.build_sections();
        let critical_tokens = sections
            .iter()
            .filter(|s| s.priority == SectionPriority::Critical)
            .map(PromptSection::estimated_tokens)
            .sum::<usize>();

        let prompt = spec
            .compose_with_budget(critical_tokens)
            .expect("composition should keep critical layers");

        assert!(prompt.contains("--- role_identity ---"));
        assert!(prompt.contains("--- task_context ---"));
        assert!(!prompt.contains("--- conventions ---"));
        assert!(!prompt.contains("--- domain_context ---"));
        assert!(!prompt.contains("--- tool_instructions ---"));
        assert!(!prompt.contains("--- anti_patterns ---"));
    }

    #[test]
    fn compose_build_with_budget_returns_auction_manifest() {
        let ctx = TaskContext::new("Implement prompt metadata");
        // Budget must exceed the role_identity section size (~1100 tokens for
        // implementer). 2048 gives comfortable headroom.
        let build = RoleSystemPromptSpec::new(AgentRole::Implementer, ctx, "Read,Edit")
            .compose_build_with_budget(2048)
            .expect("composition build");

        let manifest = build
            .composition_manifest
            .expect("composition manifest sidecar");
        assert_eq!(build.sections_kept, manifest.included.len());
        assert!(
            manifest
                .included
                .iter()
                .any(|section| section.name == "role_identity")
        );
    }

    #[test]
    fn compose_from_unmodified_sections_matches_existing_compose_path() {
        let ctx = TaskContext::new("Keep baseline composition stable")
            .with_plan_id("baseline-plan")
            .with_context("bounded context");
        let spec = RoleSystemPromptSpec::new(AgentRole::Implementer, ctx, "Read,Edit")
            .with_extra_conventions("Keep changes focused.");

        let existing = spec
            .compose_build_with_budget_and_composer(4_096, PromptComposer::new())
            .expect("existing composition path");
        let supplied = spec
            .compose_build_from_sections_with_budget_and_composer(
                spec.build_sections(),
                4_096,
                PromptComposer::new(),
            )
            .expect("supplied-sections composition path");

        assert_eq!(supplied.prompt, existing.prompt);
        assert_eq!(
            supplied.composition_manifest, existing.composition_manifest,
            "unmodified caller-supplied sections must preserve selection metadata"
        );
    }

    #[test]
    fn compose_from_supplied_sections_preserves_policy_and_emits_attribution() {
        let ctx = TaskContext::new("Implement an assigned prompt variant");
        let spec = RoleSystemPromptSpec::new(AgentRole::Implementer, ctx, "Read,Edit")
            .with_extra_conventions("ORIGINAL_CONVENTIONS_CONTENT");
        let mut sections = spec.build_sections();
        let conventions = sections
            .iter_mut()
            .find(|section| section.name == "conventions")
            .expect("canonical conventions section");
        let policy = (
            conventions.section_id.clone(),
            conventions.priority,
            conventions.cache_layer,
            conventions.placement,
            conventions.hard_cap,
            conventions.bidder,
        );

        conventions.content = "ASSIGNED_CONVENTIONS_CONTENT".into();
        conventions.source_type = Some("prompt_experiment".into());
        conventions.source_id = Some("variant-a".into());
        conventions.provenance = Some("experiment:experiment-a:variant-a".into());
        conventions.experiment_id = Some("experiment-a".into());

        assert_eq!(
            (
                conventions.section_id.clone(),
                conventions.priority,
                conventions.cache_layer,
                conventions.placement,
                conventions.hard_cap,
                conventions.bidder,
            ),
            policy,
            "content replacement must not alter canonical policy metadata"
        );

        let build = spec
            .compose_build_from_sections_with_budget_and_composer(
                sections,
                64_000,
                PromptComposer::new(),
            )
            .expect("composition from supplied sections");

        assert!(build.prompt.contains("ASSIGNED_CONVENTIONS_CONTENT"));
        assert!(!build.prompt.contains("ORIGINAL_CONVENTIONS_CONTENT"));
        let manifest = build.composition_manifest.expect("composition manifest");
        let included = manifest
            .included
            .iter()
            .find(|section| section.name == "conventions")
            .expect("assigned section included");
        assert!(included.action_id.contains("prompt-experiment"));
        assert!(included.action_id.contains("variant-a"));
        assert!(included.action_id.contains("experiment-a"));
    }

    #[test]
    fn compose_with_budget_uses_goal_aware_active_inference_scoring() {
        let ctx = TaskContext::new("Compose goal-aware prompt sections")
            .with_goal("reduce routing latency");
        let spec = RoleSystemPromptSpec::new(AgentRole::Implementer, ctx, "Read,Edit")
            .with_extra_conventions("Prefer the fastest viable path.")
            .with_pheromones(&[ContextChunk {
                content: "- [Threat] context assembly is too slow.".to_string(),
                source: crate::ContextSource::RecentSignal {
                    signal_id: "pheromone-1".to_string(),
                    plan_id: "plan-x".to_string(),
                    kind: "pheromone".to_string(),
                },
                relevance: 0.95,
                track_record: Some(0.9),
                confidence: Some(0.8),
                recency: Some(0.95),
                emotional_tag: None,
            }]);
        let sections = spec.build_sections();
        let critical_budget = sections
            .iter()
            .filter(|section| section.priority == SectionPriority::Critical)
            .map(PromptSection::estimated_tokens)
            .sum::<usize>();
        let active_signal_budget = sections
            .iter()
            .find(|section| section.name == "active_signals")
            .map(PromptSection::estimated_tokens)
            .unwrap_or(0);

        let prompt = spec
            .compose_with_budget(critical_budget + active_signal_budget + 96)
            .expect("composition should succeed");

        assert!(prompt.contains("Goal: reduce routing latency"));
        assert!(prompt.contains("context assembly is too slow"));
    }

    /// S02 L9: the pinned and droppable lists split every canonical section
    /// in two. Every Critical section is pinned, and every droppable one sits
    /// below the Critical band; `[sections] pinned` keeps a droppable section
    /// in, and so does raising it to Critical.
    #[test]
    fn droppable_sections_are_the_optional_bands_minus_pinned() {
        let chunk = ContextChunk {
            content: "- [Threat] context assembly is too slow.".to_string(),
            source: crate::ContextSource::RecentSignal {
                signal_id: "pheromone-1".to_string(),
                plan_id: "plan-x".to_string(),
                kind: "pheromone".to_string(),
            },
            relevance: 0.95,
            track_record: Some(0.9),
            confidence: Some(0.8),
            recency: Some(0.95),
            emotional_tag: None,
        };
        let raw = "noise\nerror[E0425]: cannot find value\n --> src/lib.rs:7:5";
        let sections = SystemPromptBuilder::new("You are the Implementer.")
            .with_conventions("Use snake_case")
            .with_model_hint("claude-sonnet-4-6")
            .with_tools("Use the Read tool")
            .with_domain("Domain notes")
            .with_context("Files in scope")
            .with_pheromones(&[chunk])
            .with_task("Implement feature X")
            .with_raw_gate_feedback(raw, 3)
            .with_playbooks(&[Playbook::new("pb-feature", "Implement feature X")])
            .with_tool_hints("Read a file before you edit it")
            .add_anti_pattern("Do not push branches directly.")
            .with_affect_state(Some(PadState::new(0.0, 0.8, 0.0)))
            .build_sections();
        let built: HashSet<&str> = sections
            .iter()
            .map(|section| section.name.as_str())
            .collect();
        let listed: HashSet<&str> = PINNED_SECTIONS
            .iter()
            .chain(&DROPPABLE_SECTIONS)
            .copied()
            .collect();
        assert_eq!(built, listed, "every canonical section is in one list");
        for section in &sections {
            let pinned = PINNED_SECTIONS.contains(&section.name.as_str());
            assert_ne!(is_droppable_section(section, &[]), pinned, "{section:?}");
            if section.priority == SectionPriority::Critical {
                assert!(pinned, "{section:?}");
            }
        }

        let conventions = sections
            .iter()
            .find(|section| section.name == "conventions")
            .expect("the conventions section");
        assert!(is_droppable_section(conventions, &[]));
        let pinned = ["conventions".to_string()];
        assert!(!is_droppable_section(conventions, &pinned));
        let raised = conventions.clone().with_priority(SectionPriority::Critical);
        assert!(!is_droppable_section(&raised, &[]));
    }
}
