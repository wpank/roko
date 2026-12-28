//! Static registry of well-known built-in models.
//!
//! Provides [`BUILTIN_MODELS`] — a compile-time table of popular models across
//! Anthropic, OpenAI, Gemini, and Perplexity — and a [`builtin_model`] lookup
//! function that resolves by exact slug or common alias.
//!
//! On top of that table sits the shared [`model_meta`] resolver: one place
//! that classifies any model slug into family / tier / context window /
//! pricing, so the TUI and the learning layer stop re-implementing substring
//! matchers. Pricing rows come from [`BUILTIN_PRICING`].

use std::collections::HashSet;
use std::sync::OnceLock;

use parking_lot::Mutex;

use crate::agent::{ModelTier, ProviderKind};

/// A single entry in the built-in model registry.
#[derive(Debug, Clone)]
pub struct BuiltinModel {
    /// Wire slug sent to the provider API (e.g. `"claude-opus-4-6"`).
    pub slug: &'static str,
    /// Provider protocol family.
    pub provider_kind: ProviderKind,
    /// Context window in tokens.
    pub context_window: u64,
    /// Maximum output tokens.
    pub max_output: u64,
    /// Whether the model supports tool/function calling.
    pub supports_tools: bool,
    /// Whether the model supports image/vision inputs.
    pub supports_vision: bool,
    /// Whether the model supports thinking/reasoning output.
    pub supports_thinking: bool,
    /// Whether the model uses `max_completion_tokens` instead of `max_tokens`.
    pub use_max_completion_tokens: bool,
    /// Environment variable name holding the API key.
    pub api_key_env: &'static str,
}

/// All well-known built-in models.
pub static BUILTIN_MODELS: &[BuiltinModel] = &[
    // ── Anthropic ────────────────────────────────────────────────────────
    BuiltinModel {
        slug: "claude-opus-4-6",
        provider_kind: ProviderKind::AnthropicApi,
        context_window: 200_000,
        max_output: 32_000,
        supports_tools: true,
        supports_vision: true,
        supports_thinking: true,
        use_max_completion_tokens: false,
        api_key_env: "ANTHROPIC_API_KEY",
    },
    BuiltinModel {
        slug: "claude-sonnet-4-6",
        provider_kind: ProviderKind::AnthropicApi,
        context_window: 200_000,
        max_output: 16_384,
        supports_tools: true,
        supports_vision: true,
        supports_thinking: true,
        use_max_completion_tokens: false,
        api_key_env: "ANTHROPIC_API_KEY",
    },
    BuiltinModel {
        slug: "claude-haiku-4-5",
        provider_kind: ProviderKind::AnthropicApi,
        context_window: 200_000,
        max_output: 8_192,
        supports_tools: true,
        supports_vision: true,
        supports_thinking: false,
        use_max_completion_tokens: false,
        api_key_env: "ANTHROPIC_API_KEY",
    },
    // ── OpenAI ───────────────────────────────────────────────────────────
    BuiltinModel {
        slug: "gpt-5.5",
        provider_kind: ProviderKind::OpenAiCompat,
        context_window: 200_000,
        max_output: 32_768,
        supports_tools: true,
        supports_vision: true,
        supports_thinking: true,
        use_max_completion_tokens: true,
        api_key_env: "OPENAI_API_KEY",
    },
    BuiltinModel {
        slug: "gpt-5.4-mini",
        provider_kind: ProviderKind::OpenAiCompat,
        context_window: 200_000,
        max_output: 16_384,
        supports_tools: true,
        supports_vision: true,
        supports_thinking: false,
        use_max_completion_tokens: true,
        api_key_env: "OPENAI_API_KEY",
    },
    BuiltinModel {
        slug: "o3",
        provider_kind: ProviderKind::OpenAiCompat,
        context_window: 200_000,
        max_output: 100_000,
        supports_tools: true,
        supports_vision: true,
        supports_thinking: true,
        use_max_completion_tokens: true,
        api_key_env: "OPENAI_API_KEY",
    },
    BuiltinModel {
        slug: "o4-mini",
        provider_kind: ProviderKind::OpenAiCompat,
        context_window: 200_000,
        max_output: 100_000,
        supports_tools: true,
        supports_vision: true,
        supports_thinking: true,
        use_max_completion_tokens: true,
        api_key_env: "OPENAI_API_KEY",
    },
    BuiltinModel {
        slug: "gpt-4o",
        provider_kind: ProviderKind::OpenAiCompat,
        context_window: 128_000,
        max_output: 16_384,
        supports_tools: true,
        supports_vision: true,
        supports_thinking: false,
        use_max_completion_tokens: true,
        api_key_env: "OPENAI_API_KEY",
    },
    BuiltinModel {
        slug: "codex-mini",
        provider_kind: ProviderKind::OpenAiCompat,
        context_window: 200_000,
        max_output: 16_384,
        supports_tools: true,
        supports_vision: false,
        supports_thinking: true,
        use_max_completion_tokens: true,
        api_key_env: "OPENAI_API_KEY",
    },
    // ── Gemini ───────────────────────────────────────────────────────────
    BuiltinModel {
        slug: "gemini-2.5-pro",
        provider_kind: ProviderKind::GeminiApi,
        context_window: 1_048_576,
        max_output: 65_536,
        supports_tools: true,
        supports_vision: true,
        supports_thinking: true,
        use_max_completion_tokens: false,
        api_key_env: "GEMINI_API_KEY",
    },
    BuiltinModel {
        slug: "gemini-2.5-flash",
        provider_kind: ProviderKind::GeminiApi,
        context_window: 1_048_576,
        max_output: 65_536,
        supports_tools: true,
        supports_vision: true,
        supports_thinking: true,
        use_max_completion_tokens: false,
        api_key_env: "GEMINI_API_KEY",
    },
    // ── Perplexity ───────────────────────────────────────────────────────
    BuiltinModel {
        slug: "sonar-pro",
        provider_kind: ProviderKind::PerplexityApi,
        context_window: 200_000,
        max_output: 8_000,
        supports_tools: false,
        supports_vision: false,
        supports_thinking: false,
        use_max_completion_tokens: false,
        api_key_env: "PERPLEXITY_API_KEY",
    },
    BuiltinModel {
        slug: "sonar",
        provider_kind: ProviderKind::PerplexityApi,
        context_window: 128_000,
        max_output: 8_000,
        supports_tools: false,
        supports_vision: false,
        supports_thinking: false,
        use_max_completion_tokens: false,
        api_key_env: "PERPLEXITY_API_KEY",
    },
];

