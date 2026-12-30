//! Skills: reusable capabilities a prompt can carry.
//!
//! A [`Skill`] captures a named capability with a prompt template, the tools
//! it depends on, example input/output pairs and its validation record. The
//! prompt builders render the skills a caller hands them (roko-compose's
//! `relevant_techniques` section), and the TUI's skills view reads them.
//! [`evolve_skills`] turns episode outcomes into [`SkillUpdate`]s.
//!
//! No store holds skills: the JSON-file-backed `SkillLibrary` and its
//! LLM-judged extraction had no production caller and were deleted
//! (find-2630b0), so nothing hands a prompt any skills today.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A reusable capability the agent can invoke.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Skill {
    /// Stable identifier for the skill record.
    #[serde(default)]
    pub id: String,
    /// Human-readable name for the skill.
    /// Unique, human-readable identifier for the skill (`snake_case` preferred).
    pub name: String,
    /// One-line description of what the skill does.
    pub summary: String,
    /// Prompt template injected when the skill is selected.
    pub prompt_template: String,
    /// When to apply this skill.
    #[serde(default)]
    pub precondition: String,
    /// Procedure or tool-call sequence summary.
    #[serde(default)]
    pub procedure: String,
    /// Expected result after following the procedure.
    #[serde(default)]
    pub postcondition: String,
    /// Confidence in `[0.0, 1.0]`, derived from validation outcomes.
    #[serde(default)]
    pub confidence: f64,
    /// Episode IDs this skill was extracted from.
    #[serde(default)]
    pub source_episodes: Vec<String>,
    /// Number of successful validations.
    #[serde(default)]
    pub validations: u64,
    /// Number of failed applications.
    #[serde(default)]
    pub failures: u64,
    /// Task categories where the skill applies.
    #[serde(default)]
    pub task_categories: Vec<String>,
    /// RFC3339 timestamp when the skill was created.
    #[serde(default)]
    pub created_at: String,
    /// RFC3339 timestamp of the last validation outcome.
    #[serde(default)]
    pub last_validated_at: Option<String>,
    /// Names of tools this skill expects the caller to expose.
    #[serde(default)]
    pub required_tools: Vec<String>,
    /// Illustrative inputs the skill was designed for.
    #[serde(default)]
    pub example_inputs: Vec<String>,
    /// Illustrative outputs corresponding to `example_inputs`.
    #[serde(default)]
    pub example_outputs: Vec<String>,
    /// Free-form tags, matched by task tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Smoothed success rate in `[0.0, 1.0]`. Starts at `0.0`.
    #[serde(default)]
    pub success_rate: f64,
    /// Number of times the skill has been used.
    #[serde(default)]
    pub usage_count: u64,

    // ── Voyager-style extraction fields (§16.3.2-16.3.4) ───────────
    /// Longer description (1-2 sentences) of the skill's purpose.
    #[serde(default)]
    pub description: String,
    /// Plan identifier where this skill was first extracted.
    #[serde(default)]
    pub plan_id: String,
    /// Files touched in the originating task.
    #[serde(default)]
    pub files: Vec<String>,
    /// Numbered-step recipe extracted from a successful episode (≤750 chars).
    #[serde(default)]
    pub pattern: String,
    /// Eval score from the originating episode, in `[0.0, 1.0]`.
    #[serde(default)]
    pub score: f64,
    /// When the skill was first extracted.
    #[serde(default)]
    pub first_seen: Option<DateTime<Utc>>,
    /// When the skill was last injected into a prompt.
    #[serde(default)]
    pub last_matched: Option<DateTime<Utc>>,
    /// How many prompts have had this skill injected.
    #[serde(default)]
    pub match_count: u32,
    /// Of those injections, how many led to a gate pass.
    #[serde(default)]
    pub validated_count: u32,
    /// Task category for dedup (skills sharing ≥70% tags + same category are duplicates).
    #[serde(default)]
    pub task_category: String,
}

