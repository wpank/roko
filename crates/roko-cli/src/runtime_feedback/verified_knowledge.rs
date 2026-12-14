//! Verified-knowledge sink — grows durable knowledge from task attempts
//! whose authored verify steps all passed.
//!
//! Each [`FeedbackEvent::TaskVerified`] becomes one
//! [`RuntimeEpisodeObservation`] for [`RuntimeKnowledgeLifecycle`], which:
//!
//! - admits the lesson the agent stated, its `Lesson:` line, when it is
//!   novel, and nothing for a pass that states none (decision 4201, backlog
//!   4216); a repeat of a stored lesson confirms that entry instead, and
//!   other close matches go to the evidence-based admission store, so the
//!   durable store does not fill with copies,
//! - reinforces the knowledge entries the attempt's prompt surfaced, and
//!   records the gate confirmation and context once on each of them and on
//!   the learned entry, so `TierProgression` can promote them
//!   (Working → Consolidated → ...),
//! - appends an auditable receipt to `.roko/neuro/knowledge-lifecycle.jsonl`.
//!
//! Tasks without verify steps never emit the event: a provider's own claim
//! of success is not evidence.
//!
//! An attempt that failed through the agent's own work (learning label 0,
//! blame `agent`) counts one contradiction against each entry its prompt
//! surfaced, and weakens none of them (S02 L5, decision 4).

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use roko_learn::episode_logger::EpisodeGateVerdict;
use roko_learn::telemetry::Blame;
use roko_neuro::{RuntimeEpisodeObservation, RuntimeKnowledgeLifecycle, SourceChannel};

use super::{FeedbackEvent, FeedbackSink};

/// Longest agent output kept on an observation, in bytes.
const MAX_AGENT_OUTPUT_BYTES: usize = 2_000;

/// Most declared files kept as knowledge tags.
const MAX_FILE_TAGS: usize = 16;
/// The longest lesson a verified pass stores, in characters (decision 4201).
const MAX_LESSON_CHARS: usize = 300;
/// The longest lesson a `knowledge_written` event carries, in characters.
const EVENT_LESSON_CHARS: usize = 160;

/// A task attempt whose every authored verify step passed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VerifiedAttempt {
    pub plan_id: String,
    pub task_id: String,
    /// Attempt identity, unique across runs; knowledge provenance
    /// (`source_episodes`) cites it.
    pub attempt_id: String,
    pub title: String,
    /// The task's description; empty when it has none.
    pub description: String,
    /// The task's topic terms, sorted: the words prompt assembly matches
    /// knowledge and playbooks against (backlogs 4211-4213). A playbook the
    /// attempt teaches is keyed by them (gap-89f985).
    pub topic_terms: Vec<String>,
    /// Tier or task type (`"focused"`, ...).
    pub task_type: String,
    pub role: String,
    /// Model that produced the verified output.
    pub model: String,
    /// Files the task declares.
    pub files: Vec<String>,
    /// `(label, command)` of each passed verify step, such as
    /// `("verify[0:test]", "cargo test")`.
    pub verify_steps: Vec<(String, String)>,
    /// Knowledge entry ids the attempt's prompt surfaced.
    pub knowledge_ids: Vec<String>,
    /// The playbooks the attempt's prompt included, which dispatch credits
    /// with the attempt's learning label (W07).
    pub playbook_ids: Vec<String>,
    /// The tool calls the attempt made, in order, as its live output showed
    /// them.
    pub tool_calls: Vec<AttemptToolCall>,
    /// The agent's final output.
    pub agent_output: String,
}

/// One tool call of a verified attempt (gap-89f985).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttemptToolCall {
    /// The tool's name, such as `Read` or `Bash`; empty when only the call's
    /// result was seen.
    pub name: String,
    /// What it acted on, as its tool step showed it: a scrubbed path or the
    /// first line of a command; empty when unknown.
    pub target: String,
    /// Whether it succeeded; `None` when no result for it was seen.
    pub succeeded: Option<bool>,
}

