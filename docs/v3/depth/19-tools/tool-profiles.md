# Tool Profiles

> Depth file for [19-TOOLS-PLUGINS](../../19-TOOLS-PLUGINS.md) -- which tools a role's agent may
> run: roko-std's role profiles, the rule for tools a domain owns, the tool policy that applies
> them on every call, and the configuration that narrows them.

---

## 1. Overview

No profile loads tools for a role. roko-std's registry holds its sixteen local tools, the 19
`github.*` definitions and, in a build with `--features chain`, the 17 `chain.*` tools; a run
adds the tools of the MCP servers and plugins it loads. What a role's agent may run is decided
call by call: roko-agent's tool policy (`EffectiveToolPolicy`,
`crates/roko-agent/src/safety/tool_policy.rs`) refuses a call before any hook or handler runs,
and a CLI agent's own tool flags are narrowed to match (section 2).

Four sources narrow a role's tools:

| Source | What it gives | Where |
|---|---|---|
| The role's contract | The tools the role may never run: its role profile's denied tools, as a `ForbiddenTools` rule | `AgentContract::load_for_role`, `crates/roko-agent/src/safety/contract.rs` |
| The task | `allowed_tools` and `denied_tools` in `tasks.toml`; a task with no `denied_tools` gets its role's | `apply_role_tool_defaults`, `crates/roko-cli/src/task_parser.rs` |
| The operator | `[agent.roles.<role>] tools`, tool-name globs the role is held to | `RoleOverride::tools`, `crates/roko-core/src/config/agent.rs` |
| The tool loop | The capabilities it grants every call (`ToolContext::capabilities`): the network to the researcher alone | `tool_loop_grant`, `crates/roko-agent/src/safety/tool_policy.rs` |

No command-line flag or environment variable selects tools.

---

## 2. Role Profiles

A role's restrictions are written once, in roko-std's role profiles
(`RoleToolProfile`, `crates/roko-std/src/roles.rs`). Each holds a denylist of canonical tool
names: the tools the role may never run. The five file editors are `write_file`, `edit_file`,
`multi_edit`, `apply_patch` and `notebook_edit`.

| Profile | Denied |
|---|---|
| Implementer | `web_fetch`, `web_search`: the researcher reads the web (q-d5b61d) |
| Researcher | the five file editors, `bash` |
| Reviewer | the five file editors |
| Strategist | the five file editors, `bash`, `run_tests` |
| Scribe | `bash`, `run_tests` |

`role_tool_profile` maps a role label to its profile, and `denied_tools_for_role` gives that
profile's denied tools:

| Role labels | Profile |
|---|---|
| `implementer` | Implementer |
| `researcher` | Researcher |
| `reviewer`, `auditor`, `quick-reviewer`, `critic` | Reviewer |
| `strategist`, `architect`, `pre-planner` | Strategist |
| `scribe`, `doc-verifier` | Scribe |
| Any other label (`auto-fixer`, `refactorer`, ...) | None: no tool is denied by profile |

A profile names no tools a role may run, only those it may not: a reviewer's agent is refused
the file editors but not `bash` or `run_tests`. The denials reach a call three ways:

- **The contract.** `AgentContract::load_for_role` reads the role's bundled contract
  (`crates/roko-agent/src/safety/contracts/<role>.yaml`, for `architect`, `auditor`,
  `auto-fixer`, `implementer`, `quick-reviewer`, `researcher`, `reviewer`, `scribe` and
  `strategist`) and adds its profile's denied tools as a `ForbiddenTools` rule. The contracts
  name no tools themselves. A role with no bundled contract gets the restricted fallback, which
  allows no tool, unless `[agent.roles.<role>] tools` lists some.
- **The task.** A task that sets no `denied_tools` gets its role's (`apply_role_tool_defaults`).
  Plan generation and `roko plan validate` read what a role may do from the same contract and
  denials (`role_capabilities`).
- **The CLI agents.** The Claude CLI gets the contract's allowlist as `--tools` and its denials
  as `--disallowed-tools`, in Claude's own names: an implementer's is `WebFetch,WebSearch`. The
  Gemini CLI gets, in the system settings roko writes for the run, the built-in tools the
  contract permits (`permitted_gemini_tools`, `crates/roko-agent/src/provider/gemini_cli.rs`).

---

## 3. Tools a Domain Owns

A domain profile (`DomainToolProfile`: `coding`, `chain`, `research` and `general`) names the
tools its domain owns by name prefix. Only the chain domain owns any: the `chain.*` tools.
Graph dispatch denies a task the tools another domain owns unless its `allowed_tools` names
them (`task_denied_tools`, `crates/roko-cli/src/graph_task_dispatch/routing_context.rs`). A
task with no domain counts as coding, so no coding task is offered `chain.transfer` or
`chain.swap`.

---

## 4. The Tool Policy

`EffectiveToolPolicy` puts the four sources together, and the dispatcher asks it once per call.
A tool is refused when

1. the role's contract or the task denies its name;
2. a list that narrows the role's tools (the contract's or the task's allowlist, or
   `[agent.roles.<role>] tools`) does not name it;
