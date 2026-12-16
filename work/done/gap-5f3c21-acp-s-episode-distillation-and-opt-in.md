+++
id = "gap-5f3c21"
kind = "gap"
title = "ACP's episode distillation and opt-in dream run detached from the prompt and the server: nothing owns their tasks, so the server's exit at EOF can cut a distillation off mid-way"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-acp", "roko-neuro"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "b6c7860fd"
source = "bug-0e081d's plan step 2: what handle_session_prompt still leaves running once its learning writes settle (W2, refactor round 2026-12-09)"
discovered_from = "agent:W2 (refactor round 2026-12-09), while fixing bug-0e081d"
anchors = ["crates/roko-acp/src/bridge_events/cost.rs::append_acp_episode", "crates/roko-neuro/src/episode_completion.rs::spawn_episode_distillation", "crates/roko-acp/src/handler.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-0e081d"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn the_server_waits_at_eof_for_the_work_its_prompts_started' crates/roko-acp/src/handler.rs && cargo test -p roko-acp --lib the_server_waits_at_eof_for_the_work_its_prompts_started"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:37:07Z"
commit = "3eef23a8b"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:30Z"
forced = false
evidence = "3eef23a8b: roko-neuro's spawn_episode_distillation and spawn_recorded_episode_distillation return their JoinHandle; ACP's BackgroundWork (crates/roko-acp/src/background.rs), shared by the SessionManager's sessions, holds the distillation and dream tasks; serve() waits up to 30 s when stdin closes and aborts and logs what still runs. Dreams themselves unchanged (held). Test the_server_waits_at_eof_for_the_work_its_prompts_started fails when serve does not wait and passes now; BackgroundWork tests cover waiting, the bound and pruning."
+++

## Problem

An ACP prompt starts two kinds of model-backed work it never waits for: the distillation of its episode
(`spawn_acp_distillation`, through roko-neuro's `spawn_episode_distillation`, a detached `tokio::spawn`) and, when
`learning.dreams.trigger_on_acp_episodes` is on, a dream (`maybe_spawn_dream_consolidation`). Nothing owns their
tasks. When the editor closes stdin, the ACP server finishes its running prompts and returns, and the process exit
cuts these tasks off wherever they are: a distillation's model call, its knowledge-store write, or its spend record.

## Why it matters

Goal core. A distillation cut off at exit loses what the episode would have taught, without a trace; and a caller
of `handle_session_prompt` cannot wait for the prompt's work to settle. bug-0e081d made the prompt's local learning
records (episode, experiment receipt, efficiency row, router observation) settle before it returns; these two are
the rest.

## Where

- `crates/roko-acp/src/bridge_events/cost.rs`: `append_acp_episode` calls `spawn_acp_distillation` and
  `maybe_spawn_dream_consolidation`, both fire-and-forget.
- `crates/roko-neuro/src/episode_completion.rs::spawn_episode_distillation` returns no handle.
- `crates/roko-acp/src/handler.rs`: the request loop's EOF path awaits running prompts, then returns.

## Plan

1. Return the `JoinHandle` from `spawn_episode_distillation` / `spawn_recorded_episode_distillation` and from the
   dream spawn (other callers may drop it).
2. Keep the handles in a `JoinSet` the server owns (per session or per server), and await them at EOF with a bound,
   logging the ones cut off.
3. A test: a prompt with a fake distiller whose call waits on a signal, then EOF; the server waits for the
   distillation before it returns.

## Done when

At EOF the ACP server waits (up to a bound) for the distillations and dreams its prompts started.
