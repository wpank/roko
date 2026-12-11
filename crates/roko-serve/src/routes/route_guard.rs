//! What serve's authorization asks of a request to each route.
//!
//! The tests below walk every route in `tools/http_route_inventory.snapshot.json` and list what
//! the guards ask of it in `route_guard.snapshot`, so a change to any route's classification
//! shows up as a reviewed diff.

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use axum::http::Method;
    use serde_json::Value;

    use crate::rbac::Permission;

    /// Every route registration in roko-serve's source, as CI keeps it
    /// (`tools/http_route_inventory.py --check-snapshot`).
    const INVENTORY: &str = include_str!("../../../../tools/http_route_inventory.snapshot.json");

    /// What [`route_guard_snapshot_lists_every_route`] expects.
    const SNAPSHOT: &str = include_str!("route_guard.snapshot");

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
    /// router function of the inventory is merged into the `/api` router, guarded.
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
        ("routes/chain_disabled.rs", "relay_routes", "", Mount::Guarded),
        ("routes/mcp.rs", "routes", "", Mount::Guarded),
        ("routes/providers.rs", "router", "/api/providers", Mount::Guarded),
        ("routes/providers.rs", "models_router", "/api/models", Mount::Guarded),
        ("routes/providers.rs", "routing_router", "/api/routing", Mount::Guarded),
        ("routes/platforms.rs", "routes", "", Mount::Unmounted),
    ];

    /// One registration of the inventory, at the path a client requests.
    struct InventoryRoute {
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

    /// The scope and permission the guards ask of `method path`.
    fn classify(method: &Method, path: &str) -> (&'static str, Option<Permission>) {
        (
            super::super::middleware::required_scope_for(method, path),
            super::super::route_permissions::required_permission_for(method, path),
        )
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
                    let (scope, permission) = classify(&method, &path);
                    format!(
                        "{:<7} {:<56} {:<9} {:<18} {:<14} {}",
                        method.as_str(),
                        route.path,
                        route.mount.label(),
                        scope,
                        permission.map_or("-", Permission::as_str),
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
        let actual = actual.iter().map(|line| line.trim_end()).collect::<Vec<_>>();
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
}
