+++
id = "gap-4c2e56"
kind = "gap"
title = "The demo app at /demo has no content security policy beyond framing: it loads styles and fonts from three CDNs and renders style elements"
status = "done"
triage = "verified"
severity = "p3"
goal = "release"
size = "S"
subsystem = ["demo/demo-app"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "b35d032bb"
source = "audit portal PORTAL-03, the demo part left by r4-portal-guard (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-03"
anchors = ["crates/roko-serve/src/routes/browser.rs::DEMO_CSP", "demo/demo-app/index.html"]
links = { depends_on = [], blocks = [], related = ["bug-d2f44b"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn the_demo_policy_names_what_it_loads' crates/roko-serve/src/routes/browser.rs && cargo test -p roko-serve --lib the_demo_policy_names_what_it_loads"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T22:14:02Z"
commit = "b35d032bb"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "b35d032bb: DEMO_CSP (routes/browser.rs) is now: default-src self; script-src self; style-src self, unsafe-inline (Curtain and ErrorBoundary render style elements), https://fonts.googleapis.com, https://api.fontshare.com; font-src https://fonts.gstatic.com, https://cdn.fontshare.com; img-src self and data: (the grain texture); object-src none; base-uri none; form-action self; frame-ancestors none. demo/demo-app/index.html drops its jsDelivr Nerd Font stylesheet, a dead link (jsDelivr refuses the mshaugh/nerdfont-webfonts package, over its 50 MB limit, so it answered 404) whose family no CSS uses; allowing cdn.jsdelivr.net would have widened the policy for nothing. the_demo_policy_names_what_it_loads ties the policy to index.html (each linked stylesheet host in style-src with its font host in font-src and no other, no script from elsewhere, /demo documents carry the policy and no inline script); red first on the old policy. Headless Chrome (Playwright 1.59) loaded the VITE_SHOWCASE_SOURCE=api build from a real roko serve built from the branch, with a build_bundle.py replay bundle: overview, p1 head-to-head (charts drawn), p2 audits, replays, a replay, login and an unknown path, 0 violations, all four font families loaded, the Curtain style element applied, the served policy equal to DEMO_CSP; four controls each dropping one part (inline styles, font hosts, stylesheet hosts, data: images) each showed violations of exactly that part. rcargo test -p roko-serve and clippy -p roko-serve pass."
+++

## Problem

Serve's answers under `/demo` carry only `frame-ancestors 'none'; object-src 'none'; base-uri 'none'` as their
content security policy (`browser::DEMO_CSP`, PORTAL-03), so the demo app, which the public showcase serves, runs
with no limit on what it loads or which scripts run. It needs more than the portal's `'self'` policy: its
`index.html` loads stylesheets from `fonts.googleapis.com`, `cdn.jsdelivr.net` (a Nerd Font) and
`api.fontshare.com`, their fonts come from those hosts' font CDNs, and components render `<style>` elements
(`Curtain.tsx`, `ErrorBoundary.tsx`).

## Why it matters

The showcase is public. A policy is its second line of defence against an injected script. Left over from audit
finding PORTAL-03, which allowed relaxing the demo's policy when its app needs more.

## Where

`crates/roko-serve/src/routes/browser.rs::DEMO_CSP`, `crates/roko-serve/src/embedded.rs` (`Ui::Demo`),
`demo/demo-app/index.html`.

## Current state

Open. No page frames the demo, so the framing policy breaks nothing.

## Plan

Either self-host the demo's fonts (as the portal does: `apps/portal/public/fonts/`) and give it the portal's kind of
policy, or name the five hosts in `style-src` and `font-src`, with `'unsafe-inline'` for styles only. Check the built
app (`npm ci && npm run build` in `demo/demo-app`) in headless Chrome for violations, showcase pages included, as
r4-portal-guard did for the portal. Add a route test named `the_demo_policy_names_what_it_loads`.

## Done when

The demo app loads under its policy with no violation, and the test passes.

## Notes

Showcase hardening is S11's; check `deploy/showcase/` and the showcase e2e (`demo/demo-app/e2e/showcase/`).
