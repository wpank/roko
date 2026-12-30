//! Shareable run transcripts: the share token, the record under `.roko/shared/`, and the routes.
//!
//! `POST /api/runs/{id}/share` (admin scope) stores a scrubbed transcript and returns a token;
//! `GET /api/shared/{token}` (JSON) and `GET /runs/{token}` (a self-contained HTML page) serve it
//! to anyone who holds the token, with no auth. The token is therefore a capability: whoever can
//! guess one reads that transcript.
//!
//! A token is `<selector>-<verifier>`, 64 and 128 bits from the OS CSPRNG in lowercase hex
//! ([`ShareToken`]). The selector names the record, `.roko/shared/<selector>.json`, and is not
//! the secret: the record keeps only the verifier's SHA-256, and a read compares the presented
//! verifier's hash with it in constant time. So the file lookup never sees the secret part, the
//! comparison is no timing oracle, and a listing of the directory holds no working link. A record
//! with a verifier hash opens only with the whole token, never by its selector alone.
//!
//! Records an older binary wrote (named by tokens like `<run id>-<pid>` or `<millis>-<bits>`)
//! carry no verifier hash and open by their file name, as they always did; a token in the current
//! format never opens one. `roko run --share` writes through [`write_share`] as well, so this
//! module is the one owner of the token format and the record layout.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{Html, IntoResponse, Json, Response},
};
use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use rand::rngs::OsRng;
use roko_core::obs::LogScrubber;
use roko_core::runtime_event::{RuntimeEvent, RuntimeEventEnvelope, WorkflowOutcome};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::middleware::{constant_time_eq, hash_api_key};
use crate::openapi::ApiErrorResponse;
use crate::state::AppState;

/// Random bytes in a token's selector: unique names for the records, not secret.
const SELECTOR_BYTES: usize = 8;
/// Random bytes in a token's verifier: the secret a reader must present.
const VERIFIER_BYTES: usize = 16;

/// A share's capability token, `<selector>-<verifier>` in lowercase hex (see the module doc).
///
/// `Debug` shows the selector only, so a token in a log line does not open the share.
#[derive(Clone, PartialEq, Eq)]
pub struct ShareToken {
    selector: String,
    verifier: String,
}

impl ShareToken {
    /// A fresh token from the OS CSPRNG.
    #[must_use]
    pub fn generate() -> Self {
        Self {
            selector: random_hex(SELECTOR_BYTES),
            verifier: random_hex(VERIFIER_BYTES),
        }
    }

    /// The token in this format, or `None` for anything else (an older token, a typo).
    fn parse(token: &str) -> Option<Self> {
        let (selector, verifier) = token.split_once('-')?;
        let is_hex = |part: &str, bytes: usize| {
            part.len() == bytes * 2 && part.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        (is_hex(selector, SELECTOR_BYTES) && is_hex(verifier, VERIFIER_BYTES)).then(|| Self {
            selector: selector.to_string(),
            verifier: verifier.to_string(),
        })
    }

    /// The record's name under `.roko/shared/`, also the shared transcript's `id`. Not secret.
    #[must_use]
    pub fn selector(&self) -> &str {
        &self.selector
    }

    fn verifier_sha256(&self) -> String {
        hash_api_key(&self.verifier)
    }
}

impl std::fmt::Display for ShareToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}-{}", self.selector, self.verifier)
    }
}

impl std::fmt::Debug for ShareToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShareToken")
            .field("selector", &self.selector)
            .finish_non_exhaustive()
    }
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0_u8; bytes];
    OsRng.fill_bytes(&mut buf);
    buf.iter()
        .fold(String::with_capacity(bytes * 2), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

fn shared_dir(workdir: &FsPath) -> PathBuf {
    roko_fs::RokoLayout::for_project(workdir).shared_runs_dir()
}

/// Store `transcript` as the share `token` opens, at `.roko/shared/<selector>.json`, and return
/// the record's path. The caller has scrubbed the transcript. An existing record is never
/// overwritten.
///
/// # Errors
///
/// When the directory or the record cannot be written, or a record with that name exists.
pub fn write_share(
    workdir: &FsPath,
    token: &ShareToken,
    metadata: ShareMetadata,
    transcript: &RunTranscript,
) -> std::io::Result<PathBuf> {
    let dir = shared_dir(workdir);
    std::fs::create_dir_all(&dir)?;
    let record = SharedTranscriptRecord {
        metadata,
        verifier_sha256: Some(token.verifier_sha256()),
        transcript: transcript.clone(),
    };
    let json = serde_json::to_string_pretty(&record).map_err(std::io::Error::other)?;
    let path = dir.join(format!("{}.json", token.selector()));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?
        .write_all(json.as_bytes())?;
    Ok(path)
}

/// A persisted run transcript for sharing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunTranscript {
    /// Unique run ID.
    pub id: String,
    /// Agent name.
    pub agent: String,
    /// Agent role.
    pub role: String,
    /// The original prompt.
    pub prompt: String,
    /// Whether the run succeeded.
    pub success: bool,
    /// Gate verdicts: (name, passed).
    pub gates: Vec<(String, bool)>,
    /// Agent output text.
    pub output: Option<String>,
    /// Cost in USD.
    pub cost_usd: Option<f64>,
    /// Input tokens.
    pub input_tokens: Option<u64>,
    /// Output tokens.
    pub output_tokens: Option<u64>,
    /// Model used.
    pub model: Option<String>,
    /// Duration in seconds.
    pub duration_s: Option<f64>,
    /// Episode ID.
    pub episode_id: Option<String>,
    /// Durable runtime event transcript.
    #[serde(default)]
    pub transcript: Vec<RuntimeEventEnvelope>,
    /// Timestamp (ISO 8601).
    pub timestamp: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct CreateShareRequest {
    /// Prompt to run when no run `{id}` exists yet. It runs once through the
    /// runtime; a `workflow` or `enabled_gates` key is ignored (gap-38a529).
    #[serde(default)]
    prompt: Option<String>,
    /// Request a public base URL instead of the default local-only path.
    #[serde(default)]
    public: bool,
    /// Create a permanent share that never expires.
    #[serde(default, alias = "no-expire")]
    no_expire: bool,
}

/// Metadata stored alongside a shared transcript.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShareMetadata {
    /// Whether the transcript was scrubbed before persistence.
    pub scrubbed: bool,
    /// Whether the share should resolve through the configured public URL.
    pub public: bool,
    /// Expiration timestamp; `None` means the share is permanent.
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
}

