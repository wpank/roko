//! In-memory costs database for recording and querying per-request LLM costs.
//!
//! This module provides a lightweight alternative to a full SQL database. The
//! [`CostsDb`] struct stores cost records in memory with `Vec`-backed storage
//! and supports queries by multiple dimensions: model, role, plan, complexity
//! band, and time range.
//!
//! # Design
//!
//! No `SQLite` dependency. Records are appended to a `Vec<CostRecord>` behind a
//! `parking_lot::RwLock`. Query methods scan the vec with linear complexity —
//! fine for up to ~100k records per run. For longer histories, records should
//! be serialized to JSONL and loaded on demand.
//!
//! Thread-safe: all read/write access is lock-protected.

use parking_lot::RwLock;
use roko_agent::Usage;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::telemetry::CostSource;

// ─── CostRecord ─────────────────────────────────────────────────────────────

/// One cost entry per LLM API request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CostRecord {
    /// ISO-8601 UTC timestamp.
    pub timestamp: String,
    /// Model slug.
    pub model: String,
    /// Provider / backend (e.g. `"anthropic"`, `"openai"`).
    pub provider: String,
    /// Agent role.
    pub role: String,
    /// Plan identifier.
    pub plan_id: String,
    /// Task identifier.
    pub task_id: String,
    /// Complexity band.
    pub complexity_band: String,
    /// Input tokens.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Cached input tokens.
    pub cached_tokens: u64,
    /// Cost in USD.
    pub cost_usd: f64,
    /// Wall-clock milliseconds for the request.
    pub duration_ms: u64,
    /// Whether the request succeeded.
    pub success: bool,
    /// Optional session / run identifier for grouping.
    pub session_id: String,
    /// Where the usage behind `cost_usd` came from: S01 §4.4's `cost.source`,
    /// which flat records spell `cost_source`. `estimated` marks usage that a
    /// call streamed before it was cancelled or timed out (bug-aa2044): no
    /// provider reported it, so totals show it apart. A row written before
    /// this field reads `unknown` (gap-288e38).
    #[serde(default)]
    pub cost_source: CostSource,
    /// Whether roko could price the call: its usage had a known cost, or a
    /// rate applied to it (a rate of 0 is free, and priced), the fallback
    /// rate included (`priced_as`). `false` means `cost_usd` is an unknown
    /// cost written as 0, not a free call: the call ran and reported no
    /// usage (bug-c67afc). `None` on a row written before this field, or by a
    /// writer that cannot tell; readers then infer it (backlog 2109).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priced: Option<bool>,
    /// The call's tokens priced at the API rates of `price_snapshot_id`
    /// (S01 §4.4): what a subscription-billed call, whose `cost_usd` is about
    /// $0, would cost on the API, and the figure the homeostasis cost fold
    /// reads first (gap-e73a26). `None` when nothing priced the call, and on
    /// a row written before this field (gap-546e8a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_equiv_usd: Option<f64>,
    /// The price snapshot behind `api_equiv_usd`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_snapshot_id: Option<String>,
    /// The model whose rates priced the call because roko has none for the
    /// call's own (SL-02): the priciest model of the price snapshot the run
    /// prices from. `cost_usd` is then an estimate, likely above what the
    /// call cost, which every spend cap counts so that it binds on the call;
    /// `api_equiv_usd` stays `None`. `None` when the model's own rate or its
    /// agent's figure priced the call, and on a row written before this
    /// field. It is a field of its own rather than a `cost_source` value: a
    /// binary that predates it skips a row whose `cost_source` it cannot
    /// read, and would leave out what the call cost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priced_as: Option<String>,
}

impl CostRecord {
    /// The row of one model call made outside a plan run (a sidecar turn, a
    /// dream review, a provider probe; gap-48fca4): made now by `role` on
    /// `model` at `provider`, with the tokens and the cost `usage` reports,
    /// priced when the usage shows its cost ([`Usage::has_known_cost`], as a
    /// chat turn's row is).
    #[must_use]
    pub fn of_call(
        role: &str,
        model: &str,
        provider: &str,
        usage: &Usage,
        duration_ms: u64,
        success: bool,
    ) -> Self {
        Self {
            timestamp: chrono::Utc::now().to_rfc3339(),
            model: model.to_string(),
            provider: provider.to_string(),
            role: role.to_string(),
            plan_id: String::new(),
            task_id: String::new(),
            complexity_band: "standard".to_string(),
            input_tokens: u64::from(usage.input_tokens),
            output_tokens: u64::from(usage.output_tokens),
            cached_tokens: u64::from(usage.cache_read_tokens),
            cost_usd: f64::from(usage.cost_usd),
            duration_ms,
            success,
            session_id: String::new(),
            cost_source: CostSource::Unknown,
            priced: Some(usage.has_known_cost()),
            api_equiv_usd: None,
            price_snapshot_id: None,
            priced_as: None,
        }
    }
}

/// One payment entry for a paid feed request or metered session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaymentCostRecord {
    /// ISO-8601 UTC timestamp.
    pub timestamp: String,
    /// Feed that incurred the payment.
    pub feed_id: String,
    /// Payment protocol (`"x402"` or `"mpp"`).
    pub protocol: String,
    /// Amount paid in KORAI.
    pub amount_korai: f64,
    /// Paying account or agent identifier.
    pub payer: String,
    /// Receiving account or agent identifier.
    pub payee: String,
    /// Session identifier, empty for per-request payments.
    pub session_id: String,
    /// Whether the payment has been settled.
    pub settled: bool,
}

// ─── CostSummary ────────────────────────────────────────────────────────────

/// Aggregate summary over a set of cost records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CostSummary {
    /// Total cost in USD.
    pub total_cost_usd: f64,
    /// Total input tokens.
    pub total_input_tokens: u64,
    /// Total output tokens.
    pub total_output_tokens: u64,
    /// Total cached tokens.
    pub total_cached_tokens: u64,
    /// Number of records.
    pub record_count: usize,
    /// Average cost per record.
    pub avg_cost_usd: f64,
    /// Average duration per record.
    pub avg_duration_ms: f64,
    /// Success rate.
    pub success_rate: f64,
}

/// Aggregate summary over payment cost records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaymentSummary {
    /// Total amount paid across all records.
    pub total_korai: f64,
    /// Number of payment records.
    pub record_count: usize,
    /// Total KORAI amount grouped by payment protocol.
    pub by_protocol: HashMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "record_type", content = "record", rename_all = "snake_case")]