impl VerifiedAttempt {
    /// The knowledge-lifecycle observation for this attempt.
    #[must_use]
    pub fn observation(&self) -> RuntimeEpisodeObservation {
        let non_empty = |value: &str| (!value.trim().is_empty()).then(|| value.to_string());
        let mut task_tags: Vec<String> = self.files.iter().take(MAX_FILE_TAGS).cloned().collect();
        task_tags.push(format!("plan:{}", self.plan_id));
        let gate_output = self
            .verify_steps
            .iter()
            .map(|(label, command)| format!("{label} `{command}` passed"))
            .collect::<Vec<_>>()
            .join("\n");
        let agent_output = bounded(
            &format!("Verified `{}`: {}", self.title, self.agent_output.trim()),
            MAX_AGENT_OUTPUT_BYTES,
        );
        RuntimeEpisodeObservation {
            episode_id: self.attempt_id.clone(),
            task_id: self.task_id.clone(),
            plan_id: non_empty(&self.plan_id),
            task_type: non_empty(&self.task_type),
            model: non_empty(&self.model),
            agent_id: non_empty(&self.role),
            gate_passed: true,
            gate_verdicts: self
                .verify_steps
                .iter()
                .map(|(label, _)| EpisodeGateVerdict::new(label, true))
                .collect(),
            gate_output,
            agent_output,
            lesson: stated_lesson(&self.agent_output),
            context_entry_ids: self.knowledge_ids.clone(),
            task_tags,
            source_channel: SourceChannel::GateVerdict,
            observed_at: chrono::Utc::now(),
        }
    }
}

/// The lesson the agent stated: the text after `Lesson:` on the last line of
/// its output that starts with it (backlog 4216). `none`, an empty lesson or
/// one longer than [`MAX_LESSON_CHARS`] is no lesson.
fn stated_lesson(agent_output: &str) -> Option<String> {
    let lesson = agent_output
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("Lesson:"))?
        .trim();
    let none = lesson.is_empty()
        || lesson.trim_end_matches('.').eq_ignore_ascii_case("none")
        || lesson.chars().count() > MAX_LESSON_CHARS;
    (!none).then(|| lesson.to_string())
}

/// The first `max` bytes of `text`, cut at a character boundary.
fn bounded(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// Sink that feeds [`FeedbackEvent::TaskVerified`] into the durable
/// knowledge lifecycle.
pub struct VerifiedKnowledgeSink {
    lifecycle: RuntimeKnowledgeLifecycle,
    /// Where what an ingestion wrote is published (gap-7576c7): the run's
    /// hub.
    publisher: Option<crate::state_hub::StateHubSender>,
    /// One ingestion at a time: each rewrites the knowledge store several
    /// times, and parallel tasks can finish together. Each rewrite is whole
    /// on its own, under the file's write gate, which every store of the
    /// file shares (bug-c4f0ed); this lock keeps the ingestion's steps
    /// together, so the next one sees what this one admitted.
    serial: Arc<Mutex<()>>,
}

impl std::fmt::Debug for VerifiedKnowledgeSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifiedKnowledgeSink")
            .field("lifecycle", &self.lifecycle)
            .field("publishes", &self.publisher.is_some())
            .finish_non_exhaustive()
    }
}

impl VerifiedKnowledgeSink {
    /// Sink over the lifecycle rooted at `<workdir>/.roko`.
    #[must_use]
    pub fn for_workdir(workdir: impl AsRef<Path>) -> Self {
        Self::new(RuntimeKnowledgeLifecycle::for_workdir(workdir))
    }

    /// Sink over an explicit lifecycle.
    #[must_use]
    pub fn new(lifecycle: RuntimeKnowledgeLifecycle) -> Self {
        Self {
            lifecycle,
            publisher: None,
            serial: Arc::new(Mutex::new(())),
        }
    }

    /// Publish what each ingestion wrote on `publisher`, the run's hub, as
    /// a `knowledge_written` event (gap-7576c7).
    #[must_use]
    pub fn with_publisher(mut self, publisher: crate::state_hub::StateHubSender) -> Self {
        self.publisher = Some(publisher);
        self
    }

    /// Add what this sink admits to the run `batch`'s knowledge batch, which
    /// the run's end proposes to the knowledge store's guard (P21, 8138).
    #[must_use]
    pub fn with_commit_batch(mut self, batch: impl Into<String>) -> Self {
        self.lifecycle = self.lifecycle.with_commit_batch(batch);
        self
    }

