//! What a request to each of serve's routes needs: one table, read by both authorization
//! guards.
//!
//! With `serve.auth` on, [`super::guarded`] puts three layers in front of a router, outermost
//! first: `require_api_key` (who is calling), `require_scope` (whether the caller's key or
//! session holds the scope the request needs) and `require_route_permission` (whether the
//! caller's workspace role grants the request's RBAC permission). The `/api` router, the relay
//! and `/mcp` are guarded when auth is on and the terminal always; the event sockets take only
//! `require_api_key`, and the public groups (`serve.public_routes`) and session minting none.
//!
//! Both authorization layers classify a request with [`route_guard_for`], so a route has one
//! row of [`ROUTE_GUARDS`] saying everything it needs, and the two layers cannot disagree about
//! which row that is. Rows match the path the client sent, `/api` included: axum strips the
//! nest prefix before the `/api` router's middleware runs, so the guards read the request's
//! `OriginalUri` ([`request_path`]). The first row that matches wins, so a narrower row comes
//! before a broader one.
//!
//! A request no row matches gets [`UNCLASSIFIED`]: the scope `write:unclassified`, which
//! `is_scope_sufficient` treats as `write`, and `ConfigEdit`, so an unlisted write fails
//! closed. A plugin's webhook route may declare its scope at startup
//! ([`register_extension_route_scopes`]); that is read only after the table, so a plugin
//! cannot weaken a core route.
//!
//! The tests walk every route of `tools/http_route_inventory.snapshot.json`: no route may fall
//! to [`UNCLASSIFIED`], every row must be the first match of some route, an unauthenticated
//! request to every guarded route is refused, and `route_guard.snapshot` lists what each route
//! needs, so a new route or a changed classification is a reviewed diff.

use std::sync::OnceLock;

use axum::body::Body;
use axum::extract::OriginalUri;
use axum::http::{Method, Request};

use crate::rbac::Permission;
use crate::rbac::Permission::{
    AgentSpawn, AgentStop, ApiKeyCreate, ConfigEdit, PlanCreate, PlanExecute, SecretsRead,
    SecretsWrite, TeamManage, TokenIssue, ViewDashboard,
};

/// The methods a row covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Methods {
    /// `GET`, `HEAD` and `OPTIONS`: the reads.
    Reads,
    /// `GET` and `HEAD`.
    GetHead,
    /// Every method that is not a read.
    Writes,
    /// Every method.
    Any,
}

impl Methods {
    fn covers(self, method: &Method) -> bool {
        match self {
            Self::Reads => is_read(method),
            Self::GetHead => matches!(*method, Method::GET | Method::HEAD),
            Self::Writes => !is_read(method),
            Self::Any => true,
        }
    }
}

/// `GET`, `HEAD` and `OPTIONS`: the methods that read rather than change state.
pub(crate) fn is_read(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// One row of [`ROUTE_GUARDS`]: what a request to the routes it matches needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RouteGuard {
    /// The methods the row covers.
    pub methods: Methods,
    /// The paths the row covers, as the client sends them: `/`-separated segments, where `*`
    /// matches any one segment and a final `**` matches any further segments, or none.
    pub path: &'static str,
    /// The scope the caller's key or session must hold: `read`, `write`, `admin`,
    /// `agent:write`, `plan:write` or `terminal:write` (see `is_scope_sufficient`).
    pub scope: &'static str,
    /// The RBAC permission the caller's workspace role must grant; `None` asks nothing of
    /// the role.
    pub permission: Option<Permission>,
}

impl RouteGuard {
    fn matches(&self, method: &Method, path: &str) -> bool {
        self.methods.covers(method) && path_matches(self.path, path)
    }
}

/// A row for the reads of `path`.
const fn reads(path: &'static str, permission: Option<Permission>) -> RouteGuard {
    RouteGuard {
        methods: Methods::Reads,
        path,
        scope: "read",
        permission,
    }
}