enum CostsJsonlRecord {
    Llm(CostRecord),
    Payment(PaymentCostRecord),
}

impl CostSummary {
    /// Compute a summary from a slice of records.
    #[allow(clippy::cast_precision_loss)]
    pub fn from_records(records: &[CostRecord]) -> Self {
        if records.is_empty() {
            return Self {
                total_cost_usd: 0.0,
                total_input_tokens: 0,
                total_output_tokens: 0,
                total_cached_tokens: 0,
                record_count: 0,
                avg_cost_usd: 0.0,
                avg_duration_ms: 0.0,
                success_rate: 0.0,
            };
        }

        let n = records.len() as f64;
        let total_cost: f64 = records.iter().map(|r| r.cost_usd).sum();
        let total_input: u64 = records.iter().map(|r| r.input_tokens).sum();
        let total_output: u64 = records.iter().map(|r| r.output_tokens).sum();
        let total_cached: u64 = records.iter().map(|r| r.cached_tokens).sum();
        let total_duration: f64 = records.iter().map(|r| r.duration_ms as f64).sum();
        let successes = records.iter().filter(|r| r.success).count();

        Self {
            total_cost_usd: total_cost,
            total_input_tokens: total_input,
            total_output_tokens: total_output,
            total_cached_tokens: total_cached,
            record_count: records.len(),
            avg_cost_usd: total_cost / n,
            avg_duration_ms: total_duration / n,
            success_rate: successes as f64 / n,
        }
    }
}

// ─── CostTable ──────────────────────────────────────────────────────────────

/// Per-model pricing data stored in the default cost table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelPricing {
    /// Input token cost per 1M tokens, in USD.
    pub input_per_m: f64,
    /// Output token cost per 1M tokens, in USD.
    pub output_per_m: f64,
    /// Input token cost per 1M tokens for requests above 200K input tokens, in USD.
    pub input_per_m_high: Option<f64>,
    /// Output token cost per 1M tokens for requests above 200K input tokens, in USD.
    pub output_per_m_high: Option<f64>,
    /// Cached input token cost per 1M tokens, in USD.
    pub cache_read_per_m: Option<f64>,
    /// Cache write cost per 1M tokens, in USD.
    pub cache_write_per_m: Option<f64>,
    /// Flat per-request fee, in USD (e.g. Perplexity search fee).
    pub per_request: Option<f64>,
}

impl ModelPricing {
    /// Estimate total cost for a request given token counts.
    ///
    /// Adds per-request fee (if any) on top of token-based costs.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn estimate_total(&self, input_tokens: u64, output_tokens: u64) -> f64 {
        let input_rate = if input_tokens > 200_000 {
            self.input_per_m_high.unwrap_or(self.input_per_m)
        } else {
            self.input_per_m
        };
        let output_rate = if input_tokens > 200_000 {
            self.output_per_m_high.unwrap_or(self.output_per_m)
        } else {
            self.output_per_m
        };
        let token_cost = (input_tokens as f64 / 1_000_000.0) * input_rate
            + (output_tokens as f64 / 1_000_000.0) * output_rate;
        token_cost + self.per_request.unwrap_or(0.0)
    }
}

/// Default pricing table keyed by model slug.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CostTable {
    /// Pricing records keyed by model slug.
    pub models: HashMap<String, ModelPricing>,
}

impl CostTable {
    /// Look up the pricing entry for a model slug.
    ///
    /// Emits a `tracing::warn` on a miss so silent $0.00 fallbacks are visible.
    #[must_use]
    pub fn lookup(&self, model: &str) -> Option<&ModelPricing> {
        let result = self.models.get(model);
        if result.is_none() && !model.is_empty() {
            tracing::warn!(model, "costs_db: no pricing entry for model slug");
        }
        result
    }

    /// Build the default cost table.
    ///
    /// Seeds from the canonical shared registry
    /// ([`roko_core::config::model_registry::BUILTIN_PRICING`]) for all
    /// well-known models, then layers what the shared registry does not
    /// track (OpenRouter prefixed slugs, Gemini high-context tiers, Perplexity
    /// per-request fees, models with no registry row). A registry row keeps
    /// the registry's rates (bug-0c0747).
    #[must_use]
    pub fn with_defaults() -> Self {
        let mut models = HashMap::new();

        // ── Seed from canonical shared registry ──────────────────────────────
        for (slug, reg) in roko_core::config::model_registry::BUILTIN_PRICING {
            models.insert(
                (*slug).to_string(),
                ModelPricing {
                    input_per_m: reg.input_per_m,
                    output_per_m: reg.output_per_m,
                    input_per_m_high: None,
                    output_per_m_high: None,
                    cache_read_per_m: if reg.cache_read_per_m > 0.0 {
                        Some(reg.cache_read_per_m)
                    } else {
                        None
                    },
                    cache_write_per_m: if reg.cache_write_per_m > 0.0 {
                        Some(reg.cache_write_per_m)
                    } else {
                        None
                    },
                    per_request: None,
                },
            );
        }

        // ── Provider-specific overrides not in the shared registry ───────────

        // OpenRouter prefixed slugs (different pricing from direct API).
        models.insert(
            "moonshotai/kimi-k2.5".to_string(),
            ModelPricing {
                input_per_m: 0.38,
                output_per_m: 1.72,
                cache_read_per_m: Some(0.10),
                ..Default::default()
            },
        );
        models.insert(
            "z-ai/glm-5.1".to_string(),
            ModelPricing {
                input_per_m: 1.26,
                output_per_m: 3.96,
                cache_read_per_m: Some(0.26),
                ..Default::default()
            },
        );

        // Kimi thinking variant.
        models.insert(
            "kimi-k2-thinking".to_string(),
            ModelPricing {
                input_per_m: 0.60,
                output_per_m: 2.50,
                cache_read_per_m: Some(0.15),
                ..Default::default()
            },
        );

        // Older GLM models not in the shared registry.
        models.insert(
            "glm-4.7".to_string(),
            ModelPricing {
                input_per_m: 0.60,
                output_per_m: 2.20,
                ..Default::default()
            },
        );

        // Legacy Claude slug (sonnet-4-5 superseded by sonnet-4-6).
        models
            .entry("claude-sonnet-4-5".to_string())
            .or_insert(ModelPricing {
                input_per_m: 3.00,
                output_per_m: 15.00,
                ..Default::default()
            });

        // Gemini 2.5 Pro's rates for prompts over 200K tokens
        // (https://ai.google.dev/gemini-api/docs/pricing, checked
        // 2026-10-01); its other rates are the shared registry's (bug-0c0747).
        models.entry("gemini-2.5-pro".to_string()).and_modify(|p| {
            p.input_per_m_high = Some(2.50);
            p.output_per_m_high = Some(15.00);
        });

        // Gemini models with no registry row.
        models.insert(
            "gemini-3.1-pro-preview".to_string(),
            ModelPricing {
                input_per_m: 2.00,
                output_per_m: 12.00,
                input_per_m_high: Some(4.00),
                output_per_m_high: Some(18.00),
                ..Default::default()
            },
        );
        models.insert(
            "gemini-3-flash-preview".to_string(),
            ModelPricing {
                input_per_m: 0.50,
                output_per_m: 3.00,
                ..Default::default()
            },
        );
        models.insert(
            "gemini-3.1-flash-lite-preview".to_string(),
            ModelPricing {
                input_per_m: 0.25,
                output_per_m: 1.50,
                ..Default::default()
            },
        );

        // Perplexity Sonar per-request fees, every model at the default "low"
        // search context size: https://docs.perplexity.ai/docs/getting-started/pricing,
        // checked 2026-10-02, in "$ per 1,000 requests (varies by search context
        // size)". Medium and high cost more: $8 and $12 for Sonar, $10 and $14
        // for the others (bug-e2b31a).
        models.entry("sonar".to_string()).and_modify(|p| {
            p.per_request = Some(0.005);
        });
        models.entry("sonar-pro".to_string()).and_modify(|p| {
            p.per_request = Some(0.006);
        });
        models
            .entry("sonar-reasoning-pro".to_string())
            .and_modify(|p| {
                p.per_request = Some(0.006);
            });
        // Sonar Deep Research stays unpriced, as in the shared registry: it
        // bills citation tokens, reasoning tokens and search queries, which
        // `ModelPricing` cannot express (bug-c0602b).

        Self { models }
    }
}