/// Common aliases mapped to their canonical slug.
pub static ALIASES: &[(&str, &str)] = &[
    // Anthropic short names
    ("opus", "claude-opus-4-6"),
    ("claude-opus", "claude-opus-4-6"),
    ("sonnet", "claude-sonnet-4-6"),
    ("claude-sonnet", "claude-sonnet-4-6"),
    ("haiku", "claude-haiku-4-5"),
    ("claude-haiku", "claude-haiku-4-5"),
    // OpenAI short names
    ("gpt5", "gpt-5.5"),
    ("gpt-5", "gpt-5.5"),
    ("4o", "gpt-4o"),
    ("codex", "codex-mini"),
    // Gemini short names
    ("gemini-pro", "gemini-2.5-pro"),
    ("gemini-flash", "gemini-2.5-flash"),
    ("flash", "gemini-2.5-flash"),
];

/// Look up a built-in model by exact slug or common alias.
///
/// Returns `None` if the slug is not recognized.
#[must_use]
pub fn builtin_model(slug: &str) -> Option<&'static BuiltinModel> {
    // Exact match first.
    if let Some(m) = BUILTIN_MODELS.iter().find(|m| m.slug == slug) {
        return Some(m);
    }
    // Alias resolution.
    let canonical = ALIASES.iter().find(|(alias, _)| *alias == slug)?.1;
    BUILTIN_MODELS.iter().find(|m| m.slug == canonical)
}

// ── Shared model metadata resolver ──────────────────────────────────────────

/// Pricing for a well-known model, in USD per million tokens.
///
/// The rows are in [`BUILTIN_PRICING`], which names the price page behind
/// each rate and the date it was checked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelPricing {
    /// Cost in USD per million input tokens.
    pub input_per_m: f64,
    /// Cost in USD per million output tokens.
    pub output_per_m: f64,
    /// Cost in USD per million cache-read tokens.
    pub cache_read_per_m: f64,
    /// Cost in USD per million cache-write tokens.
    pub cache_write_per_m: f64,
    /// Tokenizer size ratio relative to OpenAI `o200k_base`.
    pub tokenizer_ratio: f64,
}