/// A row for the writes to `path`.
const fn writes(path: &'static str, scope: &'static str, permission: Permission) -> RouteGuard {
    RouteGuard {
        methods: Methods::Writes,
        path,
        scope,
        permission: Some(permission),
    }
}

/// What a request to each guarded route needs; the first row that matches wins.
///
/// A scope is checked against an API key's or a session's scope; JWT callers hold `admin` and
/// answer to the permission alone, which their team role must grant. A permission that only
/// Admin holds (`ConfigEdit`, the secrets, keys and tokens) refuses a `write` key whatever the
/// row's scope, since `write` maps to the Member role.
pub(crate) const ROUTE_GUARDS: &[RouteGuard] = &[
    // --- reads ---------------------------------------------------------------------------
    // The auth audit log and the secrets store are sensitive even to read.
    reads("/api/auth/audit/**", Some(SecretsRead)),
    RouteGuard {
        methods: Methods::GetHead,
        path: "/api/secrets/**",
        scope: "read",
        permission: Some(SecretsRead),
    },
    // A terminal socket's GET opens a shell, so it is guarded as a write.
    RouteGuard {
        methods: Methods::Any,
        path: "/ws/terminal/**",
        scope: "terminal:write",
        permission: Some(AgentSpawn),
    },
    reads("/**", None),
    // --- writes: keys, tokens, secrets and configuration ---------------------------------
    writes("/api/api-keys/**", "admin", ApiKeyCreate),
    writes("/api/agent-tokens/**", "admin", TokenIssue),
    // Issuing a relay token needs `token:issue`, which only admins hold.
    writes("/api/relay-tokens/**", "admin", TokenIssue),
    writes("/api/secrets/**", "admin", SecretsWrite),
    writes("/api/config/**", "admin", ConfigEdit),
    // Durable local registry lifecycle and indexer control.
    writes("/api/registries/**", "admin", ConfigEdit),
    // Releasing an immune isolation control lifts a security block (backlog 1106).
    writes("/api/safety/**", "admin", ConfigEdit),
    // The loop audit's canary and fault routes, and the showcase's "break a loop" (S03 §5;
    // 5133).
    writes("/api/learn/loops/**", "admin", ConfigEdit),
    writes("/api/showcase/m2/loops/**", "admin", ConfigEdit),
    // The showcase's admin routes (S11): bundle reload, login unlock.
    writes("/api/showcase/admin/**", "admin", ConfigEdit),
    // Anyone holding a share's link can read it without auth, so minting one publishes the
    // run (9328).
    writes("/api/runs/*/share", "admin", PlanExecute),
    // --- writes: agents ------------------------------------------------------------------
    writes("/api/events/ingest/**", "agent:write", ConfigEdit),
    writes("/api/agents/*/stop", "agent:write", AgentStop),
    writes("/api/agents/**", "agent:write", AgentSpawn),
    writes("/api/meta/**", "agent:write", AgentSpawn),
    writes("/relay/**", "agent:write", AgentSpawn),
    // --- writes: plans and the terminal --------------------------------------------------
    writes("/api/plans/execute", "plan:write", PlanExecute),
    writes("/api/plans/*/execute", "plan:write", PlanExecute),
    writes("/api/plans/**", "plan:write", PlanCreate),
    writes("/api/terminal/**", "terminal:write", AgentSpawn),
    // --- writes: the team and MCP --------------------------------------------------------
    // Any authenticated workspace identity may accept an invitation; the handler refuses a
    // caller that is not a JWT user.
    writes("/api/team/join", "read", ViewDashboard),
    writes("/api/team/**", "write", TeamManage),
    // The MCP endpoint takes every JSON-RPC call by POST; `tools/call` checks each tool's own
    // scope (9114).
    writes("/mcp", "read", ViewDashboard),
    // --- writes: work --------------------------------------------------------------------
    writes("/api/run/**", "write", PlanExecute),
    writes("/api/jobs/**", "write", PlanExecute),
    writes("/api/research/**", "write", PlanExecute),
    writes("/api/inference/**", "write", PlanExecute),
    writes("/api/gateway/**", "write", PlanExecute),
    writes("/api/rpc/**", "write", PlanExecute),
    writes("/api/vision-loop/**", "write", PlanExecute),
    writes("/api/defi/**", "write", PlanExecute),
    // Approving a staged outbound effect runs a plan agent's held tool call (9133).
    writes("/api/effects/**", "write", PlanExecute),
    writes("/api/arenas/*/attempts/**", "write", PlanExecute),
    writes("/api/arenas/**", "write", PlanCreate),
    writes("/api/marketplace/**", "write", PlanCreate),
    writes("/api/templates/**", "write", PlanCreate),
    writes("/api/groups/**", "write", PlanCreate),
    writes("/api/invitations/**", "write", PlanCreate),
    // --- writes: workspace state ---------------------------------------------------------
    writes("/api/deployments/**", "write", ConfigEdit),
    writes("/api/subscriptions/**", "write", ConfigEdit),
    writes("/api/triggers/**", "write", ConfigEdit),
    writes("/api/heartbeats/**", "write", ConfigEdit),
    writes("/api/neuro/**", "write", ConfigEdit),
    writes("/api/signals/**", "write", ConfigEdit),
    writes("/api/connectors/**", "write", ConfigEdit),
    writes("/api/feeds/**", "write", ConfigEdit),
    writes("/api/recipes/**", "write", ConfigEdit),
    writes("/api/webhooks/**", "write", ConfigEdit),
    writes("/api/providers/**", "write", ConfigEdit),
    writes("/api/cache/**", "write", ConfigEdit),
    writes("/api/learn/homeostasis/**", "write", ConfigEdit),
    writes("/api/surface-events", "write", ConfigEdit),
];

