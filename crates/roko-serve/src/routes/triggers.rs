//! The public webhook ingress of trigger bindings: `ANY /{*path}`.
//!
//! A webhook trigger binding (`.roko/triggers/<name>.toml`, written by `roko trigger create` and
//! loaded at startup) names a path; a request to it is authenticated as the binding says and
//! submitted to the trigger runtime. Any other GET or HEAD falls through to the embedded SPA.
//! Bindings are managed from the command line; serve has no route that edits or fires them
//! (find-83dd18).

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{Json, Router};
use serde_json::{Value, json};

use roko_core::trigger::{TriggerEvent, TriggerSource};

use crate::error::ApiError;
use crate::state::AppState;
use crate::trigger_runtime::{TriggerSubmitStatus, ensure_trigger_runtime, verify_webhook_auth};

/// Public dynamic webhook ingress. Static routes take precedence over this
/// catch-all; unmatched GET requests retain the embedded SPA fallback.
pub fn public_routes() -> Router<Arc<AppState>> {
    Router::new().route("/{*path}", any(webhook_or_spa))
}

fn submit_status_label(status: TriggerSubmitStatus) -> &'static str {
    match status {
        TriggerSubmitStatus::Started => "started",
        TriggerSubmitStatus::Queued => "queued",
        TriggerSubmitStatus::Suppressed => "suppressed",
    }
}

