//! Playbook rules (§16.2.2–§16.2.4): the [`Rule`] type.
//!
//! A rule is an if-then hint mined from episodes: it fires when task context
//! matches its [`Triggers`] and injects its `body` into the Implementer's
//! prompt. Confidence moves on evidence, not time:
//! - validation: `confidence = min(0.95, confidence + 0.05)`
//! - contradiction: `confidence = max(0.0, confidence - 0.10)`
//!
//! and the attention budget (`balance`) decays by demurrage until a
//! validation replenishes it. Nothing mines or stores rules any more: the
//! TOML-backed `PlaybookRules` store had no production caller and was deleted
//! (find-2630b0). Hindsight relabelling still takes rules as input
//! ([`crate::hindsight`]).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

// ─── Types ───────────────────────────────────────────────────────────────────

/// The task context a [`Rule`] fires on: OR semantics across the five trigger
/// kinds, so a rule fires when any of its lists matches the context, and an
/// all-empty [`Triggers`] never fires.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Triggers {
    /// Shell glob patterns matched against the files the task touches.
    pub file_globs: Vec<String>,
    /// Tag strings, matched case-insensitively against the task's tags.
    pub tags: Vec<String>,
    /// Task categories.
    pub categories: Vec<String>,
    /// Error signatures from a prior gate failure.
    pub error_signatures: Vec<String>,
    /// Agent roles (e.g. `"implementer"`, `"auto_fixer"`).
    pub roles: Vec<String>,
}

/// One playbook rule: an if-then rule over task context, with a bounded
/// confidence that climbs on validated predictions and falls on
/// contradiction, and an attention budget that decays by demurrage.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Rule {
    /// Stable identifier synthesized from the `(category, error_signature)`
    /// clustering key.
    pub rule_id: String,
    /// Short human-readable label (≤80 chars).
    pub title: String,
    /// Text the rule injects into the Implementer prompt.
    pub body: String,
    /// Conditions that cause this rule to fire.
    pub triggers: Triggers,
    /// Confidence score; bounded to `[0.0, 0.95]`.
    pub confidence: f64,
    /// Number of times a prediction by this rule was validated.
    pub validations: u32,
    /// Number of times evidence contradicted this rule.
    pub contradictions: u32,
    /// When a prompt last applied this rule.
    pub last_applied: Option<DateTime<Utc>>,
    /// Timestamp when the rule was first created.
    pub created_at: DateTime<Utc>,
    /// Identifiers of the episodes whose cluster generated this rule.
    pub source_episodes: Vec<String>,
    /// Attention budget decayed via Gesellian demurrage tax.
    /// Rules must be actively validated to replenish balance.
    #[serde(default = "default_balance")]
    pub balance: f64,
    /// Hourly decay rate for the attention budget (default 0.01 per hour).
    #[serde(default = "default_demurrage_rate")]
    pub demurrage_rate: f64,
    /// Millisecond timestamp of the last demurrage decay application.
    #[serde(default)]
    pub last_decay_at_ms: i64,
}

fn default_balance() -> f64 {
    1.0
}

fn default_demurrage_rate() -> f64 {
    0.01
}

impl Rule {
    /// Apply continuous demurrage decay to the rule's attention budget.
    ///
    /// `balance *= (1 - demurrage_rate) ^ elapsed_hours`
    pub fn tick_demurrage(&mut self, now_ms: i64) {
        let elapsed_hours = (now_ms - self.last_decay_at_ms) as f64 / 3_600_000.0;
        if elapsed_hours > 0.0 {
            self.balance *= (1.0 - self.demurrage_rate).powf(elapsed_hours);
            self.last_decay_at_ms = now_ms;
        }
    }

    /// Replenish the attention budget (capped at 1.0).
    pub fn replenish(&mut self, amount: f64) {
        self.balance = (self.balance + amount).min(1.0);
    }
}

impl roko_core::Demurrage for Rule {
    fn balance(&self) -> f64 {
        self.balance
    }

    fn demurrage_rate(&self) -> f64 {
        self.demurrage_rate
    }

    fn tick(&mut self, elapsed_hours: f64) {
        let now_ms = self.last_decay_at_ms + (elapsed_hours * 3_600_000.0) as i64;
        self.tick_demurrage(now_ms);
    }