/// Pricing rows for well-known models, keyed by canonical slug.
///
/// Each provider block names the price page its rates come from and the date
/// they were checked against it (bug-3de629). Rates are the standard tier for
/// prompts under 200K tokens. A cache read is a cached input token; a cache
/// write is billed as input where the provider publishes no write price. Rows
/// no current price page lists keep the rates they had and are named in
/// [`UNVERIFIED_PRICING`].
///
/// Lookup matches a slug exactly or as a snapshot of a key
/// ([`is_snapshot_of`]), as `CostTable::lookup` does, so dated slugs
/// (`claude-sonnet-4-6-20250514`) resolve to their base model's rates.
pub static BUILTIN_PRICING: &[(&str, ModelPricing)] = &[
    // Anthropic: https://platform.claude.com/docs/en/about-claude/pricing,
    // checked 2026-10-01. Cache reads are 0.1x input and 5-minute cache
    // writes 1.25x input.
    (
        "claude-opus-4-6",
        ModelPricing {
            input_per_m: 5.00,
            output_per_m: 25.00,
            cache_read_per_m: 0.50,
            cache_write_per_m: 6.25,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "claude-sonnet-4-6",
        ModelPricing {
            input_per_m: 3.00,
            output_per_m: 15.00,
            cache_read_per_m: 0.30,
            cache_write_per_m: 3.75,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "claude-haiku-4-5",
        ModelPricing {
            input_per_m: 1.00,
            output_per_m: 5.00,
            cache_read_per_m: 0.10,
            cache_write_per_m: 1.25,
            tokenizer_ratio: 1.0,
        },
    ),
    // Z.AI GLM: https://docs.z.ai/guides/overview/pricing, checked
    // 2026-10-01. No cache-write price (cache storage is free for now).
    (
        "glm-5.1",
        ModelPricing {
            input_per_m: 1.40,
            output_per_m: 4.40,
            cache_read_per_m: 0.26,
            cache_write_per_m: 1.40,
            tokenizer_ratio: 1.05,
        },
    ),
    (
        "glm-5",
        ModelPricing {
            input_per_m: 1.00,
            output_per_m: 3.20,
            cache_read_per_m: 0.20,
            cache_write_per_m: 1.00,
            tokenizer_ratio: 1.05,
        },
    ),
    // Moonshot Kimi: unverified. https://platform.kimi.ai/docs/pricing/chat
    // no longer lists kimi-k2.5 (checked 2026-10-01), so these are the rates
    // this table had before that check.
    (
        "kimi-k2.5",
        ModelPricing {
            input_per_m: 0.60,
            output_per_m: 3.00,
            cache_read_per_m: 0.10,
            cache_write_per_m: 0.75,
            tokenizer_ratio: 0.98,
        },
    ),
    // OpenAI: https://developers.openai.com/api/docs/pricing, standard tier,
    // short context, checked 2026-10-01. Only gpt-5.6-sol has a cache-write
    // price.
    (
        "gpt-4o",
        ModelPricing {
            input_per_m: 2.50,
            output_per_m: 10.00,
            cache_read_per_m: 1.25,
            cache_write_per_m: 2.50,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "gpt-4o-mini",
        ModelPricing {
            input_per_m: 0.15,
            output_per_m: 0.60,
            cache_read_per_m: 0.075,
            cache_write_per_m: 0.15,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "o3",
        ModelPricing {
            input_per_m: 2.00,
            output_per_m: 8.00,
            cache_read_per_m: 0.50,
            cache_write_per_m: 2.00,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "o3-mini",
        ModelPricing {
            input_per_m: 1.10,
            output_per_m: 4.40,
            cache_read_per_m: 0.55,
            cache_write_per_m: 1.10,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "o4-mini",
        ModelPricing {
            input_per_m: 1.10,
            output_per_m: 4.40,
            cache_read_per_m: 0.275,
            cache_write_per_m: 1.10,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "gpt-5.2",
        ModelPricing {
            input_per_m: 1.75,
            output_per_m: 14.00,
            cache_read_per_m: 0.175,
            cache_write_per_m: 1.75,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "gpt-5.4",
        ModelPricing {
            input_per_m: 2.50,
            output_per_m: 15.00,
            cache_read_per_m: 0.25,
            cache_write_per_m: 2.50,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "gpt-5.4-mini",
        ModelPricing {
            input_per_m: 0.75,
            output_per_m: 4.50,
            cache_read_per_m: 0.075,
            cache_write_per_m: 0.75,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "gpt-5.5",
        ModelPricing {
            input_per_m: 5.00,
            output_per_m: 30.00,
            cache_read_per_m: 0.50,
            cache_write_per_m: 5.00,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "gpt-5.6-sol",
        ModelPricing {
            input_per_m: 4.00,
            output_per_m: 20.00,
            cache_read_per_m: 0.40,
            cache_write_per_m: 5.00,
            tokenizer_ratio: 1.0,
        },
    ),
    // Codex: unverified. The OpenAI price page lists no codex-mini (checked
    // 2026-10-01), so these are the rates this table had before that check.
    (
        "codex-mini",
        ModelPricing {
            input_per_m: 2.00,
            output_per_m: 8.00,
            cache_read_per_m: 0.50,
            cache_write_per_m: 2.50,
            tokenizer_ratio: 1.0,
        },
    ),
    // Perplexity: https://docs.perplexity.ai/docs/getting-started/pricing,
    // checked 2026-10-02. The Sonar models also bill per request; that fee
    // lives on `ModelProfile::cost_per_request`. None publishes a cache
    // price, so a cache read or write costs the input price. The $0.0625/M
    // cached rate on Perplexity's site belongs to the Agent API's
    // `perplexity/sonar`, another model ($0.25/$2.50) (bug-9d77f1).
    (
        "sonar",
        ModelPricing {
            input_per_m: 1.00,
            output_per_m: 1.00,
            cache_read_per_m: 1.00,
            cache_write_per_m: 1.00,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "sonar-pro",
        ModelPricing {
            input_per_m: 3.00,
            output_per_m: 15.00,
            cache_read_per_m: 3.00,
            cache_write_per_m: 3.00,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "sonar-reasoning-pro",
        ModelPricing {
            input_per_m: 2.00,
            output_per_m: 8.00,
            cache_read_per_m: 2.00,
            cache_write_per_m: 2.00,
            tokenizer_ratio: 1.0,
        },
    ),
    // Sonar Deep Research has no row. Besides $2/M input and $8/M output it
    // bills citation tokens ($2/M), reasoning tokens ($3/M) and search queries
    // ($5 per 1K) (https://docs.perplexity.ai/docs/getting-started/pricing,
    // checked 2026-10-02), which `ModelPricing` cannot express. Its cost is
    // unknown rather than understated (bug-c0602b).
    // Google Gemini: https://ai.google.dev/gemini-api/docs/pricing, paid
    // tier, checked 2026-10-01. A cache read is the context-caching price;
    // cache storage is billed per hour, which a token rate cannot express.
    (
        "gemini-2.5-pro",
        ModelPricing {
            input_per_m: 1.25,
            output_per_m: 10.00,
            cache_read_per_m: 0.125,
            cache_write_per_m: 1.25,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "gemini-2.5-flash",
        ModelPricing {
            input_per_m: 0.30,
            output_per_m: 2.50,
            cache_read_per_m: 0.03,
            cache_write_per_m: 0.30,
            tokenizer_ratio: 1.0,
        },
    ),
    (
        "gemini-2.5-flash-lite",
        ModelPricing {
            input_per_m: 0.10,
            output_per_m: 0.40,
            cache_read_per_m: 0.01,
            cache_write_per_m: 0.10,
            tokenizer_ratio: 1.0,
        },
    ),
];

/// [`BUILTIN_PRICING`] rows that no current price page confirms (checked
/// 2026-10-01). They keep the rates the table had before that check rather
/// than guessed ones.
pub const UNVERIFIED_PRICING: &[&str] = &["kimi-k2.5", "codex-mini"];

/// A cache read's price as a multiple of the input price, for a model that
/// names no cache-read price of its own: Anthropic's rate, which gpt-5.x and
/// Gemini 2.5 share. Every cost path uses it (bug-0c0747).
pub const DEFAULT_CACHE_READ_MULTIPLIER: f64 = 0.1;

/// A cache write's price as a multiple of the input price, for a model that
/// names no cache-write price of its own: Anthropic's 5-minute write.
pub const DEFAULT_CACHE_WRITE_MULTIPLIER: f64 = 1.25;

/// Anthropic's price for a cache write with a 1-hour TTL, as a multiple of
/// the input price (<https://docs.claude.com/en/docs/build-with-claude/prompt-caching>).
/// A Claude Code session in print mode writes its prompt cache with that TTL
/// (bug-acfced).
pub const ONE_HOUR_CACHE_WRITE_MULTIPLIER: f64 = 2.0;

/// Price of one Perplexity Search API request (`POST /search`), which runs
/// no model and reports no usage: a flat $5 per 1,000 requests, the rate
/// `roko_agent::perplexity::search` documents. Not yet checked against
/// <https://docs.perplexity.ai/getting-started/pricing>.
pub const PERPLEXITY_SEARCH_REQUEST_USD: f64 = 0.005;

/// Whether roko has a rate for `model_slug`, as a run prices its calls
/// (backlog 2114): the price `snapshot`'s row, the `profile`'s per-million
/// prices, or the model's built-in pricing ([`builtin_pricing`]). A rate of 0
/// is free, and still a rate (backlog 2109). A budget cap can count only the
/// calls of a model that has one (gap-8548e3).
#[must_use]
pub fn model_has_price(
    snapshot: Option<&crate::pricing_snapshot::PriceSnapshot>,
    profile: Option<&crate::config::provider::ModelProfile>,
    model_slug: &str,
) -> bool {
    snapshot.is_some_and(|snapshot| snapshot.row(model_slug).is_some())
        || profile.is_some_and(|profile| {
            profile.cost_input_per_m.is_some() || profile.cost_output_per_m.is_some()
        })
        || builtin_pricing(model_slug).is_some()
}

/// Which rates price a model's calls (backlog 2114), as
/// [`effective_rates`] picks them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateSource {
    /// The model's row in the dated price snapshot.
    Snapshot,
    /// The model's `[models.*]` per-million prices.
    Profile,
    /// roko's built-in pricing ([`builtin_pricing`]).
    Builtin,
}

impl RateSource {
    /// The source's word: `snapshot`, `profile` or `builtin`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::Profile => "profile",
            Self::Builtin => "builtin",
        }
    }
}

/// A model's rates as a run prices its calls, in USD per 1M tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EffectiveRates {
    /// Uncached input.
    pub input_per_m: f64,
    /// Output.
    pub output_per_m: f64,
    /// Input read from the prompt cache: [`DEFAULT_CACHE_READ_MULTIPLIER`]
    /// times the input rate when the rates name none, as dispatch charges it
    /// (bug-1c0a66).
    pub cache_read_per_m: f64,
    /// Input written to the prompt cache, at the 5-minute TTL dispatch prices
    /// every cache write at: [`DEFAULT_CACHE_WRITE_MULTIPLIER`] times the
    /// input rate when a profile names none (bug-eb55eb).
    pub cache_write_per_m: f64,
    /// Input written to the prompt cache with a 1-hour TTL, which Claude
    /// Code's print mode writes, when the rates name one: a price snapshot's
    /// row does, a profile and the built-in table do not.
    pub cache_write_1h_per_m: Option<f64>,
    /// Where the rates come from.
    pub source: RateSource,
}

/// The rates a run prices `model_slug`'s calls at, in the order dispatch
/// tries them (backlog 2114): the price `snapshot`'s row, else the
/// `profile`'s input and output prices, with its cache-read price (the
/// caller applies its provider's, `ModelProfile::with_provider_cache_rate`),
/// else the model's built-in pricing. A profile that charges nothing gives
/// way to the built-in pricing, as a call it prices at $0 does in dispatch;
/// a model with none is free (backlog 2109, bug-1c0a66). `None` when none
/// prices it.
#[must_use]
pub fn effective_rates(
    snapshot: Option<&crate::pricing_snapshot::PriceSnapshot>,
    profile: Option<&crate::config::provider::ModelProfile>,
    model_slug: &str,
) -> Option<EffectiveRates> {
    if let Some(row) = snapshot.and_then(|snapshot| snapshot.row(model_slug)) {
        return Some(EffectiveRates {
            input_per_m: row.input,
            output_per_m: row.output,
            cache_read_per_m: row.cache_read,
            cache_write_per_m: row.cache_write_5m,
            cache_write_1h_per_m: Some(row.cache_write_1h),
            source: RateSource::Snapshot,
        });
    }
    let builtin = builtin_pricing(model_slug).map(|pricing| EffectiveRates {
        input_per_m: pricing.input_per_m,
        output_per_m: pricing.output_per_m,
        cache_read_per_m: pricing.cache_read_per_m,
        cache_write_per_m: pricing.cache_write_per_m,
        cache_write_1h_per_m: None,
        source: RateSource::Builtin,
    });
    if let Some(profile) = profile
        && let (Some(input_per_m), Some(output_per_m)) =
            (profile.cost_input_per_m, profile.cost_output_per_m)
    {
        let cache_read_per_m = profile
            .cost_cache_read_per_m
            .unwrap_or(input_per_m * DEFAULT_CACHE_READ_MULTIPLIER);
        let cache_write_per_m = profile
            .cost_cache_write_per_m
            .unwrap_or(input_per_m * DEFAULT_CACHE_WRITE_MULTIPLIER);
        let prices = [
            input_per_m,
            output_per_m,
            cache_read_per_m,
            cache_write_per_m,
        ];
        if prices.iter().any(|price| *price > 0.0) || builtin.is_none() {
            return Some(EffectiveRates {
                input_per_m,
                output_per_m,
                cache_read_per_m,
                cache_write_per_m,
                cache_write_1h_per_m: None,
                source: RateSource::Profile,
            });
        }
    }
    builtin
}

/// Look up pricing for a model slug.
///
/// Tries an exact match first, then a table key the slug is a snapshot of
/// ([`is_snapshot_of`]; the longest such key wins). Matching is
/// case-insensitive. Returns `None` for unknown slugs.
#[must_use]
pub fn builtin_pricing(slug: &str) -> Option<ModelPricing> {
    let lower = slug.to_ascii_lowercase();
    if let Some((_, pricing)) = BUILTIN_PRICING.iter().find(|(key, _)| *key == lower) {
        return Some(*pricing);
    }
    BUILTIN_PRICING
        .iter()
        .filter(|(key, _)| is_snapshot_of(&lower, key))
        .max_by_key(|(key, _)| key.len())
        .map(|(_, pricing)| *pricing)
}

/// Whether `slug` names the model `key` names: `key` itself, or `key` with a
/// snapshot suffix, a date or zero-padded version (`-20250514`,
/// `-2024-08-06`, `-001`), `-latest` or `-preview`. Any other suffix names
/// another model (`o3-mini`, `gemini-2.5-flash-lite`, `sonar-reasoning-pro`,
/// `glm-5.2`), which is not priced at `key`'s rates (bug-1f81ab).
#[must_use]
pub fn is_snapshot_of(slug: &str, key: &str) -> bool {
    let Some(suffix) = slug.strip_prefix(key) else {
        return false;
    };
    if suffix.is_empty() {
        return true;
    }
    let Some(suffix) = suffix.strip_prefix(['-', '.']) else {
        return false;
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let mut parts = suffix.split(['-', '.']);
    let snapshot = parts.next().is_some_and(|first| {
        matches!(first, "latest" | "preview") || (first.len() >= 3 && digits(first))
    });
    snapshot && parts.all(digits)
}

/// Log, once per slug, that `model_slug` has no price, so its usage is
/// recorded with an unknown cost rather than priced at another model's
/// rates (gap-ad0d39). Every cost table logs through it, so a model is
/// reported once.
pub fn warn_unpriced_model(model_slug: &str) {
    static WARNED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let first = WARNED
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .insert(model_slug.to_string());
    if first {
        tracing::warn!(
            model = model_slug,
            "no price for this model: its usage is recorded with an unknown cost; set \
             cost_input_per_m and cost_output_per_m on its [models.*] entry"
        );
    }
}

/// The cheapest built-in model of `kind` by input price: the model a probe
/// that only needs the provider to answer, such as a credit check, requests.
/// `None` when no priced built-in model has that kind.
#[must_use]
pub fn cheapest_builtin_model(kind: ProviderKind) -> Option<&'static BuiltinModel> {
    BUILTIN_MODELS
        .iter()
        .filter(|model| model.provider_kind == kind)
        .filter_map(|model| Some((model, builtin_pricing(model.slug)?.input_per_m)))
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(model, _)| model)
}

/// Resolved metadata for a model slug: the single source of truth shared by
/// the TUI and the learning layer for family / tier / context / pricing.
///
/// Built by [`model_meta`]. Fields that cannot be resolved (unknown slugs)
/// are `None` except `family` and `tier`, which fall back to heuristics
/// (`"unknown"` / [`ModelTier::Standard`]).
#[derive(Debug, Clone, PartialEq)]
pub struct ModelMeta {
    /// Coarse family: `"claude"`, `"gpt"`, `"codex"`, `"glm"`, `"kimi"`,
    /// `"gemini"`, `"sonar"`, `"deepseek"`, or `"unknown"`.
    pub family: &'static str,
    /// Capability tier for routing/display (Fast/Standard/Premium).
    pub tier: ModelTier,
    /// Context window in tokens, when the slug is in [`BUILTIN_MODELS`].
    pub context_window: Option<u64>,
    /// Maximum output tokens, when the slug is in [`BUILTIN_MODELS`].
    pub max_output: Option<u64>,
    /// Pricing from [`BUILTIN_PRICING`] (exact or snapshot match).
    pub pricing: Option<ModelPricing>,
    /// Canonical registry slug when resolved via [`BUILTIN_MODELS`] or
    /// [`ALIASES`]; `None` for unregistered slugs.
    pub canonical_slug: Option<&'static str>,
}

/// Classify a (lowercased) slug into a coarse model family.
fn family_for_slug(slug: &str) -> &'static str {
    if slug.starts_with("claude")
        || slug.contains("haiku")
        || slug.contains("sonnet")
        || slug.contains("opus")
    {
        "claude"
    } else if slug.contains("codex") {
        "codex"
    } else if slug.starts_with("gpt")
        || slug.starts_with("o1")
        || slug.starts_with("o3")
        || slug.starts_with("o4")
    {
        "gpt"
    } else if slug.contains("glm") {
        "glm"
    } else if slug.starts_with("kimi") {
        "kimi"
    } else if slug.contains("gemini") {
        "gemini"
    } else if slug.starts_with("sonar") {
        "sonar"
    } else if slug.starts_with("deepseek") {
        "deepseek"
    } else {
        "unknown"
    }
}

/// Classify a (lowercased) slug into a capability tier.
///
/// Fast: haiku / mini / nano / flash-lite class. Premium: opus, `-pro`
/// variants, o1/o3 reasoning, and gpt-5 mainline. Everything else Standard.
fn tier_for_slug(slug: &str) -> ModelTier {
    if slug.contains("haiku")
        || slug.contains("mini")
        || slug.contains("nano")
        || slug.contains("flash-lite")
    {
        ModelTier::Fast
    } else if slug.contains("opus")
        || slug.contains("-pro")
        || slug.starts_with("o1")
        || slug.starts_with("o3")
        || slug.starts_with("gpt-5")
        || slug.starts_with("gpt5")
    {
        ModelTier::Premium
    } else {
        ModelTier::Standard
    }
}

/// Resolve family, tier, context window, and pricing for any model slug.
///
/// Resolution order: registry exact/alias ([`builtin_model`]) supplies the
/// canonical slug and context sizes; [`builtin_pricing`] supplies pricing
/// (exact then snapshot match, so dated variants resolve), retried against
/// the canonical slug when the input was an alias; family and tier come from
/// substring heuristics that also cover unregistered slugs. Matching is
/// case-insensitive.
#[must_use]
pub fn model_meta(slug: &str) -> ModelMeta {
    let lower = slug.to_ascii_lowercase();
    let registered = builtin_model(&lower);
    let pricing =
        builtin_pricing(&lower).or_else(|| registered.and_then(|m| builtin_pricing(m.slug)));
    ModelMeta {
        family: family_for_slug(&lower),
        tier: tier_for_slug(&lower),
        context_window: registered.map(|m| m.context_window),
        max_output: registered.map(|m| m.max_output),
        pricing,
        canonical_slug: registered.map(|m| m.slug),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cheapest_builtin_anthropic_model_is_haiku() {
        let model = cheapest_builtin_model(ProviderKind::AnthropicApi).expect("anthropic");
        assert_eq!(model.slug, "claude-haiku-4-5");
        // No built-in model is served by a CLI provider.
        assert!(cheapest_builtin_model(ProviderKind::ClaudeCli).is_none());
    }

    #[test]
    fn exact_slug_lookup() {
        let m = builtin_model("claude-opus-4-6").expect("opus by slug");
        assert_eq!(m.slug, "claude-opus-4-6");
        assert_eq!(m.provider_kind, ProviderKind::AnthropicApi);
        assert!(m.supports_thinking);
    }

    #[test]
    fn alias_lookup() {
        let m = builtin_model("opus").expect("opus alias");
        assert_eq!(m.slug, "claude-opus-4-6");

        let m = builtin_model("sonnet").expect("sonnet alias");
        assert_eq!(m.slug, "claude-sonnet-4-6");

        let m = builtin_model("haiku").expect("haiku alias");
        assert_eq!(m.slug, "claude-haiku-4-5");

        let m = builtin_model("flash").expect("flash alias");
        assert_eq!(m.slug, "gemini-2.5-flash");
    }

    #[test]
    fn unknown_returns_none() {
        assert!(builtin_model("nonexistent-model").is_none());
    }

    #[test]
    fn all_models_present() {
        assert_eq!(BUILTIN_MODELS.len(), 13);
    }

    #[test]
    fn openai_models_use_max_completion_tokens() {
        for m in BUILTIN_MODELS {
            if m.provider_kind == ProviderKind::OpenAiCompat {
                assert!(
                    m.use_max_completion_tokens,
                    "{} should use max_completion_tokens",
                    m.slug
                );
            }
        }
    }

    #[test]
    fn vision_capable_models_have_supports_vision() {
        let expected = [
            "claude-opus-4-6",
            "claude-sonnet-4-6",
            "claude-haiku-4-5",
            "gpt-5.5",
            "gpt-5.4-mini",
            "o3",
            "o4-mini",
            "gpt-4o",
            "gemini-2.5-pro",
            "gemini-2.5-flash",
        ];
        for m in BUILTIN_MODELS {
            assert_eq!(
                m.supports_vision,
                expected.contains(&m.slug),
                "unexpected vision capability for {}",
                m.slug
            );
            if m.supports_vision {
                assert!(
                    m.provider_kind.supports_inline_images(),
                    "{} advertises vision but provider {} lacks an inline-image wire path",
                    m.slug,
                    m.provider_kind
                );
            }
        }
    }

    #[test]
    fn builtin_pricing_exact_and_longest_prefix() {
        let sonnet = builtin_pricing("claude-sonnet-4-6").expect("sonnet pricing");
        assert!((sonnet.input_per_m - 3.00).abs() < 1e-12);
        assert!((sonnet.output_per_m - 15.00).abs() < 1e-12);

        // Date-suffixed variants resolve to the base model's rates.
        let dated = builtin_pricing("claude-sonnet-4-6-20250514").expect("dated variant");
        assert_eq!(dated, sonnet);

        // Longest prefix wins: gpt-5.4-mini must not resolve to gpt-5.4 rates.
        let mini = builtin_pricing("gpt-5.4-mini").expect("mini pricing");
        assert!((mini.input_per_m - 0.75).abs() < 1e-12);
        let base = builtin_pricing("gpt-5.4").expect("base pricing");
        assert!((base.input_per_m - 2.50).abs() < 1e-12);

        // sonar is a prefix of sonar-pro; each keeps its own rates.
        let sonar = builtin_pricing("sonar").expect("sonar pricing");
        assert!((sonar.input_per_m - 1.00).abs() < 1e-12);
        let sonar_pro = builtin_pricing("sonar-pro").expect("sonar-pro pricing");
        assert!((sonar_pro.input_per_m - 3.00).abs() < 1e-12);

        // No partial-word matches; unknown slugs yield None.
        assert!(builtin_pricing("glmx").is_none());
        assert!(builtin_pricing("my-fine-tuned-model").is_none());
    }

    /// bug-1f81ab: a dated, versioned, `-latest` or `-preview` snapshot of a
    /// model takes its rates.
    #[test]
    fn builtin_pricing_prefix_takes_a_snapshot_suffix() {
        for (snapshot, model) in [
            ("claude-sonnet-4-6-20250514", "claude-sonnet-4-6"),
            ("gpt-4o-2024-08-06", "gpt-4o"),
            ("gemini-2.5-flash-001", "gemini-2.5-flash"),
            ("gemini-2.5-pro-preview-06-05", "gemini-2.5-pro"),
            ("codex-mini-latest", "codex-mini"),
            ("gpt-5.6-sol-2026", "gpt-5.6-sol"),
        ] {
            assert!(builtin_pricing(snapshot).is_some(), "{snapshot}");
            assert_eq!(
                builtin_pricing(snapshot),
                builtin_pricing(model),
                "{snapshot}"
            );
        }
    }

    /// bug-1f81ab: a suffix that names another model does not take the
    /// shorter slug's rates. A sibling with its own row gets that row, and
    /// one without stays unpriced.
    #[test]
    fn builtin_pricing_prefix_refuses_another_models_suffix() {
        let input = |slug: &str| builtin_pricing(slug).map(|pricing| pricing.input_per_m);
        assert_eq!(input("o3-mini"), Some(1.10));
        assert_eq!(input("gpt-4o-mini"), Some(0.15));
        assert_eq!(input("gemini-2.5-flash-lite"), Some(0.10));
        assert_eq!(input("sonar-reasoning-pro"), Some(2.00));
        for other in [
            "o3-pro",
            "gpt-5.4-nano",
            "gemini-2.5-flash-image",
            "sonar-reasoning",
            "sonar-deep-research",
            "glm-5.2",
        ] {
            assert_eq!(builtin_pricing(other), None, "{other}");
        }
    }

    /// bug-c0602b: Sonar Deep Research bills charges a price row cannot
    /// express, so it stays unpriced: its cost is unknown, not Sonar's $1/$1.
    #[test]
    fn sonar_deep_research_price() {
        assert_eq!(builtin_pricing("sonar-deep-research"), None);
        assert_eq!(model_meta("sonar-deep-research").pricing, None);
        assert!(builtin_pricing("sonar").is_some());
    }

    /// bug-9d77f1: Perplexity publishes no cache price for the Sonar API
    /// models, so a cached token costs the input price. ($0.0625/M belongs to
    /// the Agent API's `perplexity/sonar`, another model.)
    #[test]
    fn sonar_has_no_cache_price() {
        for slug in ["sonar", "sonar-pro", "sonar-reasoning-pro"] {
            let pricing = builtin_pricing(slug).expect("a Sonar row");
            assert_eq!(pricing.cache_read_per_m, pricing.input_per_m, "{slug}");
            assert_eq!(pricing.cache_write_per_m, pricing.input_per_m, "{slug}");
        }
    }

    #[test]
    fn builtin_pricing_case_insensitive() {
        let pricing = builtin_pricing("CLAUDE-HAIKU-4-5").expect("uppercase slug");
        assert!((pricing.input_per_m - 1.00).abs() < 1e-12);
    }

    #[test]
    fn model_meta_registered_slug() {
        let meta = model_meta("claude-opus-4-6");
        assert_eq!(meta.family, "claude");
        assert_eq!(meta.tier, ModelTier::Premium);
        assert_eq!(meta.context_window, Some(200_000));
        assert_eq!(meta.canonical_slug, Some("claude-opus-4-6"));
        let pricing = meta.pricing.expect("opus pricing");
        assert!((pricing.input_per_m - 5.00).abs() < 1e-12);
        assert!((pricing.output_per_m - 25.00).abs() < 1e-12);
    }

    #[test]
    fn model_meta_alias_resolves_canonical() {
        let meta = model_meta("sonnet");
        assert_eq!(meta.canonical_slug, Some("claude-sonnet-4-6"));
        assert_eq!(meta.family, "claude");
        assert_eq!(meta.tier, ModelTier::Standard);
        // Aliases resolve pricing through their canonical slug.
        let pricing = meta.pricing.expect("alias pricing");
        assert!((pricing.input_per_m - 3.00).abs() < 1e-12);
        assert!((pricing.output_per_m - 15.00).abs() < 1e-12);
    }

    #[test]
    fn model_meta_codex_family() {
        let meta = model_meta("codex-mini");
        assert_eq!(meta.family, "codex");
        assert_eq!(meta.tier, ModelTier::Fast);
        assert_eq!(meta.canonical_slug, Some("codex-mini"));
        let pricing = meta.pricing.expect("codex-mini pricing");
        assert!((pricing.input_per_m - 2.00).abs() < 1e-12);
        assert!((pricing.output_per_m - 8.00).abs() < 1e-12);

        // Codex CLI default slug: gpt family, gpt-5-class tier, priced.
        let meta = model_meta("gpt-5.6-sol");
        assert_eq!(meta.family, "gpt");
        assert_eq!(meta.tier, ModelTier::Premium);
        assert_eq!(meta.canonical_slug, None);
        let pricing = meta.pricing.expect("gpt-5.6-sol pricing");
        assert!((pricing.input_per_m - 4.00).abs() < 1e-12);

        // gpt-*-codex slugs classify as codex family.
        assert_eq!(model_meta("gpt-5-codex").family, "codex");

        // The "codex" alias resolves to codex-mini and its pricing.
        let meta = model_meta("codex");
        assert_eq!(meta.canonical_slug, Some("codex-mini"));
        assert_eq!(meta.family, "codex");
        assert!(meta.pricing.is_some());
    }

    #[test]
    fn model_meta_glm_kimi_sonar() {
        let glm = model_meta("glm-5.1");
        assert_eq!(glm.family, "glm");
        assert_eq!(glm.tier, ModelTier::Standard);
        let pricing = glm.pricing.expect("glm pricing");
        assert!((pricing.input_per_m - 1.40).abs() < 1e-12);
        assert!((pricing.output_per_m - 4.40).abs() < 1e-12);

        let kimi = model_meta("kimi-k2.5");
        assert_eq!(kimi.family, "kimi");
        let pricing = kimi.pricing.expect("kimi pricing");
        assert!((pricing.input_per_m - 0.60).abs() < 1e-12);
        assert!((pricing.cache_read_per_m - 0.10).abs() < 1e-12);

        let sonar = model_meta("sonar");
        assert_eq!(sonar.family, "sonar");
        assert_eq!(sonar.context_window, Some(128_000));
        assert!(sonar.pricing.is_some());
    }

    #[test]
    fn model_meta_unknown_slug() {
        let meta = model_meta("some-mystery-model-v3");
        assert_eq!(meta.family, "unknown");
        assert_eq!(meta.tier, ModelTier::Standard);
        assert_eq!(meta.context_window, None);
        assert_eq!(meta.max_output, None);
        assert_eq!(meta.pricing, None);
        assert_eq!(meta.canonical_slug, None);
    }

    #[test]
    fn model_meta_case_insensitive() {
        let meta = model_meta("Claude-Haiku-4-5");
        assert_eq!(meta.family, "claude");
        assert_eq!(meta.tier, ModelTier::Fast);
        assert_eq!(meta.canonical_slug, Some("claude-haiku-4-5"));
    }

    #[test]
    fn pricing_rows_cover_learning_cost_table_models() {
        // Rows the learning-layer cost tables already knew about, plus the
        // codex / sonar rows added for the efficiency pipeline, plus the
        // Anthropic / Gemini / GPT-4o rows added by P2-MCP-1.
        for slug in [
            // Anthropic
            "claude-opus-4-6",
            "claude-sonnet-4-6",
            "claude-haiku-4-5",
            // Z.AI GLM
            "glm-5.1",
            "glm-5",
            // Moonshot Kimi
            "kimi-k2.5",
            // OpenAI
            "gpt-4o",
            "o3",
            "o4-mini",
            "gpt-5.2",
            "gpt-5.4",
            "gpt-5.4-mini",
            "gpt-5.5",
            "gpt-5.6-sol",
            "codex-mini",
            // Perplexity
            "sonar",
            "sonar-pro",
            // Google Gemini
            "gemini-2.5-pro",
            "gemini-2.5-flash",
        ] {
            assert!(
                builtin_pricing(slug).is_some(),
                "{slug} missing from BUILTIN_PRICING"
            );
        }
    }

    #[test]
    fn all_builtin_models_have_pricing() {
        // Every model in BUILTIN_MODELS must have a pricing entry.
        for model in BUILTIN_MODELS {
            assert!(
                builtin_pricing(model.slug).is_some(),
                "{} in BUILTIN_MODELS but missing from BUILTIN_PRICING",
                model.slug
            );
        }
    }
}