impl Default for CostTable {
    fn default() -> Self {
        Self::with_defaults()
    }
}

// ─── CostsDb ────────────────────────────────────────────────────────────────

/// In-memory costs database with query methods.
///
/// Thread-safe via `parking_lot::RwLock`.
pub struct CostsDb {
    records: RwLock<Vec<CostRecord>>,
    payment_records: RwLock<Vec<PaymentCostRecord>>,
}

impl CostsDb {
    /// Create an empty database.
    pub const fn new() -> Self {
        Self {
            records: RwLock::new(Vec::new()),
            payment_records: RwLock::new(Vec::new()),
        }
    }

    /// Insert a single cost record.
    pub fn insert(&self, record: CostRecord) {
        self.records.write().push(record);
    }

    /// Insert multiple cost records.
    pub fn insert_batch(&self, records: Vec<CostRecord>) {
        self.records.write().extend(records);
    }

    /// Insert a payment cost record independently of LLM request costs.
    pub fn record_payment(&self, record: PaymentCostRecord) {
        self.payment_records.write().push(record);
    }

    /// Total number of records in the database.
    pub fn len(&self) -> usize {
        self.records.read().len()
    }

    /// Whether the database is empty.
    pub fn is_empty(&self) -> bool {
        self.records.read().is_empty() && self.payment_records.read().is_empty()
    }

    /// Retrieve all records (clone).
    pub fn all(&self) -> Vec<CostRecord> {
        self.records.read().clone()
    }

    /// Retrieve all payment records (clone).
    pub fn all_payments(&self) -> Vec<PaymentCostRecord> {
        self.payment_records.read().clone()
    }

    /// Query payment records by feed identifier.
    pub fn payments_by_feed(&self, feed_id: &str) -> Vec<PaymentCostRecord> {
        self.payment_records
            .read()
            .iter()
            .filter(|record| record.feed_id == feed_id)
            .cloned()
            .collect()
    }

    /// Query payment records by protocol name.
    pub fn payments_by_protocol(&self, protocol: &str) -> Vec<PaymentCostRecord> {
        self.payment_records
            .read()
            .iter()
            .filter(|record| record.protocol == protocol)
            .cloned()
            .collect()
    }

    /// Compute aggregate payment totals and totals by protocol.
    pub fn payment_summary(&self) -> PaymentSummary {
        let records = self.payment_records.read();
        let mut by_protocol = HashMap::new();
        for record in records.iter() {
            *by_protocol.entry(record.protocol.clone()).or_insert(0.0) += record.amount_korai;
        }

        PaymentSummary {
            total_korai: records.iter().map(|record| record.amount_korai).sum(),
            record_count: records.len(),
            by_protocol,
        }
    }

    /// Query records by model.
    pub fn by_model(&self, model: &str) -> Vec<CostRecord> {
        self.records
            .read()
            .iter()
            .filter(|r| r.model == model)
            .cloned()
            .collect()
    }

    /// Query records by provider.
    pub fn by_provider(&self, provider: &str) -> Vec<CostRecord> {
        self.records
            .read()
            .iter()
            .filter(|r| r.provider == provider)
            .cloned()
            .collect()
    }

    /// Query records by role.
    pub fn by_role(&self, role: &str) -> Vec<CostRecord> {
        self.records
            .read()
            .iter()
            .filter(|r| r.role == role)
            .cloned()
            .collect()
    }

    /// Query records by plan.
    pub fn by_plan(&self, plan_id: &str) -> Vec<CostRecord> {
        self.records
            .read()
            .iter()
            .filter(|r| r.plan_id == plan_id)
            .cloned()
            .collect()
    }

    /// Query records by complexity band.
    pub fn by_complexity(&self, band: &str) -> Vec<CostRecord> {
        self.records
            .read()
            .iter()
            .filter(|r| r.complexity_band == band)
            .cloned()
            .collect()
    }

    /// Query records by session.
    pub fn by_session(&self, session_id: &str) -> Vec<CostRecord> {
        self.records
            .read()
            .iter()
            .filter(|r| r.session_id == session_id)
            .cloned()
            .collect()
    }

    /// Compute a summary over all records.
    pub fn summary(&self) -> CostSummary {
        let records = self.records.read();
        CostSummary::from_records(&records)
    }

    /// Compute a summary grouped by model.
    pub fn summary_by_model(&self) -> HashMap<String, CostSummary> {
        let snapshot = self.all();
        let mut groups: HashMap<String, Vec<CostRecord>> = HashMap::new();
        for r in snapshot {
            groups.entry(r.model.clone()).or_default().push(r);
        }
        groups
            .into_iter()
            .map(|(k, v)| (k, CostSummary::from_records(&v)))
            .collect()
    }

