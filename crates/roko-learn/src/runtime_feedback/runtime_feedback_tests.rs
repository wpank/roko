use std::time::Duration;

use super::cfactor_snapshot::{
    ContextAttributionRecord, KnowledgeConfirmationRecord, convergence_velocity_from_agreement,
    knowledge_integration_rate, social_perceptiveness_from_attribution,
};
use super::episode_helpers::gate_counts_from_episode;
use super::*;
use crate::provider_model_outcome::{
    read_provider_model_outcomes, summarize_provider_model_outcomes,
};
use chrono::Utc;
use serde::Serialize;
use tempfile::TempDir;

fn sample_episode(success: bool) -> Episode {
    let mut ep = Episode::new("claude", "task-1");
    ep.success = success;
    ep.timestamp = Utc::now();
    ep.usage.input_tokens = 123;
    ep.usage.output_tokens = 45;
    ep.usage.cache_read_tokens = 7;
    ep.usage.cost_usd = 0.42;
    ep.usage.wall_ms = 900;
    ep.extra
        .insert("provider".to_string(), serde_json::json!("anthropic"));
    ep.extra
        .insert("model".to_string(), serde_json::json!("claude-opus-4-6"));
    ep.extra
        .insert("role".to_string(), serde_json::json!("Implementer"));
    ep.extra
        .insert("plan_id".to_string(), serde_json::json!("plan-1"));
    ep.extra
        .insert("complexity_band".to_string(), serde_json::json!("standard"));
    ep.extra
        .insert("iteration".to_string(), serde_json::json!(1_u64));
    ep.extra
        .insert("task_tags".to_string(), serde_json::json!(["rust", "fix"]));
    ep.extra.insert(
        "files".to_string(),
        serde_json::json!(["crates/roko-cli/src/run.rs"]),
    );
    ep.extra
        .insert("task_category".to_string(), serde_json::json!("bugfix"));
    ep
}

fn skipped_only_episode() -> Episode {
    let mut ep = sample_episode(true);
    ep.gate_verdicts.clear();
    ep.extra
        .insert("gates_passed".to_string(), serde_json::json!(0_u64));
    ep.extra
        .insert("gates_failed".to_string(), serde_json::json!(0_u64));
    ep.extra
        .insert("gates_skipped".to_string(), serde_json::json!(3_u64));
    ep.extra
        .insert("gates_executed".to_string(), serde_json::json!(0_u64));
    ep
}

#[test]
fn project_paths_keep_learning_state_under_learn_and_episodes_at_root() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = LearningPaths::for_project(tmp.path());
    assert_eq!(paths.root, tmp.path().join(".roko/learn"));
    assert_eq!(
        paths.episodes_jsonl,
        tmp.path().join(".roko/episodes.jsonl")
    );
    assert_eq!(
        paths.cascade_router_json,
        tmp.path().join(".roko/learn/cascade-router.json")
    );
}

#[tokio::test]
async fn project_runtime_appends_only_the_root_episode_log() {
    let tmp = TempDir::new().expect("tempdir");
    let runtime = LearningRuntime::open_for_project(tmp.path())
        .await
        .expect("open project runtime");
    runtime
        .record_completed_run(CompletedRunInput::from_episode(sample_episode(true)))
        .await
        .expect("record capture");

    assert!(tmp.path().join(".roko/episodes.jsonl").is_file());
    assert!(!tmp.path().join(".roko/learn/episodes.jsonl").exists());
    assert!(!tmp.path().join(".roko/memory/episodes.jsonl").exists());
}