impl Skill {
    /// Construct a new skill with defaults for telemetry + example fields.
    pub fn new(
        name: impl Into<String>,
        summary: impl Into<String>,
        prompt_template: impl Into<String>,
    ) -> Self {
        let name = name.into();
        let summary = summary.into();
        let prompt_template = prompt_template.into();
        Self {
            id: name.clone(),
            name,
            summary: summary.clone(),
            prompt_template: prompt_template.clone(),
            precondition: String::new(),
            procedure: prompt_template,
            postcondition: summary,
            confidence: 0.0,
            source_episodes: Vec::new(),
            validations: 0,
            failures: 0,
            task_categories: Vec::new(),
            created_at: Utc::now().to_rfc3339(),
            last_validated_at: None,
            required_tools: Vec::new(),
            example_inputs: Vec::new(),
            example_outputs: Vec::new(),
            tags: Vec::new(),
            success_rate: 0.0,
            usage_count: 0,
            description: String::new(),
            plan_id: String::new(),
            files: Vec::new(),
            pattern: String::new(),
            score: 0.0,
            first_seen: None,
            last_matched: None,
            match_count: 0,
            validated_count: 0,
            task_category: String::new(),
        }
    }

    /// Construct a structured skill contract with explicit applicability and outcome fields.
    pub fn new_structured(
        id: impl Into<String>,
        name: impl Into<String>,
        precondition: impl Into<String>,
        procedure: impl Into<String>,
        postcondition: impl Into<String>,
    ) -> Self {
        let id = id.into();
        let name = name.into();
        let precondition = precondition.into();
        let procedure = procedure.into();
        let postcondition = postcondition.into();

        Self {
            id: id.clone(),
            name,
            summary: postcondition.clone(),
            prompt_template: procedure.clone(),
            precondition,
            procedure,
            postcondition,
            confidence: 0.0,
            source_episodes: Vec::new(),
            validations: 0,
            failures: 0,
            task_categories: Vec::new(),
            created_at: Utc::now().to_rfc3339(),
            last_validated_at: None,
            required_tools: Vec::new(),
            example_inputs: Vec::new(),
            example_outputs: Vec::new(),
            tags: Vec::new(),
            success_rate: 0.0,
            usage_count: 0,
            description: String::new(),
            plan_id: String::new(),
            files: Vec::new(),
            pattern: String::new(),
            score: 0.0,
            first_seen: None,
            last_matched: None,
            match_count: 0,
            validated_count: 0,
            task_category: String::new(),
        }
    }

    /// Builder helper: attach required tool names.
    #[must_use]
    pub fn with_required_tools<I, S>(mut self, tools: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.required_tools = tools.into_iter().map(Into::into).collect();
        self
    }

    /// Builder helper: attach example input/output pairs.
    #[must_use]
    pub fn with_examples<I, S1, S2>(mut self, pairs: I) -> Self
    where
        I: IntoIterator<Item = (S1, S2)>,
        S1: Into<String>,
        S2: Into<String>,
    {
        for (input, output) in pairs {
            self.example_inputs.push(input.into());
            self.example_outputs.push(output.into());
        }
        self
    }

    /// Builder helper: attach tags.
    #[must_use]
    pub fn with_tags<I, S>(mut self, tags: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.tags = tags.into_iter().map(Into::into).collect();
        self
    }

    /// Builder helper: attach task categories.
    #[must_use]
    pub fn with_task_categories<I, S>(mut self, categories: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.task_categories = categories.into_iter().map(Into::into).collect();
        if self.task_category.is_empty() {
            self.task_category = self.task_categories.first().cloned().unwrap_or_default();
        }
        self
    }

    /// Builder helper: attach source episode IDs.
    #[must_use]
    pub fn with_source_episodes<I, S>(mut self, episode_ids: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.source_episodes = episode_ids.into_iter().map(Into::into).collect();
        self
    }

    fn recompute_confidence(&mut self) {
        let total = self.validations.saturating_add(self.failures);
        self.confidence = if total == 0 {
            self.success_rate.clamp(0.0, 1.0)
        } else {
            #[allow(clippy::cast_precision_loss)]
            let total_f = total as f64;
            #[allow(clippy::cast_precision_loss)]
            let validations_f = self.validations as f64;
            (validations_f / total_f).clamp(0.0, 1.0)
        };
    }

    fn matches_task_category(&self, task_category: &str) -> bool {
        if task_category.is_empty() {
            return true;
        }
        self.task_category == task_category
            || self
                .task_categories
                .iter()
                .any(|category| category == task_category)
    }
}

