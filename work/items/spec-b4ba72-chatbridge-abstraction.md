+++
id = "spec-b4ba72"
kind = "spec"
title = "ChatBridge Abstraction"
status = "open"
triage = "verified"
severity = "p2"
goal = "features"
hold = "Set aside per tldr/05 §3; Will chose hold over park on 2026-09-29 (dec-e70592). Remove this line to revive."
subsystem = ["roko-cli"]
created = 2026-09-21
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "tmp/backlog/archive/414-chat-bridge-abstraction.md#414 — ChatBridge Abstraction"
discovered_from = "audit:tmp/backlog/archive/414-chat-bridge-abstraction.md#414 — ChatBridge Abstraction"
anchors = ["crates/roko-runtime/src/platforms.rs::ChatBridge", "crates/roko-cli/src/chat_inline/", "crates/roko-cli/src/chat_session.rs", "crates/roko-cli/src/serve_client.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rq 'impl ChatBridge for' crates/roko-cli/src && grep -rq 'impl ChatBridge for' crates/roko-serve/src"
+++
agents have no channel-neutral conversation interface; every transport (CLI, portal WebSocket, Telegram, Discord) requires bespoke dispatch wiring. Roko has multiple conversation surfaces that each implement their own message plumbing. `roko chat` (direct CLI REPL in `crates/roko-cli/src/chat.rs`)…

Imported without verification from:
- `tmp/backlog/archive/414-chat-bridge-abstraction.md#414 — ChatBridge Abstraction`

How to verify: Check: `ChatMessage` and `ChatBridge` trait defined in `roko-core`; `TerminalChatBridge` wraps existing CLI chat with no behavior change; `PortalChatBridge` wraps WebSocket connections in `roko-serve` [evidence: 00-INDEX (2026-09-21) listed active: 2026-09-21 Channel/Webhook/Reactive Audit (#409-#4]

Verified 2026-09-28: partially implemented - a ChatBridge trait exists in roko-runtime (platforms.rs:268, not roko-core as specified) with Telegram/WhatsApp/Discord/Matrix/Mattermost/Slack adapters (roko-runtime/src/adapters/*), but no terminal (`roko chat`, chat.rs) or portal WebSocket (roko-serve) bridge implements it. Severity lowered p1 -> p2: architecture refactor with no user-facing breakage.

Re-verified 2026-09-29: unchanged. The trait is at roko-runtime/src/platforms.rs:289. The terminal (roko chat) and portal WebSocket bridges are still missing, and roko-cli and roko-serve do not reference ChatBridge.

2026-10-17 (gap-7ebc4f): `ChatBridge` (`crates/roko-runtime/src/platforms.rs`) now compiles behind roko-runtime's off-by-default `channels` feature, and the 18 tests in `platforms::tests` pass with `cargo test -p roko-runtime --features channels --lib platforms::`. The terminal and portal bridges are still missing, and nothing outside the feature references `ChatBridge`.

Checked 2026-10-27: The batch's 'touched' commits (chat.rs, chat_session.rs: cost rows, provider-health, isolation flags) are general chat-path work unrelated to ChatBridge; none references the trait. Still correctly held per dec-e70592.

2026-12-22 sweep: still as described at 0fce7fe60, and still under its hold. The anchor crates/roko-cli/src/chat.rs is gone: d2453235d (2026-12-16) folded the chat into one front end (crates/roko-cli/src/chat_inline/), one in-process turn engine (chat_session.rs) and one HTTP client (serve_client.rs), with one set of slash commands. A terminal ChatBridge would wrap that front end now. The ChatBridge contract stays parked behind the channels feature in roko-core and roko-runtime.