async fn webhook_or_spa(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let path = request.uri().path().to_string();
    let method = request.method().clone();
    let bindings = state.trigger_bindings.read().await;
    let path_binding = bindings.values().find(|binding| {
        matches!(&binding.kind, roko_core::trigger::TriggerKind::Webhook(config) if config.path == path)
    });
    let binding = path_binding.and_then(|binding| {
        let roko_core::trigger::TriggerKind::Webhook(config) = &binding.kind else {
            return None;
        };
        config
            .method
            .as_ref()
            .is_none_or(|expected| expected.eq_ignore_ascii_case(method.as_str()))
            .then(|| binding.clone())
    });
    let path_exists = path_binding.is_some();
    drop(bindings);

    let Some(binding) = binding else {
        if path_exists {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        if method == Method::GET || method == Method::HEAD {
            return crate::showcase_or_spa_fallback(&state, request).await;
        }
        return StatusCode::NOT_FOUND.into_response();
    };
    if !binding.enabled {
        return ApiError::not_found("webhook trigger is disabled").into_response();
    }

    let client_identity = request
        .extensions()
        .get::<crate::trigger_tls::VerifiedClientIdentity>()
        .cloned();
    let headers = request.headers().clone();
    let body = match to_bytes(request.into_body(), 10 * 1024 * 1024).await {
        Ok(body) => body,
        Err(error) => {
            return ApiError::bad_request(format!("read webhook body: {error}")).into_response();
        }
    };
    let runtime = ensure_trigger_runtime(&state).await;
    if let Err(error) =
        verify_webhook_auth(&state, &binding, &headers, &body, client_identity.as_ref())
    {
        runtime
            .record_source_error(
                binding.name.clone(),
                json!({"phase": "authentication", "error": error.to_string()}),
            )
            .await;
        return ApiError::unauthorized("webhook authentication failed").into_response();
    }

    let payload = serde_json::from_slice(&body).unwrap_or_else(|_| {
        String::from_utf8(body.to_vec()).map_or_else(
            |_| {
                json!({
                    "base64": base64::Engine::encode(
                        &base64::engine::general_purpose::STANDARD,
                        &body,
                    ),
                })
            },
            Value::String,
        )
    });
    let mut selected_headers: BTreeMap<String, String> = headers
        .iter()
        .filter(|(name, _)| {
            matches!(
                name.as_str(),
                "content-type" | "user-agent" | "x-request-id" | "x-github-event"
            )
        })
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.to_string(), value.to_string()))
        })
        .collect();
    if let Some(identity) = client_identity {
        selected_headers.insert(
            "tls-client-certificate-sha256".to_string(),
            identity.certificate_sha256,
        );
    }
    let mut event = TriggerEvent::new(
        binding.name.clone(),
        payload,
        TriggerSource::Webhook {
            method: method.to_string(),
            path,
            headers: selected_headers,
        },
        uuid::Uuid::new_v4().to_string(),
    );
    if let Some(space_id) = &binding.space {
        event = event.with_space(space_id.clone());
    }
    match runtime.submit(event.clone()).await {
        Ok(status) => (
            StatusCode::ACCEPTED,
            Json(json!({
                "trigger_name": binding.name,
                "status": submit_status_label(status),
                "event": event,
            })),
        )
            .into_response(),
        Err(error) => ApiError::internal(error.to_string()).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use axum::body::Body;
    use axum::http::Request;
    use roko_core::config::schema::RokoConfig;
    use roko_core::trigger::TriggerBinding;
    use tower::ServiceExt;

    use crate::deploy::create_backend;
    use crate::runtime::NoOpRuntime;

    fn test_state(workdir: std::path::PathBuf) -> Arc<AppState> {
        let deploy_backend =
            Arc::from(create_backend("manual", None, None, None).expect("manual backend"));
        Arc::new(
            AppState::new(
                workdir,
                Arc::new(NoOpRuntime),
                RokoConfig::default(),
                deploy_backend,
            )
            .expect("AppState::new"),
        )
    }

    #[tokio::test]
    async fn dynamic_webhook_authenticates_and_submits_to_runtime() {
        use roko_core::trigger::{SecretRef, TriggerAuth, TriggerKind, WebhookTrigger};

        let dir = tempfile::tempdir().expect("tempdir");
        let layout = roko_fs::RokoLayout::for_project(dir.path());
        std::fs::create_dir_all(layout.root()).unwrap();
        std::fs::write(layout.root().join("webhook-secret"), "expected-token\n").unwrap();
        let mut binding = TriggerBinding::new(
            "incoming",
            TriggerKind::Webhook(WebhookTrigger {
                method: Some("POST".to_string()),
                path: "/hook/incoming".to_string(),
            }),
            "graphs/incoming.toml",
        );
        binding.auth = Some(TriggerAuth::BearerToken {
            secret: SecretRef::File {
                path: std::path::PathBuf::from(".roko/webhook-secret"),
            },
        });
        binding
            .save_to_file(&layout.triggers_dir().join("incoming.toml"))
            .unwrap();
        let state = test_state(dir.path().to_path_buf());
        let app = public_routes().with_state(Arc::clone(&state));

        let rejected = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/hook/incoming")
                    .header("authorization", "Bearer wrong-token")
                    .body(Body::from(r#"{"event":"push"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);

        let accepted = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/hook/incoming")
                    .header("authorization", "Bearer expected-token")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"event":"push"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(accepted.status(), StatusCode::ACCEPTED);
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let events = layout.triggers_dir().join("events");
            while !events.is_dir()
                || std::fs::read_dir(&events)
                    .map(|entries| entries.count() == 0)
                    .unwrap_or(true)
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("webhook event persisted");
        state.cancel.cancel();
    }

    #[tokio::test]
    async fn mutual_tls_webhook_requires_transport_verified_identity() {
        use roko_core::trigger::{SecretRef, TriggerAuth, TriggerKind, WebhookTrigger};

        let dir = tempfile::tempdir().expect("tempdir");
        let layout = roko_fs::RokoLayout::for_project(dir.path());
        let mut binding = TriggerBinding::new(
            "mtls-incoming",
            TriggerKind::Webhook(WebhookTrigger {
                method: Some("POST".to_string()),
                path: "/hook/mtls".to_string(),
            }),
            "graphs/incoming.toml",
        );
        binding.auth = Some(TriggerAuth::MutualTls {
            cert: "server.pem".into(),
            key: SecretRef::File {
                path: "server.key".into(),
            },
            client_ca: "client-ca.pem".into(),
        });
        binding
            .save_to_file(&layout.triggers_dir().join("mtls-incoming.toml"))
            .unwrap();
        let state = test_state(dir.path().to_path_buf());
        let app = public_routes().with_state(Arc::clone(&state));

        let unauthenticated = Request::builder()
            .method("POST")
            .uri("/hook/mtls")
            .body(Body::from("{}"))
            .unwrap();
        assert_eq!(
            app.clone().oneshot(unauthenticated).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        let mut authenticated = Request::builder()
            .method("POST")
            .uri("/hook/mtls")
            .body(Body::from("{}"))
            .unwrap();
        authenticated
            .extensions_mut()
            .insert(crate::trigger_tls::VerifiedClientIdentity {
                certificate_sha256: "transport-verified".to_string(),
            });
        assert_eq!(
            app.oneshot(authenticated).await.unwrap().status(),
            StatusCode::ACCEPTED
        );
        state.cancel.cancel();
    }
}