/// Extract a string from `episode.extra[key]`, defaulting to `""`.
fn extra_str(episode: &crate::episode_logger::Episode, key: &str) -> String {
    episode
        .extra
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// Extract a `Vec<String>` from `episode.extra[key]` (expects a JSON array of strings).
fn extra_strings(episode: &crate::episode_logger::Episode, key: &str) -> Vec<String> {
    episode
        .extra
        .get(key)
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn episode_source_id(episode: &crate::episode_logger::Episode) -> &str {
    if episode.episode_id.trim().is_empty() {
        &episode.id
    } else {
        &episode.episode_id
    }
}

fn episode_files(episode: &crate::episode_logger::Episode) -> Vec<String> {
    dedup_strings(extra_strings(episode, "files"))
}

fn dedup_strings(values: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for value in values {
        if seen.insert(value.clone()) {
            out.push(value);
        }
    }
    out
}

fn episode_tool_sequence(episode: &crate::episode_logger::Episode) -> Vec<String> {
    for key in ["tool_calls", "tool_sequence", "tools_used", "tools"] {
        if let Some(arr) = episode.extra.get(key).and_then(Value::as_array) {
            let tools: Vec<String> = arr.iter().filter_map(extract_tool_name).collect();
            if !tools.is_empty() {
                return tools;
            }
        }
    }

    episode
        .external_actions
        .iter()
        .filter_map(extract_tool_name)
        .collect()
}

fn extract_tool_name(value: &Value) -> Option<String> {
    if let Some(name) = value.as_str().filter(|name| !name.trim().is_empty()) {
        return Some(name.to_string());
    }

    let object = value.as_object()?;
    for key in ["tool_name", "tool", "name", "action_type", "kind"] {
        if let Some(name) = object.get(key).and_then(Value::as_str)
            && !name.trim().is_empty()
        {
            return Some(name.to_string());
        }
    }

    object
        .get("function")
        .and_then(Value::as_object)
        .and_then(|function| function.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .map(ToOwned::to_owned)
}

fn short_hash(hash: &str) -> String {
    hash.chars().take(12).collect()
}

fn sanitize_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "unknown".to_string()
    } else {
        out
    }
}

// ─── EvoSkills learning loop (GATE-06) ──────────────────────────────────────

/// An update to apply to a set of skills after analyzing episode outcomes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SkillUpdate {
    /// A successful episode produced a new skill pattern to add.
    Add {
        /// Skill to register.
        skill: Box<Skill>,
    },
    /// A gate failure produced an anti-pattern to record.
    AddAntiPattern {
        /// Skill name to mark as an anti-pattern.
        skill_name: String,
        /// Description of the anti-pattern.
        anti_pattern: String,
        /// Verify that failed.
        failed_gate: String,
    },
    /// A skill's confidence should be updated based on new evidence.
    UpdateConfidence {
        /// Skill name to update.
        skill_name: String,
        /// Whether the latest usage was successful.
        success: bool,
    },
    /// A skill should be retired (confidence dropped too low).
    Retire {
        /// Skill name to retire.
        skill_name: String,
        /// Reason for retirement.
        reason: String,
    },
}

/// Minimum confidence below which a skill is retired.
const RETIRE_THRESHOLD: f64 = 0.15;

