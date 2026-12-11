//! Knowledge the neuro store holds, read for two decisions a plan run makes:
//!
//! - [`apply_neuro_gate_hints`] tunes the adaptive gate thresholds that set a
//!   Graph run's task retry budgets (`graph_task_dispatch/retry_budget.rs`)
//!   from entries about rungs that keep failing or keep passing;
//! - [`build_knowledge_routing_advice`] turns entries that name a candidate
//!   model into the per-model score nudges the cascade router weighs
//!   (`dispatch/model_routing.rs`).
//!
//! Both only read the store. What writes knowledge for Graph runs is the
//! feedback sinks in `runtime_feedback/` (verified knowledge and playbooks).

use roko_core::AgentRole;
use roko_gate::adaptive_threshold::AdaptiveThresholds;
use roko_neuro::{KnowledgeKind, KnowledgeStore};

// ─── Neuro gate hints ────────────────────────────────────────────────────

/// INT-15: Query neuro knowledge for gate-related failure and stability
/// patterns and apply them as hints to the adaptive gate thresholds.
///
/// This bridges neuro (durable knowledge) with the gate verification pipeline,
/// so that known problematic or reliably stable rungs are tuned accordingly
/// before the plan run begins. Graph plan runs apply it to the thresholds that
/// set their tasks' retry budgets (`TaskRetryBudgets::with_neuro_gate_hints`).
pub(crate) fn apply_neuro_gate_hints(
    knowledge_store: &KnowledgeStore,
    thresholds: &mut AdaptiveThresholds,
) {
    let failure_rungs = match knowledge_store.query("gate failure compile lint test", 10) {
        Ok(entries) => entries
            .into_iter()
            .filter_map(|entry| {
                let content_lower = entry.content.to_lowercase();
                if content_lower.contains("compile") || content_lower.contains("rung 0") {
                    Some(0u32)
                } else if content_lower.contains("lint")
                    || content_lower.contains("clippy")
                    || content_lower.contains("rung 1")
                {
                    Some(1)
                } else if content_lower.contains("test fail") || content_lower.contains("rung 2") {
                    Some(2)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>(),
        Err(err) => {
            tracing::debug!(error = %err, "INT-15: skipping neuro gate hints (query failed)");
            return;
        }
    };

    let stable_rungs = match knowledge_store.query("gate stable passing consistently", 10) {
        Ok(entries) => entries
            .into_iter()
            .filter_map(|entry| {
                let content_lower = entry.content.to_lowercase();
                if content_lower.contains("compile") || content_lower.contains("rung 0") {
                    Some(0u32)
                } else if content_lower.contains("lint") || content_lower.contains("rung 1") {
                    Some(1)
                } else if content_lower.contains("test") || content_lower.contains("rung 2") {
                    Some(2)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>(),
        Err(_) => Vec::new(),
    };

    if !failure_rungs.is_empty() || !stable_rungs.is_empty() {
        tracing::info!(
            failure_rungs = ?failure_rungs,
            stable_rungs = ?stable_rungs,
            "INT-15: applying neuro knowledge hints to adaptive gate thresholds"
        );
        thresholds.apply_neuro_hints(&failure_rungs, &stable_rungs);
    }
}

/// Item 13: Build knowledge-informed routing advice for model selection.
///
/// Queries the neuro knowledge store for entries related to the task category
/// and candidate models, then computes per-model score adjustments.
pub(crate) fn build_knowledge_routing_advice(
    knowledge_store: &KnowledgeStore,
    candidate_slugs: &[String],
    role: AgentRole,
    task_category: &str,
) -> roko_learn::cascade_router::KnowledgeRoutingAdvice {
    use roko_learn::cascade_router::{KnowledgeHint, KnowledgeRoutingAdvice};

    let query = format!("{} {} routing model", role.label(), task_category);
    let entries = match knowledge_store.query(&query, 10) {
        Ok(entries) => entries,
        Err(err) => {
            tracing::debug!(
                error = %err,
                "failed to query knowledge store for routing advice"
            );
            return KnowledgeRoutingAdvice::default();
        }
    };

    if entries.is_empty() {
        return KnowledgeRoutingAdvice::default();
    }

    let mut hints: Vec<KnowledgeHint> = Vec::new();

    for slug in candidate_slugs {
        let slug_lower = slug.to_lowercase();
        let mut score = 0.0_f64;
        let mut supporting = 0_u32;
        let mut positive_count = 0_u32;
        let mut negative_count = 0_u32;

        for entry in &entries {
            let content_matches = entry.content.to_lowercase().contains(&slug_lower)
                || entry
                    .source_model
                    .as_deref()
                    .is_some_and(|sm| sm.eq_ignore_ascii_case(slug))
                || entry.tags.iter().any(|t| t.eq_ignore_ascii_case(slug));
            if !content_matches {
                continue;
            }

            supporting += 1;
            let weight = entry.confidence.clamp(0.0, 1.0);
            if entry.kind == KnowledgeKind::AntiKnowledge {
                score -= weight * 0.15;
                negative_count += 1;
            } else {
                score += weight * 0.10;
                positive_count += 1;
            }
        }

        if supporting > 0 {
            let reason = if negative_count > 0 && positive_count > 0 {
                format!("{positive_count} positive + {negative_count} negative entries for {slug}")
            } else if negative_count > 0 {
                format!("{negative_count} anti-knowledge entries for {slug}")
            } else {
                format!("{positive_count} positive entries for {slug}")
            };

            hints.push(KnowledgeHint {
                model_slug: slug.clone(),
                score: score.clamp(-0.3, 0.3),
                supporting_entries: supporting,
                reason,
            });
        }
    }

    let has_signal = !hints.is_empty();
    KnowledgeRoutingAdvice { hints, has_signal }
}

// ─── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use roko_neuro::KnowledgeEntry;

    #[test]
    fn routing_advice_reads_positive_and_negative_model_knowledge() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let store = KnowledgeStore::new(tmp.path().join("knowledge.jsonl"));
        store
            .add(KnowledgeEntry {
                id: "routing-positive".into(),
                kind: KnowledgeKind::Heuristic,
                content: "implementer code routing model model-good succeeds reliably".into(),
                confidence: 0.9,
                source_model: Some("model-good".into()),
                ..KnowledgeEntry::default()
            })
            .expect("persist positive routing knowledge");
        store
            .add(KnowledgeEntry {
                id: "routing-negative".into(),
                kind: KnowledgeKind::AntiKnowledge,
                content: "implementer code routing model model-bad repeatedly fails".into(),
                confidence: 0.8,
                source_model: Some("model-bad".into()),
                ..KnowledgeEntry::default()
            })
            .expect("persist negative routing knowledge");

        let advice = build_knowledge_routing_advice(
            &store,
            &["model-good".into(), "model-bad".into()],
            AgentRole::Implementer,
            "code",
        );

        assert!(advice.has_signal);
        assert_eq!(advice.hints.len(), 2);
        assert!(advice.score_for("model-good") > 0.0);
        assert!(advice.score_for("model-bad") < 0.0);
        assert_eq!(advice.hint_for("model-good").unwrap().supporting_entries, 1);
        assert_eq!(advice.hint_for("model-bad").unwrap().supporting_entries, 1);
    }

    #[test]
    fn routing_advice_is_empty_without_relevant_knowledge() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let store = KnowledgeStore::new(tmp.path().join("knowledge.jsonl"));
        store
            .add(KnowledgeEntry {
                id: "unrelated".into(),
                kind: KnowledgeKind::Insight,
                content: "database indexing observation".into(),
                confidence: 1.0,
                ..KnowledgeEntry::default()
            })
            .expect("persist unrelated knowledge");

        let advice = build_knowledge_routing_advice(
            &store,
            &["model-good".into()],
            AgentRole::Implementer,
            "code",
        );

        assert!(!advice.has_signal);
        assert!(advice.hints.is_empty());
    }
}
