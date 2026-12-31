//! What serve does about web browsers: which requests a web page may make
//! ([`guard`]), and the headers every answer carries ([`security_headers`]).
//!
//! **The guard** (bug-8f82f7). Serve's state-bearing routes (`/api`, `/mcp`,
//! the event and terminal sockets, the relay) answer whether or not
//! `[serve.auth]` is on, and two attacks let a web page drive them through
//! its visitor's browser without any credential:
//!
//! - cross-site request forgery: any page can send a "simple" request (a
//!   POST with a form content type, or with no body) or open a WebSocket to
//!   `http://127.0.0.1:6677`; CORS only keeps it from reading the answer;
//! - DNS rebinding: a page on `evil.example` points its own name at
//!   127.0.0.1, and the browser then treats serve as `evil.example` itself,
//!   same origin, which it may read as well.
//!
//! The guard refuses (403) a request whose `Host` is not a name this server
//! answers to, and a write or socket upgrade whose `Origin` is a page it does
//! not trust; [`BrowserGuard`] holds the rule, which `/mcp` shares with the
//! API. A client outside a browser (the Hermes plugin, `roko login`, the CLI)
//! sends no `Origin` and uses the `127.0.0.1` address `serve.json` gives, so
//! it passes. With auth on, the guard runs before any credential is read,
//! and the session cookie keeps its own stricter rule (`Origin` equal to
//! `Host`, `middleware::check_cookie_same_origin`). Showcase mode does not
//! install it: a public showcase checks its one public origin and a CSRF
//! header itself (S11 §4.3). `/health` answers any name, since a platform's
//! health check sends its own, but says which server answers only to a
//! request the `Host` rule accepts ([`BrowserGuard::names_this_server`],
//! bug-09d0f7): a rebinding page would read the project's path and PID.
//!
//! **The headers** (bug-d2f44b), on every answer serve gives:
//! `X-Frame-Options: DENY` and `frame-ancestors 'none'`, since a page on
//! another localhost port is same-site with the portal, gets its cookie and
//! could otherwise frame it to steal a click on Run or Approve;
//! `X-Content-Type-Options: nosniff`; `Referrer-Policy: no-referrer`; and a
//! `Content-Security-Policy`: the portal's ([`portal_csp`]), the demo app's
//! ([`DEMO_CSP`]) or, for the rest (the API's JSON, the share page, errors),
//! [`DEFAULT_CSP`], under which a document runs nothing and loads nothing.

use std::net::IpAddr;
use std::sync::{Arc, OnceLock};