#[tokio::test]
async fn project_runtime_migrates_v2_episode_stores_before_append() {
    let tmp = TempDir::new().expect("tempdir");
    let layout = roko_fs::RokoLayout::for_project(tmp.path());
    std::fs::create_dir_all(layout.learn_dir()).expect("create learn dir");
    std::fs::create_dir_all(layout.memory_dir()).expect("create memory dir");
    std::fs::write(layout.version_file(), "2").expect("write version");

    let mut legacy = sample_episode(true);
    legacy.id = "legacy-episode".to_string();
    legacy.episode_id = "legacy-episode".to_string();
    write_jsonl(layout.learn_dir().join("episodes.jsonl"), &[legacy]);

    let runtime = LearningRuntime::open_for_project(tmp.path())
        .await
        .expect("open project runtime");
    let mut appended = sample_episode(false);
    appended.id = "new-episode".to_string();
    appended.episode_id = "new-episode".to_string();
    runtime
        .record_completed_run(CompletedRunInput::from_episode(appended))
        .await
        .expect("record capture");

    assert_eq!(
        layout.read_version().await.expect("read version"),
        Some(roko_fs::LayoutVersion::V3)
    );
    let episodes = EpisodeLogger::read_all_lossy(&layout.episodes_path())
        .await
        .expect("read canonical episodes");
    assert_eq!(episodes.len(), 2);
    assert_eq!(episodes[0].episode_id, "legacy-episode");
    assert_eq!(episodes[1].episode_id, "new-episode");
    assert!(!layout.learn_dir().join("episodes.jsonl").exists());
    assert!(layout.learn_dir().join("episodes.jsonl.v2-legacy").exists());
}

fn episode_at(task_id: &str, minutes_ago: i64, success: bool) -> Episode {
    let mut ep = sample_episode(success);
    ep.id = format!("{task_id}-id");
    ep.episode_id = task_id.to_string();
    ep.task_id = task_id.to_string();
    ep.timestamp = Utc::now() - chrono::Duration::minutes(minutes_ago);
    ep
}

fn episode_with_agent(task_id: &str, minutes_ago: i64, success: bool, agent_id: &str) -> Episode {
    let mut ep = episode_at(task_id, minutes_ago, success);
    ep.agent_id = agent_id.to_string();
    ep
}

fn write_jsonl<T: Serialize>(path: impl AsRef<Path>, values: &[T]) {
    let mut contents = String::new();
    for value in values {
        contents.push_str(&serde_json::to_string(value).unwrap());
        contents.push('\n');
    }
    std::fs::write(path, contents).unwrap();
}

/// The rows of a JSONL file, or none when it does not exist.
fn rows(path: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// bug-d5cddf: a recorder opened on a directory of its own keeps its affect
/// state inside it, where a project's recorder keeps it in `.roko/daimon`.
#[tokio::test]
async fn a_recorder_keeps_its_affect_state_inside_its_root() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("learning");
    let _runtime = LearningRuntime::open_under(&root).await.unwrap();
    assert!(root.join("daimon").is_dir());
    assert!(
        !tmp.path().join("daimon").exists(),
        "nothing lands beside the root"
    );

    let _project = LearningRuntime::open_for_project(tmp.path()).await.unwrap();
    assert!(tmp.path().join(".roko/daimon").is_dir());
}

#[tokio::test]
async fn completed_run_with_unmeasured_cost_writes_no_cost_record() {
    let tmp = TempDir::new().unwrap();
    let runtime = LearningRuntime::open_under(tmp.path()).await.unwrap();

    let mut episode = sample_episode(true);
    episode.usage.cost_usd = 0.0;
    episode.mark_cost_unknown();
    let update = runtime
        .record_completed_run(CompletedRunInput::from_episode(episode))
        .await
        .unwrap();

    // The episode is kept, but a $0 cost row would read as a free run.
    assert_eq!(update.episode_logged, ApplyStatus::Applied);
    assert_ne!(update.cost_logged, ApplyStatus::Applied);
    assert!(rows(&runtime.paths().costs_jsonl).is_empty());
}