    /// Compute a summary grouped by role.
    pub fn summary_by_role(&self) -> HashMap<String, CostSummary> {
        let snapshot = self.all();
        let mut groups: HashMap<String, Vec<CostRecord>> = HashMap::new();
        for r in snapshot {
            groups.entry(r.role.clone()).or_default().push(r);
        }
        groups
            .into_iter()
            .map(|(k, v)| (k, CostSummary::from_records(&v)))
            .collect()
    }

    /// Compute a summary grouped by plan.
    pub fn summary_by_plan(&self) -> HashMap<String, CostSummary> {
        let snapshot = self.all();
        let mut groups: HashMap<String, Vec<CostRecord>> = HashMap::new();
        for r in snapshot {
            groups.entry(r.plan_id.clone()).or_default().push(r);
        }
        groups
            .into_iter()
            .map(|(k, v)| (k, CostSummary::from_records(&v)))
            .collect()
    }

    /// Total cost across all records.
    pub fn total_cost(&self) -> f64 {
        self.records.read().iter().map(|r| r.cost_usd).sum()
    }

    /// Clear all records.
    pub fn clear(&self) {
        self.records.write().clear();
        self.payment_records.write().clear();
    }

    /// Export all records as JSONL text.
    ///
    /// # Errors
    ///
    /// Returns an error if any record fails to serialize (should never
    /// happen in practice).
    pub fn to_jsonl(&self) -> Result<String, serde_json::Error> {
        let llm_snapshot = self.all();
        let payment_snapshot = self.all_payments();
        let mut out = String::new();
        for record in llm_snapshot {
            let line = serde_json::to_string(&CostsJsonlRecord::Llm(record))?;
            out.push_str(&line);
            out.push('\n');
        }
        for record in payment_snapshot {
            let line = serde_json::to_string(&CostsJsonlRecord::Payment(record))?;
            out.push_str(&line);
            out.push('\n');
        }
        Ok(out)
    }

    /// Import records from JSONL text, appending to existing records.
    ///
    /// Tolerant of corrupted lines — skips unparseable lines and returns the
    /// count of successfully imported records.
    pub fn from_jsonl(&self, text: &str) -> usize {
        let mut llm_records = Vec::new();
        let mut payment_records = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<CostsJsonlRecord>(trimmed) {
                Ok(CostsJsonlRecord::Llm(record)) => llm_records.push(record),
                Ok(CostsJsonlRecord::Payment(record)) => payment_records.push(record),
                Err(_) => {
                    // Backward compatibility with pre-tagged JSONL cost logs.
                    if let Ok(record) = serde_json::from_str::<CostRecord>(trimmed) {
                        llm_records.push(record);
                    }
                }
            }
        }
        let count = llm_records.len() + payment_records.len();
        self.records.write().extend(llm_records);
        self.payment_records.write().extend(payment_records);
        count
    }
}

impl Default for CostsDb {
    fn default() -> Self {
        Self::new()
    }
}

// ─── Record construction ───────────────────────────────────────────────────

/// Create a [`CostRecord`], falling back to token-based pricing when the
/// agent did not self-report a cost.
#[must_use]
pub fn create_cost_record(
    timestamp: String,
    model: &str,
    provider: &str,
    role: &str,
    plan_id: &str,
    task_id: &str,
    complexity_band: &str,
    usage: &Usage,
    cost_table: &crate::cost_table::CostTable,
    duration_ms: u64,
    success: bool,
    session_id: &str,
) -> CostRecord {
    let cost_usd = if usage.cost_usd > 0.0 {
        f64::from(usage.cost_usd)
    } else {
        cost_table.calculate(model, usage)
    };

    CostRecord {
        timestamp,
        model: model.to_string(),
        provider: provider.to_string(),
        role: role.to_string(),
        plan_id: plan_id.to_string(),
        task_id: task_id.to_string(),
        complexity_band: complexity_band.to_string(),
        input_tokens: u64::from(usage.input_tokens),
        output_tokens: u64::from(usage.output_tokens),
        cached_tokens: u64::from(usage.cache_read_tokens),
        cost_usd,
        duration_ms,
        success,
        session_id: session_id.to_string(),
        // A `Usage` does not say where its tokens came from.
        cost_source: CostSource::Unknown,
        priced: None,
        api_equiv_usd: None,
        price_snapshot_id: None,
        priced_as: None,
    }
}

// ─── Helpers ────────────────────────────────────────────────────────────────

/// Create a test fixture [`CostRecord`].
#[cfg(test)]
fn make_test_record(
    model: &str,
    provider: &str,
    role: &str,
    plan_id: &str,
    cost: f64,
    success: bool,
) -> CostRecord {
    CostRecord {
        timestamp: "2026-04-06T12:00:00Z".into(),
        model: model.into(),
        provider: provider.into(),
        role: role.into(),
        plan_id: plan_id.into(),
        task_id: "t1".into(),
        complexity_band: "standard".into(),
        input_tokens: 1000,
        output_tokens: 200,
        cached_tokens: 100,
        cost_usd: cost,
        duration_ms: 5000,
        success,
        session_id: "session-1".into(),
        cost_source: CostSource::Unknown,
        priced: None,
        api_equiv_usd: None,
        price_snapshot_id: None,
        priced_as: None,
    }
}

#[cfg(test)]
fn make_payment_record(feed_id: &str, protocol: &str, amount_korai: f64) -> PaymentCostRecord {
    PaymentCostRecord {
        timestamp: "2026-08-15T12:00:00Z".into(),
        feed_id: feed_id.into(),
        protocol: protocol.into(),
        amount_korai,
        payer: "subscriber-1".into(),
        payee: "provider-1".into(),
        session_id: if protocol == "mpp" {
            "session-42".into()
        } else {
            String::new()
        },
        settled: protocol == "x402",
    }
}

