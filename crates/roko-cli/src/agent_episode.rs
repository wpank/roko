//! Shared helpers for building lightweight CLI agent execution episodes.

use chrono::{DateTime, Utc};
use roko_core::ContentHash;
use roko_learn::episode_logger::Episode;

fn capture_provider(agent_command: &str, resolved_model: &str) -> String {
    let command = agent_command.trim();
    let model = resolved_model.to_ascii_lowercase();
    if command.eq_ignore_ascii_case("claude") || model.starts_with("claude") {
        "anthropic".to_string()
    } else if command.eq_ignore_ascii_case("codex")
        || command.eq_ignore_ascii_case("openai")
        || model.starts_with("gpt-")
        || model.starts_with("o1")
        || model.starts_with("o3")
        || model.starts_with("o4")
    {
        "openai".to_string()
    } else if command.eq_ignore_ascii_case("ollama") || model.starts_with("ollama/") {
        "ollama".to_string()
    } else {
        command.to_string()
    }
}

fn capture_role(task_kind: &str) -> &'static str {
    if task_kind.starts_with("research-") {
        "Researcher"
    } else {
        "Strategist"
    }
}

fn capture_task_category(task_kind: &str) -> &'static str {
    if task_kind.starts_with("research-") {
        "research"
    } else if task_kind.starts_with("plan-") {
        "scaffolding"
    } else {
        "docs"
    }
}

fn capture_complexity_band(task_kind: &str) -> &'static str {
    if task_kind == "research-analyze" {
        "standard"
    } else if task_kind.starts_with("research-") {
        "deep"
    } else {
        "standard"
    }
}

fn capture_plan_id(task_id: &str) -> Option<&str> {
    task_id
        .rsplit(':')
        .next()
        .filter(|segment| !segment.is_empty())
}

/// Build a lightweight learning episode for a direct CLI agent execution.
///
/// The episode starts at `started_at`, the clock read as the captured work
/// began, and completes `wall_time_ms` later (bug-41e2de). `model` is the
/// model the work ran on; with none (a search API request) the episode names
/// no model.
#[allow(clippy::too_many_arguments)]
pub fn build_capture_episode(
    agent_command: &str,
    model: Option<&str>,
    task_kind: &str,
    task_id: &str,
    prompt: &str,
    output: &str,
    success: bool,
    started_at: DateTime<Utc>,
    wall_time_ms: u64,
    resume_session: Option<&str>,
) -> (Episode, String) {
    let resolved_model = model
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_default()
        .to_string();
    let provider = capture_provider(agent_command, &resolved_model);
    let role = capture_role(task_kind);
    let task_category = capture_task_category(task_kind);
    let complexity_band = capture_complexity_band(task_kind);
    let mut episode = Episode::new(agent_command.to_string(), task_id.to_string());
    episode.kind = "agent_turn".to_string();
    episode.trigger_kind = task_kind.to_string();
    episode.agent_template = role.to_string();
    episode.episode_id = episode.id.clone();
    episode.model = resolved_model.clone();
    episode.input_signal_hash = ContentHash::of(prompt.as_bytes()).to_hex();
    episode.output_signal_hash = ContentHash::of(output.as_bytes()).to_hex();
    episode.set_timing(started_at, wall_time_ms);
    episode.usage.wall_ms = wall_time_ms;
    // A capture carries no tokens or cost, so its cost is a 0 placeholder and
    // no $0 cost record is derived from it. The caller records the call's
    // spend where it has the usage (`AuthoringSpend`).
    episode.mark_cost_unknown();
    episode.success = success;
    episode.turns = 1;
    if !success {
        episode.failure_reason = Some("agent returned non-zero exit code".to_string());
    }
    episode
        .extra
        .insert("role".to_string(), serde_json::json!(role));
    episode
        .extra
        .insert("command".to_string(), serde_json::json!(agent_command));
    episode
        .extra
        .insert("backend".to_string(), serde_json::json!(agent_command));
    episode
        .extra
        .insert("task_kind".to_string(), serde_json::json!(task_kind));
    episode
        .extra
        .insert("task_id".to_string(), serde_json::json!(task_id));
    episode
        .extra
        .insert("model".to_string(), serde_json::json!(resolved_model));
    episode
        .extra
        .insert("provider".to_string(), serde_json::json!(provider.clone()));
    episode.extra.insert(
        "task_category".to_string(),
        serde_json::json!(task_category),
    );
    episode.extra.insert(
        "complexity_band".to_string(),
        serde_json::json!(complexity_band),
    );
    if let Some(plan_id) = capture_plan_id(task_id) {
        episode
            .extra
            .insert("plan_id".to_string(), serde_json::json!(plan_id));
    }
    if let Some(session_id) = resume_session.filter(|value| !value.trim().is_empty()) {
        episode
            .extra
            .insert("session_id".to_string(), serde_json::json!(session_id));
    }
    episode.extra.insert(
        "prompt_chars".to_string(),
        serde_json::json!(prompt.chars().count()),
    );
    episode.extra.insert(
        "output_chars".to_string(),
        serde_json::json!(output.chars().count()),
    );
    episode
        .extra
        .insert("success".to_string(), serde_json::json!(success));
    (episode, provider)
}

