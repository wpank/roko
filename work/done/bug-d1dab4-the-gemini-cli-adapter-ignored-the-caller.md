+++
id = "bug-d1dab4"
kind = "bug"
title = "The Gemini CLI adapter ignored the caller's role-scoped safety layer and ran every Gemini CLI agent as implementer under the default posture (sandbox level, contract, warrant and budget dropped)"
status = "done"
triage = "verified"
severity = "p1"
goal = "truth"
size = "S"
subsystem = ["roko-agent/provider"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "209af05ea"
source = "audit agent-providers PROV-05 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RB1 (providers)"
anchors = ["crates/roko-agent/src/provider/gemini_cli.rs::GeminiCliAdapter", "crates/roko-agent/src/provider/mod.rs::AgentOptions"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_gemini_cli_agent_runs_under_the_caller_s_safety_layer' crates/roko-agent/src/provider/gemini_cli.rs && ! grep -q 'with_defaults().with_role(\"implementer\")' crates/roko-agent/src/provider/gemini_cli.rs && cargo test -p roko-agent --lib provider::gemini_cli::tests::a_gemini_cli_agent_runs_under_the_caller_s_safety_layer"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T17:48:36Z"
commit = "209af05ea"
forced = false
evidence = "209af05ea on work/refactor-providers. GeminiCliAdapter takes its safety layer from AgentOptions::safety_layer_for (the caller layer, else the scoped one, else SafetyLayer::with_defaults with a warning) instead of building with_defaults().with_role(\"implementer\"); the Codex CLI and Gemini native adapters use the same helper. Red first: a_gemini_cli_agent_runs_under_the_caller_s_safety_layer (fake gemini script: a quarantined reviewer layer must refuse the spawn, and the layer scrub pattern must clean the output) failed before and passes after; roko-agent lib provider:: gemini:: 316 passed; clippy -p roko-agent clean."
+++

## Problem

`GeminiCliAdapter::create_agent` built its `ExecAgent` with
`SafetyLayer::with_defaults().with_role("implementer")` and never read `AgentOptions::safety_layer`, which
`create_agent_for_model` always fills with the caller's role-scoped layer. Every Gemini CLI agent therefore ran
as `implementer` under the default posture, whatever the caller asked for: a `reviewer` or `scout` task, a task
contract, a configured `[runner] sandbox_level`, a warrant or a safety budget were all dropped. `ExecAgent` uses
its layer for the pre-spawn `check_exec_command` (sandbox level, rate limit keyed by role, warrant capability,
bash and git policy, budget) and for scrubbing the output (`scrub_text`).

Seen with a fake `gemini` script: a layer with `sandbox_level = Quarantine` (which refuses every subprocess)
in `AgentOptions` did not stop the CLI; it ran and its output came back unscrubbed by the layer's own pattern.

## Why it matters

A fail-open on the role boundary: CLAUDE.md says missing or unknown safety contracts fail closed. The Codex CLI
adapter on the same `ExecAgent` read the caller's layer; the Gemini CLI one (since 72e0a76b85, 2026-09-04) did not.

## Where

- `crates/roko-agent/src/provider/gemini_cli.rs::GeminiCliAdapter` (`create_agent`)
- `crates/roko-agent/src/provider/mod.rs::AgentOptions` (`safety_layer_for`, the one resolution rule)
- Reached from `create_agent_for_model` (provider/mod.rs) for any model whose provider has `kind = "gemini_cli"`.

## Current state

Fixed on work/refactor-providers: `AgentOptions::safety_layer_for(agent)` returns the caller's layer, else the
scoped one, else `SafetyLayer::with_defaults()` with a warning. The Gemini CLI, Codex CLI and Gemini native
adapters all use it (the latter two had inline copies of the same rule).

## Plan

1. Red: a unit test with a fake `gemini` that a quarantined `reviewer` layer refuses the spawn, and that the
   layer's own scrub pattern cleans the output.
2. Take the layer from the options through one helper; drop the adapter's own layer.

## Done when

The verify passes: the named test exists and passes, and the adapter no longer builds a layer of its own.

## Notes

- Not done here (follow-up, needs a real Gemini CLI to check flags against): derive Gemini's `--sandbox` /
  approval flags from `safety.sandbox_level` the way `codex_sandbox_args` does for Codex.
- The Hermes (`acp_agent.rs`, `http_adapter.rs`, `oneshot_agent.rs`) and OpenClaw agents also hold a
  `SafetyLayer::with_defaults()` of their own, but use it only to scrub output with the default patterns, which
  `from_config` does not change; PROV-11 (thread-locals and a resolved options type) is the structural fix.
- Source: tmp/refactor-2026-12-09/audit/agent-providers.md, PROV-05.
