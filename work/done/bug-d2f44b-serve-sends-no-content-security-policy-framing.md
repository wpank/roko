+++
id = "bug-d2f44b"
kind = "bug"
title = "Serve sends no content security policy, framing, nosniff or referrer header on the portal or the API, so any local page can frame the signed-in portal"
status = "done"
triage = "verified"
severity = "p2"
goal = "release"
size = "M"
subsystem = ["roko-serve/routes"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "b76ef7984"
source = "audit portal PORTAL-03 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-03"
anchors = ["crates/roko-serve/src/routes/browser.rs::security_headers", "crates/roko-serve/src/routes/browser.rs::portal_csp", "crates/roko-serve/src/embedded.rs::build_response", "crates/roko-serve/src/lib.rs::build_server_router"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn every_answer_carries_the_security_headers' crates/roko-serve/src/routes/browser.rs && cargo test -p roko-serve --lib routes::browser::tests::every_answer_carries_the_security_headers"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T19:11:35Z"
commit = "b76ef7984"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "b76ef7984: routes/browser.rs security_headers, outermost in build_server_router, puts X-Frame-Options DENY, nosniff and Referrer-Policy no-referrer on every answer and DEFAULT_CSP where the answer set no policy; embedded.rs gives each portal HTML document portal_csp (self plus the SHA-256 of each inline script it carries, never unsafe-inline for scripts) and /demo the framing-only DEMO_CSP (gap-4c2e56 for a real demo policy). Red first: with the header layer and the portal policy unwired, routes::browser::tests::every_answer_carries_the_security_headers failed; green with them. rcargo test -p roko-serve: 17 binaries, 1189 passed; -p roko-core: 2037 passed; clippy -p roko-core -p roko-serve --no-deps -D warnings clean; nightly fmt clean; docs Mermaid check passes. Browser proof: headless Chrome (Playwright 1.59) loaded the real portal export under these policies from a stand-in serve with no CSP violation, hydrated and signed in by link; the control with script-src self alone was blocked on exactly the 7 inline scripts whose hashes the policy carries."
+++

## Problem

Serve sent no `Content-Security-Policy`, `X-Frame-Options`/`frame-ancestors`, `X-Content-Type-Options` or
`Referrer-Policy` on any answer: the embedded portal's response builder set only `Content-Type` and
`Cache-Control`, and no header layer existed. The portal performs paid and merge-gating actions on one click (Run,
Run all, Cancel, Approve or Reject a held task, Save source). `SameSite=Strict` keeps a cross-site frame from
carrying `roko_session`, but "site" ignores the port: any page on `http://localhost:<other port>` (a dev server,
another tool's UI, a malicious package's preview) is same-site with `http://localhost:6677`, could frame the
signed-in portal with its cookie and overlay it (clickjacking). And with no CSP, a future XSS sink would have no
second line of defence.

## Why it matters

One-click actions that spend money or approve work could be clickjacked from any local page. Audit finding
PORTAL-03 (p2) of the round-4 portal audit.

## Where

- `crates/roko-serve/src/routes/browser.rs::security_headers`: the layer, outermost on the router serve runs
  (`crates/roko-serve/src/lib.rs::build_server_router`), puts `X-Frame-Options: DENY`, `nosniff` and
  `Referrer-Policy: no-referrer` on every answer, and `DEFAULT_CSP` (`default-src 'none'; style-src
  'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'`) on any answer without a policy of
  its own (the API's JSON, the share page, errors).
- `crates/roko-serve/src/routes/browser.rs::portal_csp`, called from `crates/roko-serve/src/embedded.rs`
  (`build_response`): a portal HTML document allows `'self'` plus the SHA-256 hash of each inline script it
  carries (Next.js's hydration data and the theme script), worked out from the document as served, so a rebuilt
  export needs no serve change; never `'unsafe-inline'` for scripts. Inline styles are allowed (a component renders
  a `<style>` element).
- `DEMO_CSP` for `/demo`: `frame-ancestors 'none'; object-src 'none'; base-uri 'none'` only, since the demo app
  loads stylesheets and fonts from three CDNs and renders `<style>` elements (a separate item gives it a policy).

## Current state

Fixed on `work/r4-portal-guard`.

## Plan

Done as above.

## Done when

`routes::browser::tests::every_answer_carries_the_security_headers` passes: `GET /` (the portal) has the portal
policy with every inline script's hash and no `unsafe` in `script-src`, `GET /api/status`, an unknown API route,
`/health` and a guard refusal have `DEFAULT_CSP`, `/demo/` has `DEMO_CSP`, and all carry the framing, sniffing and
referrer headers. It failed with the layers unwired. In headless Chrome (Playwright 1.59), the real export served
with these headers by a stand-in serve shows no CSP violation and hydrates (sign-in page, sign-in by link); with
`script-src 'self'` alone (the control) Chrome blocks exactly its 7 inline scripts, naming the same 7 hashes the
policy carries.

## Notes

Showcase mode serves no portal files but gets the API's headers. Browser proof artefacts: the round's scratchpad
(`work-r4-portal-guard/`: `fake_serve.py`, `probe.mjs`, the three probe reports and screenshots).