/// Analyze episodes and produce updates to `existing_skills`.
///
/// After successful task completion: extracts skill patterns and adds them.
/// After gate failure: extracts anti-patterns and marks them as avoidable.
/// Skills with very low confidence are flagged for retirement.
#[must_use]
pub fn evolve_skills(
    episodes: &[crate::episode_logger::Episode],
    existing_skills: &[Skill],
) -> Vec<SkillUpdate> {
    let mut updates = Vec::new();

    for episode in episodes {
        // An attempt without a learning label (S01 §4.1), unverified or
        // failed at the provider, neither teaches a pattern nor weakens one.
        let Some(success) = episode.learning_success() else {
            continue;
        };
        let gate_passed = if !episode.gate_verdicts.is_empty() {
            episode.gate_verdicts.iter().all(|v| v.passed)
        } else {
            success
        };

        if success && gate_passed {
            // Successful episode: extract skill pattern.
            let tags = extra_strings(episode, "task_tags");
            let category = extra_str(episode, "task_category");

            // Check for near-duplicate.
            let is_dup = existing_skills.iter().any(|skill| {
                skill.task_category == category && tag_overlap_ratio(&skill.tags, &tags) >= 0.7
            });

            if !is_dup {
                let tool_seq = episode_tool_sequence(episode);
                let files = episode_files(episode);
                let name = format!(
                    "evo_{}_{}_{}",
                    sanitize_component(&category),
                    sanitize_component(&extra_str(episode, "complexity_band")),
                    short_hash(&episode.id),
                );
                let skill = Skill::new(
                    &name,
                    format!(
                        "{} task pattern from episode {}",
                        category,
                        episode_source_id(episode),
                    ),
                    format!("Tool sequence: {}", tool_seq.join(" -> ")),
                )
                .with_tags(tags)
                .with_task_categories(std::iter::once(category))
                .with_source_episodes(std::iter::once(episode_source_id(episode).to_string()));

                let mut skill = skill;
                skill.files = files;
                skill.score = 1.0;
                skill.validations = 1;
                skill.first_seen = Some(Utc::now());
                skill.recompute_confidence();

                updates.push(SkillUpdate::Add {
                    skill: Box::new(skill),
                });
            }

            // Update confidence for matching existing skills.
            for skill in existing_skills {
                if skill.matches_task_category(&extra_str(episode, "task_category")) {
                    updates.push(SkillUpdate::UpdateConfidence {
                        skill_name: skill.name.clone(),
                        success: true,
                    });
                }
            }
        } else {
            // Failed episode: extract anti-pattern.
            let failed_gates: Vec<String> = episode
                .gate_verdicts
                .iter()
                .filter(|v| !v.passed)
                .map(|v| v.gate.clone())
                .collect();

            let category = extra_str(episode, "task_category");

            for gate in &failed_gates {
                let tool_seq = episode_tool_sequence(episode);
                let anti_pattern =
                    format!("AVOID: {} failed after {}", gate, tool_seq.join(" -> "));
                let name = format!(
                    "anti_{}_{}_{}",
                    sanitize_component(gate),
                    sanitize_component(&category),
                    short_hash(&episode.id),
                );

                updates.push(SkillUpdate::AddAntiPattern {
                    skill_name: name,
                    anti_pattern,
                    failed_gate: gate.clone(),
                });
            }

            // Downgrade confidence for matching skills.
            for skill in existing_skills {
                if skill.matches_task_category(&category) {
                    updates.push(SkillUpdate::UpdateConfidence {
                        skill_name: skill.name.clone(),
                        success: false,
                    });
                }
            }
        }
    }

    // Flag skills for retirement if confidence is too low.
    for skill in existing_skills {
        if skill.confidence < RETIRE_THRESHOLD && skill.validations + skill.failures >= 5 {
            updates.push(SkillUpdate::Retire {
                skill_name: skill.name.clone(),
                reason: format!(
                    "confidence {:.2} below threshold {RETIRE_THRESHOLD:.2} after {} evaluations",
                    skill.confidence,
                    skill.validations + skill.failures,
                ),
            });
        }
    }

    updates
}

fn tag_overlap_ratio(a: &[String], b: &[String]) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let set_a: std::collections::BTreeSet<&str> = a.iter().map(String::as_str).collect();
    let set_b: std::collections::BTreeSet<&str> = b.iter().map(String::as_str).collect();
    let intersection = set_a.intersection(&set_b).count();
    let union = set_a.union(&set_b).count();
    if union == 0 {
        0.0
    } else {
        intersection as f64 / union as f64
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn builder_helpers_compose() {
        let skill = Skill::new("builder", "sum", "tmpl")
            .with_required_tools(vec!["a", "b", "c"])
            .with_tags(vec!["x"])
            .with_examples(vec![("q", "r")]);
        assert_eq!(skill.required_tools.len(), 3);
        assert_eq!(skill.tags, vec!["x"]);
        assert_eq!(skill.example_inputs, vec!["q"]);
        assert_eq!(skill.example_outputs, vec!["r"]);
    }

    #[test]
    fn structured_skill_contract_fields_are_preserved() {
        let skill = Skill::new_structured(
            "skill.contract",
            "Contract Skill",
            "When the task requires a compile-test-fix loop",
            "Run cargo check, fix compiler errors, then run targeted tests",
            "The crate compiles and the failing test scope passes",
        )
        .with_task_categories(["implementation", "verification"])
        .with_source_episodes(["ep-001", "ep-002"]);

        assert_eq!(skill.id, "skill.contract");
        assert_eq!(skill.name, "Contract Skill");
        assert_eq!(
            skill.precondition,
            "When the task requires a compile-test-fix loop"
        );
        assert_eq!(
            skill.procedure,
            "Run cargo check, fix compiler errors, then run targeted tests"
        );
        assert_eq!(
            skill.postcondition,
            "The crate compiles and the failing test scope passes"
        );
        assert_eq!(
            skill.task_categories,
            vec!["implementation", "verification"]
        );
        assert_eq!(skill.source_episodes, vec!["ep-001", "ep-002"]);
        assert!(!skill.created_at.is_empty());
    }
}