/// A share's record on disk, `.roko/shared/<name>.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SharedTranscriptRecord {
    #[serde(default)]
    metadata: ShareMetadata,
    /// SHA-256 (hex) of the token's verifier; absent in records an older binary wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verifier_sha256: Option<String>,
    transcript: RunTranscript,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum StoredTranscript {
    Wrapped(SharedTranscriptRecord),
    Bare(RunTranscript),
}

#[derive(Debug, Clone)]
struct LoadedTranscript {
    metadata: ShareMetadata,
    transcript: RunTranscript,
}

#[derive(Debug, Clone)]
enum TranscriptLookup {
    Missing,
    Expired { expires_at: DateTime<Utc> },
    Found(LoadedTranscript),
}

/// `GET /api/shared/{token}` — JSON transcript for a shared token.
pub async fn get_shared_run(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
) -> Response {
    match load_transcript_off_worker(&state, token).await {
        TranscriptLookup::Found(loaded) => Json(json!(loaded.transcript)).into_response(),
        TranscriptLookup::Expired { expires_at } => expired_share_response(expires_at),
        TranscriptLookup::Missing => StatusCode::NOT_FOUND.into_response(),
    }
}

/// `POST /api/runs/{id}/share` — create a shared run token.
///
/// Anyone holding the link can read the share, so minting one needs the `admin` scope (9328): a
/// `write` key gets 403. A share expires after `serve.share_ttl_days` unless the body asks for
/// `no_expire`, which only a server bound to loopback grants; elsewhere that is a 400.
#[utoipa::path(post, path = "/runs/{id}/share", tag = "shared_runs", request_body = Value,
    params(("id" = String, Path, description = "The run to share")), responses(
        (status = 200, description = "The token, url, metadata and transcript", body = Value),
        (status = 400, description = "A bad id, or no_expire off a loopback bind", body = Value),
        (status = 403, description = "The key lacks the admin scope", body = ApiErrorResponse),
        (status = 404, description = "No run with that id, and no prompt to run")))]
pub async fn create_share(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    payload: Option<Json<CreateShareRequest>>,
) -> Response {
    if let Err(err) = crate::error::validate_path_segment(&id, "run id") {
        return err.into_response();
    }
    let token = ShareToken::generate();
    let requested_public = payload
        .as_ref()
        .map(|Json(request)| request.public)
        .unwrap_or(false);
    let no_expire = payload
        .as_ref()
        .map(|Json(request)| request.no_expire)
        .unwrap_or(false);
    // A share that never expires stays readable by anyone with the link, so
    // only a server bound to loopback may mint one (9328).
    if no_expire && !state.listener_is_loopback() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "a share that never expires needs a loopback bind"})),
        )
            .into_response();
    }
    let workspace_config = state.load_roko_config();
    let index_state = Arc::clone(&state);
    let index_run_id = id.clone();
    let share_id = token.selector().to_string();
    let indexed = tokio::task::spawn_blocking(move || {
        transcript_from_runtime_events(&index_state, &index_run_id, &share_id)
    })
    .await
    .ok()
    .flatten();
    let transcript = match indexed {
        Some(transcript) => transcript,
        None => {
            let Some(Json(request)) = payload else {
                return StatusCode::NOT_FOUND.into_response();
            };
            match run_shared_prompt(&state, token.selector(), request).await {
                Ok(transcript) => transcript,
                Err(e) => {
                    return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e})))
                        .into_response();
                }
            }
        }
    };
    let metadata = ShareMetadata {
        scrubbed: true,
        public: requested_public,
        expires_at: (!no_expire)
            .then(|| default_share_expires_at(workspace_config.serve.share_ttl_days)),
    };
    let transcript = match scrub_run_transcript(transcript, state.scrubber.as_ref()) {
        Some(transcript) => transcript,
        None => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "failed to scrub share transcript"})),
            )
                .into_response();
        }
    };
    let token_text = token.to_string();
    let share_url = match share_url_for(
        workspace_config.relay.public_url.as_deref(),
        &token_text,
        requested_public,
    ) {
        Ok(url) => url,
        Err(error) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": error}))).into_response();
        }
    };
    // On the blocking pool (gap-6199dd), as the transcript was read.
    let (workdir, share_token) = (state.workdir.clone(), token.clone());
    let (share_metadata, share_transcript) = (metadata.clone(), transcript.clone());
    let written = tokio::task::spawn_blocking(move || {
        write_share(&workdir, &share_token, share_metadata, &share_transcript)
            .map_err(|error| error.to_string())
    })
    .await
    .unwrap_or_else(|error| Err(error.to_string()));
    if let Err(e) = written {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("write failed: {e}")})),
        )
            .into_response();
    }
    Json(json!({
        "token": token_text,
        "url": share_url,
        "metadata": metadata,
        "transcript": transcript,
    }))
    .into_response()
}

/// `GET /runs/{id}` — Self-contained HTML page.
///
/// When the run transcript is found it is rendered as a stand-alone HTML page.
/// When the ID does not correspond to a known share token the request is
/// handed off to the portal SPA so the client-side router can handle it
/// (e.g. the portal's live run-detail view at `/runs/<run-id>`).
pub async fn get_run_html(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    match load_transcript_off_worker(&state, id.clone()).await {
        TranscriptLookup::Found(loaded) => {
            let html = render_html(&loaded.transcript);
            Html(html).into_response()
        }
        TranscriptLookup::Expired { expires_at } => expired_share_response(expires_at),
        TranscriptLookup::Missing => {
            // Unknown share ID — fall back to the portal SPA so the browser's
            // client-side router can handle `/runs/<id>` live-run paths.
            crate::embedded::serve_portal_index().await
        }
    }
}

