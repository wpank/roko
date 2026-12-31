+++
id = "bug-ed20cf"
kind = "bug"
title = "roko agent chat ignores --workdir and --repo: it resolves the chat in the current directory"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/agent"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "30b906e0c"
source = "found while doing find-9e9384 (refactor round 4, 2026-12-30)"
discovered_from = "item:find-9e9384"
anchors = ["crates/roko-cli/src/agent_serve.rs::run", "crates/roko-cli/src/agent_serve.rs::resolve_chat_launch"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["find-9e9384"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn agent_chat_resolves_its_agent_in_the_workdir' crates/roko-cli && cargo test -p roko-cli agent_chat_resolves_its_agent_in_the_workdir"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T22:42:43Z"
commit = "30b906e0c"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "30b906e0c: agent_serve::run passes the workspace it is given (the global --workdir, else --repo) to the chat launch instead of std::env::current_dir(), so roko agent chat resolves its agent, config and sidecar registry there. agent_chat_resolves_its_agent_in_the_workdir (agent_lifecycle.rs) runs roko --workdir W agent chat --text from an empty directory, W naming a default agent: red on main (\"no agent specified and no healthy agents found\"), green now; the full roko-cli suite passes. The chat front end's other uses of the current directory are bug-1a1bfa; roko agent serve's are bug-1abafb."
+++

## Problem

`roko agent chat` ignores the global `--workdir` and `--repo`. `agent_serve::run` is given the workspace
(`resolve_workdir` in `commands/agent.rs`), but its `AgentCmd::Chat` arm resolves the chat in
`std::env::current_dir()` instead (`crates/roko-cli/src/agent_serve.rs`), so `roko --workdir ~/code/app agent chat`
picks the agent, the config and the sidecar registry of whatever directory the shell is in.

## Why it matters

CLAUDE.md says every command takes the global `--workdir`; chat hosts and scripts that start a chat for a project
pass it and get another project's agent or an "agent not found".

## Where

`crates/roko-cli/src/agent_serve.rs::run` (the `AgentCmd::Chat` arm), `resolve_chat_launch`, `resolve_chat_agent`.

## Plan

Use the `workdir` `run` is given in the chat arm, as the other `agent` subcommands do; add a test that a chat launch
resolves its agent in `--workdir`.

## Done when

`agent_chat_resolves_its_agent_in_the_workdir` passes.

## Notes

Found by the r4-cli-misc worker while doing find-9e9384 (round 4, 2026-12-30), which changed the same arm to read
the global `--model`.
