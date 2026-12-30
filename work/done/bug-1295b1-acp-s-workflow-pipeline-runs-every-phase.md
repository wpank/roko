+++
id = "bug-1295b1"
kind = "bug"
title = "ACP's workflow pipeline runs every phase's Claude CLI with no contract: no MCP guard, no tier check, no role tool denials"
status = "done"
triage = "verified"
severity = "p1"
goal = "truth"
size = "S"
subsystem = ["roko-acp/runner"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "287455f16"
source = "audit safety-r2 SR2-02 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-02"
anchors = ["crates/roko-acp/src/runner.rs::run_claude_cli_via_agent", "crates/roko-acp/src/runner.rs::run_agent_phase", "crates/roko-agent/src/provider/claude_cli.rs::ClaudeCliAdapter"]
links = { depends_on = [], blocks = [], related = ["gap-5a09e2", "gap-6cbbe6", "gap-dc69ae"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rn 'build_settings_json()' crates/roko-acp/ && grep -qw 'fn the_strategist_phase_runs_claude_under_its_contract' crates/roko-acp/src/runner.rs && cargo test -p roko-acp --lib the_strategist_phase_runs_claude_under_its_contract"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T13:36:04Z"
commit = "287455f16"
executor = "claude-agent"
via = "manual"
model = "claude-opus-5-5"
forced = false
evidence = "287455f16: run_claude_cli_via_agent builds each ACP pipeline phase agent with ClaudeCliAdapter::create_agent under the phase SafetyLayer contract (the role bundled contract, as safety_layer_for_pipeline_role resolves it), with the session MCP config, the workdir, runner.dangerously_skip_permissions and bare mode; the hand-built ClaudeCliAgent with build_settings_json() is gone. So a phase gets the contract forbidden tools (and, with bug-1c8d6f, the web tools for every role but the researcher) as --disallowed-tools, its allow list as --tools, and settings whose mcp__.* PreToolUse hook holds every MCP call to the contract. Red first: the_strategist_phase_runs_claude_under_its_contract (a stand-in claude records its arguments) found no --disallowed-tools and only the Bash and file matchers on HEAD construction with only the command made a parameter; green after: Write and Edit denied, the mcp__.* matcher present. grep for build_settings_json() in crates/roko-acp finds nothing. rcargo test -p roko-acp 253 passed 0 failed; -p roko-agent 2251 passed 0 failed 28 ignored; -p roko-cli --lib dispatch 716 passed 1 ignored; clippy (acp, agent, cli, learn) -D warnings clean; nightly fmt."
+++

## Problem

ACP's workflow pipeline (`roko acp`: a prompt in a workflow template's mode, `/express` or `/full`) runs every
phase's Claude CLI with no contract.
`run_claude_cli_via_agent` hand-builds `ClaudeCliAgent::new("claude", …).with_settings_json(build_settings_json())`
and then `.with_mcp_config(…)`. `build_settings_json()` holds only the `bash` and `file` PreToolUse hooks: the `mcp`
hook, which holds every MCP call to the run's contract through `EffectiveToolPolicy`, is added only by
`build_settings_json_under(contract)`. No `--disallowed-tools` or `--tools` is passed either. The phase's
`SafetyLayer` (`safety_layer_for_pipeline_role`) is used for the pre- and post-dispatch checks only, never handed
to the agent.

So with `runner.dangerously_skip_permissions = true` (which ACP reads, and plan runs use), a Strategist, Reviewer,
Architect or Auditor phase can Write, Edit and run Bash; every phase has WebFetch and WebSearch; and every MCP
tool in the session's config runs whatever its server's tier. A reviewer reading injected text in the code under
review can merge through a sandboxed GitHub server.

## Why it matters

Round 2's claims do not hold on this path: "one per-call tool check on every agent path" (gap-5a09e2), "a
sandboxed server can't merge a PR" (gap-dc69ae), "the hook holds MCP tools" (gap-6cbbe6). ACP is an editor-facing
entry point, so this is a p1 security bug.

## Where

- `crates/roko-acp/src/runner.rs::run_claude_cli_via_agent`: the phase's agent; `run_agent_phase` calls it for
  the Strategist, Implementer and AutoFixer phases and for the Reviewer, Architect and Auditor reviews.
- `crates/roko-acp/src/runner.rs::safety_layer_for_pipeline_role`: the phase role's contract (the bundled one,
  with its roko-std profile's forbidden tools).
- `crates/roko-agent/src/provider/claude_cli.rs::ClaudeCliAdapter::create_agent`: the one Claude CLI construction
  (settings under the contract, `--disallowed-tools`, `--tools`, credential scrub, resource limits).

## Current state

Found by the round-3 safety audit (`tmp/refactor-2026-12-09/r3/audit/safety-r2.md`, SR2-02) and re-checked
against 552af8dad: as described.

## Plan

Build each phase's agent through `ClaudeCliAdapter::create_agent` with `AgentOptions { agent_contract: Some(<the
contract of the phase's SafetyLayer>), mcp_config, working_dir, dangerously_skip_permissions, bare_mode: true }`
and a `claude_cli` provider whose command is `claude`, keeping what the hand-built agent did otherwise (bare mode,
the default timeout and scrub). Delete the hand-built agent.

## Done when

The Strategist phase's command has `--disallowed-tools` naming Write and Edit and a `--settings` payload with the
`mcp__.*` matcher (`the_strategist_phase_runs_claude_under_its_contract`, a stand-in `claude` that records its
arguments), and `build_settings_json()` no longer appears in `crates/roko-acp`. The `[[verify]]` checks both.

## Notes

Every ACP role (`Strategist`, `Implementer`, `AutoFixer`, `Reviewer`, `Architect`, `Auditor`) has a bundled
contract, so no phase gets the deny-all fallback. Under a contract the Claude CLI's MCP hook judges every MCP tool
by the MCP spec's defaults (it may write and reaches the open world), so an ACP phase now calls no MCP tool the
contract does not name, as a plan run's Claude CLI agent already does; SR2-06 (hook ignores annotations) is the
follow-up that would let read-only tools through.
