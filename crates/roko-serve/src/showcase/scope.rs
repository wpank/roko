//! What a showcase session may reach (S11 §4.2): a default-deny allowlist, checked before any
//! scope rule.
//!
//! A passphrase is shared and may be forwarded, so its sessions reach only the showcase: GET and
//! HEAD on `/api/showcase/**` except `/api/showcase/admin/**`, and the session endpoint. The live
//! actions of S10 §5.3 (`LIVE_POSTS`) stay closed to a session, whatever `[showcase]
//! live_enabled` says, until the live run route holds the caps (`LIVE_POSTS_OPEN`). Anything
//! else answers `403 forbidden_for_session`.

use axum::http::Method;

/// Whether a session may post the [`LIVE_POSTS`] while `[showcase] live_enabled` is on: not yet.
///
/// The showcase has no live run route (backlog task 9357, held) to hold `[showcase.caps]`, so a
/// visitor's live action would run uncapped (gap-62db53, Will's caps decision on CORE-16). Serve
/// refuses `live_enabled = true` at startup (`validate_showcase_mode`), but it reads its config
/// on every request, and a reload can turn the key on (SR2-09): so the refusal is this constant,
/// not the config. The route 9357 builds enforces the caps and opens the posts.
const LIVE_POSTS_OPEN: bool = false;

/// Whether the live slices are in force.
///
/// They are when `[showcase] live_enabled` is on and the live posts are open
/// ([`LIVE_POSTS_OPEN`]), which they are not yet. What a session may post
/// ([`session_may_access`]) and what the manifest reports as `live_enabled` both go by this, so
/// the showcase never offers a live control that would be refused.
#[must_use]
pub const fn live_in_force(live_enabled: bool) -> bool {
    LIVE_POSTS_OPEN && live_enabled
}

/// The live actions a session may post once they are open ([`LIVE_POSTS_OPEN`]) and the live
/// slices are on (S10 §5.3); a `*` segment matches any one segment.
const LIVE_POSTS: [&str; 6] = [
    "/showcase/runs",
    "/showcase/runs/*/cancel",
    "/showcase/m4/audits/draw",
    "/showcase/m1/disturbances",
    "/showcase/m2/loops/*/break",
    "/showcase/p1/spec-duel",
];

/// Whether a `showcase` session may make the request `method path`.
///
/// `path` may carry the `/api` prefix or not: the API router's middleware sees it stripped.
pub fn session_may_access(method: &Method, path: &str, live_enabled: bool) -> bool {
    let path = path
        .strip_prefix("/api")
        .filter(|rest| rest.starts_with('/'))
        .unwrap_or(path);
    if path.split('/').any(|segment| segment == "..") {
        return false;
    }
    if path == "/auth/session" {
        return matches!(
            *method,
            Method::GET | Method::HEAD | Method::POST | Method::DELETE
        );
    }
    let showcase = path == "/showcase" || path.starts_with("/showcase/");
    let admin = path == "/showcase/admin" || path.starts_with("/showcase/admin/");
    if !showcase || admin {
        return false;
    }
    if matches!(*method, Method::GET | Method::HEAD) {
        return true;
    }
    live_in_force(live_enabled) && *method == Method::POST && is_live_post(path)
}

/// Whether `path` is one of the live actions.
fn is_live_post(path: &str) -> bool {
    LIVE_POSTS.iter().any(|pattern| {
        let mut segments = path.split('/');
        pattern.split('/').all(|want| {
            segments
                .next()
                .is_some_and(|got| want == "*" || want == got)
        }) && segments.next().is_none()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn showcase_scope_allowlist_is_default_deny() {
        let allowed = [
            (Method::GET, "/api/showcase/manifest"),
            (Method::GET, "/showcase/p1/head-to-head"),
            (
                Method::HEAD,
                "/showcase/bundles/b-1/files/data/metrics.jsonl",
            ),
            (Method::GET, "/api/showcase/stream"),
            (Method::DELETE, "/api/auth/session"),
        ];
        for (method, path) in allowed {
            assert!(session_may_access(&method, path, false), "{method} {path}");
        }
        let refused = [
            (Method::GET, "/api/config"),
            (Method::GET, "/secrets"),
            (Method::POST, "/run"),
            (Method::GET, "/api/showcase/admin/bundles/reload"),
            (Method::POST, "/showcase/admin/login-unlock"),
            (Method::POST, "/showcase/runs"),
            (Method::GET, "/showcase/../config"),
            (Method::GET, "/apishowcase/manifest"),
            (Method::GET, "/ws/terminal/x"),
        ];
        for (method, path) in refused {
            assert!(!session_may_access(&method, path, false), "{method} {path}");
        }
    }

    /// SR2-09: a session may not post a live action whatever `live_enabled`
    /// says, until the live run route holds the caps (gap-62db53).
    #[test]
    fn live_posts_stay_closed_whatever_live_enabled_says() {
        let concrete = [
            "/api/showcase/runs",
            "/showcase/runs/sr-1/cancel",
            "/showcase/m4/audits/draw",
            "/showcase/m1/disturbances",
            "/api/showcase/m2/loops/L-know/break",
            "/showcase/p1/spec-duel",
        ];
        for path in concrete {
            let path = path.strip_prefix("/api").unwrap_or(path);
            assert!(is_live_post(path), "{path} is one of LIVE_POSTS");
            for live_enabled in [false, true] {
                assert!(
                    !session_may_access(&Method::POST, path, live_enabled),
                    "{path}, live_enabled = {live_enabled}"
                );
            }
        }
        assert!(!is_live_post("/showcase/runs/sr-1/cancel/x"));
        assert!(!session_may_access(&Method::DELETE, "/showcase/runs", true));
        assert!(session_may_access(&Method::GET, "/showcase/runs", true));
    }
}