/// The scope [`UNCLASSIFIED`] asks for. `is_scope_sufficient` treats it as `write`; the tests
/// make sure no inventoried route gets it.
pub(crate) const SCOPE_WRITE_UNCLASSIFIED: &str = "write:unclassified";

/// What a request no row of [`ROUTE_GUARDS`] matches needs: `write:unclassified` and
/// `ConfigEdit`, so an unlisted write fails closed.
pub(crate) const UNCLASSIFIED: RouteGuard = RouteGuard {
    methods: Methods::Any,
    path: "/**",
    scope: SCOPE_WRITE_UNCLASSIFIED,
    permission: Some(ConfigEdit),
};

/// What `method path` needs: the first row of [`ROUTE_GUARDS`] that matches, else
/// [`UNCLASSIFIED`] with the scope a plugin declared for the path, if any. `path` is the path
/// the client sent ([`request_path`]).
pub(crate) fn route_guard_for(method: &Method, path: &str) -> RouteGuard {
    if let Some(guard) = ROUTE_GUARDS
        .iter()
        .find(|guard| guard.matches(method, path))
    {
        return *guard;
    }
    match extension_scope_for(path) {
        Some(scope) => RouteGuard {
            scope,
            ..UNCLASSIFIED
        },
        None => UNCLASSIFIED,
    }
}

/// The path the client sent. The `/api` router's middleware sees the path with `/api`
/// stripped; axum keeps the original in `OriginalUri`, which a request that never went
/// through a router lacks.
pub(crate) fn request_path(req: &Request<Body>) -> &str {
    req.extensions()
        .get::<OriginalUri>()
        .map_or_else(|| req.uri().path(), |original| original.path())
}