/// The record `token` opens, if any (see the module doc for the rules).
fn load_transcript_record(state: &AppState, token: &str) -> Option<LoadedTranscript> {
    crate::error::validate_path_segment(token, "share token").ok()?;
    let parsed = ShareToken::parse(token);
    let name = parsed.as_ref().map_or(token, ShareToken::selector);
    let data =
        std::fs::read_to_string(shared_dir(&state.workdir).join(format!("{name}.json"))).ok()?;
    let stored: StoredTranscript = serde_json::from_str(&data).ok()?;
    let (metadata, verifier_sha256, transcript) = match stored {
        StoredTranscript::Wrapped(record) => (
            ShareMetadata {
                scrubbed: true,
                ..record.metadata
            },
            record.verifier_sha256,
            record.transcript,
        ),
        StoredTranscript::Bare(transcript) => (
            ShareMetadata {
                scrubbed: true,
                public: false,
                expires_at: None,
            },
            None,
            transcript,
        ),
    };
    let opens = match (&parsed, &verifier_sha256) {
        (Some(token), Some(expected)) => {
            constant_time_eq(token.verifier_sha256().as_bytes(), expected.as_bytes())
        }
        (None, None) => true,
        _ => false,
    };
    if !opens {
        return None;
    }
    let transcript = scrub_run_transcript(transcript, state.scrubber.as_ref())?;

    Some(LoadedTranscript {
        metadata,
        transcript,
    })
}

/// [`load_transcript`] of share `id`, on the blocking pool (gap-6199dd): it
/// reads the share's files.
async fn load_transcript_off_worker(state: &Arc<AppState>, id: String) -> TranscriptLookup {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || load_transcript(&state, &id))
        .await
        .unwrap_or(TranscriptLookup::Missing)
}

fn load_transcript(state: &AppState, id: &str) -> TranscriptLookup {
    match load_transcript_record(state, id) {
        Some(loaded) => match share_expired_at(&loaded.metadata, &Utc::now()) {
            Some(expires_at) => TranscriptLookup::Expired { expires_at },
            None => TranscriptLookup::Found(loaded),
        },
        None => TranscriptLookup::Missing,
    }
}

fn transcript_from_runtime_events(
    state: &AppState,
    run_id: &str,
    share_id: &str,
) -> Option<RunTranscript> {
    // Resolve the bounded per-run index. Never replay the global compatibility
    // log from a request path; old unindexed runs require an offline repair.
    let _ = state.runtime_event_logger.flush_run(run_id);
    let path = state.runtime_event_logger.run_path(run_id).ok()?;
    const MAX_SHARE_EVENT_BYTES: u64 = 8 * 1024 * 1024;
    if std::fs::metadata(&path).ok()?.len() > MAX_SHARE_EVENT_BYTES {
        return None;
    }
    let data = match std::fs::read_to_string(&path) {
        Ok(data) => data,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // File absent: no events have been written for this run yet.
            return None;
        }
        Err(_) => return None,
    };

    let mut agent = None;
    let mut role = None;
    let mut prompt = None;
    let mut output = None;
    let mut model = None;
    let mut success = None;
    let mut gates = Vec::new();
    let mut cost_usd = 0.0;
    let mut saw_cost = false;
    let mut total_tokens: u64 = 0;
    let mut saw_tokens = false;
    let mut first_ts = None;
    let mut last_ts = None;
    let mut transcript = Vec::new();

    for line in data.lines().filter(|line| !line.trim().is_empty()) {
        let envelope: RuntimeEventEnvelope = match serde_json::from_str(line) {
            Ok(envelope) => envelope,
            Err(_) => continue,
        };
        if envelope.run_id != run_id {
            continue;
        }

        first_ts.get_or_insert(envelope.ts);
        last_ts = Some(envelope.ts);
        transcript.push(envelope.clone());

        match envelope.payload {
            RuntimeEvent::WorkflowStarted {
                prompt: event_prompt,
                ..
            } => {
                if let Some(value) = non_empty_owned(event_prompt) {
                    prompt = Some(value);
                }
            }
            RuntimeEvent::AgentSpawned {
                agent_id,
                role: event_role,
                model: event_model,
                ..
            } => {
                if agent.is_none() {
                    agent = non_empty_owned(agent_id);
                }
                if role.is_none() {
                    role = non_empty_owned(event_role);
                }
                if model.is_none() {
                    model = non_empty_owned(event_model);
                }
            }
            RuntimeEvent::AgentCompleted {
                agent_id,
                output: event_output,
                cost_usd: event_cost,
                tokens_used: event_tokens,
                ..
            } => {
                if agent.is_none() {
                    agent = non_empty_owned(agent_id);
                }
                if let Some(value) = non_empty_owned(event_output) {
                    output = Some(value);
                }
                cost_usd += event_cost;
                saw_cost = true;
                total_tokens += event_tokens;
                saw_tokens = true;
            }
            RuntimeEvent::AgentFailed {
                agent_id, error, ..
            } => {
                if agent.is_none() {
                    agent = non_empty_owned(agent_id);
                }
                if let Some(value) = non_empty_owned(error) {
                    output = Some(value);
                }
            }
            RuntimeEvent::GatePassed { gate_name, .. } => {
                if let Some(name) = non_empty_owned(gate_name) {
                    gates.push((name, true));
                }
            }
            RuntimeEvent::GateFailed { gate_name, .. } => {
                if let Some(name) = non_empty_owned(gate_name) {
                    gates.push((name, false));
                }
            }
            RuntimeEvent::WorkflowCompleted {
                outcome: event_outcome,
                ..
            } => {
                success = Some(matches!(event_outcome, WorkflowOutcome::Success { .. }));
            }
            _ => {}
        }
    }

    let started_at = first_ts?;
    let finished_at = last_ts.unwrap_or(started_at);
    let duration_s = finished_at
        .signed_duration_since(started_at)
        .num_milliseconds()
        .max(0) as f64
        / 1000.0;

    Some(RunTranscript {
        id: share_id.to_string(),
        agent: agent?,
        role: role?,
        prompt: prompt?,
        success: success.unwrap_or(false),
        gates,
        output,
        cost_usd: saw_cost.then_some(cost_usd),
        // TODO: RuntimeEvent::AgentCompleted only carries `tokens_used` (total);
        // split into input/output tokens when the event gains that breakdown.
        input_tokens: saw_tokens.then_some(total_tokens),
        output_tokens: None,
        model,
        duration_s: Some(duration_s),
        episode_id: Some(run_id.to_string()),
        transcript,
        timestamp: started_at.to_rfc3339(),
    })
}

