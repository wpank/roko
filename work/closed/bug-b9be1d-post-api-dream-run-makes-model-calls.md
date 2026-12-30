+++
id = "bug-b9be1d"
kind = "bug"
title = "POST /api/dream/run makes model calls whenever providers are configured"
status = "superseded"
triage = "verified"
severity = "p2"
goal = "learning"
subsystem = ["roko-serve/dream", "roko-dreams"]
created = 2026-09-28
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "local-audit-2026-09-26"
discovered_from = "audit:local-defect-review-2026-09-26 (untracked design notes)"
anchors = ["crates/roko-dreams/src/runner.rs::build_agent", "crates/roko-dreams/src/runner.rs::build_dream_review_dispatcher_with_model_caller"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn quick_dream_run_makes_no_model_calls' crates/roko-serve/ && cargo test -p roko-serve routes::dream::tests::quick_dream_run_makes_no_model_calls"

[closed]
at = 2026-12-22
by = "refactor-2026-12-09"
evidence = "009304de3 (2026-12-10) deleted crates/roko-serve/src/routes/dream.rs (189 lines) with POST /api/dream/run and GET /api/dream/journal, so no dashboard click or HTTP call can start a dream cycle; nothing in crates/ or apps/ references dream/run, and run_dream_cycle_now (crates/roko-serve/src/dreams.rs:199), which the route used, has no caller left. Dream cycles now start only from `roko knowledge dream run` and the daemon's resident loop (crates/roko-cli/src/daemon.rs:481), which are outside this bug's premise."
+++

The route builds a `DreamLoopConfig` with a placeholder agent command (`routes/dream.rs:64-69`), but `build_agent` (`roko-dreams/src/runner.rs:92`) ignores the command whenever the workspace has `[providers]` or `[models]` and dispatches review-agent calls with `agent.default_model` (`:97-105`).
A dashboard "run dream" click therefore spends model tokens with no budget, confirmation or cost accounting.
Fix: make model use explicit (e.g. `mode = quick|full`, quick makes no model calls), cap and account the spend, and report it in the response.

2026-12-22 sweep at 0fce7fe60: superseded by 009304de3, which deleted roko-serve's dream routes (routes/dream.rs) as lab-only routes; serve has no HTTP way to run a dream cycle. roko_serve::dreams::run_dream_cycle_now is left without a caller.
