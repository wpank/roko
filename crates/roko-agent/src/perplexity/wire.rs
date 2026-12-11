//! What Perplexity's chat completions add to the OpenAI wire: search options
//! in the request body and search metadata in the answer. The request itself
//! goes through roko's OpenAI-compatible client
//! ([`crate::OpenAiCompatLlmBackend`]), like every OpenAI-compatible call.

use crate::perplexity::types::{Annotation, PerplexityMetadata, SearchOptions, SearchResult};
use serde_json::{Map, Value, json};

/// `opts` as the chat-completions body parameters Perplexity reads them from.
pub(crate) fn search_body(opts: &SearchOptions) -> Map<String, Value> {
    let mut body = Map::new();
    if let Some(ref filter) = opts.search_domain_filter {
        body.insert("search_domain_filter".to_string(), json!(filter));
    }
    if let Some(ref recency) = opts.search_recency_filter {
        body.insert("search_recency_filter".to_string(), json!(recency));
    }
    if let Some(ref mode) = opts.search_mode {
        body.insert("search_mode".to_string(), json!(mode));
    }
    if let Some(images) = opts.return_images {
        body.insert("return_images".to_string(), json!(images));
    }
    if let Some(related) = opts.return_related_questions {
        body.insert("return_related_questions".to_string(), json!(related));
    }
    if let Some(ref size) = opts.search_context_size {
        body.insert(
            "web_search_options".to_string(),
            json!({ "search_context_size": size }),
        );
    }
    if let Some(ref after) = opts.search_after_date_filter {
        body.insert("search_after_date_filter".to_string(), json!(after));
    }
    if let Some(ref before) = opts.search_before_date_filter {
        body.insert("search_before_date_filter".to_string(), json!(before));
    }
    if let Some(ref after) = opts.last_updated_after_filter {
        body.insert("last_updated_after_filter".to_string(), json!(after));
    }
    if let Some(ref before) = opts.last_updated_before_filter {
        body.insert("last_updated_before_filter".to_string(), json!(before));
    }
    if let Some(ref location) = opts.user_location {
        body.insert("user_location".to_string(), json!(location));
    }
    body
}

/// The error an answer with an `error` object reports, in its own words:
/// Perplexity can answer a refused request with HTTP 200 and such a body.
pub(crate) fn answer_error(raw: &Value) -> Option<String> {
    let error = raw.get("error")?;
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("unknown api error");
    Some(format!("api error: {message}"))
}

pub(crate) fn parse_pplx_meta(raw: &Value) -> PerplexityMetadata {
    let citations: Vec<String> = raw
        .get("citations")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    let search_results: Vec<SearchResult> = raw
        .get("search_results")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    let annotations: Vec<Annotation> = raw
        .pointer("/choices/0/message/annotations")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    let related_questions: Vec<String> = raw
        .get("related_questions")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    PerplexityMetadata {
        citations,
        search_results,
        annotations,
        related_questions,
    }
}

pub(crate) fn metadata_is_empty(meta: &PerplexityMetadata) -> bool {
    meta.citations.is_empty()
        && meta.search_results.is_empty()
        && meta.annotations.is_empty()
        && meta.related_questions.is_empty()
}