#[tokio::test]
async fn a_capture_records_its_episode_cost_and_provider_outcome() {
    let tmp = TempDir::new().unwrap();
    let runtime = LearningRuntime::open_under(tmp.path()).await.unwrap();

    let mut episode = sample_episode(true);
    episode.backend = "claude_cli".to_string();
    let update = runtime
        .record_completed_run(CompletedRunInput::from_episode(episode))
        .await
        .unwrap();

    assert_eq!(update.episode_logged, ApplyStatus::Applied);
    assert_eq!(update.cost_logged, ApplyStatus::Applied);
    assert_eq!(update.provider_model_outcome_recorded, ApplyStatus::Applied);
    assert_eq!(update.efficiency_summary_recorded, ApplyStatus::Applied);
    let costs = rows(&runtime.paths().costs_jsonl);
    assert_eq!(costs.len(), 1, "{costs:?}");
    assert_eq!(costs[0]["provider"], "anthropic");
    assert_eq!(costs[0]["cost_usd"], 0.42);
    let outcomes = read_provider_model_outcomes(&runtime.paths().provider_model_outcomes_jsonl)
        .await
        .unwrap();
    let pass_rates = summarize_provider_model_outcomes(&outcomes, 25);
    assert_eq!(pass_rates.total_records, 1);
    assert_eq!(
        pass_rates.actions[0].action_id,
        "provider:anthropic|model:claude-opus-4-6"
    );
    assert_eq!(pass_rates.actions[0].successes, 1);
    assert_eq!(pass_rates.actions[0].task_types, vec!["bugfix"]);

    let episodes_jsonl = std::fs::read_to_string(&runtime.paths().episodes_jsonl).unwrap();
    let persisted: Episode =
        serde_json::from_str(episodes_jsonl.lines().next().unwrap()).expect("persisted episode");
    assert_eq!(persisted.backend, "claude_cli");
    let pad = persisted
        .extra
        .get("pad")
        .and_then(serde_json::Value::as_object)
        .expect("pad signature");
    assert!(pad.contains_key("pleasure"));
    assert!(pad.contains_key("arousal"));
    assert!(pad.contains_key("dominance"));
}