// ─── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use roko_agent::Usage;
    use std::collections::HashMap;

    #[test]
    fn glm_cost_table() {
        let table = CostTable::default();

        let glm_5_1 = table.lookup("glm-5.1").expect("glm-5.1 pricing");
        assert!((glm_5_1.input_per_m - 1.40).abs() < 1e-9);
        assert!((glm_5_1.output_per_m - 4.40).abs() < 1e-9);
        assert_eq!(glm_5_1.cache_read_per_m, Some(0.26));

        let glm_5 = table.lookup("glm-5").expect("glm-5 pricing");
        assert!((glm_5.input_per_m - 1.00).abs() < 1e-9);
        assert!((glm_5.output_per_m - 3.20).abs() < 1e-9);
        assert_eq!(glm_5.cache_read_per_m, Some(0.20));

        let glm_4_7 = table.lookup("glm-4.7").expect("glm-4.7 pricing");
        assert!((glm_4_7.input_per_m - 0.60).abs() < 1e-9);
        assert!((glm_4_7.output_per_m - 2.20).abs() < 1e-9);
        assert_eq!(glm_4_7.cache_read_per_m, None);
    }

    #[test]
    fn kimi_cost_table() {
        let table = CostTable::default();

        let kimi_k2_5 = table.lookup("kimi-k2.5").expect("kimi-k2.5 pricing");
        assert!((kimi_k2_5.input_per_m - 0.60).abs() < 1e-9);
        assert!((kimi_k2_5.output_per_m - 3.00).abs() < 1e-9);
        assert_eq!(kimi_k2_5.cache_read_per_m, Some(0.10));

        let kimi_k2_thinking = table
            .lookup("kimi-k2-thinking")
            .expect("kimi-k2-thinking pricing");
        assert!((kimi_k2_thinking.input_per_m - 0.60).abs() < 1e-9);
        assert!((kimi_k2_thinking.output_per_m - 2.50).abs() < 1e-9);
        assert_eq!(kimi_k2_thinking.cache_read_per_m, Some(0.15));
    }

    #[test]
    fn openrouter_cost_table() {
        let table = CostTable::default();

        let glm_5_1 = table.lookup("z-ai/glm-5.1").expect("z-ai/glm-5.1 pricing");
        assert!((glm_5_1.input_per_m - 1.26).abs() < 1e-9);
        assert!((glm_5_1.output_per_m - 3.96).abs() < 1e-9);

        let kimi_k2_5 = table
            .lookup("moonshotai/kimi-k2.5")
            .expect("moonshotai/kimi-k2.5 pricing");
        assert!((kimi_k2_5.input_per_m - 0.38).abs() < 1e-9);
        assert!((kimi_k2_5.output_per_m - 1.72).abs() < 1e-9);
    }

    #[test]
    fn cost_record_calculation() {
        let cost_table = crate::cost_table::CostTable {
            models: HashMap::new(),
        }
        .with_defaults();

        let usage = Usage {
            input_tokens: 1_000,
            output_tokens: 200,
            cache_read_tokens: 100,
            cache_create_tokens: 50,
            reasoning_tokens: 0,
            cost_usd: 0.0,
            wall_ms: 1_234,
        };

        let calculated = create_cost_record(
            "2026-04-06T12:00:00Z".to_string(),
            "glm-5.1",
            "zai",
            "Implementer",
            "plan-1",
            "t1",
            "standard",
            &usage,
            &cost_table,
            1_234,
            true,
            "session-1",
        );
        assert!((calculated.cost_usd - 0.002_376).abs() < 1e-12);

        let reported_usage = Usage {
            cost_usd: 0.123,
            ..usage
        };
        let reported = create_cost_record(
            "2026-04-06T12:00:00Z".to_string(),
            "glm-5.1",
            "zai",
            "Implementer",
            "plan-1",
            "t1",
            "standard",
            &reported_usage,
            &cost_table,
            1_234,
            true,
            "session-1",
        );
        assert_eq!(reported.cost_usd, f64::from(reported_usage.cost_usd));
    }

    #[test]
    fn gemini_cost_table() {
        let table = CostTable::default();

        let gemini_pro = table
            .lookup("gemini-2.5-pro")
            .expect("gemini-2.5-pro pricing");
        assert!((gemini_pro.input_per_m - 1.25).abs() < 1e-9);
        assert!((gemini_pro.output_per_m - 10.00).abs() < 1e-9);
        assert_eq!(gemini_pro.input_per_m_high, Some(2.50));
        assert_eq!(gemini_pro.output_per_m_high, Some(15.00));

        let gemini_flash = table
            .lookup("gemini-2.5-flash")
            .expect("gemini-2.5-flash pricing");
        assert!((gemini_flash.input_per_m - 0.30).abs() < 1e-9);
        assert!((gemini_flash.output_per_m - 2.50).abs() < 1e-9);
        assert_eq!(gemini_flash.input_per_m_high, None);
        assert_eq!(gemini_flash.output_per_m_high, None);
    }

    /// bug-0c0747: a model the shared registry prices has the registry's
    /// rates here too, cache prices included.
    #[test]
    fn price_tables_agree_costs_db_with_builtin_pricing() {
        let table = CostTable::default();
        for (slug, builtin) in roko_core::config::model_registry::BUILTIN_PRICING {
            let row = table.lookup(slug).expect("a costs_db row");
            assert_eq!(row.input_per_m, builtin.input_per_m, "{slug}");
            assert_eq!(row.output_per_m, builtin.output_per_m, "{slug}");
            assert_eq!(
                row.cache_read_per_m,
                Some(builtin.cache_read_per_m),
                "{slug}"
            );
            assert_eq!(
                row.cache_write_per_m,
                Some(builtin.cache_write_per_m),
                "{slug}"
            );
        }
    }

    #[test]
    fn costs_db_insert_and_len() {
        let db = CostsDb::new();
        assert!(db.is_empty());

        db.insert(make_test_record(
            "sonnet",
            "anthropic",
            "Impl",
            "p1",
            0.50,
            true,
        ));
        assert_eq!(db.len(), 1);
        assert!(!db.is_empty());
    }

    #[test]
    fn costs_db_insert_batch() {
        let db = CostsDb::new();
        db.insert_batch(vec![
            make_test_record("sonnet", "anthropic", "Impl", "p1", 0.50, true),
            make_test_record("haiku", "anthropic", "Review", "p2", 0.10, true),
        ]);
        assert_eq!(db.len(), 2);
    }

    #[test]
    fn costs_db_query_by_model() {
        let db = CostsDb::new();
        db.insert(make_test_record(
            "sonnet",
            "anthropic",
            "Impl",
            "p1",
            0.50,
            true,
        ));
        db.insert(make_test_record(
            "haiku",
            "anthropic",
            "Impl",
            "p2",
            0.10,
            true,
        ));
        db.insert(make_test_record(
            "sonnet",
            "anthropic",
            "Review",
            "p3",
            0.30,
            true,
        ));

        let sonnet = db.by_model("sonnet");
        assert_eq!(sonnet.len(), 2);
        let haiku = db.by_model("haiku");
        assert_eq!(haiku.len(), 1);
        let opus = db.by_model("opus");
        assert!(opus.is_empty());
    }

    #[test]
    fn costs_db_query_by_role() {
        let db = CostsDb::new();
        db.insert(make_test_record("s", "a", "Implementer", "p1", 0.50, true));
        db.insert(make_test_record("s", "a", "Reviewer", "p2", 0.10, true));
        db.insert(make_test_record("s", "a", "Implementer", "p3", 0.30, true));

        let impls = db.by_role("Implementer");
        assert_eq!(impls.len(), 2);
        let reviews = db.by_role("Reviewer");
        assert_eq!(reviews.len(), 1);
    }

    #[test]
    fn costs_db_query_by_plan() {
        let db = CostsDb::new();
        db.insert(make_test_record("s", "a", "Impl", "plan-1", 0.50, true));
        db.insert(make_test_record("s", "a", "Impl", "plan-2", 0.10, true));

        let p1 = db.by_plan("plan-1");
        assert_eq!(p1.len(), 1);
    }

    #[test]
    fn costs_db_query_by_provider() {
        let db = CostsDb::new();
        db.insert(make_test_record("s", "anthropic", "Impl", "p1", 0.50, true));
        db.insert(make_test_record(
            "gpt-4o", "openai", "Impl", "p2", 0.30, true,
        ));

        assert_eq!(db.by_provider("anthropic").len(), 1);
        assert_eq!(db.by_provider("openai").len(), 1);
    }

    #[test]
    fn costs_db_query_by_complexity() {
        let db = CostsDb::new();
        let mut r = make_test_record("s", "a", "Impl", "p1", 0.50, true);
        r.complexity_band = "complex".into();
        db.insert(r);
        db.insert(make_test_record("s", "a", "Impl", "p2", 0.10, true));

        assert_eq!(db.by_complexity("complex").len(), 1);
        assert_eq!(db.by_complexity("standard").len(), 1);
    }

    #[test]
    fn costs_db_query_by_session() {
        let db = CostsDb::new();
        db.insert(make_test_record("s", "a", "Impl", "p1", 0.50, true));
        let mut r = make_test_record("s", "a", "Impl", "p2", 0.30, true);
        r.session_id = "session-2".into();
        db.insert(r);

        assert_eq!(db.by_session("session-1").len(), 1);
        assert_eq!(db.by_session("session-2").len(), 1);
    }

    #[test]
    fn costs_db_summary() {
        let db = CostsDb::new();
        db.insert(make_test_record("s", "a", "Impl", "p1", 0.50, true));
        db.insert(make_test_record("s", "a", "Impl", "p2", 0.30, false));

        let s = db.summary();
        assert_eq!(s.record_count, 2);
        assert!((s.total_cost_usd - 0.80).abs() < 1e-9);
        assert!((s.avg_cost_usd - 0.40).abs() < 1e-9);
        assert!((s.success_rate - 0.5).abs() < 1e-9);
    }

    #[test]
    fn costs_db_summary_empty() {
        let db = CostsDb::new();
        let s = db.summary();
        assert_eq!(s.record_count, 0);
        assert!((s.total_cost_usd).abs() < 1e-9);
    }

    #[test]
    fn costs_db_summary_by_model() {
        let db = CostsDb::new();
        db.insert(make_test_record("sonnet", "a", "Impl", "p1", 0.50, true));
        db.insert(make_test_record("sonnet", "a", "Impl", "p2", 0.30, true));
        db.insert(make_test_record("haiku", "a", "Impl", "p3", 0.10, true));

        let by_model = db.summary_by_model();
        assert_eq!(by_model.len(), 2);
        assert_eq!(by_model.get("sonnet").map(|s| s.record_count), Some(2));
        assert_eq!(by_model.get("haiku").map(|s| s.record_count), Some(1));
    }

    #[test]
    fn costs_db_summary_by_role() {
        let db = CostsDb::new();
        db.insert(make_test_record("s", "a", "Implementer", "p1", 0.50, true));
        db.insert(make_test_record("s", "a", "Reviewer", "p2", 0.20, true));

        let by_role = db.summary_by_role();
        assert_eq!(by_role.len(), 2);
        assert!(by_role.contains_key("Implementer"));
        assert!(by_role.contains_key("Reviewer"));
    }

    #[test]
    fn costs_db_summary_by_plan() {
        let db = CostsDb::new();
        db.insert(make_test_record("s", "a", "Impl", "plan-A", 0.50, true));
        db.insert(make_test_record("s", "a", "Impl", "plan-A", 0.30, true));
        db.insert(make_test_record("s", "a", "Impl", "plan-B", 0.10, true));

        let by_plan = db.summary_by_plan();
        assert_eq!(by_plan.len(), 2);
        let plan_a = by_plan.get("plan-A").expect("plan-A should exist");
        assert!((plan_a.total_cost_usd - 0.80).abs() < 1e-9);
    }

    #[test]
    fn costs_db_total_cost() {
        let db = CostsDb::new();
        db.insert(make_test_record("s", "a", "Impl", "p1", 0.50, true));
        db.insert(make_test_record("s", "a", "Impl", "p2", 0.30, true));
        assert!((db.total_cost() - 0.80).abs() < 1e-9);
    }

    #[test]
    fn costs_db_clear() {
        let db = CostsDb::new();
        db.insert(make_test_record("s", "a", "Impl", "p1", 0.50, true));
        assert_eq!(db.len(), 1);
        db.clear();
        assert!(db.is_empty());
    }

    #[test]
    fn costs_db_jsonl_roundtrip() {
        let db = CostsDb::new();
        db.insert(make_test_record(
            "sonnet",
            "anthropic",
            "Impl",
            "p1",
            0.50,
            true,
        ));
        db.insert(make_test_record(
            "haiku",
            "anthropic",
            "Review",
            "p2",
            0.10,
            false,
        ));

        let jsonl = db.to_jsonl().expect("serialize");

        let db2 = CostsDb::new();
        let imported = db2.from_jsonl(&jsonl);
        assert_eq!(imported, 2);
        assert_eq!(db2.len(), 2);

        let all1 = db.all();
        let all2 = db2.all();
        assert_eq!(all1, all2);
    }

    #[test]
    fn costs_db_jsonl_tolerates_bad_lines() {
        let db = CostsDb::new();
        let good = make_test_record("s", "a", "Impl", "p1", 0.50, true);
        let line = serde_json::to_string(&good).expect("serialize");
        let text = format!("{line}\nnot-valid-json\n{line}\n");

        let imported = db.from_jsonl(&text);
        assert_eq!(imported, 2);
    }

    #[test]
    fn costs_db_payment_records_are_separate_queryable_and_summarized() {
        let db = CostsDb::new();
        db.insert(make_test_record(
            "sonnet",
            "anthropic",
            "Impl",
            "p1",
            0.5,
            true,
        ));
        db.record_payment(make_payment_record("feed-a", "x402", 2.5));
        db.record_payment(make_payment_record("feed-a", "mpp", 4.0));
        db.record_payment(make_payment_record("feed-b", "x402", 1.5));

        assert_eq!(db.len(), 1, "LLM records remain independently typed");
        assert_eq!(db.all_payments().len(), 3);
        assert_eq!(db.payments_by_feed("feed-a").len(), 2);
        assert_eq!(db.payments_by_protocol("x402").len(), 2);
        assert!(db.payments_by_protocol("unknown").is_empty());

        let summary = db.payment_summary();
        assert_eq!(summary.record_count, 3);
        assert!((summary.total_korai - 8.0).abs() < f64::EPSILON);
        assert_eq!(summary.by_protocol.get("x402"), Some(&4.0));
        assert_eq!(summary.by_protocol.get("mpp"), Some(&4.0));
    }

    #[test]
    fn costs_db_jsonl_roundtrips_tagged_llm_and_payment_records() {
        let db = CostsDb::new();
        db.insert(make_test_record(
            "sonnet",
            "anthropic",
            "Impl",
            "p1",
            0.5,
            true,
        ));
        db.record_payment(make_payment_record("feed-a", "mpp", 3.25));

        let jsonl = db.to_jsonl().expect("serialize mixed cost records");
        assert!(jsonl.contains("\"record_type\":\"llm\""));
        assert!(jsonl.contains("\"record_type\":\"payment\""));

        let restored = CostsDb::new();
        assert_eq!(restored.from_jsonl(&jsonl), 2);
        assert_eq!(restored.all(), db.all());
        assert_eq!(restored.all_payments(), db.all_payments());

        let legacy = serde_json::to_string(&make_test_record(
            "haiku",
            "anthropic",
            "Review",
            "p2",
            0.1,
            true,
        ))
        .expect("serialize legacy cost record");
        assert_eq!(restored.from_jsonl(&legacy), 1);
        assert_eq!(restored.len(), 2);
    }

    #[test]
    fn costs_db_payment_only_database_is_not_empty_and_clear_removes_both_types() {
        let db = CostsDb::new();
        db.record_payment(make_payment_record("feed-a", "x402", 1.0));
        assert!(!db.is_empty());

        db.insert(make_test_record(
            "sonnet",
            "anthropic",
            "Impl",
            "p1",
            0.5,
            true,
        ));
        db.clear();
        assert!(db.is_empty());
        assert!(db.all_payments().is_empty());
    }

    #[test]
    fn costs_db_default() {
        let db = CostsDb::default();
        assert!(db.is_empty());
    }

    #[test]
    fn costs_db_cost_record_serialization() {
        let r = make_test_record("sonnet", "anthropic", "Impl", "p1", 0.42, true);
        let json = serde_json::to_string(&r).expect("serialize");
        let r2: CostRecord = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(r, r2);
    }

    #[test]
    fn perplexity_costs() {
        let table = CostTable::default();

        // sonar: $1.00/M in, $1.00/M out, $0.005 per-request
        let sonar = table.lookup("sonar").expect("sonar pricing");
        assert!((sonar.input_per_m - 1.00).abs() < 1e-9);
        assert!((sonar.output_per_m - 1.00).abs() < 1e-9);
        assert_eq!(sonar.per_request, Some(0.005));

        // sonar-pro: $3.00/M in, $15.00/M out, $0.006 per-request
        let sonar_pro = table.lookup("sonar-pro").expect("sonar-pro pricing");
        assert!((sonar_pro.input_per_m - 3.00).abs() < 1e-9);
        assert!((sonar_pro.output_per_m - 15.00).abs() < 1e-9);
        assert_eq!(sonar_pro.per_request, Some(0.006));

        // sonar-reasoning is no longer on Perplexity's price page (checked
        // 2026-10-01), so it is unpriced here as everywhere (bug-1f81ab).
        assert!(!table.models.contains_key("sonar-reasoning"));

        // sonar-reasoning-pro: $2.00/M in, $8.00/M out, $0.006 per-request
        let sonar_rp = table
            .lookup("sonar-reasoning-pro")
            .expect("sonar-reasoning-pro pricing");
        assert!((sonar_rp.input_per_m - 2.00).abs() < 1e-9);
        assert!((sonar_rp.output_per_m - 8.00).abs() < 1e-9);
        assert_eq!(sonar_rp.per_request, Some(0.006));

        // sonar-deep-research is unpriced: a price row cannot express its
        // citation, reasoning and search-query charges (bug-c0602b).
        assert!(!table.models.contains_key("sonar-deep-research"));

        // estimate_total includes the per-request fee.
        // 1M input + 1M output on sonar = $1.00 + $1.00 + $0.005 = $2.005
        let total = sonar.estimate_total(1_000_000, 1_000_000);
        assert!((total - 2.005).abs() < 1e-9);

        // 500k input + 200k output on sonar-pro:
        // token = 0.5 * $3.00 + 0.2 * $15.00 = $1.50 + $3.00 = $4.50
        // + $0.006 per-request = $4.506
        let total_pro = sonar_pro.estimate_total(500_000, 200_000);
        assert!((total_pro - 4.506).abs() < 1e-9);

        // Non-Perplexity model has no per-request fee.
        let glm_5 = table.lookup("glm-5").expect("glm-5 pricing");
        assert_eq!(glm_5.per_request, None);
        let glm_total = glm_5.estimate_total(1_000_000, 1_000_000);
        assert!((glm_total - 4.20).abs() < 1e-9);
    }

    /// bug-e2b31a: every Sonar model pays the request fee of one search-context
    /// size, the default "low" one, from Perplexity's price page in $ per 1,000
    /// requests: Sonar $5, Sonar Pro and Sonar Reasoning Pro $6.
    #[test]
    fn perplexity_request_fees_use_the_default_low_tier() {
        let table = CostTable::default();
        for (model, per_thousand) in [
            ("sonar", 5.0),
            ("sonar-pro", 6.0),
            ("sonar-reasoning-pro", 6.0),
        ] {
            let fee = table.lookup(model).and_then(|pricing| pricing.per_request);
            assert_eq!(fee, Some(per_thousand / 1000.0), "{model}");
        }
    }

    #[test]
    fn gemini_tiered_cost() {
        let table = CostTable::default();
        let gemini_pro = table
            .lookup("gemini-2.5-pro")
            .expect("gemini-2.5-pro pricing");

        let low_tier_total = gemini_pro.estimate_total(200_000, 50_000);
        assert!((low_tier_total - 0.75).abs() < 1e-9);

        let high_tier_total = gemini_pro.estimate_total(300_000, 50_000);
        assert!((high_tier_total - 1.50).abs() < 1e-9);
    }

    #[test]
    fn costs_db_cost_summary_from_records() {
        let records = vec![
            make_test_record("s", "a", "Impl", "p1", 0.50, true),
            make_test_record("s", "a", "Impl", "p2", 0.30, true),
            make_test_record("s", "a", "Impl", "p3", 0.20, false),
        ];

        let summary = CostSummary::from_records(&records);
        assert_eq!(summary.record_count, 3);
        assert!((summary.total_cost_usd - 1.00).abs() < 1e-9);
        assert!((summary.success_rate - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(summary.total_input_tokens, 3000);
        assert_eq!(summary.total_output_tokens, 600);
        assert_eq!(summary.total_cached_tokens, 300);
    }

    #[test]
    fn cost_table_keys_are_unique() {
        // Regression test: a previous version had a duplicate `claude-haiku-4-5`
        // insert that silently overwrote the correct pricing with wrong values.
        let table = CostTable::default();
        let mut seen = std::collections::HashSet::new();
        for key in table.models.keys() {
            assert!(
                seen.insert(key.clone()),
                "duplicate key in CostTable: {key}"
            );
        }
    }

    #[test]
    fn cost_table_no_zero_dollar_pricing() {
        // Ensure every model in the default table has non-zero base rates.
        let table = CostTable::default();
        for (slug, pricing) in &table.models {
            assert!(
                pricing.input_per_m > 0.0 || pricing.output_per_m > 0.0,
                "model {slug} has $0.00 pricing — add a rate or remove it"
            );
        }
    }

    /// gap-546e8a: a subscription-billed attempt's cost row and efficiency row carry its
    /// tokens' API-rate price beside a `cost_usd` of $0, and the homeostasis cost fold reads
    /// that price from either. A row with no price leaves the fields out, and a row written
    /// before them still parses.
    #[test]
    fn costs_and_efficiency_rows_carry_api_equiv_usd() {
        use crate::efficiency::AgentEfficiencyEvent;
        use crate::homeostasis::resolution::fold_historical;

        let snapshot = "prices-2026-09-28";
        let cost = CostRecord {
            timestamp: "2026-09-01T10:00:30Z".into(),
            cost_source: CostSource::CliUsage,
            priced: Some(true),
            api_equiv_usd: Some(0.42),
            price_snapshot_id: Some(snapshot.to_string()),
            ..make_test_record("sonnet", "claude_cli", "implementer", "p", 0.0, true)
        };
        let efficiency = AgentEfficiencyEvent {
            plan_id: "p".into(),
            task_id: "t1".into(),
            attempt_id: "run:p:t1:1".into(),
            api_equiv_usd: Some(0.42),
            price_snapshot_id: Some(snapshot.to_string()),
            wall_time_ms: 60_000,
            gate_passed: Some(true),
            timestamp: "2026-09-01T10:01:00Z".into(),
            ..AgentEfficiencyEvent::default()
        };
        let cost_line = serde_json::to_string(&cost).expect("serialize the cost row");
        let efficiency_line =
            serde_json::to_string(&efficiency).expect("serialize the efficiency row");
        for line in [&cost_line, &efficiency_line] {
            let row: serde_json::Value = serde_json::from_str(line).expect("a JSON row");
            assert_eq!(row["cost_usd"], 0.0, "{row}");
            assert_eq!(row["api_equiv_usd"], 0.42, "{row}");
            assert_eq!(row["price_snapshot_id"], snapshot, "{row}");
        }
        let back: CostRecord = serde_json::from_str(&cost_line).expect("parse the cost row");
        assert_eq!(back, cost);
        let back: AgentEfficiencyEvent =
            serde_json::from_str(&efficiency_line).expect("parse the efficiency row");
        assert_eq!(back, efficiency);

        // The fold prices the chain from its cost row, or from its efficiency row alone.
        let (joined, _) = fold_historical([efficiency_line.as_str()], [cost_line.as_str()]);
        let (alone, _) = fold_historical([efficiency_line.as_str()], Vec::<&str>::new());
        for resolutions in [joined, alone] {
            let usd: Vec<Option<f64>> = resolutions
                .iter()
                .map(|resolution| resolution.api_equiv_usd)
                .collect();
            assert_eq!(usd, [Some(0.42)]);
        }

        // An unpriced row leaves the fields out.
        let unpriced = make_test_record("glm-4.7", "zai", "implementer", "p", 0.0, true);
        let unpriced = serde_json::to_value(&unpriced).expect("serialize the unpriced row");
        let default = serde_json::to_value(AgentEfficiencyEvent::default()).expect("serialize");
        for row in [&unpriced, &default] {
            assert!(row.get("api_equiv_usd").is_none(), "{row}");
            assert!(row.get("price_snapshot_id").is_none(), "{row}");
        }
        // A row written before the fields reads `None`.
        let mut old_cost = serde_json::to_value(&cost).expect("serialize the cost row");
        let mut old_efficiency = serde_json::to_value(&efficiency).expect("serialize");
        for row in [&mut old_cost, &mut old_efficiency] {
            let fields = row.as_object_mut().expect("a JSON object");
            fields.remove("api_equiv_usd");
            fields.remove("price_snapshot_id");
        }
        let old_cost: CostRecord = serde_json::from_value(old_cost).expect("an older cost row");
        assert_eq!(old_cost.api_equiv_usd, None);
        assert_eq!(old_cost.price_snapshot_id, None);
        let old_efficiency: AgentEfficiencyEvent =
            serde_json::from_value(old_efficiency).expect("an older efficiency row");
        assert_eq!(old_efficiency.api_equiv_usd, None);
        assert_eq!(old_efficiency.price_snapshot_id, None);
    }
}
