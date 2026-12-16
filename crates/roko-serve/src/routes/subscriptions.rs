//! The relay subscription consumer's status route, `GET /api/subscriptions/relay/status`.
//!
//! Subscriptions themselves are workspace config (`[[subscriptions]]` in `roko.toml`, or a file
//! under `.roko/subscriptions/`), loaded at startup into `AppState::subscriptions`; serve has no
//! route that edits them (find-83dd18). This route reports the parked `relay` feature's durable
//! consumer, and a build without the feature answers 501.

use std::sync::Arc;

use axum::routing::get;
use axum::{Json, Router};

use crate::state::AppState;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new().route(
        "/subscriptions/relay/status",
        get(relay_subscription_status),
    )
}

/// `GET /api/subscriptions/relay/status` — durable relay-consumer cursor and
/// reconciliation diagnostics. The parent API router applies normal read
/// authentication/scope enforcement when serve auth is enabled.
#[cfg(feature = "relay")]
async fn relay_subscription_status(
    axum::extract::State(state): axum::extract::State<Arc<AppState>>,
) -> Json<crate::subscription_relay::SubscriptionRelayStatus> {
    Json(state.subscription_relay.status().await)
}

/// `GET /api/subscriptions/relay/status` in a build without `relay`: no relay
/// consumer runs, so the route is parked like the relay proxy (gap-e7a3d4).
#[cfg(not(feature = "relay"))]
async fn relay_subscription_status() -> (axum::http::StatusCode, Json<serde_json::Value>) {
    super::chain_disabled::parked("the relay subscription consumer", "relay")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use roko_core::config::ApiKeyEntry;
    use roko_core::config::schema::RokoConfig;
    use tempfile::tempdir;
    use tower::ServiceExt;

    use super::*;
    use crate::deploy::create_backend;
    use crate::routes::{build_router, middleware};
    use crate::runtime::NoOpRuntime;

    #[tokio::test]
    async fn relay_status_route_uses_normal_api_authentication() {
        let dir = tempdir().expect("tempdir");
        let mut config = RokoConfig::default();
        config.serve.auth.enabled = true;
        config.serve.auth.api_keys = vec![ApiKeyEntry {
            name: "relay-reader".to_string(),
            key_hash: middleware::hash_api_key("relay-status-secret"),
            scope: "read".to_string(),
            created_at: "2026-08-16T00:00:00Z".to_string(),
            expires_at: None,
            last_used_at: None,
            previous_key_hashes: Vec::new(),
        }];
        let deploy_backend =
            Arc::from(create_backend("manual", None, None, None).expect("manual backend"));
        let state = Arc::new(
            AppState::new(
                dir.path().to_path_buf(),
                Arc::new(NoOpRuntime),
                config.clone(),
                deploy_backend,
            )
            .expect("app state"),
        );
        let app = build_router(Arc::clone(&state), &[], config.serve.auth.clone());

        let unauthenticated = app
            .clone()
            .oneshot(
                Request::get("/api/subscriptions/relay/status")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

        let authenticated = app
            .oneshot(
                Request::get("/api/subscriptions/relay/status")
                    .header("X-Api-Key", "relay-status-secret")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        // A build without `relay` parks the route behind the same authentication.
        let served = if cfg!(feature = "relay") {
            StatusCode::OK
        } else {
            StatusCode::NOT_IMPLEMENTED
        };
        assert_eq!(authenticated.status(), served);
    }

    /// gap-e7a3d4: a build without `relay` has no subscription relay. Its status
    /// route is parked like the relay proxy (501, naming the feature), and the
    /// OpenAPI document holds none of its schemas.
    #[cfg(not(feature = "relay"))]
    #[tokio::test]
    async fn default_build_has_no_subscription_relay() {
        let dir = tempdir().expect("tempdir");
        let mut config = RokoConfig::default();
        config.serve.auth.enabled = false;
        let deploy_backend =
            Arc::from(create_backend("manual", None, None, None).expect("manual backend"));
        let state = Arc::new(
            AppState::new(
                dir.path().to_path_buf(),
                Arc::new(NoOpRuntime),
                config.clone(),
                deploy_backend,
            )
            .expect("app state"),
        );
        let app = build_router(Arc::clone(&state), &[], config.serve.auth.clone());

        let status = app
            .clone()
            .oneshot(
                Request::get("/api/subscriptions/relay/status")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(status.status(), StatusCode::NOT_IMPLEMENTED);
        let body = axum::body::to_bytes(status.into_body(), usize::MAX)
            .await
            .expect("body");
        let parked: serde_json::Value = serde_json::from_slice(&body).expect("parked json");
        assert_eq!(parked["required_feature"], "relay");

        let doc = app
            .oneshot(
                Request::get("/api/openapi.json")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let body = axum::body::to_bytes(doc.into_body(), usize::MAX)
            .await
            .expect("body");
        let doc: serde_json::Value = serde_json::from_slice(&body).expect("openapi json");
        let schemas = &doc["components"]["schemas"];
        for name in [
            "SubscriptionRelayStatus",
            "ServeRelayConnectionStatus",
            "ReconciliationRecord",
            "RelayStreamBinding",
        ] {
            assert!(schemas.get(name).is_none(), "{name} without relay");
        }
        assert!(doc["paths"]["/subscriptions/relay/status"]["get"]["responses"]["501"].is_object());
    }
}