/// find-e6f156: a capture's caller sets its `success`, and no check settled
/// it, so it trains nothing. A capture that names a model, a role, a
/// playbook, a rule, a skill and gate verdicts, and the efficiency event of
/// a turn with prompt sections, leave every learned store as it was: none
/// is created, and the seeded ones keep their bytes. The capture's own
/// records are written.
#[tokio::test]
async fn a_capture_writes_no_learned_state() {
    let tmp = TempDir::new().unwrap();
    let learn = tmp.path().join(".roko").join("learn");
    std::fs::create_dir_all(&learn).unwrap();
    let seeded = [
        (
            "cascade-router.json",
            r#"{"model_slugs":["claude-opus-4-6"],"confidence_stats":{}}"#,
        ),
        ("experiments.json", r#"{"experiments":{}}"#),
        ("skills.json", "[]"),
        ("playbook-rules.toml", "# rules\n"),
    ];
    for (file, contents) in seeded {
        std::fs::write(learn.join(file), contents).unwrap();
    }
    let learned_but_absent = [
        "local-rewards.json",
        "post-gate-reflections.json",
        "section-effects.json",
        "latency-stats.json",
        "experiment-winners.json",
        "task-metrics.jsonl",
        "c-factor.jsonl",
        "playbooks",
        "wal",
    ];

    let runtime = LearningRuntime::open_for_project(tmp.path()).await.unwrap();
    for (n, success) in [true, false, true].into_iter().enumerate() {
        let mut episode = sample_episode(success);
        episode.task_id = format!("task-{n}");
        episode.gate_verdicts = vec![
            crate::episode_logger::EpisodeGateVerdict::new("compile", true),
            crate::episode_logger::EpisodeGateVerdict::new("test", success),
        ];
        for (key, value) in [
            ("playbook_id", "pb-1"),
            ("playbook_rule_id", "rule-1"),
            ("skill_name", "skill-1"),
            ("experiment_id", "exp-1"),
            ("experiment_variant_id", "v1"),
        ] {
            episode
                .extra
                .insert(key.to_string(), serde_json::json!(value));
        }
        runtime
            .record_completed_run(CompletedRunInput::from_episode(episode))
            .await
            .unwrap();
    }
    let event = AgentEfficiencyEvent {
        role: "Implementer".to_string(),
        backend: "anthropic".to_string(),
        model: "claude-opus-4-6".to_string(),
        wall_time_ms: 900,
        gate_passed: Some(true),
        prompt_sections: vec![crate::efficiency::PromptSectionMeta {
            name: "workspace_map".to_string(),
            tokens: 120,
            priority: 2,
            was_truncated: false,
            was_dropped: false,
        }],
        ..AgentEfficiencyEvent::default()
    };
    runtime.append_efficiency_event(&event).await.unwrap();

    for (file, contents) in seeded {
        assert_eq!(
            std::fs::read_to_string(learn.join(file)).unwrap(),
            contents,
            "a capture wrote {file}"
        );
    }
    for file in learned_but_absent {
        assert!(!learn.join(file).exists(), "a capture wrote {file}");
    }
    assert_eq!(rows(&runtime.paths().episodes_jsonl).len(), 3);
    assert_eq!(rows(&runtime.paths().costs_jsonl).len(), 3);
    assert_eq!(rows(&runtime.paths().efficiency_jsonl).len(), 1);
    assert_eq!(rows(&runtime.paths().efficiency_summaries_jsonl).len(), 4);
    assert_eq!(rows(&runtime.paths().gate_outcomes_jsonl).len(), 6);
    assert_eq!(
        rows(&runtime.paths().provider_model_outcomes_jsonl).len(),
        4
    );
}

#[tokio::test]
async fn skipped_only_gate_runs_are_logged_as_blocked() {
    let tmp = TempDir::new().unwrap();
    let runtime = LearningRuntime::open_under(tmp.path()).await.unwrap();

    let mut input = CompletedRunInput::from_episode(skipped_only_episode());
    input.provider = Some("anthropic".to_string());
    let update = runtime.record_completed_run(input).await.unwrap();

    assert_eq!(update.episode_logged, ApplyStatus::Applied);
    assert_eq!(update.cost_logged, ApplyStatus::Applied);
    assert_eq!(update.provider_model_outcome_recorded, ApplyStatus::Applied);
    assert_eq!(update.efficiency_summary_recorded, ApplyStatus::Applied);
    assert_eq!(update.gate_outcomes_recorded, 0);
    assert_eq!(update.knowledge_seed_recorded, ApplyStatus::Skipped);

    let persisted = std::fs::read_to_string(&runtime.paths().episodes_jsonl).unwrap();
    let episode: Episode = serde_json::from_str(persisted.lines().next().unwrap())
        .expect("persisted skip-only episode");
    assert!(!episode.success);
    assert_eq!(
        episode
            .failure_reason
            .as_deref()
            .expect("skip-only failure reason"),
        "all gates skipped"
    );
    assert_eq!(
        episode
            .extra
            .get("provider_model_outcome_status")
            .and_then(serde_json::Value::as_str),
        Some("blocked")
    );
    assert_eq!(
        episode
            .extra
            .get("gate_summary")
            .and_then(serde_json::Value::as_str),
        Some("0 passed, 0 failed, 3 skipped")
    );
    assert_eq!(
        episode
            .extra
            .get("gate_counts")
            .and_then(serde_json::Value::as_object)
            .and_then(|counts| counts.get("skipped"))
            .and_then(serde_json::Value::as_u64),
        Some(3)
    );
    assert_eq!(
        episode
            .extra
            .get("gate_pass_rate")
            .and_then(serde_json::Value::as_f64),
        Some(0.0)
    );
    assert_eq!(
        gate_counts_from_episode(&episode)
            .expect("gate counts")
            .summary(),
        "0 passed, 0 failed, 3 skipped"
    );
    assert!(
        EfficiencySummaryRecord::from_episode(&episode)
            .gate_passed
            .is_none()
    );
    assert!(GateOutcomeRecord::from_episode(&episode).is_empty());
    assert!(KnowledgeSeedRecord::from_successful_episode(&episode).is_none());
}

/// gap-88c547: an attempt without a learning label (S01 §4.1), such as an
/// unverified success, is logged and priced, but it is no evidence of how
/// its provider and model did, and seeds no knowledge.
#[tokio::test]
async fn unlabelled_attempts_record_no_outcome_or_seed() {
    let tmp = TempDir::new().unwrap();
    let runtime = LearningRuntime::open_under(tmp.path()).await.unwrap();

    let mut episode = sample_episode(true);
    episode.gate_verdicts.clear();
    episode.extra.insert(
        crate::episode_logger::LEARNING_LABEL_KEY.to_string(),
        serde_json::Value::Null,
    );
    let mut input = CompletedRunInput::from_episode(episode);
    input.provider = Some("anthropic".to_string());

    let update = runtime.record_completed_run(input).await.unwrap();

    assert_eq!(update.episode_logged, ApplyStatus::Applied);
    assert_eq!(update.cost_logged, ApplyStatus::Applied);
    assert_eq!(update.provider_model_outcome_recorded, ApplyStatus::Skipped);
    assert_eq!(update.knowledge_seed_recorded, ApplyStatus::Skipped);
}

#[tokio::test]
async fn append_efficiency_event_writes_the_event_and_its_summary() {
    let tmp = TempDir::new().unwrap();
    let runtime = LearningRuntime::open_under(tmp.path()).await.unwrap();
    let event = AgentEfficiencyEvent {
        role: "BenchAgent".to_string(),
        backend: "roko-bench".to_string(),
        model: "roko-bench/oracle".to_string(),
        gate_passed: Some(true),
        ..AgentEfficiencyEvent::default()
    };

    runtime.append_efficiency_event(&event).await.unwrap();

    assert_eq!(rows(&runtime.paths().efficiency_jsonl).len(), 1);
    let summaries = rows(&runtime.paths().efficiency_summaries_jsonl);
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0]["scope"], "turn");
    assert_eq!(summaries[0]["model"], "roko-bench/oracle");
}