/// Run a share request's prompt once through the runtime, the dispatch
/// `POST /api/run` uses, and describe the result as a transcript
/// (gap-38a529).
async fn run_shared_prompt(
    state: &AppState,
    share_id: &str,
    request: CreateShareRequest,
) -> Result<RunTranscript, String> {
    let prompt = request
        .prompt
        .as_deref()
        .and_then(non_empty)
        .map(ToOwned::to_owned)
        .ok_or_else(|| "share request requires a non-empty prompt".to_string())?;
    let started_at = Utc::now();
    let started = std::time::Instant::now();
    let result = state
        .runtime
        .run_once(&state.workdir, &prompt)
        .await
        .map_err(|e| format!("run shared prompt: {e}"))?;
    Ok(RunTranscript {
        id: share_id.to_string(),
        agent: "roko-serve".to_string(),
        role: "implementer".to_string(),
        prompt,
        success: result.success,
        gates: result
            .gate_results
            .iter()
            .map(|gate| (gate.gate.clone(), gate.passed))
            .collect(),
        output: result.output_text,
        cost_usd: None,
        input_tokens: result.usage.as_ref().map(|usage| usage.input_tokens),
        output_tokens: result.usage.as_ref().map(|usage| usage.output_tokens),
        model: None,
        duration_s: Some(started.elapsed().as_secs_f64()),
        episode_id: None,
        transcript: Vec::new(),
        timestamp: started_at.to_rfc3339(),
    })
}

/// `transcript` with every string in it redacted by roko-core's rule set for
/// shared transcripts ([`LogScrubber::scrub_transcript`]), the one `roko run
/// --share` redacts by too; `None` when it does not survive the trip through
/// JSON.
fn scrub_run_transcript(
    transcript: RunTranscript,
    scrubber: &LogScrubber,
) -> Option<RunTranscript> {
    let mut value = serde_json::to_value(transcript).ok()?;
    scrub_json_value(&mut value, scrubber);
    serde_json::from_value(value).ok()
}

fn scrub_json_value(value: &mut Value, scrubber: &LogScrubber) {
    match value {
        Value::String(text) => {
            *text = scrubber.scrub_transcript(text.as_str());
        }
        Value::Array(items) => {
            for item in items {
                scrub_json_value(item, scrubber);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                scrub_json_value(item, scrubber);
            }
        }
        _ => {}
    }
}

fn share_expired_at(metadata: &ShareMetadata, now: &DateTime<Utc>) -> Option<DateTime<Utc>> {
    metadata.expires_at.as_ref().and_then(|expires_at| {
        if now >= expires_at {
            Some(*expires_at)
        } else {
            None
        }
    })
}

fn default_share_expires_at(ttl_days: u64) -> DateTime<Utc> {
    let ttl_days = ttl_days.min(i64::MAX as u64) as i64;
    Utc::now() + Duration::days(ttl_days)
}

fn expired_share_response(expires_at: DateTime<Utc>) -> Response {
    (
        StatusCode::GONE,
        Json(json!({
            "error": "share expired",
            "expires_at": expires_at,
        })),
    )
        .into_response()
}

fn share_url_for(
    public_base_url: Option<&str>,
    token: &str,
    public: bool,
) -> Result<String, String> {
    if !public {
        return Ok(format!("/runs/{token}"));
    }

    let base_url = public_base_url
        .and_then(non_empty)
        .ok_or_else(|| "public sharing requires [relay].public_url in roko.toml".to_string())?;
    Ok(format!("{}/runs/{token}", base_url.trim_end_matches('/')))
}

