+++
id = "bug-3e0482"
kind = "bug"
title = "A Perplexity model without tools drops the caller's system prompt: PerplexityAdapter builds PerplexityChatAgent without with_system_prompt, so a no-tools Sonar model runs without the task's instructions"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-agent/provider"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "df58bce42"
source = "agent:refactor-2026-12-09 RG1 (providers2)"
discovered_from = "gap-38e879 (refactor round 2026-12-09)"
anchors = ["crates/roko-agent/src/perplexity/adapter.rs::PerplexityAdapter", "crates/roko-agent/src/perplexity/chat.rs::PerplexityChatAgent"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["gap-38e879"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_perplexity_model_without_tools_sends_the_system_prompt' crates/roko-agent/src && cargo test -p roko-agent --lib a_perplexity_model_without_tools_sends_the_system_prompt"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T17:18:40Z"
commit = "df58bce42"
forced = false
evidence = "PerplexityAdapter create_agent passes options.system_prompt to the no-tools PerplexityChatAgent with with_system_prompt (crates/roko-agent/src/perplexity/adapter.rs). Red first: a_perplexity_model_without_tools_sends_the_system_prompt (roko-agent provider/mod.rs, a scripted chat server behind create_agent_for_model) failed before (the request held only the user message) and passes; roko-agent perplexity tests and the full roko-agent suite pass."
+++

## Problem

A Perplexity model that calls no tools (`supports_tools = false`, e.g. `sonar`) never sees the caller's system
prompt. `PerplexityAdapter::create_agent` (crates/roko-agent/src/perplexity/adapter.rs) builds
`PerplexityChatAgent` with the model, name and search options only; it never calls `with_system_prompt`, so
`AgentOptions::system_prompt` (the task's role prompt, the research prompt, the chat preamble) is dropped and the
request carries the user prompt alone. The tool-calling path (`perplexity_tool_loop_agent`) does pass it.

Seen by reading the code on 2026-12-11 while moving the Perplexity paths onto the OpenAI-compatible client
(gap-38e879); not fixed there, to keep that change behaviour-neutral.

## Why it matters

Research and plan tasks routed to a no-tools Sonar model run without their instructions (output format, scope,
citation rules), so their answers are worse and can fail their checks for reasons the run never shows.

## Where

- `crates/roko-agent/src/perplexity/adapter.rs::PerplexityAdapter` (the no-tools branch of `create_agent`)
- `crates/roko-agent/src/perplexity/chat.rs::PerplexityChatAgent::with_system_prompt` (exists, only tests call it)

## Current state

Open. `PerplexityChatAgent` already sends a system message when one is set
(`perplexity_chat_agent_system_prompt_injected_as_first_message`).

## Plan

1. Red first: an adapter test that builds a no-tools Perplexity model with `AgentOptions::system_prompt` set,
   against a scripted server, and asserts the request's first message is that system prompt.
2. In the no-tools branch, call `with_system_prompt(prompt)` when `options.system_prompt` is set.

## Done when

The verify passes: the adapter's no-tools Perplexity agent sends the caller's system prompt as the first message.

## Notes

Found by RG1 (providers2) in the 2026-12-09 refactor round.