    /// Re-tier the entries this sink confirms by `rule`, the run's
    /// `[learning.knowledge]` (bug-fce0a7).
    #[must_use]
    pub fn with_promotion_rule(mut self, rule: roko_neuro::PromotionRule) -> Self {
        self.lifecycle = self.lifecycle.with_promotion_rule(rule);
        self
    }
}

#[async_trait]
impl FeedbackSink for VerifiedKnowledgeSink {
    fn name(&self) -> &'static str {
        "verified_knowledge"
    }

    fn interested(&self, event: &FeedbackEvent) -> bool {
        matches!(event, FeedbackEvent::TaskVerified(_)) || agent_blamed_failure(event).is_some()
    }

    async fn on_event(&self, event: &FeedbackEvent) -> Result<(), anyhow::Error> {
        if let Some((attempt_key, knowledge_ids)) = agent_blamed_failure(event) {
            return self.record_contradictions(attempt_key, knowledge_ids).await;
        }
        let FeedbackEvent::TaskVerified(attempt) = event else {
            return Ok(());
        };
        let observation = attempt.observation();
        let lesson = observation.lesson.clone();
        let lifecycle = self.lifecycle.clone();
        let serial = Arc::clone(&self.serial);
        let record = tokio::task::spawn_blocking(move || {
            let _serial = serial.lock().unwrap_or_else(PoisonError::into_inner);
            lifecycle.ingest_observation(observation)
        })
        .await
        .map_err(|error| anyhow::anyhow!("verified knowledge ingest task join: {error}"))??;
        tracing::debug!(
            plan_id = %attempt.plan_id,
            task_id = %attempt.task_id,
            admission = ?record.admission_path,
            entry = ?record.candidate_entry_id,
            reinforced = record.gated_reinforcements,
            promoted = record.promotion_updates,
            "verified attempt ingested into durable knowledge"
        );
        if let Some(publisher) = &self.publisher
            && let Some(event) = written_event(attempt, &record, lesson)
        {
            publisher.publish(event);
        }
        Ok(())
    }
}

/// What the ingestion `record` of `attempt` wrote, as a `knowledge_written`
/// event, or `None` when it changed nothing (gap-7576c7). `lesson` is the
/// lesson the attempt stated.
fn written_event(
    attempt: &VerifiedAttempt,
    record: &roko_neuro::KnowledgeLifecycleRecord,
    lesson: Option<String>,
) -> Option<roko_core::DashboardEvent> {
    use roko_neuro::RuntimeAdmissionPath;
    let stored = matches!(
        record.admission_path,
        RuntimeAdmissionPath::LightAdmitted
            | RuntimeAdmissionPath::FullAdmitted
            | RuntimeAdmissionPath::Duplicate
    );
    let entry_id = stored.then(|| record.candidate_entry_id.clone()).flatten();
    let reinforced = u32::try_from(record.gated_reinforcements).unwrap_or(u32::MAX);
    let promoted = u32::try_from(record.promotion_updates).unwrap_or(u32::MAX);
    if entry_id.is_none() && reinforced == 0 && promoted == 0 {
        return None;
    }
    let admission = serde_json::to_value(record.admission_path)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default();
    let lesson = lesson
        .filter(|_| stored)
        .map(|lesson| lesson.chars().take(EVENT_LESSON_CHARS).collect());
    Some(roko_core::DashboardEvent::KnowledgeWritten {
        plan_id: attempt.plan_id.clone(),
        task_id: attempt.task_id.clone(),
        admission,
        entry_id,
        reinforced,
        promoted,
        lesson,
    })
}

impl VerifiedKnowledgeSink {
    /// Count the failed attempt `attempt_key` against each entry of
    /// `knowledge_ids` its prompt surfaced, without weakening any.
    async fn record_contradictions(
        &self,
        attempt_key: &str,
        knowledge_ids: &[String],
    ) -> Result<(), anyhow::Error> {
        if knowledge_ids.is_empty() {
            return Ok(());
        }
        let store = self.lifecycle.knowledge_store().clone();
        let ids = knowledge_ids.to_vec();
        let key = attempt_key.to_string();
        let serial = Arc::clone(&self.serial);
        let counted = tokio::task::spawn_blocking(move || {
            let _serial = serial.lock().unwrap_or_else(PoisonError::into_inner);
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            store.record_contradiction(&ids, &key)
        })
        .await
        .map_err(|error| anyhow::anyhow!("knowledge contradiction task join: {error}"))??;
        tracing::debug!(
            attempt_key,
            counted,
            "an agent-blamed failure counted against the knowledge it surfaced"
        );
        Ok(())
    }
}