#[tokio::test]
async fn project_learning_snapshot_reads_episode_efficiency_router_and_knowledge_artifacts() {
    let tmp = TempDir::new().unwrap();
    let workdir = tmp.path();
    let roko = workdir.join(".roko");
    let memory_dir = roko.join("memory");
    let learn_dir = roko.join("learn");
    let neuro_dir = roko.join("neuro");
    std::fs::create_dir_all(&memory_dir).unwrap();
    std::fs::create_dir_all(&learn_dir).unwrap();
    std::fs::create_dir_all(&neuro_dir).unwrap();

    let mut memory_episode = sample_episode(true);
    memory_episode.id = "episode-memory".to_string();
    memory_episode.episode_id = "episode-memory".to_string();
    memory_episode.task_id = "task-memory".to_string();
    let duplicate_episode = memory_episode.clone();
    let mut legacy_episode = sample_episode(false);
    legacy_episode.id = "episode-legacy".to_string();
    legacy_episode.episode_id = "episode-legacy".to_string();
    legacy_episode.task_id = "task-legacy".to_string();

    write_jsonl(memory_dir.join("episodes.jsonl"), &[memory_episode]);
    write_jsonl(
        roko.join("episodes.jsonl"),
        &[duplicate_episode, legacy_episode],
    );

    let efficiency_event = AgentEfficiencyEvent {
        agent_id: "agent-1".to_string(),
        model: "claude-sonnet-4-5".to_string(),
        model_used: "claude-sonnet-4-5".to_string(),
        gate_passed: Some(true),
        cost_usd: 0.25,
        ..AgentEfficiencyEvent::default()
    };
    write_jsonl(learn_dir.join("efficiency.jsonl"), &[efficiency_event]);
    std::fs::write(
        learn_dir.join("cascade-router.json"),
        serde_json::json!({"confidence_stats": {"claude-sonnet-4-5": {"trials": 1}}}).to_string(),
    )
    .unwrap();
    std::fs::write(
        neuro_dir.join("knowledge.jsonl"),
        "{\"id\":\"k1\"}\n{\"id\":\"k2\"}\n",
    )
    .unwrap();

    let snapshot = read_project_learning_snapshot(workdir).await.unwrap();

    assert_eq!(
        snapshot.episodes.len(),
        2,
        "duplicate episode should be skipped"
    );
    assert_eq!(snapshot.efficiency_events.len(), 1);
    assert_eq!(snapshot.knowledge_entries, 2);
    assert!(snapshot.cascade_router.is_some());
    assert_eq!(snapshot.episode_paths, vec![roko.join("episodes.jsonl")]);
}