/// Whether `path` matches the pattern `pattern` (see [`RouteGuard::path`]).
fn path_matches(pattern: &str, path: &str) -> bool {
    let mut wanted = pattern.split('/');
    let mut segments = path.split('/');
    loop {
        match (wanted.next(), segments.next()) {
            (Some("**"), _) => return true,
            (Some("*"), Some(segment)) if !segment.is_empty() => {}
            (Some(want), Some(segment)) if want == segment => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

// --- plugin webhook scopes ---------------------------------------------------------------

/// The scopes plugins declared for their webhook routes: `(path prefix, scope)`.
static EXTENSION_ROUTE_SCOPES: OnceLock<Vec<(String, String)>> = OnceLock::new();

/// Register the scopes plugins declare for their webhook routes, once at startup; a later call
/// changes nothing. Each entry is `(path prefix, scope)`, the prefix matched at a segment
/// boundary. [`route_guard_for`] reads them only for a path no row of [`ROUTE_GUARDS`]
/// matches, and a scope outside the vocabulary of [`RouteGuard::scope`] counts as
/// `write:unclassified`.
pub fn register_extension_route_scopes(entries: impl IntoIterator<Item = (String, String)>) {
    let _ = EXTENSION_ROUTE_SCOPES.set(entries.into_iter().collect());
}

/// The scope a plugin declared for `path`, if any.
fn extension_scope_for(path: &str) -> Option<&'static str> {
    let entries = EXTENSION_ROUTE_SCOPES.get()?;
    entries
        .iter()
        .find(|(prefix, _)| {
            path.strip_prefix(prefix.as_str()).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with('/') || prefix.ends_with('/')
            })
        })
        .map(|(_, scope)| known_scope(scope))
}