#[cfg(test)]
mod tests {
    use super::build_capture_episode;
    use chrono::{DateTime, Utc};

    #[test]
    fn build_capture_episode_maps_scaffolding_metadata() {
        let (episode, provider) = build_capture_episode(
            "claude",
            Some("claude-sonnet-4-6"),
            "plan-generate",
            "plan:generate:demo",
            "prompt body",
            "output body",
            true,
            Utc::now(),
            42,
            Some("sess-1"),
        );

        assert_eq!(provider, "anthropic");
        assert_eq!(episode.kind, "agent_turn");
        assert_eq!(episode.model, "claude-sonnet-4-6");
        assert_eq!(
            episode.extra.get("task_category"),
            Some(&serde_json::json!("scaffolding"))
        );
        assert_eq!(
            episode.extra.get("plan_id"),
            Some(&serde_json::json!("demo"))
        );
        assert_eq!(
            episode.extra.get("session_id"),
            Some(&serde_json::json!("sess-1"))
        );
        assert!(!episode.cost_known(), "a capture records no usage");
    }

    /// A plan-generate capture's episode carries the metadata the records
    /// derived from it read: the cost record takes `extra["role"]` and
    /// `extra["complexity_band"]`, the provider/model outcome `extra["model"]`
    /// and `extra["task_category"]`, and both the call's wall time.
    #[test]
    fn plan_generate_episode_carries_its_record_fields() {
        let (episode, _provider) = build_capture_episode(
            "claude",
            Some("claude-opus-4-6"),
            "plan-generate",
            "plan:generate:my-feature",
            "generate a plan",
            "```toml\n[[task]]\n```",
            true,
            Utc::now(),
            15_000,
            None,
        );

        // role → mapped to Strategist for plan generation
        assert_eq!(
            episode.extra.get("role"),
            Some(&serde_json::json!("Strategist")),
            "the cost record names the capture's role"
        );

        // model → the API slug, as the records name it
        assert_eq!(
            episode.extra.get("model"),
            Some(&serde_json::json!("claude-opus-4-6")),
            "the provider/model outcome names the model's API slug"
        );

        // task_category → should be "scaffolding" for plan generation
        assert_eq!(
            episode.extra.get("task_category"),
            Some(&serde_json::json!("scaffolding")),
            "the provider/model outcome names the task category"
        );

        // complexity_band → should be "standard"
        assert_eq!(
            episode.extra.get("complexity_band"),
            Some(&serde_json::json!("standard")),
            "the cost record names the complexity band"
        );

        assert_eq!(
            episode.usage.wall_ms, 15_000,
            "the records take the call's wall time"
        );
    }

    /// A capture that is neither research nor planning (a docs draft) carries
    /// the same record fields, as a docs task.
    #[test]
    fn docs_capture_episode_carries_its_record_fields() {
        let (episode, _provider) = build_capture_episode(
            "claude",
            Some("claude-sonnet-4-6"),
            "docs-draft",
            "docs:draft:widget",
            "write a draft",
            "# Widget\n\nOverview.",
            true,
            Utc::now(),
            8_500,
            None,
        );

        assert_eq!(
            episode.extra.get("role"),
            Some(&serde_json::json!("Strategist")),
        );
        assert_eq!(
            episode.extra.get("model"),
            Some(&serde_json::json!("claude-sonnet-4-6")),
        );
        assert_eq!(
            episode.extra.get("task_category"),
            Some(&serde_json::json!("docs")),
            "a docs draft is a docs task (not scaffolding)"
        );
        assert!(episode.usage.wall_ms > 0, "latency must be non-zero");
    }

    /// bug-41e2de: a capture episode starts when its work began, as the
    /// caller read the clock then, and completes the work's wall time later.
    /// It does not start and complete at the moment it is built.
    #[test]
    fn capture_episode_starts_before_it_completes() {
        let started_at = DateTime::from_timestamp_millis(1_790_000_000_250).expect("a start");
        let (episode, _provider) = build_capture_episode(
            "claude",
            Some("claude-sonnet-4-6"),
            "plan-generate",
            "plan:generate:demo",
            "prompt body",
            "output body",
            true,
            started_at,
            1_500,
            None,
        );

        assert_eq!(episode.started_at, started_at);
        assert_eq!(
            (episode.completed_at - episode.started_at).num_milliseconds(),
            1_500
        );
        assert!((episode.duration_secs - 1.5).abs() < f64::EPSILON);
        assert_eq!(episode.usage.wall_ms, 1_500);
    }
}
