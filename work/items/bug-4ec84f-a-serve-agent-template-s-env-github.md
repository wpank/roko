+++
id = "bug-4ec84f"
kind = "bug"
title = "A serve agent template's {{env.GITHUB_TOKEN}} placeholder renders the real token into the system prompt sent to the model provider"
status = "open"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-serve/templates"]
created = 2026-12-15
updated = 2026-12-15
last_verified = 2026-12-15
source = "refactor round 2 (R2-N1 docs) while writing docs/v3 pages for gap-de6f67"
discovered_from = "gap-de6f67"
anchors = ["crates/roko-serve/src/templates.rs::render_prompt_with_signal"]
links = { depends_on = [], blocks = [], related = ["gap-de6f67"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q '\"env.GITHUB_TOKEN\".to_string()' crates/roko-serve/src/templates.rs"
+++

## Problem

`render_prompt_with_signal` (`crates/roko-serve/src/templates.rs`) inserts
`env.GITHUB_TOKEN = std::env::var("GITHUB_TOKEN")` into the values it substitutes into a template's system prompt.
Any agent template (`.roko/templates/`, or one a subscription dispatches on a webhook) that writes
`{{env.GITHUB_TOKEN}}` sends the token to the model provider, and into whatever the provider logs. No shipped
template uses it today (only a test template does), so the leak is latent.

## Why it matters

roko otherwise keeps credentials out of prompts and child processes (`roko_core::child_env`, `CredentialScrub`, the
output scrubbers); this placeholder is a documented-looking way to put a credential in front of a model.

## Where

`crates/roko-serve/src/templates.rs::render_prompt_with_signal` and its test.

## Plan

Delete the placeholder (an agent that needs GitHub gets it through the GitHub MCP server, whose `env` carries the
token), and make rendering refuse any `{{env.*}}` that names a credential-like variable.

## Done when

The verify passes, and a test shows a template naming `{{env.GITHUB_TOKEN}}` renders without the token.