fn non_empty_owned(value: String) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn non_empty(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn render_html(t: &RunTranscript) -> String {
    use std::fmt::Write as _;
    let gates_html: String = t
        .gates
        .iter()
        .fold(String::new(), |mut acc, (name, passed)| {
            let icon = if *passed { "✔" } else { "✖" };
            let color = if *passed { "#7d9e8c" } else { "#c36e55" };
            let _ = write!(acc, "<span style=\"color:{color}\">{icon} {name}</span>  ");
            acc
        });

    let output_html = t
        .output
        .as_deref()
        .unwrap_or("")
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");

    let cost_str = t
        .cost_usd
        .map(|c| format!("${c:.4}"))
        .unwrap_or_else(|| "—".into());
    let model_str = t.model.as_deref().unwrap_or("—");
    let duration_str = t
        .duration_s
        .map(|d| format!("{d:.1}s"))
        .unwrap_or_else(|| "—".into());
    let result_icon = if t.success { "✔" } else { "✖" };
    let result_color = if t.success { "#7d9e8c" } else { "#c36e55" };

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<title>roko run · {id}</title>
<style>
  :root {{
    --bg: #16121a;
    --fg: #a58e9e;
    --dim: #916e8a;
    --rose: #b97894;
    --sage: #7d9e8c;
    --ember: #c36e55;
    --bone: #d7c69e;
    --dream: #7873a5;
    --ghost: #372a37;
  }}
  * {{ box-sizing: border-box; margin: 0; padding: 0; }}
  body {{
    background: var(--bg);
    color: var(--fg);
    font-family: 'Geist Mono', 'SF Mono', 'Menlo', monospace;
    font-size: 14px;
    line-height: 1.6;
    padding: 2rem;
    max-width: 800px;
    margin: 0 auto;
  }}
  .header {{
    border-bottom: 1px solid var(--ghost);
    padding-bottom: 1rem;
    margin-bottom: 1.5rem;
  }}
  .header h1 {{
    color: var(--rose);
    font-size: 1.1rem;
    font-weight: 600;
  }}
  .header .meta {{
    color: var(--dim);
    font-size: 0.85rem;
    margin-top: 0.3rem;
  }}
  .section {{
    margin-bottom: 1.5rem;
  }}
  .section-title {{
    color: var(--dim);
    font-size: 0.8rem;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    margin-bottom: 0.5rem;
  }}
  .row {{
    display: flex;
    gap: 2rem;
    margin-bottom: 0.3rem;
  }}
  .label {{
    color: var(--dim);
    min-width: 80px;
  }}
  .value {{
    color: var(--fg);
  }}
  .gates {{
    font-size: 0.9rem;
  }}
  .output {{
    background: #0e0c10;
    border: 1px solid var(--ghost);
    border-radius: 6px;
    padding: 1rem;
    overflow-x: auto;
    white-space: pre-wrap;
    font-size: 0.85rem;
    color: var(--bone);
    max-height: 500px;
    overflow-y: auto;
  }}
  .result {{
    font-size: 1rem;
    font-weight: 600;
    padding: 0.5rem 0;
  }}
  .footer {{
    border-top: 1px solid var(--ghost);
    padding-top: 1rem;
    margin-top: 2rem;
    color: var(--ghost);
    font-size: 0.75rem;
  }}
</style>
</head>
<body>
  <div class="header">
    <h1>◆ roko run</h1>
    <div class="meta">{agent} · {role} · {timestamp}</div>
  </div>

  <div class="section">
    <div class="section-title">prompt</div>
    <div style="color:var(--bone)">{prompt}</div>
  </div>

  <div class="section">
    <div class="row"><span class="label">cost</span><span class="value" style="color:var(--sage)">{cost}</span></div>
    <div class="row"><span class="label">model</span><span class="value" style="color:var(--dream)">{model}</span></div>
    <div class="row"><span class="label">duration</span><span class="value">{duration}</span></div>
  </div>

  <div class="section">
    <div class="section-title">gates</div>
    <div class="gates">{gates}</div>
  </div>

  <div class="section">
    <div class="section-title">output</div>
    <div class="output">{output}</div>
  </div>

  <div class="result" style="color:{result_color}">{result_icon} {result_text}</div>

  <div class="footer">
    roko · episode {episode} · generated by the roko agent runtime
  </div>
</body>
</html>"#,
        id = t.id,
        agent = t.agent,
        role = t.role,
        timestamp = t.timestamp,
        prompt = t.prompt.replace('<', "&lt;").replace('>', "&gt;"),
        cost = cost_str,
        model = model_str,
        duration = duration_str,
        gates = gates_html,
        output = output_html,
        result_color = result_color,
        result_icon = result_icon,
        result_text = if t.success { "completed" } else { "failed" },
        episode = t.episode_id.as_deref().unwrap_or("—"),
    )
}

/// Routes that **require** authentication. Wire these inside the auth layer.
///
/// Endpoints:
/// * `POST /runs/{id}/share` — create a shareable token for a completed run.
pub fn auth_routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new().route("/runs/{id}/share", axum::routing::post(create_share))
}

/// Routes that are **intentionally public**. Wire these outside the auth layer.
///
/// Endpoints:
/// * `GET /api/shared/{token}` — retrieve a transcript by its opaque token.
/// * `GET /runs/{id}` — self-contained HTML page.
pub fn public_routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/api/shared/{token}", axum::routing::get(get_shared_run))
        .route("/runs/{id}", axum::routing::get(get_run_html))
}

#[cfg(test)]
mod tests {
    use super::*;

    use roko_core::config::schema::RokoConfig;

    #[test]
    fn shared_run_rejects_path_traversal() {
        use std::sync::Arc;

        use roko_core::config::schema::RokoConfig;

        use crate::deploy::create_backend;
        use crate::runtime::NoOpRuntime;

        let dir = tempfile::tempdir().expect("tempdir");
        let deploy_backend =
            Arc::from(create_backend("manual", None, None, None).expect("manual backend"));
        let state = AppState::new(
            dir.path().to_path_buf(),
            Arc::new(NoOpRuntime),
            RokoConfig::default(),
            deploy_backend,
        )
        .expect("AppState::new");

        assert!(
            load_transcript_record(&state, "../../etc/passwd").is_none(),
            "path traversal id must not resolve"
        );
    }

    #[test]
    fn create_and_retrieve_share() {
        let dir = tempfile::tempdir().unwrap();
        let shared_dir = dir.path().join(".roko").join("shared");
        std::fs::create_dir_all(&shared_dir).unwrap();

        let transcript = RunTranscript {
            id: "test_run_abc123".to_string(),
            agent: "implementer".to_string(),
            role: "implementer".to_string(),
            prompt: "fix the bug".to_string(),
            success: true,
            gates: vec![("compile".to_string(), true), ("test".to_string(), true)],
            output: Some("Fixed the null pointer dereference.".to_string()),
            cost_usd: Some(0.0042),
            input_tokens: Some(1500),
            output_tokens: Some(350),
            model: Some("claude-sonnet-4-20250514".to_string()),
            duration_s: Some(3.2),
            episode_id: Some("ep_001".to_string()),
            transcript: Vec::new(),
            timestamp: "2026-04-28T12:00:00Z".to_string(),
        };

        let json = serde_json::to_string(&transcript).unwrap();
        let path = shared_dir.join("test_run_abc123.json");
        std::fs::write(&path, &json).unwrap();

        let loaded: RunTranscript =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();

        assert_eq!(loaded.id, "test_run_abc123");
        assert_eq!(loaded.agent, "implementer");
        assert!(loaded.success);
        assert_eq!(loaded.gates.len(), 2);
        assert_eq!(
            loaded.output.as_deref(),
            Some("Fixed the null pointer dereference.")
        );
        assert!((loaded.cost_usd.unwrap() - 0.0042).abs() < f64::EPSILON);
    }

