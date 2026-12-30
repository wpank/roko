//! SSE endpoint for real-time dashboard event streaming.
//!
//! Clients connect at `/api/events` and receive `DashboardEvent` payloads as
//! SSE `data:` frames, each with the time the hub published it as
//! `ts_millis`. Each event carries a monotonic `id:` for reconnection.
//! An idle stream sends an `event: keepalive` frame every 8 s.

use std::convert::Infallible;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::get;
use futures::Stream;
use futures::stream::{self, StreamExt};
use roko_core::dashboard_snapshot::DashboardSnapshot;
use roko_runtime::cancel::CancelToken;
use roko_runtime::event_bus::Envelope;
use roko_runtime::state_hub::StateHubCursorSnapshot;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tracing::warn;

use roko_core::obs::LogScrubber;

use crate::state::AppState;

const MAX_REPLAY_EVENTS: usize = 256;

/// Query parameters for SSE replay fallback.
///
/// Browser `EventSource` cannot set custom headers, so the frontend reconnect
/// appends `?lastEventId=<id>` (or the legacy `?n=<id>`) as a query parameter.
/// The `Last-Event-ID` header remains highest precedence when present.
#[derive(Deserialize, Default)]
#[serde(default)]
struct ReplayQuery {
    #[serde(alias = "lastEventId")]
    last_event_id: Option<u64>,
    n: Option<u64>,
}

#[derive(Serialize)]
struct GapPayload {
    missed_events: u64,
    last_materialized_seq: u64,
    snapshot: DashboardSnapshot,
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/events", get(sse_handler))
        .route("/sse", get(sse_handler))
}

/// Response headers that instruct HTTP/2 proxies (Railway, Nginx, Cloudflare)
/// to disable buffering so SSE frames reach the client immediately.
pub(crate) fn sse_response_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert("X-Accel-Buffering", HeaderValue::from_static("no"));
    headers.insert(
        "Cache-Control",
        HeaderValue::from_static("no-cache, no-store, no-transform, must-revalidate"),
    );
    headers.insert("Connection", HeaderValue::from_static("keep-alive"));
    headers
}

