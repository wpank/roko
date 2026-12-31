+++
id = "bug-51fc19"
kind = "bug"
title = "Three CLI messages and flags were not so: unit-interval flags blamed a decay factor, worker's PORT beat --port, and resume's bad-id hint pointed at a view without run ids"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/commands"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "d83e1c70a"
source = "round 4 CLI audit, finding CLI-16 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-16"
anchors = ["crates/roko-cli/src/commands/knowledge.rs::KnowledgeCmd", "crates/roko-cli/src/worker/mod.rs::run_worker", "crates/roko-cli/src/commands/plan.rs::cmd_resume"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'decay factor must be' crates/roko-cli/src/main.rs && ! grep -q 'std::env::var(\"PORT\")' crates/roko-cli/src/worker/mod.rs && grep -rqw 'fn unit_interval_flags_name_no_decay_factor' crates/roko-cli/src && grep -rqw 'fn worker_port_flag_beats_the_port_env' crates/roko-cli/src && grep -rqw 'fn resume_of_an_unknown_run_names_the_resume_command' crates/roko-cli/tests && cargo test -p roko-cli --bin roko -- unit_interval_flags_name_no_decay_factor worker_port_flag_beats_the_port_env && cargo test -p roko-cli --test cli_fallback resume_of_an_unknown_run_names_the_resume_command"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:39:45Z"
commit = "12b74c8c9"
forced = false
evidence = "12b74c8c9: parse_unit_interval replaces parse_decay_factor and names no quantity; worker --port is bound to PORT through clap (flag, else PORT, else 8080) and run_worker reads PORT no more; resume of an unknown run hints at the resume command roko status names. unit_interval_flags_name_no_decay_factor, worker_port_flag_beats_the_port_env (bin) and cli_fallback resume_of_an_unknown_run_names_the_resume_command were red before and pass after. Left from CLI-16: run <word> (bug-de9aa0, run_cmd.rs is r4-cli-consent), status --cfactor help texts (CLI-05), the plan status hint (CLI-02 and CLI-09)."
+++

## Problem

Three small things the CLI said or did that were not so (finding CLI-16):

1. `knowledge gc --threshold`, `knowledge export --min-confidence` and `knowledge import --min-confidence` are
   validated by `parse_decay_factor` (`crates/roko-cli/src/main.rs`), so a bad value reads "invalid decay factor" /
   "decay factor must be between 0.0 and 1.0" for flags that are not decay factors.
2. `roko worker --port 9000` listened on `$PORT` when it was set: `run_worker` read `PORT` after clap and let it
   beat the flag (`crates/roko-cli/src/worker/mod.rs`), the reverse of `roko serve` (`--port` > `PORT` > default).
3. `roko resume <unknown id>` said "hint: `roko status` lists the last runs", but status lists plans' runs without
   their run ids, which is what `roko resume <id>` takes.

## Why it matters

Each sends a person the wrong way: a message about the wrong quantity, a flag that silently does nothing when the
deploy environment sets `PORT`, a hint that does not lead to an id `resume` accepts.

## Where

`crates/roko-cli/src/main.rs` (`parse_decay_factor`, `Command::Worker`), `crates/roko-cli/src/commands/knowledge.rs`
(the flags), `crates/roko-cli/src/worker/mod.rs` (`run_worker`), `crates/roko-cli/src/commands/plan.rs`
(`cmd_resume`).

## Plan

1. One parser for a value in [0, 1] whose message names no quantity (clap already names the flag).
2. `#[arg(long, env = "PORT", default_value_t = 8080)]` (flag > env > default, as for serve) and delete the read in
   `run_worker`; `docker/worker.Dockerfile` passes no `--port`, so Railway's `PORT` still applies.
3. The hint names what status does show: the runs, and a stopped run's resume command (`roko run <dir>
   --resume-plan`, status's own Next line).

## Done when

The `[[verify]]` passes: no "decay factor" message for the unit-interval flags, `worker --port` bound to `PORT`
through clap, and the resume hint tested.

## Notes

Left from CLI-16, with reasons: `roko run <word>` naming a plan (run_cmd.rs, the file r4-cli-consent changes this
wave; filed separately); `status --cfactor`'s two help texts (CLI-05, r4-cli-status's); the `roko plan run plans/`
hint in `plan status` (the message CLI-02 and CLI-09 rewrite, r4-cli-status's and r4-cli-errors').