#[test]
fn social_perceptiveness_uses_prior_output_attributions() {
    let now = Utc::now();
    let records = vec![
        ContextAttributionRecord {
            ts: now,
            source_type: "prior_output".to_string(),
            referenced: true,
        },
        ContextAttributionRecord {
            ts: now,
            source_type: "prior_output".to_string(),
            referenced: false,
        },
        ContextAttributionRecord {
            ts: now,
            source_type: "file".to_string(),
            referenced: true,
        },
    ];

    let score = social_perceptiveness_from_attribution(&records, Duration::from_secs(60));
    assert!((score - 0.5).abs() < 1e-9);
}

#[test]
fn knowledge_integration_rate_uses_confirmation_chains() {
    let episodes = vec![
        episode_at("task-1", 5, true),
        episode_at("task-2", 4, true),
        episode_at("task-3", 3, true),
    ];
    let records = vec![
        KnowledgeConfirmationRecord {
            created_at: Utc::now(),
            source_episodes: vec!["task-1".to_string(), "task-2".to_string()],
        },
        KnowledgeConfirmationRecord {
            created_at: Utc::now(),
            source_episodes: vec![
                "task-1".to_string(),
                "task-2".to_string(),
                "task-3".to_string(),
            ],
        },
        KnowledgeConfirmationRecord {
            created_at: Utc::now(),
            source_episodes: vec!["task-1".to_string()],
        },
    ];

    let score = knowledge_integration_rate(&records, &episodes, Duration::from_secs(60));
    assert!(score > 0.0);
    assert!(score <= 1.0);
}

#[test]
fn convergence_velocity_uses_agreement_across_agents() {
    let episodes = vec![
        episode_with_agent("task-1", 6, true, "agent-a"),
        episode_with_agent("task-2", 4, true, "agent-b"),
        episode_with_agent("task-3", 2, true, "agent-c"),
    ];
    let records = vec![
        KnowledgeConfirmationRecord {
            created_at: Utc::now(),
            source_episodes: vec!["task-1".to_string(), "task-2".to_string()],
        },
        KnowledgeConfirmationRecord {
            created_at: Utc::now(),
            source_episodes: vec![
                "task-1".to_string(),
                "task-2".to_string(),
                "task-3".to_string(),
            ],
        },
    ];

    let score = convergence_velocity_from_agreement(&records, &episodes, Duration::from_secs(60));
    assert!(score > 0.0);
    assert!(score <= 1.0);
}

/// An episode whose cost nobody measured yields a summary whose cost is
/// unknown (`null`), not free, and a measured one keeps its cost
/// (bug-9a6799).
#[test]
fn efficiency_summaries_keep_an_unknown_cost_unknown() {
    let measured = EfficiencySummaryRecord::from_episode(&sample_episode(true));
    assert!(
        measured
            .cost_usd
            .is_some_and(|cost| (cost - 0.42).abs() < 1e-12),
        "{:?}",
        measured.cost_usd
    );

    let mut unmeasured = sample_episode(true);
    unmeasured.usage.cost_usd = 0.0;
    unmeasured.mark_cost_unknown();
    let summary = EfficiencySummaryRecord::from_episode(&unmeasured);
    assert_eq!(summary.cost_usd, None);
    assert_eq!(summary.cost_usd_without_cache, None);
    let row = serde_json::to_value(&summary).expect("summary json");
    assert!(row["cost_usd"].is_null(), "{row}");
}
