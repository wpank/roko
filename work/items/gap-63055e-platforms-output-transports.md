+++
id = "gap-63055e"
kind = "gap"
title = "Platforms & Output Transports"
status = "open"
triage = "verified"
severity = "p2"
goal = "features"
hold = "Set aside per tldr/05 §3; Will chose hold over park on 2026-09-29 (dec-e70592). Remove this line to revive."
subsystem = ["roko-runtime/platforms"]
created = 2026-09-07
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "tmp/backlog/archive/224-platforms-and-transports.md#224 — Platforms & Output Transports"
discovered_from = "audit:tmp/backlog/archive/224-platforms-and-transports.md#224 — Platforms & Output Transports"
anchors = ["crates/roko-runtime/src/platforms.rs::ChatBridge", "crates/roko-runtime/src/platforms.rs::PlatformRegistry", "crates/roko-runtime/src/adapters/telegram.rs", "crates/roko-runtime/src/adapters/slack.rs", "crates/roko-runtime/src/adapters/discord.rs", "crates/roko-core/src/config/platforms.rs"]
links = { depends_on = [], blocks = [], related = ["spec-b3ab28"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qE '^pub mod platforms' crates/roko-runtime/src/lib.rs && grep -qE '^pub mod platforms' crates/roko-core/src/config/mod.rs && ! grep -rqE '(telegram|slack|discord)-stub-' crates/roko-runtime/src/adapters && grep -rqE 'PlatformRegistry' crates/roko-serve/src crates/roko-cli/src"
+++
operators have no way to converse with roko through messaging platforms; all interaction requires the local terminal. Hermes supports ~30 messaging platforms (Telegram, Discord, Slack, WhatsApp, LINE, Signal, Matrix, IRC, Nostr, X/Twitter, Reddit, email, SMS, Twitch, etc.) as first-class output…

Imported without verification from:
- `tmp/backlog/archive/224-platforms-and-transports.md#224 — Platforms & Output Transports`

Some cited files are gone: `crates/roko-mcp-slack/`.

How to verify: Check: `[platforms.*]` config section exists in `roko.toml` schema; `PlatformTransport` trait defined with send/listen/health/disconnect; At least 3 platform adapters work end-to-end: Slack (existing MCP), Telegram (new), Discord (new) [evidence: 00-STATUS-SUMMARY 3. Open / P1 -- High (Open): XL | 3 |]

Verified 2026-09-28: the scaffolding exists, but no platform works end to end. Commit 9c6ec420c added [platforms]/[channels] config (crates/roko-core/src/config/platforms.rs, channels.rs), a ChatBridge trait with a platform registry (crates/roko-runtime/src/platforms.rs:289, :442), and adapters for Slack, Telegram, Discord, WhatsApp, Matrix and Mattermost. The adapters are stubs: telegram.rs:1 says so, and send_message returns a fake `telegram-stub-...` ID (:94-97). No roko-serve or roko-cli code constructs or starts an adapter. Subsystem corrected to roko-runtime/platforms, since the roko-mcp-slack crate is gone. Severity lowered p1 to p2 because this is a new product surface, not the core loop.

Re-verified 2026-09-29: still open, and the scaffolding recorded on 2026-09-28 is not compiled. crates/roko-runtime/src/lib.rs has no `mod platforms`, `mod adapters` or `mod channel_binding`, and crates/roko-core/src/config/mod.rs has no `mod platforms` or `mod channels`, so the ChatBridge trait, the six adapters and the [[platforms]] config are dead files that may not build. A fix must first wire these modules into their crates.

2026-10-15 (status-quo decision 12, tmp/status-quo/2026-10-15/DECISIONS-2026-10-15.md): stays held. The files this item anchors (crates/roko-runtime/src/platforms.rs, channel_binding.rs, adapters/) are not declared in crates/roko-runtime/src/lib.rs at b42578bab, so they are never compiled; gap-7ebc4f parks them behind an off-by-default `channels` feature so they build and test on demand. Reviving this item starts from that feature.

2026-10-17 (gap-7ebc4f): parked, still not wired. `crates/roko-runtime/src/lib.rs` now declares `platforms`, `adapters` and `channel_binding` behind roko-runtime's `channels` feature. The feature is off by default and also turns on roko-core's `channels`, which declares `config::platforms` and `config::channels`. Apart from rustfmt and two clippy fixes (each adapter's `platform_id` returns `&'static str`, and `PlatformCapabilities` derives `Default`), the files compiled as they were. Their tests pass with `cargo test -p roko-runtime --features channels --lib` (platforms 18, adapters 45, channel_binding 4) and `cargo test -p roko-core --features channels --lib -- config::channels config::platforms` (14). A default build still leaves them out, and nothing in serve or the CLI uses them. gap-092d24 tracks the seven other channel-layer orphans in roko-runtime (`delivery.rs`, `message_formatter.rs`, …) and roko-serve's `routes/platforms.rs`; bug-2d3249 tracks the adapters' byte-120 preview slice, which panics on multibyte text.

Checked 2026-10-27: 2026-10-26 re-verify at 15335e2f9: unchanged since the 2026-10-17 note; still no PlatformRegistry caller in roko-serve or roko-cli, stub adapters unchanged.

2026-12-22 sweep at 0fce7fe60: unchanged. Still stubs behind roko-runtime's and roko-core's channels feature (config::platforms at roko-core/src/config/mod.rs:33); no PlatformRegistry or ChatBridge use in roko-serve or roko-cli. c99e07aa4 (2026-12-16) deleted roko-serve's routes/platforms.rs with the other unused route groups.