use axum::extract::{Request, State};
use axum::http::header::{
    CONTENT_SECURITY_POLICY, HOST, ORIGIN, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::uri::Authority;
use axum::http::{HeaderMap, HeaderValue, Method, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use roko_core::config::ServerConfig;
use sha2::{Digest, Sha256};

use super::middleware::{is_local_origin, is_websocket_upgrade};
use crate::error::ApiError;

// ── The guard ────────────────────────────────────────────────────────────────

/// Which `Host` and `Origin` serve's state-bearing routes accept, built once
/// from the config the server started with, as the CORS layer is.
///
/// - `Host`, on every request: `localhost`, a name under `.localhost`, an IP
///   address, the bind address, or a name `[server] allowed_hosts` lists. A
///   DNS-rebinding page sends its own name, never one of these, and an IP
///   address cannot be rebound. A request with no `Host` passes: a browser
///   always sends one.
/// - `Origin`, on a request that is not GET, HEAD or OPTIONS and on a
///   WebSocket upgrade: absent passes (a client outside a browser); else a
///   loopback origin on any port (the portal, `next dev`, a dev server), the
///   request's own origin, a page on a name `allowed_hosts` lists, or an
///   origin `[server] cors_origins` lists: the origins CORS lets read the API
///   may also write to it, and with `unsafe_public_cors` and no
///   `cors_origins`, any may. `null` (a sandboxed frame) never passes.
#[derive(Debug, Clone, Default)]
pub(crate) struct BrowserGuard {
    /// `[server] allowed_hosts`, and the bind address when it is a name, as
    /// [`host_name`] gives them.
    names: Vec<String>,
    /// `[server] cors_origins`.
    cors_origins: Vec<String>,
    /// `[server] unsafe_public_cors` with no `cors_origins`.
    any_origin: bool,
}

impl BrowserGuard {
    /// The guard of a server started with `server`, whose CORS layer allows
    /// `cors_origins`.
    pub(crate) fn new(server: &ServerConfig, cors_origins: &[String]) -> Self {
        let bind = host_name(&server.bind);
        let bind_is_name = bind.parse::<IpAddr>().is_err();
        let names = server
            .allowed_hosts
            .iter()
            .map(|name| host_name(name))
            .chain(bind_is_name.then_some(bind))
            .collect();
        Self {
            names,
            cors_origins: cors_origins.to_vec(),
            any_origin: server.unsafe_public_cors && cors_origins.is_empty(),
        }
    }

    /// Why the guard refuses a request with `method`, `headers` and `uri`, or
    /// `None` when it may go on.
    fn refusal(&self, method: &Method, headers: &HeaderMap, uri: &Uri) -> Option<String> {
        let Ok(host) = request_host(headers, uri) else {
            return Some("the request's Host is not readable".to_string());
        };
        if let Some(host) = host
            && !self.host_allowed(host)
        {
            return Some(format!(
                "this roko serve does not answer to {host:?}; if that is one of its names, list it \
                 in [server] allowed_hosts"
            ));
        }
        let writes = !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
            || is_websocket_upgrade(headers);
        if writes
            && let Some(origin) = headers.get(ORIGIN)
            && !self.origin_allowed(origin, host)
        {
            let origin = origin.to_str().unwrap_or("an unreadable origin");
            return Some(format!(
                "a web page on {origin:?} may not change anything on this roko serve or open its \
                 sockets"
            ));
        }
        None
    }

    /// Whether a request with `headers` and `uri` reached this server by one
    /// of its names: the `Host` rule alone, which `/health` applies before it
    /// says which server answers (bug-09d0f7).
    pub(crate) fn names_this_server(&self, headers: &HeaderMap, uri: &Uri) -> bool {
        request_host(headers, uri).is_ok_and(|host| host.is_none_or(|host| self.host_allowed(host)))
    }

    /// Whether `host`, a `Host` header, names this server.
    fn host_allowed(&self, host: &str) -> bool {
        let name = host_name(host);
        name.parse::<IpAddr>().is_ok()
            || name == "localhost"
            || name.ends_with(".localhost")
            || self.names.contains(&name)
    }

    /// Whether a page on `origin` may write to this server, reached as `host`.
    fn origin_allowed(&self, origin: &HeaderValue, host: Option<&str>) -> bool {
        let Ok(origin) = origin.to_str() else {
            return false;
        };
        if origin == "null" {
            return false;
        }
        if self.any_origin
            || is_local_origin(origin)
            || self.cors_origins.iter().any(|listed| listed == origin)
        {
            return true;
        }
        let Some(authority) = origin
            .parse::<Uri>()
            .ok()
            .and_then(|uri| uri.authority().cloned())
        else {
            return false;
        };
        host.is_some_and(|host| authority.as_str().eq_ignore_ascii_case(host))
            || self.names.contains(&host_name(authority.host()))
    }
}

/// The name a request reached the server by: its `Host`, else its URI's
/// authority (an HTTP/2 request's); `None` when it gives neither, `Err` when
/// its `Host` is not readable.
fn request_host<'a>(headers: &'a HeaderMap, uri: &'a Uri) -> Result<Option<&'a str>, ()> {
    match headers.get(HOST) {
        Some(value) => value.to_str().map(Some).map_err(drop),
        None => Ok(uri.authority().map(Authority::as_str)),
    }
}

/// The host part of `value` (a `Host` header, an origin's authority or a
/// configured name, with or without a port), lowercased, with no brackets
/// around an IPv6 address and no trailing dot.
fn host_name(value: &str) -> String {
    let host = value.parse::<Authority>().map_or_else(
        |_| value.to_string(),
        |authority| authority.host().to_string(),
    );
    let host = host
        .strip_prefix('[')
        .and_then(|bare| bare.strip_suffix(']'))
        .unwrap_or(&host);
    host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase()
}

/// Says once that `[server] allowed_hosts` is empty while the server listens
/// beyond this machine: a client that reaches it by a name (a reverse proxy,
/// a platform's domain) is refused until that name is listed.
pub(crate) fn warn_if_names_unlisted(server: &ServerConfig) {
    static WARNED: OnceLock<()> = OnceLock::new();
    if super::bind_is_loopback(&server.bind) || !server.allowed_hosts.is_empty() {
        return;
    }
    if WARNED.set(()).is_ok() {
        tracing::warn!(
            bind = %server.bind,
            "roko serve listens beyond this machine and [server] allowed_hosts is empty: /api, \
             /mcp and the sockets refuse a request that reaches it by a name other than \
             localhost (an IP address works); list the names it is reached by"
        );
    }
}

/// The guard as a layer: answers 403 to a request [`BrowserGuard`] refuses,
/// before anything else sees it.
pub(crate) async fn guard(
    State(guard): State<Arc<BrowserGuard>>,
    req: Request,
    next: Next,
) -> Response {
    if let Some(reason) = guard.refusal(req.method(), req.headers(), req.uri()) {
        tracing::warn!(
            method = %req.method(),
            path = req.uri().path(),
            %reason,
            "refused a request by its Host or Origin"
        );
        return ApiError::forbidden(reason).into_response();
    }
    next.run(req).await
}

// ── The headers ──────────────────────────────────────────────────────────────

/// The content security policy of every answer that sets none of its own:
/// the API's JSON, the share page (`/runs/{id}`), errors. A document under it
/// runs no script and loads nothing; the share page's inline styles still
/// apply.
pub(crate) const DEFAULT_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; \
                                      frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

/// The demo app's policy (`/demo`, the public showcase), which names what the
/// app loads and no more (gap-4c2e56): scripts from serve only (its Vite
/// build inlines none); stylesheets from serve, from the two font CDNs its
/// `index.html` links (Google Fonts, Fontshare) and inline, since components
/// render `<style>` elements; fonts from those CDNs' font hosts; and `data:`
/// images (its grain texture). Nothing frames it.
pub(crate) const DEMO_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' \
                                   'unsafe-inline' https://fonts.googleapis.com \
                                   https://api.fontshare.com; font-src https://fonts.gstatic.com \
                                   https://cdn.fontshare.com; img-src 'self' data:; object-src \
                                   'none'; base-uri 'none'; form-action 'self'; frame-ancestors \
                                   'none'";

/// The portal's policy for its HTML document `html`: everything from serve's
/// own origin, and scripts also by the hash of each inline script in `html`
/// (the static export inlines Next.js's hydration data and the theme script
/// that runs before the first paint); never `'unsafe-inline'` for scripts.
/// Inline styles are allowed, since a component renders a `<style>` element,
/// and they run no code.
pub(crate) fn portal_csp(html: &[u8]) -> String {
    let mut scripts = String::from("'self'");
    for hash in std::str::from_utf8(html)
        .map(inline_script_hashes)
        .unwrap_or_default()
    {
        if !scripts.contains(&hash) {
            scripts.push(' ');
            scripts.push_str(&hash);
        }
    }
    format!(
        "default-src 'self'; script-src {scripts}; style-src 'self' 'unsafe-inline'; img-src \
         'self' data:; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors \
         'none'"
    )
}

/// The CSP source (`'sha256-…'`) of each inline script in `html`, in
/// document order: the base64 SHA-256 of the script's text as a browser
/// hashes it, with its line breaks normalized to `\n` as the HTML parser
/// does. A `<script>` with a `src` loads from that URL instead.
fn inline_script_hashes(html: &str) -> Vec<String> {
    // ASCII lowercasing keeps every byte offset, so positions found in
    // `lower` slice `html` too.
    let lower = html.to_ascii_lowercase();
    let mut hashes = Vec::new();
    let mut at = 0;
    while let Some(found) = lower[at..].find("<script") {
        let attributes = at + found + "<script".len();
        at = attributes;
        // `<scripts>` or `<script-x>` is another element.
        match lower.as_bytes().get(attributes) {
            Some(b'>' | b'/') => {}
            Some(byte) if byte.is_ascii_whitespace() => {}
            Some(_) => continue,
            None => break,
        }
        let Some((names, tag_end)) = start_tag(&lower[attributes..]) else {
            break;
        };
        let text_start = attributes + tag_end + 1;
        let Some(text_len) = lower[text_start..].find("</script") else {
            break;
        };
        if !names.contains(&"src") {
            let text = html[text_start..text_start + text_len]
                .replace("\r\n", "\n")
                .replace('\r', "\n");
            let digest = Sha256::digest(text.as_bytes());
            let digest = base64::engine::general_purpose::STANDARD.encode(digest);
            hashes.push(format!("'sha256-{digest}'"));
        }
        at = text_start + text_len;
    }
    hashes
}

/// The attribute names of the start tag whose attributes begin `rest` (in
/// lowercase), and the index of the `>` that ends it; `None` when the tag
/// never ends. A quoted value may hold `>`.
fn start_tag(rest: &str) -> Option<(Vec<&str>, usize)> {
    let bytes = rest.as_bytes();
    let mut names = Vec::new();
    let mut i = 0;
    loop {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        match bytes.get(i) {
            None => return None,
            Some(b'>') => return Some((names, i)),
            Some(_) => {}
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'/' | b'>' | b'=')
        {
            i += 1;
        }
        names.push(&rest[name_start..i]);
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) != Some(&b'=') {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        match bytes.get(i) {
            Some(&quote @ (b'"' | b'\'')) => {
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                i += 1;
            }
            _ => {
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
            }
        }
    }
}

/// Adds the security headers to every answer: no framing, no sniffing, no
/// referrer, and [`DEFAULT_CSP`] when the answer set no policy of its own.
pub(crate) async fn security_headers(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers
        .entry(CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(DEFAULT_CSP));
    response
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use axum::body::Body;
    use axum::http::StatusCode;
    use roko_core::config::ServeAuthConfig;
    use roko_core::config::schema::RokoConfig;
    use tower::ServiceExt as _;

    use crate::runtime::NoOpRuntime;
    use crate::state::AppState;

    const ADMIN_KEY: &str = "browser-guard-admin-key";
    const TOOLS_LIST: &str = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    const EVIL: &str = "https://evil.test";

    /// The router serve runs, over a fresh workspace with `config`.
    fn serve_router(config: RokoConfig) -> (tempfile::TempDir, axum::Router) {
        let dir = tempfile::tempdir().expect("tempdir");
        let deploy_backend = Arc::from(
            crate::deploy::create_backend("manual", None, None, None).expect("manual backend"),
        );
        let auth = config.serve.auth.clone();
        let cors_origins = config.server.cors_origins.clone();
        let unsafe_public_cors = config.server.unsafe_public_cors;
        let state = Arc::new(
            AppState::new(
                dir.path().to_path_buf(),
                Arc::new(NoOpRuntime),
                config,
                deploy_backend,
            )
            .expect("AppState::new"),
        );
        let router = crate::build_server_router(state, &cors_origins, unsafe_public_cors, auth);
        (dir, router)
    }

    fn auth_off() -> RokoConfig {
        let mut config = RokoConfig::default();
        config.serve.auth.enabled = false;
        config
    }

    fn auth_on() -> RokoConfig {
        let mut config = RokoConfig::default();
        config.serve.auth = ServeAuthConfig {
            enabled: true,
            api_key: ADMIN_KEY.into(),
            ..ServeAuthConfig::default()
        };
        config
    }

    /// `method uri` with `headers` (and `body`, as JSON, when not empty): the
    /// answer's status and headers.
    async fn send(
        router: &axum::Router,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (StatusCode, HeaderMap) {
        let mut request = axum::http::Request::builder().method(method).uri(uri);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if !body.is_empty() {
            request = request.header("content-type", "application/json");
        }
        let request = request.body(Body::from(body.to_string())).expect("request");
        let response = router.clone().oneshot(request).await.expect("response");
        (response.status(), response.headers().clone())
    }

    async fn status(
        router: &axum::Router,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> StatusCode {
        send(router, method, uri, headers, "").await.0
    }

    /// The headers of a WebSocket handshake with `/ws`, from a page on `origin`.
    fn upgrade(origin: &'static str) -> [(&'static str, &'static str); 6] {
        [
            ("host", "127.0.0.1:6677"),
            ("origin", origin),
            ("connection", "upgrade"),
            ("upgrade", "websocket"),
            ("sec-websocket-version", "13"),
            ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
        ]
    }

    // ── The rule ─────────────────────────────────────────────────────────────

    #[test]
    fn host_rule_accepts_this_machine_and_listed_names_only() {
        let guard = BrowserGuard::default();
        for host in [
            "127.0.0.1:6677",
            "localhost",
            "LOCALHOST:6677",
            "localhost.:6677",
            "app.localhost:3000",
            "[::1]:6677",
            "10.0.0.5:6677",
            "0.0.0.0:6677",
        ] {
            assert!(guard.host_allowed(host), "{host}");
        }
        for host in [
            "evil.test",
            "evil.test:6677",
            "127.0.0.1.evil.test",
            "localhost.evil.test:6677",
            "",
        ] {
            assert!(!guard.host_allowed(host), "{host}");
        }

        let server = ServerConfig {
            bind: "devbox.local".into(),
            allowed_hosts: vec!["Roko.Example.com.".into(), "proxy.example.com:8443".into()],
            ..ServerConfig::default()
        };
        let guard = BrowserGuard::new(&server, &[]);
        for host in [
            "roko.example.com",
            "ROKO.EXAMPLE.COM:443",
            "proxy.example.com",
            "devbox.local:6677",
        ] {
            assert!(guard.host_allowed(host), "{host}");
        }
        assert!(!guard.host_allowed("example.com"));
    }

    /// Loading keeps only the keys the config's schema tree knows, so a name
    /// listed in roko.toml must survive a load to reach the guard.
    #[test]
    fn a_name_listed_in_roko_toml_reaches_the_guard() {
        use roko_core::config::loader::{LoadOptions, load_config_file};
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("roko.toml");
        std::fs::write(
            &path,
            "schema_version = 2\nconfig_version = 2\n\n[server]\nallowed_hosts = [\"roko.example.com\"]\n",
        )
        .expect("write roko.toml");
        let options = LoadOptions {
            merge_global: false,
            apply_env_overrides: false,
            apply_hierarchical_env: false,
            strict_validation: false,
        };
        let config = load_config_file(&path, &options).expect("load roko.toml");
        assert_eq!(config.server.allowed_hosts, ["roko.example.com"]);
        let guard = BrowserGuard::new(&config.server, &[]);
        assert!(guard.host_allowed("roko.example.com:443"));
    }

    #[test]
    fn origin_rule_accepts_loopback_own_listed_and_cors_origins() {
        let allowed = |guard: &BrowserGuard, origin: &str, host: Option<&str>| {
            guard.origin_allowed(&HeaderValue::from_str(origin).expect("origin"), host)
        };
        let guard = BrowserGuard::default();
        for origin in [
            "http://localhost:3000",
            "http://127.0.0.1:6677",
            "https://[::1]:8443",
        ] {
            assert!(allowed(&guard, origin, None), "{origin}");
        }
        // A page on another machine, even one on this server's own network.
        for origin in [
            "null",
            EVIL,
            "http://192.168.1.50:8080",
            "http://evil.test:6677",
        ] {
            assert!(!allowed(&guard, origin, Some("127.0.0.1:6677")), "{origin}");
        }
        // A page this server served itself, by its address.
        assert!(allowed(
            &guard,
            "http://192.168.1.5:6677",
            Some("192.168.1.5:6677")
        ));
        assert!(!allowed(
            &guard,
            "http://192.168.1.5:8080",
            Some("192.168.1.5:6677")
        ));

        let server = ServerConfig {
            allowed_hosts: vec!["roko.example.com".into()],
            ..ServerConfig::default()
        };
        let cors = ["https://app.example.com".to_string()];
        let guard = BrowserGuard::new(&server, &cors);
        assert!(allowed(
            &guard,
            "https://roko.example.com",
            Some("127.0.0.1:6677")
        ));
        assert!(allowed(&guard, "https://app.example.com", None));
        assert!(!allowed(&guard, "https://app.example.com.evil.test", None));

        // `unsafe_public_cors` lets any page call, as it lets any page read,
        // but never a sandboxed frame; listed origins override it, as for CORS.
        let open = ServerConfig {
            unsafe_public_cors: true,
            ..ServerConfig::default()
        };
        let guard = BrowserGuard::new(&open, &[]);
        assert!(allowed(&guard, EVIL, None));
        assert!(!allowed(&guard, "null", None));
        let guard = BrowserGuard::new(&open, &cors);
        assert!(!allowed(&guard, EVIL, None));
    }

    #[test]
    fn inline_scripts_hash_as_a_browser_does() {
        let alert = "'sha256-bhHHL3z2vDgxUt0W3dWQOrprscmda2Y5pLsLg4GF+pI='";
        let cases: [(&str, Vec<&str>); 9] = [
            ("<script>alert(1)</script>", vec![alert]),
            ("<SCRIPT type=\"module\">alert(1)</SCRIPT>", vec![alert]),
            ("<script src=\"/a.js\" async=\"\"></script>", vec![]),
            ("<script async src=/b.js></script>", vec![]),
            ("<script data-src=\"x\">alert(1)</script>", vec![alert]),
            ("<script title=\"a>b\">alert(1)</script>", vec![alert]),
            ("<scripts>alert(1)</scripts><noscript>x</noscript>", vec![]),
            // The HTML parser turns CR LF into LF before the script runs.
            (
                "<script>a\r\nb</script>",
                vec!["'sha256-fhj3NzEbLcOy8mndeDlrA1HxT7Zu+oefdoyyMYGIPHg='"],
            ),
            (
                "<script></script><script src=x></script>",
                vec!["'sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU='"],
            ),
        ];
        for (html, expected) in cases {
            assert_eq!(inline_script_hashes(html), expected, "{html}");
        }
    }

    /// The portal's theme script (`apps/portal/src/lib/theme.ts`), and the
    /// hash its policy allows, worked out apart from this code.
    #[test]
    fn the_portal_policy_allows_its_inline_scripts_by_hash_only() {
        let html = concat!(
            "<!DOCTYPE html><html><head><script src=\"/_next/static/chunks/main.js\" ",
            "async=\"\"></script><script>try{var t=localStorage.getItem(\"roko.theme\");",
            "if(t===\"light\"||t===\"dark\")document.documentElement.setAttribute(",
            "\"data-theme\",t)}catch(e){}</script></head></html>"
        );
        assert_eq!(
            portal_csp(html.as_bytes()),
            "default-src 'self'; script-src 'self' \
             'sha256-HacTfWpGK5FpiV1IkLxBE8df6BE24Fy2vrxidz/ySSg='; style-src 'self' \
             'unsafe-inline'; img-src 'self' data:; object-src 'none'; base-uri 'none'; \
             form-action 'self'; frame-ancestors 'none'"
        );
    }

    /// Each host the demo app's `index.html` links a stylesheet from, with
    /// the host that stylesheet loads its fonts from, as a browser fetching
    /// them finds (gap-4c2e56): Google Fonts, and Fontshare (General Sans).
    const DEMO_FONT_CDNS: [(&str, &str); 2] = [
        ("https://fonts.googleapis.com", "https://fonts.gstatic.com"),
        ("https://api.fontshare.com", "https://cdn.fontshare.com"),
    ];

    /// The value of each `name` attribute of the `tag` start tags in `html`,
    /// in document order (enough for the demo app's own `index.html`).
    fn attribute_values<'a>(
        html: &'a str,
        tag: &str,
        name: &str,
    ) -> Vec<(&'a str, Option<&'a str>)> {
        let attribute = format!(" {name}=\"");
        html.split(&format!("<{tag}"))
            .skip(1)
            .map(|rest| {
                let tag = &rest[..rest.find('>').unwrap_or(rest.len())];
                let value = tag.find(&attribute).and_then(|at| {
                    let value = &tag[at + attribute.len()..];
                    value.find('"').map(|end| &value[..end])
                });
                (tag, value)
            })
            .collect()
    }

    /// gap-4c2e56: the demo app's policy lets it load what it loads and no
    /// more: its own scripts only, its stylesheets from serve and from each
    /// CDN its `index.html` links, those stylesheets' fonts, its inline
    /// styles (components render `<style>` elements) and the `data:` image
    /// of its grain. Its answers under `/demo` carry the policy, and its
    /// document has no inline script for the policy to block.
    #[tokio::test]
    async fn the_demo_policy_names_what_it_loads() {
        let directives: HashMap<&str, Vec<&str>> = DEMO_CSP
            .split(';')
            .filter_map(|directive| {
                let mut words = directive.split_whitespace();
                Some((words.next()?, words.collect()))
            })
            .collect();
        let sources = |name: &str| {
            let mut sources = directives.get(name).cloned().unwrap_or_default();
            sources.sort_unstable();
            sources
        };
        for (name, expected) in [
            ("default-src", vec!["'self'"]),
            ("script-src", vec!["'self'"]),
            ("img-src", vec!["'self'", "data:"]),
            ("object-src", vec!["'none'"]),
            ("base-uri", vec!["'none'"]),
            ("form-action", vec!["'self'"]),
            ("frame-ancestors", vec!["'none'"]),
        ] {
            assert_eq!(sources(name), expected, "{name} in {DEMO_CSP}");
        }

        let index = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../demo/demo-app/index.html"
        ))
        .expect("the demo app's index.html");
        for (tag, src) in attribute_values(&index, "script", "src") {
            let src = src.unwrap_or_default();
            assert!(
                src.starts_with('/') && !src.starts_with("//"),
                "the demo app loads a script from elsewhere, which its policy refuses: <script{tag}>"
            );
        }
        let mut styles = vec!["'self'", "'unsafe-inline'"];
        let mut fonts = Vec::new();
        for (tag, href) in attribute_values(&index, "link", "href") {
            let Some(href) = href else { continue };
            if !tag.contains(" rel=\"stylesheet\"")
                || (href.starts_with('/') && !href.starts_with("//"))
            {
                continue;
            }
            let (stylesheets, fonts_from) = DEMO_FONT_CDNS
                .iter()
                .find(|(origin, _)| href.starts_with(&format!("{origin}/")))
                .unwrap_or_else(|| {
                    panic!(
                        "the demo app links a stylesheet from {href}, which its policy does not \
                         name: add its origin to DEMO_CSP's style-src, and the host its fonts \
                         come from to font-src and DEMO_FONT_CDNS"
                    )
                });
            if !styles.contains(stylesheets) {
                styles.push(stylesheets);
                fonts.push(*fonts_from);
            }
        }
        styles.sort_unstable();
        fonts.sort_unstable();
        assert_eq!(sources("style-src"), styles, "{DEMO_CSP}");
        assert_eq!(sources("font-src"), fonts, "{DEMO_CSP}");

        let (_dir, router) = serve_router(auth_off());
        for uri in ["/demo/", "/demo/p1/head-to-head"] {
            let request = axum::http::Request::builder()
                .uri(uri)
                .header("host", "127.0.0.1:6677")
                .body(Body::empty())
                .expect("request");
            let response = router.clone().oneshot(request).await.expect("response");
            assert_eq!(
                response.headers()[CONTENT_SECURITY_POLICY],
                DEMO_CSP,
                "{uri}"
            );
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("body");
            let html = std::str::from_utf8(&body).expect("UTF-8 page");
            assert_eq!(inline_script_hashes(html), Vec::<String>::new(), "{uri}");
        }
    }

    // ── The guard on serve's routes ──────────────────────────────────────────

    /// bug-8f82f7: with auth off, a page elsewhere cannot change anything; the
    /// portal, a dev server and a client outside a browser still can.
    #[tokio::test]
    async fn with_auth_off_a_page_elsewhere_cannot_write() {
        let (_dir, router) = serve_router(auth_off());
        let cancel = "/api/plans/hello/cancel";
        let host = ("host", "127.0.0.1:6677");
        assert_eq!(
            status(&router, "POST", cancel, &[host, ("origin", EVIL)]).await,
            StatusCode::FORBIDDEN
        );
        for origin in [
            None,
            Some("http://127.0.0.1:6677"),
            Some("http://localhost:3000"),
        ] {
            let headers: Vec<_> = std::iter::once(host)
                .chain(origin.map(|origin| ("origin", origin)))
                .collect();
            let answer = status(&router, "POST", cancel, &headers).await;
            assert_ne!(answer, StatusCode::FORBIDDEN, "{origin:?}");
        }
        // A read is not checked by origin: CORS keeps a page elsewhere from
        // reading the answer.
        assert_eq!(
            status(&router, "GET", "/api/status", &[host, ("origin", EVIL)]).await,
            StatusCode::OK
        );
    }

    /// bug-8f82f7: a DNS-rebinding page names its own host; it reaches none of
    /// the API, `/mcp`, the sockets or the session exchange, while every name
    /// of this machine does.
    #[tokio::test]
    async fn a_rebinding_page_reaches_nothing() {
        let (_dir, router) = serve_router(auth_off());
        let rebound = ("host", "evil.test:6677");
        assert_eq!(
            status(&router, "GET", "/api/status", &[rebound]).await,
            StatusCode::FORBIDDEN
        );
        let (refused, _) = send(&router, "POST", "/mcp", &[rebound], TOOLS_LIST).await;
        assert_eq!(refused, StatusCode::FORBIDDEN);
        let mut socket = upgrade("http://evil.test:6677");
        socket[0] = rebound;
        assert_eq!(
            status(&router, "GET", "/ws", &socket).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status(&router, "POST", "/api/auth/session", &[rebound]).await,
            StatusCode::FORBIDDEN
        );

        for host in ["127.0.0.1:6677", "localhost:6677", "[::1]:6677"] {
            let answer = status(&router, "GET", "/api/status", &[("host", host)]).await;
            assert_eq!(answer, StatusCode::OK, "{host}");
        }
        // Hosts call `/mcp` with no Origin, at serve.json's address.
        let (answered, _) = send(
            &router,
            "POST",
            "/mcp",
            &[("host", "127.0.0.1:6677")],
            TOOLS_LIST,
        )
        .await;
        assert_eq!(answered, StatusCode::OK);
        // The public probes answer any name: a platform's health check sends
        // its own.
        assert_eq!(
            status(&router, "GET", "/health", &[rebound]).await,
            StatusCode::OK
        );
    }

    /// bug-8f82f7: a WebSocket handshake is a GET, but it opens a live stream a
    /// page elsewhere could read, so its origin is checked too.
    #[tokio::test]
    async fn a_socket_from_elsewhere_is_refused() {
        let (_dir, router) = serve_router(auth_off());
        assert_eq!(
            status(&router, "GET", "/ws", &upgrade(EVIL)).await,
            StatusCode::FORBIDDEN
        );
        let local = status(&router, "GET", "/ws", &upgrade("http://127.0.0.1:6677")).await;
        assert_ne!(local, StatusCode::FORBIDDEN);
    }

    /// bug-8f82f7: with auth on, the guard runs first, whatever the credential;
    /// a client outside a browser with its key goes on as before.
    #[tokio::test]
    async fn with_auth_on_the_guard_runs_before_the_key() {
        let (_dir, router) = serve_router(auth_on());
        let key = ("x-api-key", ADMIN_KEY);
        let host = ("host", "127.0.0.1:6677");
        assert_eq!(
            status(&router, "GET", "/api/status", &[key, host]).await,
            StatusCode::OK
        );
        assert_eq!(
            status(&router, "GET", "/api/status", &[host]).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status(&router, "GET", "/api/status", &[key, ("host", "evil.test")]).await,
            StatusCode::FORBIDDEN
        );
        let cancel = "/api/plans/hello/cancel";
        assert_eq!(
            status(&router, "POST", cancel, &[key, host, ("origin", EVIL)]).await,
            StatusCode::FORBIDDEN
        );
        assert_ne!(
            status(&router, "POST", cancel, &[key, host]).await,
            StatusCode::FORBIDDEN
        );
        let (answered, _) = send(&router, "POST", "/mcp", &[key, host], TOOLS_LIST).await;
        assert_eq!(answered, StatusCode::OK);
    }

    /// A name `[server] allowed_hosts` lists is this server's: a request by it
    /// passes, and so does a write from a page on it behind a proxy that
    /// rewrote `Host` to the loopback address.
    #[tokio::test]
    async fn listed_names_are_this_servers() {
        let mut config = auth_off();
        config.server.allowed_hosts = vec!["roko.example.com".into()];
        config.server.cors_origins = vec!["https://app.example.com".into()];
        let (_dir, router) = serve_router(config);
        let named = ("host", "roko.example.com");
        assert_eq!(
            status(&router, "GET", "/api/status", &[named]).await,
            StatusCode::OK
        );
        assert_eq!(
            status(
                &router,
                "GET",
                "/api/status",
                &[("host", "other.example.com")]
            )
            .await,
            StatusCode::FORBIDDEN
        );
        let cancel = "/api/plans/hello/cancel";
        let proxied = ("host", "127.0.0.1:6677");
        for origin in ["https://roko.example.com", "https://app.example.com"] {
            let answer = status(&router, "POST", cancel, &[proxied, ("origin", origin)]).await;
            assert_ne!(answer, StatusCode::FORBIDDEN, "{origin}");
        }
        assert_eq!(
            status(&router, "POST", cancel, &[named, ("origin", EVIL)]).await,
            StatusCode::FORBIDDEN
        );
    }

    /// Showcase mode installs no browser guard: its own checks hold its one
    /// public origin (S11 §4.3), and it is reached by its public name.
    #[tokio::test]
    async fn showcase_mode_keeps_its_own_checks() {
        let mut config = auth_on();
        config.showcase.enabled = true;
        config.showcase.public_origin = Some("https://showcase.test".into());
        let (_dir, router) = serve_router(config);
        let answer = status(&router, "GET", "/api/status", &[("host", "showcase.test")]).await;
        assert_eq!(answer, StatusCode::UNAUTHORIZED);
    }

    // ── The headers ──────────────────────────────────────────────────────────

    fn assert_framing_sniffing_referrer(headers: &HeaderMap, what: &str) {
        assert_eq!(headers[X_FRAME_OPTIONS], "DENY", "{what}");
        assert_eq!(headers[X_CONTENT_TYPE_OPTIONS], "nosniff", "{what}");
        assert_eq!(headers[REFERRER_POLICY], "no-referrer", "{what}");
    }

    /// bug-d2f44b: the portal's document allows exactly its own inline scripts,
    /// by hash; the API, the demo app and a refusal carry their policies, and
    /// every answer the framing, sniffing and referrer headers.
    #[tokio::test]
    async fn every_answer_carries_the_security_headers() {
        let (_dir, router) = serve_router(auth_off());
        let host = ("host", "127.0.0.1:6677");

        let request = axum::http::Request::builder()
            .uri("/")
            .header(host.0, host.1)
            .body(Body::empty())
            .expect("request");
        let response = router.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers().clone();
        assert_framing_sniffing_referrer(&headers, "the portal");
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let policy = headers[CONTENT_SECURITY_POLICY].to_str().expect("policy");
        assert_eq!(policy, portal_csp(&body));
        assert!(policy.contains("frame-ancestors 'none'"), "{policy}");
        let scripts = policy
            .split(';')
            .find(|directive| directive.trim_start().starts_with("script-src"))
            .expect("script-src");
        assert!(!scripts.contains("unsafe"), "{scripts}");
        let html = std::str::from_utf8(&body).expect("UTF-8 page");
        for hash in inline_script_hashes(html) {
            assert!(scripts.contains(&hash), "{hash} missing from {scripts}");
        }

        for (uri, policy) in [
            ("/api/status", DEFAULT_CSP),
            ("/api/no-such-route", DEFAULT_CSP),
            ("/health", DEFAULT_CSP),
            ("/demo/", DEMO_CSP),
        ] {
            let (_, headers) = send(&router, "GET", uri, &[host], "").await;
            assert_framing_sniffing_referrer(&headers, uri);
            assert_eq!(headers[CONTENT_SECURITY_POLICY], policy, "{uri}");
        }
        let (refused, headers) =
            send(&router, "GET", "/api/status", &[("host", "evil.test")], "").await;
        assert_eq!(refused, StatusCode::FORBIDDEN);
        assert_framing_sniffing_referrer(&headers, "a refusal");
        assert_eq!(headers[CONTENT_SECURITY_POLICY], DEFAULT_CSP);
    }
}