/// `GET /api/events` and `GET /api/sse` — SSE stream of dashboard events.
///
/// Replay cursor precedence: `Last-Event-ID` header > `?lastEventId=` > `?n=` > 0.
async fn sse_handler(
    headers: HeaderMap,
    Query(query): Query<ReplayQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let requested_seq = replay_start(&headers, &query);
    let subscription = state.state_hub.subscribe_events_from(requested_seq);
    let needs_snapshot = replay_requires_snapshot(
        requested_seq,
        subscription.cursor.next_seq,
        &subscription.replay,
        MAX_REPLAY_EVENTS,
    );
    let live_floor = subscription.cursor.next_seq;
    let scrubber = Arc::clone(&state.scrubber);

    // Never truncate replay silently. If the cursor has fallen out of the ring,
    // is past its head, or the retained suffix is too large, replace it with
    // one explicit snapshot gap frame and continue live from that snapshot's
    // atomic cursor.
    let replay = if needs_snapshot {
        vec![Ok::<_, Infallible>(gap_event(
            gap_payload(requested_seq, subscription.cursor),
            &scrubber,
        ))]
    } else {
        let scrub = &scrubber;
        subscription
            .replay
            .into_iter()
            .map(|e| dashboard_event(e, scrub))
            .map(Ok::<_, Infallible>)
            .collect()
    };

    let live_state = Arc::clone(&state);
    let live = stream::unfold(
        (subscription.live, live_state, live_floor, scrubber),
        |(mut rx, state, mut live_floor, scrubber)| async move {
            loop {
                match rx.recv().await {
                    Ok(envelope) => {
                        if envelope.seq < live_floor {
                            continue;
                        }
                        live_floor = envelope.seq.saturating_add(1);
                        return Some((
                            Ok(dashboard_event(envelope, &scrubber)),
                            (rx, state, live_floor, scrubber),
                        ));
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        warn!(n, "SSE client lagged; sending materialized snapshot resync");
                        let expected_seq = live_floor;
                        let cursor = state.state_hub.cursor_snapshot();
                        live_floor = cursor.next_seq;
                        return Some((
                            Ok(gap_event(gap_payload(expected_seq, cursor), &scrubber)),
                            (rx, state, live_floor, scrubber),
                        ));
                    }
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        },
    );

    // Use a shorter keep-alive interval than the default 15s to survive
    // aggressive proxy timeouts (Railway 30s, Nginx 60s).
    let sse = Sse::new(until_shutdown(
        stream::iter(replay).chain(live),
        state.cancel.clone(),
    ))
    .keep_alive(
        KeepAlive::new()
            .interval(std::time::Duration::from_secs(8))
            .event(keepalive_event()),
    );

    (sse_response_headers(), sse)
}

/// Ends `events` once the server starts shutting down.
///
/// Graceful shutdown waits for every open response to finish, and an event
/// stream never finishes by itself: one open `/api/events` client kept
/// `roko serve` from exiting on Ctrl-C. Every SSE route wraps its stream in
/// this.
pub(crate) fn until_shutdown<S: Stream>(
    events: S,
    shutdown: CancelToken,
) -> impl Stream<Item = S::Item> {
    events.take_until(async move { shutdown.cancelled().await })
}

/// The keep-alive frame of `/api/events`: `event: keepalive` with `{}` as data.
///
/// It is a named event rather than an SSE comment because `EventSource` never
/// hands comments to script, so the portal's silence watchdog could not tell
/// an idle stream from a dead one. `EventSource` clients that do not listen
/// for `keepalive` never see it, and a browser drops an event without data.
fn keepalive_event() -> Event {
    Event::default().event("keepalive").data("{}")
}

/// One event's data frame: the event, plus the time the hub published it as
/// `ts_millis` (gap-8a1fb3), so a client places replayed events at their own
/// time rather than when they arrive.
fn dashboard_event(envelope: Envelope<roko_core::DashboardEvent>, scrubber: &LogScrubber) -> Event {
    let mut frame = serde_json::to_value(&envelope.payload).unwrap_or_default();
    if let Some(fields) = frame.as_object_mut() {
        fields.insert("ts_millis".into(), envelope.ts_millis.into());
    }
    let data = scrubber.scrub(&frame.to_string());
    Event::default().data(data).id(envelope.seq.to_string())
}

fn gap_event(payload: GapPayload, scrubber: &LogScrubber) -> Event {
    let event_id = payload.last_materialized_seq.to_string();
    let data = scrubber.scrub(&serde_json::to_string(&payload).unwrap_or_default());
    Event::default().event("gap").data(data).id(event_id)
}

fn gap_payload(requested_seq: u64, cursor: StateHubCursorSnapshot) -> GapPayload {
    // A cursor past the head numbers another ring's events: the client has
    // none of this one's.
    let seen = if requested_seq > cursor.next_seq {
        0
    } else {
        requested_seq
    };
    GapPayload {
        missed_events: cursor.next_seq - seen,
        last_materialized_seq: cursor.next_seq.saturating_sub(1),
        snapshot: cursor.snapshot,
    }
}

/// Whether a client asking to replay from `requested_seq` gets one gap
/// snapshot instead of the retained events.
///
/// A cursor at the head (`next_seq`) is a client that has every event. A
/// cursor past it numbers another ring's events: `roko serve` restarted, and
/// numbers its events from 0 again, while the client stayed open (PORTAL-05).
/// Nothing in this ring follows from it, so it gets the snapshot, as a cursor
/// the ring no longer holds does.
fn replay_requires_snapshot(
    requested_seq: u64,
    next_seq: u64,
    replay: &[Envelope<roko_core::DashboardEvent>],
    max_replay: usize,
) -> bool {
    if requested_seq == next_seq {
        return false;
    }
    if requested_seq > next_seq || replay.len() > max_replay {
        return true;
    }
    if replay.first().map(|event| event.seq) != Some(requested_seq)
        || replay.last().map(|event| event.seq.saturating_add(1)) != Some(next_seq)
    {
        return true;
    }
    replay
        .windows(2)
        .any(|pair| pair[0].seq.saturating_add(1) != pair[1].seq)
}

/// Determine the replay start sequence.
///
/// Precedence: `Last-Event-ID` header > `?lastEventId=` > `?n=` > 0.
/// Invalid or missing values silently fall back to 0.
fn replay_start(headers: &HeaderMap, query: &ReplayQuery) -> u64 {
    let last_seen = headers
        .get("Last-Event-ID")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .or(query.last_event_id)
        .or(query.n);

    last_seen.map_or(0, |id| id.saturating_add(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt as _;
    use roko_runtime::StateHub;

    use crate::deploy::create_backend;
    use crate::runtime::NoOpRuntime;

    fn test_state() -> (tempfile::TempDir, Arc<AppState>) {
        let dir = tempfile::tempdir().expect("tempdir");
        let deploy_backend =
            Arc::from(create_backend("manual", None, None, None).expect("manual backend"));
        let state = Arc::new(
            AppState::new(
                dir.path().to_path_buf(),
                Arc::new(NoOpRuntime),
                roko_core::config::schema::RokoConfig::default(),
                deploy_backend,
            )
            .expect("AppState::new"),
        );
        (dir, state)
    }

    /// Open `/api/events` and return its response body.
    async fn open_event_stream(state: Arc<AppState>) -> axum::body::Body {
        sse_handler(
            HeaderMap::new(),
            Query(ReplayQuery::default()),
            State(state),
        )
        .await
        .into_response()
        .into_body()
    }

    /// An idle stream's keep-alive is a named `keepalive` event, which
    /// `EventSource` hands to the portal's silence watchdog. An SSE comment
    /// never reaches script, so the portal reopened idle streams every 60 s.
    #[tokio::test(start_paused = true)]
    async fn idle_stream_sends_a_named_keepalive_event_every_8_seconds() {
        let (_dir, state) = test_state();
        let mut body = open_event_stream(state).await;

        for _ in 0..2 {
            let started = tokio::time::Instant::now();
            let frame = body
                .frame()
                .await
                .expect("the stream stays open")
                .expect("a frame")
                .into_data()
                .expect("a data frame");
            assert_eq!(&frame[..], b"event: keepalive\ndata: {}\n\n");
            assert_eq!(started.elapsed(), std::time::Duration::from_secs(8));
        }
    }

    /// Graceful shutdown waits for open responses, so the stream must end when
    /// the server is cancelled: one client that never disconnects kept
    /// `roko serve` from exiting.
    #[tokio::test]
    async fn stream_ends_when_the_server_shuts_down() {
        let (_dir, state) = test_state();
        let mut body = open_event_stream(Arc::clone(&state)).await;

        state.cancel.cancel();

        let end = tokio::time::timeout(std::time::Duration::from_secs(1), body.frame())
            .await
            .expect("the stream ends promptly");
        assert!(end.is_none(), "no frame after shutdown: {end:?}");
    }

    /// gap-8a1fb3: a data frame carries the time the hub published its event,
    /// so a client folds a replayed event at its own time. A reader that does
    /// not know the field still reads the event.
    #[tokio::test]
    async fn data_frames_carry_the_time_the_hub_published_their_event() {
        let (_dir, state) = test_state();
        let seq = state
            .state_hub
            .publish(roko_core::DashboardEvent::PlanStarted {
                plan_id: "plan-a".into(),
                tasks_total: 1,
            });
        let replay = state.state_hub.subscribe_events_from(seq).replay;
        let published = replay.first().expect("the published event").ts_millis;
        assert!(published > 0);

        let mut body = open_event_stream(state).await;
        let text = loop {
            let frame = tokio::time::timeout(std::time::Duration::from_secs(5), body.frame())
                .await
                .expect("a frame in time")
                .expect("the stream stays open")
                .expect("a frame")
                .into_data()
                .expect("a data frame");
            let text = String::from_utf8(frame.to_vec()).expect("a UTF-8 frame");
            if text.contains("plan_started") {
                break text;
            }
        };
        let data = text
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .expect("a data line");
        let frame: serde_json::Value = serde_json::from_str(data).expect("JSON data");
        assert_eq!(frame["type"], "plan_started");
        assert_eq!(frame["ts_millis"], published);
        let event: roko_core::DashboardEvent = serde_json::from_str(data).expect("an event");
        assert!(matches!(
            event,
            roko_core::DashboardEvent::PlanStarted { .. }
        ));
    }

    #[test]
    fn replay_starts_after_last_acknowledged_event() {
        let no_query = ReplayQuery::default();

        let mut headers = HeaderMap::new();
        assert_eq!(replay_start(&headers, &no_query), 0);

        headers.insert("Last-Event-ID", HeaderValue::from_static("41"));
        assert_eq!(replay_start(&headers, &no_query), 42);

        headers.insert(
            "Last-Event-ID",
            HeaderValue::from_static("18446744073709551615"),
        );
        assert_eq!(replay_start(&headers, &no_query), u64::MAX);
    }

    #[test]
    fn replay_falls_back_to_last_event_id_query_param() {
        let headers = HeaderMap::new();

        let query = ReplayQuery {
            last_event_id: Some(41),
            n: None,
        };
        assert_eq!(replay_start(&headers, &query), 42);
    }

    #[test]
    fn replay_falls_back_to_n_query_param() {
        let headers = HeaderMap::new();

        let query = ReplayQuery {
            last_event_id: None,
            n: Some(99),
        };
        assert_eq!(replay_start(&headers, &query), 100);
    }

    #[test]
    fn header_takes_precedence_over_query_params() {
        let mut headers = HeaderMap::new();
        headers.insert("Last-Event-ID", HeaderValue::from_static("10"));

        let query = ReplayQuery {
            last_event_id: Some(50),
            n: Some(99),
        };
        // Header value (10) wins → replay starts at 11
        assert_eq!(replay_start(&headers, &query), 11);
    }

    #[test]
    fn last_event_id_query_takes_precedence_over_n() {
        let headers = HeaderMap::new();

        let query = ReplayQuery {
            last_event_id: Some(20),
            n: Some(99),
        };
        // lastEventId (20) wins over n (99) → replay starts at 21
        assert_eq!(replay_start(&headers, &query), 21);
    }

    #[test]
    fn reconnect_replays_exact_suffix_without_snapshot() {
        let hub = StateHub::new(8);
        for plan_id in ["plan-0", "plan-1"] {
            hub.publish(roko_core::DashboardEvent::PlanStarted {
                plan_id: plan_id.into(),
                tasks_total: 0,
            });
        }

        let subscription = hub.subscribe_events_from(1);
        assert!(!replay_requires_snapshot(
            1,
            subscription.cursor.next_seq,
            &subscription.replay,
            MAX_REPLAY_EVENTS,
        ));
        assert_eq!(
            subscription
                .replay
                .iter()
                .map(|event| event.seq)
                .collect::<Vec<_>>(),
            vec![1]
        );
    }

    #[test]
    fn evicted_cursor_requires_snapshot_with_latest_state() {
        let hub = StateHub::new(2);
        for index in 0..3 {
            hub.publish(roko_core::DashboardEvent::PlanStarted {
                plan_id: format!("plan-{index}"),
                tasks_total: 0,
            });
        }

        let subscription = hub.subscribe_events_from(0);
        assert!(replay_requires_snapshot(
            0,
            subscription.cursor.next_seq,
            &subscription.replay,
            MAX_REPLAY_EVENTS,
        ));
        let payload = gap_payload(0, subscription.cursor);
        assert_eq!(payload.missed_events, 3);
        assert_eq!(payload.last_materialized_seq, 2);
        assert!(payload.snapshot.plans.contains_key("plan-2"));
    }

    /// A client whose cursor is the hub's head has every event: it needs
    /// neither replay nor a snapshot. A cursor past the head numbers another
    /// ring's events (PORTAL-05), so it needs the snapshot.
    #[test]
    fn a_cursor_past_the_head_requires_a_snapshot() {
        let hub = StateHub::new(8);
        hub.publish(roko_core::DashboardEvent::PlanStarted {
            plan_id: "plan-0".into(),
            tasks_total: 0,
        });
        let head = hub.cursor_snapshot().next_seq;

        let caught_up = hub.subscribe_events_from(head);
        assert!(!replay_requires_snapshot(
            head,
            caught_up.cursor.next_seq,
            &caught_up.replay,
            MAX_REPLAY_EVENTS,
        ));

        let ahead = hub.subscribe_events_from(head + 99);
        assert!(replay_requires_snapshot(
            head + 99,
            ahead.cursor.next_seq,
            &ahead.replay,
            MAX_REPLAY_EVENTS,
        ));
        let payload = gap_payload(head + 99, ahead.cursor);
        assert_eq!(
            payload.missed_events, head,
            "the client has none of this ring's events"
        );
    }

    /// PORTAL-05: a portal tab left open while `roko serve` restarts
    /// reconnects with the old serve's cursor, past the new hub's head. The
    /// stream opens with one gap frame holding the new serve's state, at its
    /// head, instead of streaming on from a state the client never had.
    #[tokio::test(start_paused = true)]
    async fn a_reconnect_from_past_the_head_opens_with_the_current_snapshot() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt as _;

        let (_dir, state) = test_state();
        state
            .state_hub
            .publish(roko_core::DashboardEvent::PlanStarted {
                plan_id: "plan-after-restart".into(),
                tasks_total: 1,
            });
        let head = state.state_hub.cursor_snapshot().next_seq;
        let app = crate::routes::build_router(
            Arc::clone(&state),
            &[],
            roko_core::config::ServeAuthConfig {
                enabled: false,
                ..roko_core::config::ServeAuthConfig::default()
            },
        );

        let response = app
            .oneshot(
                Request::get(format!("/api/events?lastEventId={}", head + 40))
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let frame = response
            .into_body()
            .frame()
            .await
            .expect("the stream stays open")
            .expect("a frame")
            .into_data()
            .expect("a data frame");
        let text = String::from_utf8(frame.to_vec()).expect("a UTF-8 frame");

        assert!(
            text.starts_with("event: gap\n"),
            "the stream opens with a gap frame, not: {text:?}"
        );
        assert!(
            text.contains(&format!("\nid: {}\n", head - 1)),
            "the gap frame is numbered at the hub's head: {text:?}"
        );
        let data = text
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .expect("a data line");
        let payload: serde_json::Value = serde_json::from_str(data).expect("JSON data");
        assert!(
            payload["snapshot"]["plans"]
                .get("plan-after-restart")
                .is_some(),
            "the gap frame holds the current state: {payload}"
        );
        assert_eq!(payload["last_materialized_seq"], head - 1);
        assert_eq!(payload["missed_events"], head);
    }

    #[test]
    fn oversized_replay_requires_snapshot_instead_of_truncation() {
        let hub = StateHub::new(MAX_REPLAY_EVENTS + 1);
        for index in 0..=MAX_REPLAY_EVENTS {
            hub.publish(roko_core::DashboardEvent::PlanStarted {
                plan_id: format!("plan-{index}"),
                tasks_total: 0,
            });
        }

        let subscription = hub.subscribe_events_from(0);
        assert_eq!(subscription.replay.len(), MAX_REPLAY_EVENTS + 1);
        assert!(replay_requires_snapshot(
            0,
            subscription.cursor.next_seq,
            &subscription.replay,
            MAX_REPLAY_EVENTS,
        ));
    }

    /// Verify that SSE, WS, and terminal streaming producers scrub secrets
    /// from textual payloads before sending them to clients.
    #[test]
    fn streaming_payloads_scrub_secrets() {
        let scrubber = LogScrubber::new();

        // SSE: dashboard_event scrubs secrets from serialized JSON.
        let envelope = Envelope {
            seq: 1,
            ts_millis: 0,
            cursor: None,
            payload: roko_core::DashboardEvent::Error {
                message: "key sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAAAAAA leaked".into(),
            },
        };
        let event = dashboard_event(envelope, &scrubber);
        // The Event doesn't expose its data directly, but we can check via
        // Debug output that the secret is not present.
        let rendered = format!("{event:?}");
        assert!(
            !rendered.contains("sk-ant-api03"),
            "SSE dashboard_event must scrub API keys: {rendered}"
        );
        assert!(
            rendered.contains("[REDACTED"),
            "SSE dashboard_event must contain redaction marker"
        );

        // SSE: gap_event scrubs secrets from gap payloads.
        let hub = StateHub::new(4);
        hub.publish(roko_core::DashboardEvent::Error {
            message: "token ghp_ABCDEFGHIJKLMNOPqrstuvwxyz1234567890 in gap".into(),
        });
        let cursor = hub.cursor_snapshot();
        let gap = gap_event(gap_payload(0, cursor), &scrubber);
        let gap_rendered = format!("{gap:?}");
        assert!(
            !gap_rendered.contains("ghp_"),
            "SSE gap_event must scrub GitHub tokens: {gap_rendered}"
        );
    }
}