    #[test]
    fn retrieve_share_renders_html() {
        let transcript = RunTranscript {
            id: "run_html_test".to_string(),
            agent: "reviewer".to_string(),
            role: "reviewer".to_string(),
            prompt: "review the changes".to_string(),
            success: false,
            gates: vec![("clippy".to_string(), false)],
            output: Some("Found 3 lint warnings.".to_string()),
            cost_usd: Some(0.0018),
            input_tokens: Some(800),
            output_tokens: Some(200),
            model: Some("claude-sonnet-4-20250514".to_string()),
            duration_s: Some(1.5),
            episode_id: Some("ep_002".to_string()),
            transcript: Vec::new(),
            timestamp: "2026-04-28T13:00:00Z".to_string(),
        };

        let html = render_html(&transcript);

        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("run_html_test"));
        assert!(html.contains("reviewer"));
        assert!(html.contains("review the changes"));
        assert!(html.contains("clippy"));
        assert!(html.contains("Found 3 lint warnings."));
        assert!(html.contains("failed"));
    }

    fn sample_share_transcript() -> RunTranscript {
        RunTranscript {
            id: "shared-1".into(),
            agent: "researcher".into(),
            role: "analyst".into(),
            prompt: "ANTHROPIC_API_KEY=sk-ant-abc123".into(),
            success: true,
            gates: vec![("compile".into(), true)],
            output: Some(
                "Bearer abcdefghijklmnopqrstuvwxyz1234 0123456789abcdef0123456789ABCDEF QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo="
                    .into(),
            ),
            cost_usd: Some(0.0),
            input_tokens: Some(1),
            output_tokens: None,
            model: Some("claude-sonnet-4-20250514".into()),
            duration_s: Some(1.0),
            episode_id: Some("ep".into()),
            transcript: vec![RuntimeEventEnvelope::new(
                "ep",
                1,
                "workflow",
                RuntimeEvent::WorkflowStarted {
                    run_id: "ep".into(),
                    template: "express".into(),
                    prompt: "OPENAI_API_KEY=sk-proj-abcdefghijklmnopqrstuvwxyz".into(),
                },
            )],
            timestamp: "2026-04-28T12:00:00Z".into(),
        }
    }

    #[test]
    fn scrub_run_transcript_redacts_secret_patterns() {
        let transcript = sample_share_transcript();
        let scrubbed = scrub_run_transcript(transcript, &LogScrubber::new())
            .expect("transcript scrubs successfully");
        let json = serde_json::to_string(&scrubbed).unwrap();
        assert!(!json.contains("sk-ant-abc123"));
        assert!(!json.contains("sk-proj-abcdefghijklmnopqrstuvwxyz"));
        assert!(!json.contains("abcdefghijklmnopqrstuvwxyz1234"));
        assert!(!json.contains("0123456789abcdef0123456789ABCDEF"));
        assert!(!json.contains("QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo="));
        assert!(json.contains("[REDACTED]"));
    }

    #[test]
    fn stored_transcript_supports_wrapped_and_bare_formats() {
        let transcript = sample_share_transcript();
        let expires_at = chrono::DateTime::parse_from_rfc3339("2026-05-05T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let wrapped_json = serde_json::to_string(&SharedTranscriptRecord {
            metadata: ShareMetadata {
                scrubbed: true,
                public: true,
                expires_at: Some(expires_at.clone()),
            },
            verifier_sha256: None,
            transcript: transcript.clone(),
        })
        .unwrap();
        match serde_json::from_str::<StoredTranscript>(&wrapped_json).unwrap() {
            StoredTranscript::Wrapped(record) => {
                assert!(record.metadata.scrubbed);
                assert!(record.metadata.public);
                assert_eq!(record.metadata.expires_at, Some(expires_at.clone()));
                assert_eq!(record.transcript.id, transcript.id);
            }
            StoredTranscript::Bare(_) => panic!("wrapped share should deserialize as wrapped"),
        }

        let bare_json = serde_json::to_string(&transcript).unwrap();
        assert!(matches!(
            serde_json::from_str::<StoredTranscript>(&bare_json).unwrap(),
            StoredTranscript::Bare(_)
        ));
    }

    #[test]
    fn share_expired_at_distinguishes_permanent_and_expired_shares() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-05-06T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let expired = ShareMetadata {
            scrubbed: true,
            public: false,
            expires_at: Some(
                chrono::DateTime::parse_from_rfc3339("2026-05-05T12:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc),
            ),
        };
        let permanent = ShareMetadata {
            scrubbed: true,
            public: false,
            expires_at: None,
        };

        assert!(share_expired_at(&expired, &now).is_some());
        assert!(share_expired_at(&permanent, &now).is_none());
    }

    #[test]
    fn expired_share_response_uses_gone_status() {
        let expires_at = chrono::DateTime::parse_from_rfc3339("2026-05-05T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let response = expired_share_response(expires_at);
        assert_eq!(response.status(), StatusCode::GONE);
    }

    #[test]
    fn share_url_supports_local_and_public_scopes() {
        assert_eq!(
            share_url_for(None, "abc123", false).expect("local url"),
            "/runs/abc123"
        );
        assert_eq!(
            share_url_for(Some("https://share.example.com/"), "abc123", true).expect("public url"),
            "https://share.example.com/runs/abc123"
        );
        assert!(share_url_for(None, "abc123", true).is_err());
    }

    #[test]
    fn unknown_share_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let shared_dir = dir.path().join(".roko").join("shared");
        std::fs::create_dir_all(&shared_dir).unwrap();

        let path = shared_dir.join("nonexistent_run.json");
        let data = std::fs::read_to_string(path);
        assert!(data.is_err());

        let bad_path = shared_dir.join("bad_run.json");
        std::fs::write(&bad_path, "not valid json").unwrap();
        let result: Result<RunTranscript, _> =
            serde_json::from_str(&std::fs::read_to_string(&bad_path).unwrap());
        assert!(result.is_err());
    }

    // ---------------------------------------------------------------------------
    // runtime_events contract tests
    // ---------------------------------------------------------------------------

    fn make_state_in_dir(dir: &tempfile::TempDir) -> Arc<AppState> {
        use crate::deploy::create_backend;
        use crate::runtime::NoOpRuntime;

        let deploy_backend =
            Arc::from(create_backend("manual", None, None, None).expect("manual backend"));
        Arc::new(
            AppState::new(
                dir.path().to_path_buf(),
                Arc::new(NoOpRuntime),
                RokoConfig::default(),
                deploy_backend,
            )
            .expect("AppState::new"),
        )
    }

    /// Echoes the prompt it ran, so a test can see a shared prompt ran.
    struct EchoRuntime;

    #[async_trait::async_trait]
    impl crate::runtime::CliRuntime for EchoRuntime {
        async fn run_once(
            &self,
            _workdir: &std::path::Path,
            prompt: &str,
        ) -> anyhow::Result<crate::runtime::RunResult> {
            Ok(crate::runtime::RunResult {
                success: true,
                output_text: Some(format!("ran: {prompt}")),
                usage: Some(crate::runtime::RunResultUsage {
                    input_tokens: 12,
                    output_tokens: 3,
                    model: None,
                }),
                gate_results: Vec::new(),
            })
        }

        fn session_status(&self, workdir: std::path::PathBuf) -> crate::runtime::SessionStatusInfo {
            crate::runtime::SessionStatusInfo {
                session_id: None,
                workdir,
                daemon_running: false,
                signal_count: None,
                episode_count: None,
                last_episode_passed: None,
            }
        }

        fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> crate::runtime::DashboardInfo {
            crate::runtime::DashboardInfo {
                rendered: String::new(),
            }
        }
    }

    /// gap-38a529: a share request for an unknown run with a prompt runs the
    /// prompt instead of storing a skipped stub.
    #[tokio::test]
    async fn share_with_a_prompt_runs_it_through_the_runtime() {
        use crate::deploy::manual::ManualBackend;

        let dir = tempfile::tempdir().expect("tempdir");
        let state = Arc::new(
            AppState::new(
                dir.path().to_path_buf(),
                Arc::new(EchoRuntime),
                RokoConfig::default(),
                Arc::new(ManualBackend::default()),
            )
            .expect("AppState::new"),
        );
        let request = CreateShareRequest {
            prompt: Some("say hello".to_string()),
            ..CreateShareRequest::default()
        };

        let response = create_share(
            State(Arc::clone(&state)),
            Path("unknown-run".to_string()),
            Some(Json(request)),
        )
        .await;

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let shared: Value = serde_json::from_slice(&body).expect("json body");
        let transcript = &shared["transcript"];
        assert_eq!(transcript["success"], true);
        assert_eq!(transcript["prompt"], "say hello");
        assert_eq!(transcript["output"], "ran: say hello");
        assert_eq!(transcript["input_tokens"], 12);
    }

    /// 9328: a permanent share is refused on a public bind before any work, and still allowed on
    /// a loopback one.
    #[tokio::test]
    async fn permanent_share_is_refused_on_a_public_bind() {
        use crate::deploy::manual::ManualBackend;

        let dir = tempfile::tempdir().expect("tempdir");
        let state = Arc::new(
            AppState::new(
                dir.path().to_path_buf(),
                Arc::new(EchoRuntime),
                RokoConfig::default(),
                Arc::new(ManualBackend::default()),
            )
            .expect("AppState::new"),
        );
        let permanent = || CreateShareRequest {
            prompt: Some("say hello".to_string()),
            no_expire: true,
            ..CreateShareRequest::default()
        };

        state.configure_listener_security("0.0.0.0", true);
        let response = create_share(
            State(Arc::clone(&state)),
            Path("public-run".to_string()),
            Some(Json(permanent())),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let stored = std::fs::read_dir(shared_dir(dir.path()))
            .map(|entries| entries.count())
            .unwrap_or(0);
        assert_eq!(stored, 0, "a refused share must store nothing");

        state.configure_listener_security("127.0.0.1", true);
        let response = create_share(
            State(Arc::clone(&state)),
            Path("local-run".to_string()),
            Some(Json(permanent())),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
    }

    /// Writer (JsonlLogger) and route readers must resolve to the same path.
    #[test]
    fn runtime_events_logger_and_routes_agree_on_path() {
        let dir = tempfile::tempdir().unwrap();
        let state = make_state_in_dir(&dir);

        let logger_path = state.runtime_event_logger.path().to_path_buf();
        let expected = state.layout.root().join("runtime-events.jsonl");
        assert_eq!(
            logger_path, expected,
            "JsonlLogger path must match layout.root()/runtime-events.jsonl"
        );
    }

    /// When the per-run index is absent, `transcript_from_runtime_events`
    /// must return None — not panic or emit fake data.
    #[test]
    fn runtime_events_missing_file_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let state = make_state_in_dir(&dir);

        assert!(
            !state
                .runtime_event_logger
                .run_path("run-1")
                .unwrap()
                .exists(),
            "run index must be absent before test"
        );

        let result = transcript_from_runtime_events(&state, "run-1", "token-1");
        assert!(result.is_none(), "must return None when file is absent");
    }

    /// Events for a different run_id must not match the requested run.
    #[test]
    fn runtime_events_different_run_id_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let state = make_state_in_dir(&dir);

        let log_path = state.runtime_event_logger.run_path("run-1").unwrap();
        std::fs::create_dir_all(log_path.parent().unwrap()).unwrap();

        let envelope = RuntimeEventEnvelope::new(
            "other-run",
            0,
            "test",
            RuntimeEvent::WorkflowStarted {
                run_id: "other-run".into(),
                template: "express".into(),
                prompt: "do something".into(),
            },
        );
        let line = serde_json::to_string(&envelope).unwrap();
        std::fs::write(&log_path, format!("{line}\n")).unwrap();

        let result = transcript_from_runtime_events(&state, "run-1", "token-1");
        assert!(result.is_none(), "mismatched run_id must return None");
    }

    /// A complete workflow sequence produces a non-empty transcript.
    #[test]
    fn runtime_events_full_run_produces_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let state = make_state_in_dir(&dir);

        let run_id = "run-abc";
        let log_path = state.runtime_event_logger.run_path(run_id).unwrap();
        std::fs::create_dir_all(log_path.parent().unwrap()).unwrap();
        let mut seq = 0u64;
        let mut lines = Vec::new();

        for event in [
            RuntimeEvent::WorkflowStarted {
                run_id: run_id.into(),
                template: "express".into(),
                prompt: "fix the tests".into(),
            },
            RuntimeEvent::AgentSpawned {
                run_id: run_id.into(),
                agent_id: "agent-1".into(),
                role: "implementer".into(),
                model: "claude-sonnet".into(),
            },
            RuntimeEvent::AgentCompleted {
                run_id: run_id.into(),
                agent_id: "agent-1".into(),
                output: "done".into(),
                cost_usd: 0.01,
                tokens_used: 100,
            },
            RuntimeEvent::WorkflowCompleted {
                run_id: run_id.into(),
                outcome: WorkflowOutcome::Success { commit_hash: None },
            },
        ] {
            let envelope = RuntimeEventEnvelope::new(run_id, seq, "test", event);
            seq += 1;
            lines.push(serde_json::to_string(&envelope).unwrap());
        }

        std::fs::write(&log_path, lines.join("\n") + "\n").unwrap();

        let transcript = transcript_from_runtime_events(&state, run_id, "token-abc")
            .expect("must produce transcript from runtime events");

        assert_eq!(transcript.agent, "agent-1");
        assert_eq!(transcript.role, "implementer");
        assert_eq!(transcript.prompt, "fix the tests");
        assert!(transcript.success);
        assert!((transcript.cost_usd.unwrap() - 0.01).abs() < f64::EPSILON);
    }

    fn echo_state(dir: &tempfile::TempDir) -> Arc<AppState> {
        use crate::deploy::manual::ManualBackend;

        Arc::new(
            AppState::new(
                dir.path().to_path_buf(),
                Arc::new(EchoRuntime),
                RokoConfig::default(),
                Arc::new(ManualBackend::default()),
            )
            .expect("AppState::new"),
        )
    }

    /// Share `run_id` (running a prompt, as no such run exists) and return the token.
    async fn share_token_for(state: &Arc<AppState>, run_id: &str) -> String {
        let request = CreateShareRequest {
            prompt: Some("say hello".to_string()),
            ..CreateShareRequest::default()
        };
        let response = create_share(
            State(Arc::clone(state)),
            Path(run_id.to_string()),
            Some(Json(request)),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let shared: Value = serde_json::from_slice(&body).expect("json body");
        shared["token"].as_str().expect("token").to_string()
    }

    /// CORE-04: a share link is a capability URL that `GET /api/shared/{token}` serves without
    /// auth, so its token must not be derivable from the run id, the clock or the pid, and each
    /// share mints its own.
    #[tokio::test]
    async fn shares_of_one_run_get_distinct_unguessable_tokens() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = echo_state(&dir);

        let first = share_token_for(&state, "run-x").await;
        let second = share_token_for(&state, "run-x").await;

        assert_ne!(first, second, "each share mints its own token");
        for token in [&first, &second] {
            assert!(
                !token.contains("run-x"),
                "a token must not carry the run id: {token}"
            );
            let hex_digits = token.chars().filter(char::is_ascii_hexdigit).count();
            assert!(
                hex_digits >= 48,
                "a token carries 192 random bits (48 hex digits): {token}"
            );
        }
    }

    /// A share opens with its whole token only: a changed last digit, or the token without its
    /// last part, finds nothing.
    #[tokio::test]
    async fn a_share_opens_only_with_its_whole_token() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = echo_state(&dir);
        let token = share_token_for(&state, "run-y").await;

        let read = |token: String| {
            let state = Arc::clone(&state);
            async move { get_shared_run(State(state), Path(token)).await.status() }
        };
        assert_eq!(read(token.clone()).await, StatusCode::OK);

        let mut changed = token.clone();
        let last = changed.pop().expect("non-empty token");
        changed.push(if last == '0' { '1' } else { '0' });
        assert_eq!(read(changed).await, StatusCode::NOT_FOUND);

        let (head, _) = token.rsplit_once('-').expect("token has parts");
        assert_eq!(read(head.to_string()).await, StatusCode::NOT_FOUND);
    }

    #[test]
    fn share_tokens_are_random_hex_that_parses_back() {
        let tokens: std::collections::HashSet<String> = (0..1_000)
            .map(|_| ShareToken::generate().to_string())
            .collect();
        assert_eq!(tokens.len(), 1_000, "no two tokens repeat");
        for token in &tokens {
            let parsed = ShareToken::parse(token).expect("a generated token parses");
            assert_eq!(&parsed.to_string(), token);
            assert_eq!(parsed.selector().len(), SELECTOR_BYTES * 2);
        }

        let token = ShareToken::generate();
        assert!(
            !format!("{token:?}").contains(&token.verifier),
            "Debug must not print the verifier"
        );
        for not_a_token in ["run-x-4c52", "18c3f2a1b4d-1a2b", "ABCDEF0123456789-x", ""] {
            assert!(ShareToken::parse(not_a_token).is_none(), "{not_a_token}");
        }
    }

    /// A record an older binary wrote, named by its own token and with no verifier hash, still
    /// opens by that name; a current-format token never opens such a record.
    #[test]
    fn a_record_without_a_verifier_opens_by_its_name_only() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = make_state_in_dir(&dir);
        let shared = shared_dir(dir.path());
        std::fs::create_dir_all(&shared).expect("shared dir");
        let bare = serde_json::to_string(&sample_share_transcript()).expect("json");
        std::fs::write(shared.join("run-old-4c52.json"), &bare).expect("legacy record");

        assert!(load_transcript_record(&state, "run-old-4c52").is_some());

        let token = ShareToken::generate();
        std::fs::write(shared.join(format!("{}.json", token.selector())), &bare)
            .expect("bare record under a selector");
        assert!(
            load_transcript_record(&state, &token.to_string()).is_none(),
            "a token opens only a record that holds its verifier hash"
        );
    }

    /// `roko run --share` and the share route write the same record: one `write_share` writes it,
    /// and the whole token reads it back.
    #[test]
    fn write_share_round_trips_through_the_reader() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = make_state_in_dir(&dir);
        let token = ShareToken::generate();
        let mut transcript = sample_share_transcript();
        transcript.id = token.selector().to_string();
        let metadata = ShareMetadata {
            scrubbed: true,
            public: false,
            expires_at: None,
        };

        write_share(dir.path(), &token, metadata.clone(), &transcript).expect("write");
        let loaded = load_transcript_record(&state, &token.to_string()).expect("reads back");
        assert_eq!(loaded.transcript.id, token.selector());
        assert!(
            write_share(dir.path(), &token, metadata, &transcript).is_err(),
            "an existing record is never overwritten"
        );
    }
}
