+++
id = "find-19efd2"
kind = "finding"
title = "Command handlers are god functions (cmd_plan 1,196 lines, cmd_neuro 476) and util.rs is a grab-bag holding init, run, doctor, replay, index and runtime logic"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "4e723c27b"
source = "audit agent-cmd CMD-16 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/commands/plan.rs::cmd_plan", "crates/roko-cli/src/commands/util.rs", "crates/roko-cli/src/commands/knowledge.rs::cmd_neuro"]
links = { depends_on = [], blocks = [], related = ["gap-9681d2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = '''
python3 - <<'EOF'
import re,glob,sys
bad=[]
for f in sorted(glob.glob('crates/roko-cli/src/commands/**/*.rs',recursive=True)):
    s=open(f).read().split('\n')
    end=next((k for k,l in enumerate(s) if l.strip()=='#[cfg(test)]' and k+1<len(s) and re.match(r'\s*mod \w+',s[k+1])),len(s))
    for i,l in enumerate(s[:end]):
        if re.match(r'\s*(pub(\([^)]*\))? )?(const )?(async )?fn \w',l):
            d=0;o=False;j=i
            for j in range(i,len(s)):
                d+=s[j].count('{')-s[j].count('}');o=o or '{' in s[j]
                if o and d<=0: break
                if not o and s[j].rstrip().endswith(';'): break
            if j-i+1>150: bad.append(f'{f}:{i+1}')
sys.exit(1 if bad else 0)
EOF
'''

[closed]
at = 2026-12-17
at_ts = "2026-12-17T12:57:29Z"
commit = "4e723c27b"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "L"
claimed_at = "2026-12-17T10:40:59Z"
forced = false
evidence = "No function in crates/roko-cli/src/commands/ is over 150 lines (brace-matched scan; longest 148), util.rs 152 lines: the twelve left (dispatch_learn, cmd_index, cmd_plan, StatusDetails::lines, run_prompt_plan, build_graph_report, cmd_deploy_railway, collect_details, run_with_control_plane, cmd_plan_dir_status, cmd_init, plan_generate) split into documented steps (4e723c27b); plan validate/import take Args structs. main.rs main and dispatch_subcommand filed as find-58fbad. rcargo test -p roko-cli --bin roko 419 passed"
+++

## Problem

`status.rs` contains only `pub(crate) use super::util::cmd_status;`. `commands/init.rs` is not the `init` command: it is the library's `roko_cli::init` via `#[path = "commands/init.rs"]` (lib.rs:183), while the command handler `cmd_init` lives in util.rs. Capture-episode building (`build_capture_episode`, `persist_capture_episode`) and `preflight_provider_for_model` are runtime logic with no CLI concern.

## Why it matters

a 1,200-line match is unreviewable and untestable in parts; finding a command's code requires knowing util.rs; logic in the binary crate cannot be reused by roko-serve or ACP (which then grow their own).

## Where

commands/plan.rs:718-1914 (`cmd_plan`, 1,196 lines, one `match` over 20 subcommands with inline logic such as the `--from-backlog` generation loop at 1463-1540); commands/util.rs:694-1285 (`cmd_status`, 590 lines, five output modes); commands/knowledge.rs:825-1301 (`cmd_neuro`, 476 lines); main.rs:1935-2389 (`dispatch_subcommand`, 454 lines); commands/util.rs (2,987 lines) holding `cmd_init` (213), `cmd_run` (497, which `run_cmd.rs:231` delegates back to), `cmd_status` (694; `commands/status.rs` is a 3-line re-export), `cmd_doctor`, `cmd_replay`, `cmd_inject`, `cmd_index` (221 lines), the completion generators, the capture-episode builders (2563-2780) and the provider preflight (2780-2895)

## Current state

Not done in the 2026-12-09 refactor round (RC3 reached CMD-01..06, 08, 12 and 13 on work/refactor-cmd). Note
that work/refactor-cmd already removed the per-command `--workdir`/`--json` fields, the deprecated commands and
the typed-overrides layer, so line numbers in the audit text below have moved.

2026-12-16 (R2-5, work/r2-cli): done in part. util.rs is split by command (a5f1b8207: init_cmd, doctor,
replay, inject, index, completions; the `--serve/--share` path and the provider preflight in run_cmd.rs; two
dead preflight helpers deleted; util.rs 154 lines), the library `init` module lives at src/init.rs and is no
longer compiled into the binary twice, `cmd_plan` dispatches to `plan_list`, `plan_show`, `plan_create`,
`plan_generate`, `plan_regenerate`, `plan_status` and `cmd_plan_run` (cfe23a3fc; 214 lines, from ~1,200), and
`cmd_neuro` is gone (find-d17472). `roko run` and `roko plan run` take `#[derive(Args)]` structs
(`RunArgs`, 3153a3b81; `PlanRunArgs`, b4d8ee639), so main.rs no longer copies run's 18 fields into a mirror.
What remains of "no function over ~150 lines in commands/": research.rs `cmd_research` (615; its arms share a
preamble of ten locals, so it wants a context struct), job.rs `cmd_job` (518; `Create` and `Match` have 8 and 7
fields, so they want Args structs first), config_cmd.rs `cmd_plugin` (432), main.rs `dispatch_subcommand` (265)
and `main` (274), learn.rs `dispatch_learn` (230), index.rs `cmd_index` (222), and a dozen at 150-215.
commands/graph.rs is still compiled twice (lib.rs `#[path]` as `graph_command`, and the binary's
`commands::graph`), as init was. The other subcommands still destructure struct variants.

2026-12-16 (R2-12, work/r2-chat): research.rs, job.rs and config_cmd.rs's `cmd_plugin` are one documented
function per subcommand (research's share a `ResearchContext` and `run_research_agent`; `job create` and `job match`
take `#[derive(Args)]` structs), `dispatch_config` sends `init`, `providers`, `models` and `subscriptions` to one
function each, `cmd_provider_test` is its selection and its per-kind run, `run_gemini_grounded` builds its agent in
`gemini_research_agent`, and `cmd_serve` builds its server through `serve_runtime::build_server` (find-018585):
research.rs, job.rs, config_cmd.rs and show.rs have no function over ~150 lines. What remains: main.rs
`dispatch_subcommand` and `main`, learn.rs `dispatch_learn`, index.rs `cmd_index`, plan.rs `cmd_plan` and
`cmd_plan_dir_status`, run_cmd.rs `run_prompt_plan` and `run_with_control_plane`, diagnose.rs `build_graph_report`,
status.rs `lines` and `collect_details`, server.rs `cmd_deploy_railway`, init_cmd.rs `cmd_init`.

## Plan

one file per command, each with a thin handler: move `cmd_status` into status.rs, `cmd_run` into run_cmd.rs, `cmd_init` into a new `commands/init_cmd.rs` (and move the library `init` module out of `src/commands/` to `src/init.rs` so paths stop lying), `cmd_index` into `commands/index.rs`, completions into `commands/completions.rs`. Move `build_capture_episode`/`persist_capture_episode` and the preflight helpers into library modules (`runtime_feedback/episodes.rs` already owns episodes per CLAUDE.md). Split `cmd_plan` into one `async fn plan_<sub>(cli, args)` per subcommand with typed `#[derive(Args)]` structs instead of struct-variant destructuring.

## Done when

`wc -l crates/roko-cli/src/commands/util.rs` under ~400; no function over ~150 lines in commands/ (`awk` scan); `cargo test -p roko-cli` unchanged.

## Notes

Risk: big diffs collide with parallel work in plan.rs; do it in its own wave with no other plan.rs items.
Audit: tmp/refactor-2026-12-09/audit/cli-cmd.md CMD-16 (existing: gap-9681d2 (eprintln migration touches the same files)   reverses: none).