3. it needs a capability that is not granted. The tool loop's grant applies to every tool. A
   tool that is not one of roko-std's sixteen (an MCP server's, a plugin's) needs the role's
   grant as well, unless the contract's own `allowed_tools` or `[agent.roles.<role>] tools`
   names it exactly. A glob never lifts the grant, and neither does the task's list, which a
   model writes into the plan: both only narrow. roko-std's sixteen are the definitions
   roko-std marks as its own (`ToolSource::Std`), not any tool under one of their names.

The role grants a capability when its name rules let it run every one of roko-std's tools that
needs it: writing, the five file editors; running commands, `bash` and `run_tests`; the network,
`web_fetch` and `web_search`, with no `NoNetworkAccess` invariant in its contract (the auditor's,
quick-reviewer's, reviewer's and scribe's contracts have one); reading, `read_file`, `grep`,
`glob` and `ls`; git, writing and running commands both. So a researcher,
which may not edit files, may not call an MCP server's `write_file` or a plugin's editor either,
and a tool nothing names fails closed.

A provider's pre-check of the calls in a response has no tool definitions to check, so it gets the
name rules alone (`EffectiveToolPolicy::check_name`).

A capability is a [permission flag](tool-categories.md#3-permission-flags) of the tool's
definition, never its category.

---

## 5. Configuration

To narrow what a role's agent may run, list its tools in `[agent.roles.<role>] tools`. Each entry
is a glob: `*` matches any run of characters.

```toml
[agent.roles.reviewer]
tools = ["read_file", "grep", "glob", "run_tests"]
```

roko.toml has no `[tools]` section: the `allow`, `deny` and `[tools.profiles.<name>]` lists it
took narrowed no tool call, so it was removed (gap-0ea248), and an old file that still has one
loads with a warning ([19-TOOLS-PLUGINS section 14](../../19-TOOLS-PLUGINS.md#14-tool-configuration)).

An MCP server's tools come from the MCP config file ([MCP Architecture](mcp-architecture.md)),
and a plugin's from its manifest
([Plugin Loading and Admission](plugin-loading-and-admission.md)).

---

## 6. What a Role May Do

One function answers what a role may do: `role_permissions`
(`crates/roko-agent/src/safety/tool_policy.rs`), the tool policy's role grant for the role's
contract within its tool loop's grant (`EffectiveToolPolicy::granted`). Meta-agent delegation
and roko serve's meta-agent grant ceilings, ACP's session ceiling, the built-in role manifest
(`RoleProfile::builtin`) and `AgentIdentity` read it, and roko serve lists the tools a template
that names none gets from the same policy (`role_policy`, in `default_allowed_tools_for_role`).
No other per-role table exists (gap-1149ce, Will's decision of 2026-12-17: the profiles win, and
the network stays the researcher's).

| Roles | May do |
|---|---|
| `researcher` | read, network |
| `implementer`, `auto-fixer` | read, write, exec, git |
| `scribe`, `doc-verifier` | read, write |
| `auditor`, `quick-reviewer`, `critic` | read, exec |
| `strategist`, `architect`, `pre-planner` | read |
| Every other role (`refactorer`, `merge-resolver`, `conductor`, the testers and validators) | nothing: with neither a contract nor a profile, it gets the restricted fallback's grant |

The network is the researcher's alone: a tool loop grants it only to the role whose profile
reads the web (`roko_std::role_reads_the_web`) and whose contract permits it, whatever other
profiles name the web tools (gap-da31f2). A CLI provider runs its own tools, so its adapter
reads the same answer (`role_network`) and switches the CLI's web off for every other role:
the Claude CLI gets `WebFetch` and `WebSearch` in `--disallowed-tools`, Codex's sandbox loses
its network and web search, and the Gemini CLI's settings leave out its web tools (bug-1c8d6f).
The Cursor CLI, Cursor's ACP fallback, Hermes and an OpenClaw ACP session cannot be told, so a
contract that keeps its role off the network, forbids tools or names the only ones it may call is
refused for them (`roko-agent/src/provider/contract_support.rs`). A model that searches the web
on its provider's side cannot be told either (`searches_the_web`: every Perplexity model but an
embedding one, Sonar on another provider, OpenAI's `-search-preview` and `-search-api` models,
an OpenRouter `:online` model), so it is refused for every role but the researcher, by the agent
factory and by Graph dispatch, whose failover moves the task on; and the Gemini API asks for
Google Search grounding only for a role that may reach the network, so for any other a grounding
model runs on roko's tool loop without it (bug-cf376b). A
role with a profile but no contract (`critic`,
`pre-planner`, `doc-verifier`) gets its profile's tools here: a contract that holds only the
tools its profile denies. A role with neither gets what dispatch runs it under, the restricted
fallback (section 2), which grants nothing, so safety fails closed and the meta-agent ceilings
agree with dispatch. Dispatch runs every role without a contract under that fallback, and a
plan task, `roko run --role` and ACP declare only roles that have a contract.