/// The attempt key and surfaced knowledge ids of `event` when it settles an
/// attempt that failed through the agent's own work: learning label 0,
/// blame `agent` (S01 §4.3). Infra and harness failures, and attempts
/// without a label, are no evidence about the knowledge.
fn agent_blamed_failure(event: &FeedbackEvent) -> Option<(&str, &[String])> {
    let FeedbackEvent::TaskCompleted {
        settled: Some(settled),
        knowledge_ids,
        ..
    } = event
    else {
        return None;
    };
    (settled.learning_label == Some(0) && settled.blame == Blame::Agent).then(|| {
        (
            settled.identity.attempt_key.as_str(),
            knowledge_ids.as_slice(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_learn::telemetry::AttemptOutcome;
    use roko_neuro::{
        KnowledgeEntry, KnowledgeKind, KnowledgeStore, KnowledgeTier, RuntimeAdmissionPath,
    };
    use tempfile::tempdir;

    /// The lesson the fixture's agent states.
    const LESSON: &str = "Keep hello/main.rs free of external crates.";

    fn attempt(attempt_id: &str, knowledge_ids: Vec<String>) -> VerifiedAttempt {
        VerifiedAttempt {
            plan_id: "hello-plan".into(),
            task_id: "T01".into(),
            attempt_id: attempt_id.into(),
            title: "Write the hello world program".into(),
            task_type: "focused".into(),
            role: "implementer".into(),
            model: "claude-sonnet-4-6".into(),
            files: vec!["hello/main.rs".into()],
            verify_steps: vec![(
                "verify[0:build]".into(),
                "rustc hello/main.rs -o hello/hello-bin".into(),
            )],
            knowledge_ids,
            agent_output: format!("Created hello/main.rs printing hello world.\nLesson: {LESSON}"),
            ..VerifiedAttempt::default()
        }
    }

    #[test]
    fn observation_is_a_bounded_gate_verdict_pass() {
        let mut long = attempt("run:hello-plan/T01/a0", vec![]);
        long.agent_output = "é".repeat(MAX_AGENT_OUTPUT_BYTES);
        let observation = long.observation();

        assert!(observation.gate_passed);
        assert_eq!(observation.source_channel, SourceChannel::GateVerdict);
        assert_eq!(observation.episode_id, "run:hello-plan/T01/a0");
        assert_eq!(
            observation.gate_verdicts,
            [EpisodeGateVerdict::new("verify[0:build]", true)]
        );
        assert!(observation.gate_output.contains("`rustc hello/main.rs"));
        assert!(
            observation
                .agent_output
                .starts_with("Verified `Write the hello world program`: ")
        );
        assert!(observation.agent_output.len() <= MAX_AGENT_OUTPUT_BYTES);
        assert!(observation.task_tags.contains(&"hello/main.rs".to_string()));
        assert!(
            observation
                .task_tags
                .contains(&"plan:hello-plan".to_string())
        );
    }

    #[tokio::test]
    async fn verified_attempt_becomes_durable_knowledge_and_promotes_context() {
        let dir = tempdir().unwrap();
        let store = KnowledgeStore::for_workdir(dir.path());
        // A Transient hint an earlier run confirmed once: the surfacing pass
        // is its second confirmation (find-d03fcd: ingest keeps its tier).
        store
            .add(KnowledgeEntry {
                id: "prior-hint".into(),
                kind: KnowledgeKind::Insight,
                content: "Rust hello world programs compile with a plain rustc call".into(),
                confidence: 0.8,
                confidence_weight: 0.8,
                tags: vec!["rust".into()],
                confirmation_count: 1,
                ..KnowledgeEntry::default()
            })
            .unwrap();
        let sink = VerifiedKnowledgeSink::for_workdir(dir.path());

        sink.on_event(&FeedbackEvent::TaskVerified(attempt(
            "run-1:hello-plan/T01/a0",
            vec!["prior-hint".into()],
        )))
        .await
        .unwrap();

        let entries = store.read_all().unwrap();
        let learned = entries
            .iter()
            .find(|entry| entry.source.as_deref() == Some("runtime:gate_verdict"))
            .expect("the verified attempt is admitted as durable knowledge");
        assert_eq!(learned.kind, KnowledgeKind::StrategyFragment);
        assert_eq!(learned.content, LESSON);
        assert_eq!(learned.source_episodes, ["run-1:hello-plan/T01/a0"]);
        assert!(learned.confirmation_count >= 1);
        let hint = entries
            .iter()
            .find(|entry| entry.id == "prior-hint")
            .unwrap();
        assert!(
            hint.confirmation_count >= 2,
            "the surfaced entry gains the gate confirmation"
        );
        assert!(
            hint.distinct_contexts
                .iter()
                .any(|context| context.contains("run-1:hello-plan/T01/a0"))
        );
        assert_eq!(
            hint.tier,
            KnowledgeTier::Working,
            "its second confirmation promotes it (PromotionRule)"
        );

        let receipts = sink.lifecycle.read_records().unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(
            receipts[0].admission_path,
            RuntimeAdmissionPath::LightAdmitted
        );
        assert_eq!(receipts[0].gated_reinforcements, 1);
    }

    /// gap-7576c7: an ingestion that wrote something publishes it on the
    /// run's hub as `knowledge_written`: the lesson admitted, the entries
    /// reinforced. A repeat confirms the stored entry instead.
    #[tokio::test]
    async fn verified_knowledge_publishes_what_it_wrote() {
        let dir = tempdir().unwrap();
        let store = KnowledgeStore::for_workdir(dir.path());
        store
            .add(KnowledgeEntry {
                id: "prior-hint".into(),
                kind: KnowledgeKind::Insight,
                content: "Rust hello world programs compile with a plain rustc call".into(),
                confidence: 0.8,
                confidence_weight: 0.8,
                tags: vec!["rust".into()],
                ..KnowledgeEntry::default()
            })
            .unwrap();
        let hub = crate::state_hub::shared_state_hub();
        let mut events = hub.subscribe_events();
        let sink = VerifiedKnowledgeSink::for_workdir(dir.path()).with_publisher(hub.sender());

        sink.on_event(&FeedbackEvent::TaskVerified(attempt(
            "run-1:hello-plan/T01/a0",
            vec!["prior-hint".into()],
        )))
        .await
        .unwrap();
        sink.on_event(&FeedbackEvent::TaskVerified(attempt(
            "run-2:hello-plan/T01/a0",
            vec![],
        )))
        .await
        .unwrap();

        let mut written = Vec::new();
        loop {
            match events.try_recv() {
                Ok(envelope) => {
                    if let roko_core::DashboardEvent::KnowledgeWritten {
                        plan_id,
                        task_id,
                        admission,
                        entry_id,
                        reinforced,
                        lesson,
                        ..
                    } = envelope.payload
                    {
                        written.push((plan_id, task_id, admission, entry_id, reinforced, lesson));
                    }
                }
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
                Err(_) => break,
            }
        }
        assert_eq!(written.len(), 2, "{written:?}");
        let (plan_id, task_id, admission, entry_id, reinforced, lesson) = &written[0];
        assert_eq!((plan_id.as_str(), task_id.as_str()), ("hello-plan", "T01"));
        assert_eq!(admission, "light_admitted");
        assert!(entry_id.is_some(), "{written:?}");
        assert_eq!(*reinforced, 1);
        assert_eq!(lesson.as_deref(), Some(LESSON));
        let (_, _, admission, entry_id, _, lesson) = &written[1];
        assert_eq!(admission, "duplicate", "{written:?}");
        assert_eq!(entry_id, &written[0].3);
        assert_eq!(lesson.as_deref(), Some(LESSON));
    }

    /// backlog 4216 (decision 4201): a verified pass stores the lesson its
    /// agent stated, not a success note, and a pass that states none adds
    /// no entry. The last `Lesson:` line counts; an over-long one is none.
    #[tokio::test]
    async fn verified_pass_stores_stated_lesson() {
        let dir = tempdir().expect("tempdir");
        let store = KnowledgeStore::for_workdir(dir.path());
        let sink = VerifiedKnowledgeSink::for_workdir(dir.path());
        let mut silent = attempt("run-1:hello-plan/T01/a0", vec![]);
        silent.agent_output = "Created hello/main.rs.\nLesson: none".into();
        sink.on_event(&FeedbackEvent::TaskVerified(silent))
            .await
            .expect("ingest the silent pass");
        assert!(store.read_all().expect("read").is_empty());

        let stated = attempt("run-2:hello-plan/T01/a0", vec![]);
        sink.on_event(&FeedbackEvent::TaskVerified(stated))
            .await
            .expect("ingest the stated lesson");
        let entries = store.read_all().expect("read");
        let [learned] = entries.as_slice() else {
            panic!("one lesson, one entry: {entries:#?}");
        };
        assert_eq!(learned.content, LESSON);
        let tags = &learned.tags;
        assert!(tags.contains(&"lesson".to_string()), "{tags:?}");
        assert!(tags.contains(&"hello".to_string()), "{tags:?}");

        let long = format!("Lesson: {}", "x".repeat(MAX_LESSON_CHARS + 1));
        assert_eq!(stated_lesson(&long), None);
        let twice = "Lesson: first\nmore work\n  Lesson: second";
        assert_eq!(stated_lesson(twice).as_deref(), Some("second"));
    }

    #[tokio::test]
    async fn repeated_verified_attempts_confirm_one_entry() {
        let dir = tempdir().unwrap();
        let sink = VerifiedKnowledgeSink::for_workdir(dir.path());
        for run in 0..3 {
            sink.on_event(&FeedbackEvent::TaskVerified(attempt(
                &format!("run-{run}:hello-plan/T01/a0"),
                vec![],
            )))
            .await
            .unwrap();
        }

        let durable = KnowledgeStore::for_workdir(dir.path())
            .read_all()
            .unwrap()
            .into_iter()
            .filter(|entry| entry.source.as_deref() == Some("runtime:gate_verdict"))
            .collect::<Vec<_>>();
        let [learned] = durable.as_slice() else {
            panic!("the same attempt verified again must not add entries: {durable:#?}");
        };
        assert_eq!(learned.confirmation_count, 3, "one confirmation per run");
        assert_eq!(learned.tier, KnowledgeTier::Consolidated);
        let paths = sink
            .lifecycle
            .read_records()
            .unwrap()
            .into_iter()
            .map(|record| record.admission_path)
            .collect::<Vec<_>>();
        assert_eq!(
            paths,
            [
                RuntimeAdmissionPath::LightAdmitted,
                RuntimeAdmissionPath::Duplicate,
                RuntimeAdmissionPath::Duplicate
            ]
        );
    }

    /// The `TaskCompleted` event of an attempt that settled `outcome` after
    /// its prompt surfaced `knowledge_ids`.
    fn completed(outcome: AttemptOutcome, knowledge_ids: Vec<String>) -> FeedbackEvent {
        FeedbackEvent::TaskCompleted {
            plan_id: "p".into(),
            task_id: "t".into(),
            outcome: crate::dispatch::AgentOutcome {
                task_id: "t".into(),
                plan_id: "p".into(),
                model: "claude-sonnet-4-6".into(),
                provider: "claude_cli".into(),
                output: String::new(),
                tokens_in: 0,
                tokens_out: 0,
                cost_usd: 0.0,
                duration_ms: 0,
                exit_code: Some(1),
                is_error: true,
            },
            model_source: crate::dispatch::ModelChoiceSource::Router,
            succeeded: false,
            routing_context: None,
            prompt_text: None,
            cache_read_tokens: 0,
            knowledge_ids,
            playbook_ids: vec![],
            initial_model: String::new(),
            turns: 0,
            failure_reason: None,
            settled: crate::runtime_feedback::settled_as(outcome, true),
        }
    }

    /// S02 L5, decision 4: an attempt that failed through the agent's own
    /// work counts one contradiction against each entry its prompt surfaced
    /// and weakens none of them; an infra failure, or an attempt without a
    /// learning label, records nothing.
    #[tokio::test]
    async fn agent_blamed_failure_counts_a_contradiction_without_weakening() {
        let dir = tempdir().unwrap();
        let store = KnowledgeStore::for_workdir(dir.path());
        store
            .add(KnowledgeEntry {
                id: "prior-hint".into(),
                kind: KnowledgeKind::Insight,
                content: "Rust hello world programs compile with a plain rustc call".into(),
                confidence: 0.8,
                confidence_weight: 0.8,
                ..KnowledgeEntry::default()
            })
            .unwrap();
        let before = store.read_all().unwrap().remove(0);
        let sink = VerifiedKnowledgeSink::for_workdir(dir.path());
        let surfaced = vec!["prior-hint".to_string()];

        for outcome in [AttemptOutcome::ProviderError, AttemptOutcome::Unverified] {
            let event = completed(outcome, surfaced.clone());
            assert!(!sink.interested(&event), "{outcome:?}");
            sink.on_event(&event).await.unwrap();
        }
        assert_eq!(store.read_all().unwrap()[0].contradiction_count, 0);

        let failure = completed(AttemptOutcome::GateFailed, surfaced);
        assert!(sink.interested(&failure));
        sink.on_event(&failure).await.unwrap();
        let after = store.read_all().unwrap().remove(0);
        assert_eq!(after.contradiction_count, 1);
        assert_eq!(after.confidence, before.confidence);
        assert_eq!(after.confidence_weight, before.confidence_weight);
        assert_eq!(after.balance, before.balance);
        assert_eq!(after.tier, before.tier);
        assert_eq!(after.confirmation_count, before.confirmation_count);
    }

    #[tokio::test]
    async fn sink_ignores_other_events() {
        let dir = tempdir().unwrap();
        let sink = VerifiedKnowledgeSink::for_workdir(dir.path());
        let event = FeedbackEvent::IdleTick {
            ticks_since_last_work: 1,
        };
        assert!(!sink.interested(&event));
        sink.on_event(&event).await.unwrap();
        assert!(!dir.path().join(".roko").exists());
    }

    /// bug-c4f0ed: background access counts, each through a store of its
    /// own as `record_knowledge_access` builds one, and verified-attempt
    /// reinforcement, through the lifecycle's store, rewrite one knowledge
    /// file at once. Every store of the file takes its one write gate, so
    /// neither loses an update: each count lands, and so does each
    /// attempt's episode.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_access_count_and_reinforcement_writes_do_not_lose_an_update() {
        const WRITES: usize = 16;
        let dir = tempdir().expect("tempdir");
        KnowledgeStore::for_workdir(dir.path())
            .add(KnowledgeEntry {
                id: "prior-hint".into(),
                kind: KnowledgeKind::Insight,
                content: "Rust hello world programs compile with a plain rustc call".into(),
                confidence: 0.8,
                confidence_weight: 0.8,
                ..KnowledgeEntry::default()
            })
            .expect("seed the entry");
        let sink = Arc::new(VerifiedKnowledgeSink::for_workdir(dir.path()));
        let mut counts = Vec::new();
        let mut ingests = Vec::new();
        for run in 0..WRITES {
            let workdir = dir.path().to_path_buf();
            counts.push(tokio::task::spawn_blocking(move || {
                KnowledgeStore::for_workdir(&workdir).count_access(&["prior-hint"])
            }));
            let mut verified = attempt(
                &format!("run-{run}:hello-plan/T01/a0"),
                vec!["prior-hint".into()],
            );
            verified.agent_output = "Created hello/main.rs.\nLesson: none".into();
            let sink = Arc::clone(&sink);
            ingests.push(tokio::spawn(async move {
                let event = FeedbackEvent::TaskVerified(verified);
                sink.on_event(&event).await
            }));
        }
        for count in counts {
            assert_eq!(count.await.expect("join").expect("count"), 1);
        }
        for ingest in ingests {
            ingest.await.expect("join").expect("ingest");
        }

        let entries = KnowledgeStore::for_workdir(dir.path())
            .read_all()
            .expect("read");
        let [hint] = entries.as_slice() else {
            panic!("one entry: {entries:#?}");
        };
        assert_eq!(hint.access_count, WRITES as u64, "a count was lost");
        assert_eq!(hint.source_episodes.len(), WRITES, "an episode was lost");
    }
}