    fn replenish(&mut self, amount: f64) {
        Rule::replenish(self, amount);
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    // ── Fixtures ────────────────────────────────────────────────────────────

    fn make_rule(id: &str, confidence: f64, triggers: Triggers) -> Rule {
        let now = Utc::now();
        Rule {
            rule_id: id.to_string(),
            title: format!("Rule {id}"),
            body: "example body".to_string(),
            triggers,
            confidence,
            validations: 0,
            contradictions: 0,
            last_applied: None,
            created_at: now,
            source_episodes: Vec::new(),
            balance: 1.0,
            demurrage_rate: 0.01,
            last_decay_at_ms: now.timestamp_millis(),
        }
    }

    fn role_trigger(role: &str) -> Triggers {
        Triggers {
            roles: vec![role.to_string()],
            ..Default::default()
        }
    }

    // ── Test 25: Triggers serde roundtrip ──────────────────────────────

    #[test]
    fn triggers_serde_roundtrip() {
        let t = Triggers {
            file_globs: vec!["**/*.rs".to_string(), "src/*.toml".to_string()],
            tags: vec!["async".to_string(), "unsafe".to_string()],
            categories: vec!["Refactor".to_string()],
            error_signatures: vec!["E0277".to_string()],
            roles: vec!["implementer".to_string(), "reviewer".to_string()],
        };
        let json = serde_json::to_string(&t).expect("serialize triggers");
        let back: Triggers = serde_json::from_str(&json).expect("deserialize triggers");
        assert_eq!(t, back);
    }

    // ── Test 26: Rule serde roundtrip (JSON) ───────────────────────────

    #[test]
    fn rule_serde_json_roundtrip() {
        let mut rule = make_rule("serde-test", 0.75, role_trigger("implementer"));
        rule.validations = 5;
        rule.contradictions = 2;
        rule.last_applied = Some(Utc::now());
        rule.source_episodes = vec!["ep1".into(), "ep2".into()];
        rule.balance = 0.8;
        rule.demurrage_rate = 0.02;

        let json = serde_json::to_string(&rule).expect("serialize rule");
        let back: Rule = serde_json::from_str(&json).expect("deserialize rule");

        assert_eq!(back.rule_id, rule.rule_id);
        assert_eq!(back.title, rule.title);
        assert_eq!(back.body, rule.body);
        assert_eq!(back.triggers, rule.triggers);
        assert!((back.confidence - rule.confidence).abs() < f64::EPSILON);
        assert_eq!(back.validations, rule.validations);
        assert_eq!(back.contradictions, rule.contradictions);
        assert_eq!(back.source_episodes, rule.source_episodes);
        assert!((back.balance - 0.8).abs() < f64::EPSILON);
        assert!((back.demurrage_rate - 0.02).abs() < f64::EPSILON);
    }

    // ── Test 27: Rule serde defaults for demurrage fields ──────────────

    #[test]
    fn rule_serde_defaults_for_demurrage_fields() {
        // Simulate a legacy TOML without balance/demurrage_rate/last_decay_at_ms.
        let toml_text = r#"
rule_id = "legacy"
title = "Legacy rule"
body = "old body"
confidence = 0.6
validations = 1
contradictions = 0
created_at = "2025-01-01T00:00:00Z"
source_episodes = []

[triggers]
roles = ["implementer"]
file_globs = []
tags = []
categories = []
error_signatures = []
"#;
        let rule: Rule = toml::from_str(toml_text).expect("deserialize legacy TOML");
        assert!(
            (rule.balance - 1.0).abs() < f64::EPSILON,
            "default balance should be 1.0"
        );
        assert!(
            (rule.demurrage_rate - 0.01).abs() < f64::EPSILON,
            "default demurrage_rate should be 0.01"
        );
        assert_eq!(
            rule.last_decay_at_ms, 0,
            "default last_decay_at_ms should be 0"
        );
    }

    // ── Test 41: demurrage tick decays balance ─────────────────────────

    #[test]
    fn demurrage_tick_decays_balance() {
        let mut rule = make_rule("decay-test", 0.5, role_trigger("implementer"));
        let start_ms = rule.last_decay_at_ms;
        let initial_balance = rule.balance;

        // Advance by 1 hour.
        let one_hour_later = start_ms + 3_600_000;
        rule.tick_demurrage(one_hour_later);

        // balance *= (1 - 0.01)^1 = 0.99
        let expected = initial_balance * 0.99;
        assert!(
            (rule.balance - expected).abs() < 1e-10,
            "expected {expected}, got {}",
            rule.balance
        );
        assert_eq!(rule.last_decay_at_ms, one_hour_later);
    }

    // ── Test 42: demurrage tick with zero elapsed is no-op ─────────────

    #[test]
    fn demurrage_tick_zero_elapsed_is_noop() {
        let mut rule = make_rule("no-decay", 0.5, role_trigger("implementer"));
        let balance_before = rule.balance;
        let ts = rule.last_decay_at_ms;

        rule.tick_demurrage(ts); // same timestamp
        assert!((rule.balance - balance_before).abs() < f64::EPSILON);
    }

    // ── Test 43: replenish caps at 1.0 ─────────────────────────────────

    #[test]
    fn replenish_caps_at_one() {
        let mut rule = make_rule("replenish-test", 0.5, role_trigger("implementer"));
        rule.balance = 0.9;

        rule.replenish(0.2);
        assert!(
            (rule.balance - 1.0).abs() < f64::EPSILON,
            "balance should cap at 1.0"
        );

        rule.replenish(0.5);
        assert!(
            (rule.balance - 1.0).abs() < f64::EPSILON,
            "balance should stay at 1.0"
        );
    }

    // ── Test 45: Demurrage trait implementation ────────────────────────

    #[test]
    fn demurrage_trait_tick_and_replenish() {
        use roko_core::Demurrage;

        let mut rule = make_rule("trait-test", 0.5, role_trigger("implementer"));
        assert!((rule.balance() - 1.0).abs() < f64::EPSILON);
        assert!((rule.demurrage_rate() - 0.01).abs() < f64::EPSILON);

        // Tick via trait method (1 hour).
        Demurrage::tick(&mut rule, 1.0);
        let expected = 0.99;
        assert!(
            (rule.balance() - expected).abs() < 1e-10,
            "trait tick: expected {expected}, got {}",
            rule.balance()
        );

        // Replenish via trait method.
        Demurrage::replenish(&mut rule, 0.05);
        // 0.99 + 0.05 = 1.04, capped at 1.0.
        assert!(
            (rule.balance() - 1.0).abs() < 1e-10,
            "trait replenish should cap at 1.0, got {}",
            rule.balance()
        );
    }
}