/// `scope` as one of the scopes [`RouteGuard::scope`] names, else `write:unclassified`.
fn known_scope(scope: &str) -> &'static str {
    match scope {
        "read" => "read",
        "write" => "write",
        "admin" => "admin",
        "agent:write" => "agent:write",
        "plan:write" => "plan:write",
        "terminal:write" => "terminal:write",
        _ => SCOPE_WRITE_UNCLASSIFIED,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use axum::Router;
    use axum::http::{Method, Request, StatusCode};
    use axum::routing::post;
    use http_body_util::BodyExt as _;
    use roko_core::config::RokoConfig;
    use serde_json::Value;
    use tower::ServiceExt as _;

    use super::*;
    use crate::state::AppState;

    /// Every route registration in roko-serve's source, as CI keeps it
    /// (`tools/http_route_inventory.py --check-snapshot`).
    const INVENTORY: &str = include_str!("../../../../tools/http_route_inventory.snapshot.json");

    /// What [`route_guard_snapshot_lists_every_route`] expects.
    const SNAPSHOT: &str = include_str!("route_guard.snapshot");

    /// What `require_api_key` answers a request that carries no credential.
    const NO_CREDENTIAL: &str = "missing X-Api-Key header or Authorization bearer token";

    /// How `build_router` mounts a router function, which decides the guards a request to it
    /// passes.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Mount {
        /// Behind `require_api_key`, `require_scope` and `require_route_permission` when
        /// `serve.auth` is on (the terminal always).
        Guarded,
        /// Behind `require_api_key` only: the event sockets.
        ApiKey,
        /// Outside every guard: probes, signed webhooks, share links and session minting.
        Public,
        /// Not compiled into any build: no module declares the file.
        Unmounted,
    }

    impl Mount {
        fn label(self) -> &'static str {
            match self {
                Self::Guarded => "guarded",
                Self::ApiKey => "api-key",
                Self::Public => "public",
                Self::Unmounted => "unmounted",
            }
        }
    }

    /// The router functions `build_router` does not merge into the `/api` router: `(source
    /// file under crates/roko-serve/src, router function, mount prefix, mount)`. Every other
    /// router function of the inventory is merged into the `/api` router, guarded;
    /// [`unauthenticated_requests_to_guarded_routes_are_refused`] fails for one that is not.
    const MOUNTS: &[(&str, &str, &str, Mount)] = &[
        ("routes/mod.rs", "build_router", "", Mount::Public),
        ("routes/auth_session.rs", "routes", "", Mount::Public),
        ("routes/webhooks.rs", "public_routes", "", Mount::Public),
        ("routes/triggers.rs", "public_routes", "", Mount::Public),
        ("routes/shared_runs.rs", "public_routes", "", Mount::Public),
        ("terminal.rs", "disabled_routes", "", Mount::Public),
        ("routes/ws.rs", "routes", "", Mount::ApiKey),
        ("terminal.rs", "routes", "", Mount::Guarded),
        ("routes/relay_proxy.rs", "routes", "", Mount::Guarded),
        (
            "routes/chain_disabled.rs",
            "relay_routes",
            "",
            Mount::Guarded,
        ),
        ("routes/mcp.rs", "routes", "", Mount::Guarded),
        (
            "routes/providers.rs",
            "router",
            "/api/providers",
            Mount::Guarded,
        ),
        (
            "routes/providers.rs",
            "models_router",
            "/api/models",
            Mount::Guarded,
        ),
        (
            "routes/providers.rs",
            "routing_router",
            "/api/routing",
            Mount::Guarded,
        ),
        ("routes/platforms.rs", "routes", "", Mount::Unmounted),
    ];

    /// The router functions this build leaves out (their feature is off), whose paths no
    /// mounted route answers.
    const NOT_IN_THIS_BUILD: &[(&str, &str)] = &[
        #[cfg(not(feature = "fault-injection"))]
        ("routes/learning/loops.rs", "require_admin"),
    ];

    /// One registration of the inventory, at the path a client requests.
    struct InventoryRoute {
        source: String,
        router_fn: String,
        method: String,
        /// The externally visible path, with its `{param}` segments.
        path: String,
        mount: Mount,
    }

    fn inventory() -> Vec<InventoryRoute> {
        let inventory: Value = serde_json::from_str(INVENTORY).expect("inventory parses");
        let registrations = inventory["registrations"]
            .as_array()
            .expect("inventory lists registrations");
        registrations
            .iter()
            .map(|registration| {
                let field = |name: &str| {
                    registration[name]
                        .as_str()
                        .unwrap_or_else(|| panic!("registration without {name}: {registration}"))
                };
                let source = field("source_file")
                    .strip_prefix("crates/roko-serve/src/")
                    .expect("inventory scans crates/roko-serve/src");
                let router_fn = field("router_fn");
                let (prefix, mount) = MOUNTS
                    .iter()
                    .find(|(file, function, _, _)| *file == source && *function == router_fn)
                    .map_or(("/api", Mount::Guarded), |(_, _, prefix, mount)| {
                        (*prefix, *mount)
                    });
                let path = match field("path") {
                    "/" if !prefix.is_empty() => prefix.to_string(),
                    path => format!("{prefix}{path}"),
                };
                InventoryRoute {
                    source: source.to_string(),
                    router_fn: router_fn.to_string(),
                    method: field("method").to_string(),
                    path,
                    mount,
                }
            })
            .collect()
    }

    /// `path` with each `{param}` segment filled in and each `{*rest}` given two segments.
    fn concrete(path: &str) -> String {
        path.split('/')
            .map(|segment| {
                if segment.starts_with("{*") {
                    "x/y"
                } else if segment.starts_with('{') {
                    "x"
                } else {
                    segment
                }
            })
            .collect::<Vec<_>>()
            .join("/")
    }

    /// The methods a registration answers: `ANY` stands for every method a client sends.
    fn methods(method: &str) -> Vec<Method> {
        match method {
            "ANY" => vec![
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::PATCH,
                Method::DELETE,
            ],
            method => vec![Method::from_bytes(method.as_bytes()).expect("inventory method")],
        }
    }

    /// Every guarded `(method, concrete path)` of the inventory.
    fn guarded_requests() -> Vec<(Method, String)> {
        inventory()
            .into_iter()
            .filter(|route| route.mount == Mount::Guarded)
            .flat_map(|route| {
                let path = concrete(&route.path);
                methods(&route.method)
                    .into_iter()
                    .map(move |method| (method, path.clone()))
            })
            .collect()
    }

    /// What a passphrase session may do with `method path` in showcase mode.
    fn showcase_access(method: &Method, path: &str) -> &'static str {
        use crate::showcase::scope::session_may_access;
        if session_may_access(method, path, false) {
            "session"
        } else if session_may_access(method, path, true) {
            "live"
        } else {
            "-"
        }
    }

    fn snapshot_lines() -> Vec<String> {
        let mut lines = BTreeSet::new();
        for route in inventory() {
            let path = concrete(&route.path);
            for method in methods(&route.method) {
                let line = if route.mount == Mount::Guarded {
                    let guard = route_guard_for(&method, &path);
                    format!(
                        "{:<7} {:<56} {:<9} {:<18} {:<14} {}",
                        method.as_str(),
                        route.path,
                        route.mount.label(),
                        guard.scope,
                        guard.permission.map_or("-", Permission::as_str),
                        showcase_access(&method, &path),
                    )
                } else {
                    format!(
                        "{:<7} {:<56} {}",
                        method.as_str(),
                        route.path,
                        route.mount.label()
                    )
                };
                lines.insert((route.path.clone(), method.to_string(), line));
            }
        }
        lines.into_iter().map(|(_, _, line)| line).collect()
    }

    /// `route_guard.snapshot` lists every inventoried route, at the path a client requests,
    /// with how it is mounted and, when guarded, the scope and permission a request needs and
    /// whether a showcase session may make it. A new route, or a changed classification,
    /// fails here until the snapshot is updated: copy the file this test writes to the
    /// temporary directory over `route_guard.snapshot` and review the diff.
    #[test]
    fn route_guard_snapshot_lists_every_route() {
        let header = SNAPSHOT
            .lines()
            .take_while(|line| line.starts_with('#'))
            .collect::<Vec<_>>();
        let expected = SNAPSHOT
            .lines()
            .skip(header.len())
            .map(str::trim_end)
            .collect::<Vec<_>>();
        let actual = snapshot_lines();
        let actual = actual
            .iter()
            .map(|line| line.trim_end())
            .collect::<Vec<_>>();
        if actual != expected {
            let written = std::env::temp_dir().join("route_guard.snapshot");
            let mut text = header.join("\n");
            text.push('\n');
            for line in &actual {
                text.push_str(line);
                text.push('\n');
            }
            std::fs::write(&written, text).expect("write the actual snapshot");
            let missing = expected
                .iter()
                .filter(|line| !actual.contains(line))
                .collect::<Vec<_>>();
            let extra = actual
                .iter()
                .filter(|line| !expected.contains(line))
                .collect::<Vec<_>>();
            panic!(
                "route_guard.snapshot is out of date; the actual listing is at {}\n\
                 only in the snapshot:\n{missing:#?}\nonly in the code:\n{extra:#?}",
                written.display()
            );
        }
    }

    /// No guarded route of the inventory falls to [`UNCLASSIFIED`]: each has a row that says
    /// what it needs (gap-2c1b76).
    #[test]
    fn every_inventoried_mutating_route_is_classified() {
        let unclassified = guarded_requests()
            .into_iter()
            .filter(|(method, path)| route_guard_for(method, path) == UNCLASSIFIED)
            .map(|(method, path)| format!("{method} {path}"))
            .collect::<BTreeSet<_>>();
        assert!(
            unclassified.is_empty(),
            "routes with no row in ROUTE_GUARDS: {unclassified:#?}"
        );
    }

    /// Each row of [`ROUTE_GUARDS`] is the first match of some inventoried route, so no row
    /// outlives its routes or hides behind a broader one.
    #[test]
    fn every_route_guard_row_classifies_a_route() {
        let requests = guarded_requests();
        let unused = ROUTE_GUARDS
            .iter()
            .filter(|row| {
                !requests
                    .iter()
                    .any(|(method, path)| route_guard_for(method, path) == **row)
            })
            .map(|row| row.path)
            .collect::<Vec<_>>();
        assert!(unused.is_empty(), "rows no route reaches: {unused:?}");
    }

    /// Each row names a scope `is_scope_sufficient` knows, and `**` only as its last segment.
    #[test]
    fn route_guard_rows_are_well_formed() {
        for row in ROUTE_GUARDS {
            assert_eq!(
                known_scope(row.scope),
                row.scope,
                "{}: unknown scope",
                row.path
            );
            let segments = row.path.split('/').collect::<Vec<_>>();
            assert!(
                segments[..segments.len() - 1].iter().all(|s| *s != "**"),
                "{}: `**` must be the last segment",
                row.path
            );
        }
    }

    #[test]
    fn route_guard_patterns_match_whole_segments() {
        for (pattern, path, expected) in [
            ("/relay/**", "/relay", true),
            ("/relay/**", "/relay/agents/1", true),
            ("/relay/**", "/relay-tokens", false),
            ("/api/run/**", "/api/runs/x/share", false),
            ("/api/runs/*/share", "/api/runs/x/share", true),
            ("/api/runs/*/share", "/api/runs//share", false),
            ("/api/runs/*/share", "/api/runs/x/share/y", false),
            ("/mcp", "/mcp", true),
            ("/mcp", "/mcp/x", false),
            ("/**", "/anything/at/all", true),
        ] {
            assert_eq!(path_matches(pattern, path), expected, "{pattern} vs {path}");
        }
    }

    #[test]
    fn route_guard_reads_need_read_except_secrets_the_audit_log_and_a_terminal() {
        let guard = |method: Method, path: &str| {
            let guard = route_guard_for(&method, path);
            (guard.scope, guard.permission)
        };
        assert_eq!(guard(Method::GET, "/api/jobs"), ("read", None));
        assert_eq!(
            guard(Method::GET, "/api/secrets"),
            ("read", Some(SecretsRead))
        );
        assert_eq!(guard(Method::OPTIONS, "/api/secrets"), ("read", None));
        assert_eq!(
            guard(Method::OPTIONS, "/api/auth/audit"),
            ("read", Some(SecretsRead))
        );
        assert_eq!(
            guard(Method::GET, "/ws/terminal/x"),
            ("terminal:write", Some(AgentSpawn))
        );
        assert_eq!(guard(Method::GET, "/ws/terminals"), ("read", None));
    }

    #[test]
    fn route_guard_falls_back_to_unclassified() {
        assert_eq!(
            route_guard_for(&Method::PATCH, "/api/new-feature"),
            UNCLASSIFIED
        );
        // A table row wins over a plugin's declared scope.
        register_extension_route_scopes([
            ("/hooks/test-plugin".to_string(), "write".to_string()),
            ("/api/secrets".to_string(), "read".to_string()),
        ]);
        assert_eq!(
            route_guard_for(&Method::POST, "/api/secrets").scope,
            "admin"
        );
        let plugin = route_guard_for(&Method::POST, "/hooks/test-plugin/run");
        assert_eq!(
            (plugin.scope, plugin.permission),
            ("write", Some(ConfigEdit))
        );
        assert_eq!(known_scope("superuser"), SCOPE_WRITE_UNCLASSIFIED);
    }

    /// The `/api` router's guards classify the path the client sent, not the one axum hands
    /// them with `/api` stripped: `/config/reload` alone would match no row.
    #[tokio::test]
    async fn route_guard_classifies_the_path_the_client_sent() {
        let workdir = tempfile::tempdir().expect("tempdir");
        let state = test_state(workdir.path(), RokoConfig::default());
        let api = Router::new()
            .route("/config/reload", post(|| async { StatusCode::NO_CONTENT }))
            .layer(axum::middleware::from_fn_with_state(
                state,
                super::super::middleware::require_scope,
            ))
            .layer(axum::Extension(super::super::middleware::AuthContext {
                method: super::super::middleware::AuthMethod::ApiKey,
                scope: "write".to_string(),
                user_id: None,
            }));
        let app = Router::new().nest("/api", api);
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/config/reload")
            .body(Body::empty())
            .expect("request");
        let response = app.oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    fn test_state(workdir: &std::path::Path, config: RokoConfig) -> Arc<AppState> {
        let deploy = Arc::from(
            crate::deploy::create_backend("manual", None, None, None).expect("manual backend"),
        );
        Arc::new(
            AppState::new(
                workdir.to_path_buf(),
                Arc::new(crate::runtime::NoOpRuntime),
                config,
                deploy,
            )
            .expect("AppState::new"),
        )
    }

    /// The router `roko serve` runs with auth on and its rate limits out of the way.
    fn auth_router(workdir: &std::path::Path, terminal_enabled: bool) -> Router {
        let mut config = RokoConfig::default();
        config.serve.auth.enabled = true;
        config.serve.auth.api_key = "route-guard-test-key".to_string();
        config.serve.terminal_enabled = terminal_enabled;
        config.server.rate_limit_per_sec = 1_000_000;
        config.server.rate_limit_per_key_per_sec = 1_000_000;
        let state = test_state(workdir, config.clone());
        super::super::build_router(state, &[], config.serve.auth)
    }

    /// Send `method path` with no credential, as caller number `caller` (its own address, so
    /// the per-caller rate limits stay out of the way); the status and the error message.
    async fn anonymous(
        router: &Router,
        method: &Method,
        path: &str,
        caller: usize,
    ) -> (StatusCode, String) {
        let mut request = Request::builder().method(method.clone()).uri(path).header(
            "x-forwarded-for",
            format!(
                "10.{}.{}.{}",
                (caller >> 16) & 255,
                (caller >> 8) & 255,
                caller & 255
            ),
        );
        let body = if is_read(method) {
            Body::empty()
        } else {
            request = request.header("content-type", "application/json");
            Body::from("{}")
        };
        let response = router
            .clone()
            .oneshot(request.body(body).expect("request"))
            .await
            .expect("response");
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let message = body["message"].as_str().unwrap_or_default().to_string();
        (status, message)
    }

    /// With auth on, a request with no credential to any guarded or socket route of the
    /// inventory is refused by `require_api_key`, and no public route is.
    #[tokio::test]
    async fn unauthenticated_requests_to_guarded_routes_are_refused() {
        let workdir = tempfile::tempdir().expect("tempdir");
        let router = auth_router(workdir.path(), true);
        let mut failures = Vec::new();
        let mut caller = 0;
        for route in inventory() {
            let left_out =
                NOT_IN_THIS_BUILD.contains(&(route.source.as_str(), route.router_fn.as_str()));
            // The disabled terminal's public answers stand in for the terminal only when it is
            // off; see the next test.
            let disabled_terminal = (route.source.as_str(), route.router_fn.as_str())
                == ("terminal.rs", "disabled_routes");
            if route.mount == Mount::Unmounted || left_out || disabled_terminal {
                continue;
            }
            let path = concrete(&route.path);
            for method in methods(&route.method) {
                caller += 1;
                let (status, message) = anonymous(&router, &method, &path, caller).await;
                let refused = status == StatusCode::UNAUTHORIZED && message == NO_CREDENTIAL;
                let should_refuse = matches!(route.mount, Mount::Guarded | Mount::ApiKey);
                if refused != should_refuse {
                    failures.push(format!(
                        "{method} {path} ({}, {}::{}): {status} {message}",
                        route.mount.label(),
                        route.source,
                        route.router_fn
                    ));
                }
            }
        }
        assert!(
            caller > 300,
            "only {caller} requests: is the inventory read?"
        );
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// With the terminal off, its routes answer that it is disabled, credential or not.
    #[tokio::test]
    async fn disabled_terminal_routes_answer_without_a_credential() {
        let workdir = tempfile::tempdir().expect("tempdir");
        let router = auth_router(workdir.path(), false);
        let mut caller = 0;
        for route in inventory().into_iter().filter(|route| {
            (route.source.as_str(), route.router_fn.as_str()) == ("terminal.rs", "disabled_routes")
        }) {
            let path = concrete(&route.path);
            for method in methods(&route.method) {
                caller += 1;
                let (status, _) = anonymous(&router, &method, &path, caller).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
            }
        }
        assert!(caller > 0, "the inventory lists the disabled terminal");
    }
}
