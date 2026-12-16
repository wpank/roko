#![allow(missing_docs)]

//! Chooses what roko-serve embeds for its two front ends: the portal export at `/` and the demo
//! app at `/demo`. It never runs npm for either: each UI is built outside Cargo (see the crate
//! README), and release automation builds both before `cargo build`. A UI that was not built is
//! replaced by `assets/frontend-fallback/`, through a cfg the `embedded` module reads; with
//! `ROKO_REQUIRE_EMBEDDED_UI` set, a missing UI fails the build instead.

use std::env;
use std::path::Path;

const PORTAL_NOT_BUILT: &str = "apps/portal/out/index.html is missing, so `/` serves the fallback \
                                page; run `npm ci && npm run build:export` in apps/portal first";
const DEMO_NOT_BUILT: &str = "demo/demo-app/dist/index.html is missing, so `/demo` serves the \
                              fallback page; run `npm ci && npm run build` in demo/demo-app first";

/// The built UIs whose arrival or change reruns this script, relative to this package (Cargo runs
/// build scripts there).
///
/// Cargo treats a watched path that does not exist as always stale: it reruns the script and
/// rebuilds roko-serve, and every crate that depends on it, on every build. So only the paths
/// that exist are watched. Both UIs are gitignored build products, missing in fresh checkouts and
/// git worktrees. After building one into a tree that was compiled without it, rebuild roko-serve
/// once, for example with `touch crates/roko-serve/build.rs`.
const WATCHED_PATHS: &[&str] = &[
    "../../apps/portal/out/index.html",
    "../../demo/demo-app/dist/index.html",
    "assets/frontend-fallback/index.html",
];

fn main() {
    println!("cargo:rustc-check-cfg=cfg(roko_demo_fallback)");
    println!("cargo:rustc-check-cfg=cfg(roko_portal_fallback)");
    println!("cargo:rerun-if-env-changed=ROKO_REQUIRE_EMBEDDED_UI");
    for path in WATCHED_PATHS {
        if Path::new(path).exists() {
            println!("cargo:rerun-if-changed={path}");
        }
    }

    let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") else {
        embed_fallback(
            "roko_portal_fallback",
            "CARGO_MANIFEST_DIR is not set, so `/` serves the fallback page",
        );
        embed_fallback(
            "roko_demo_fallback",
            "CARGO_MANIFEST_DIR is not set, so `/demo` serves the fallback page",
        );
        return;
    };
    let root = Path::new(&manifest_dir).join("../..");
    if !root.join("apps/portal/out/index.html").is_file() {
        embed_fallback("roko_portal_fallback", PORTAL_NOT_BUILT);
    }
    if !root.join("demo/demo-app/dist/index.html").is_file() {
        embed_fallback("roko_demo_fallback", DEMO_NOT_BUILT);
    }
}

/// Embed `assets/frontend-fallback/` in place of a UI that was not built.
///
/// Release builds warn. With `ROKO_REQUIRE_EMBEDDED_UI=1`, which the release workflow and the
/// Dockerfiles set, the build fails instead, so a packaged binary never serves the fallback page.
fn embed_fallback(cfg: &str, why: &str) {
    assert!(
        !env_flag("ROKO_REQUIRE_EMBEDDED_UI"),
        "ROKO_REQUIRE_EMBEDDED_UI is set but {why}"
    );
    if env::var("PROFILE").is_ok_and(|profile| profile == "release") {
        println!("cargo:warning={why}");
    }
    println!("cargo:rustc-cfg={cfg}");
}

/// True when the variable is set to 1, true, yes or on (any case): a copy
/// of `roko_core::config::parse_bool_env`, roko's one switch parser, since a
/// build script cannot link roko-core.
fn env_flag(name: &str) -> bool {
    env::var(name).is_ok_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}
