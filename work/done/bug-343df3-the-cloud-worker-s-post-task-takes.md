+++
id = "bug-343df3"
kind = "bug"
title = "The cloud worker's POST /task takes any caller on 0.0.0.0, logs the GitHub token, and runs a command and removes a directory the request names"
status = "done"
triage = "verified"
severity = "p0"
goal = "release"
size = "M"
subsystem = ["roko-cli/worker", "roko-serve/deploy"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "4d2c95caf"
source = "audit safety-r2 SR2-01 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-01"
anchors = ["crates/roko-cli/src/worker/handler.rs::build_router", "crates/roko-cli/src/worker/handler.rs::run_task", "crates/roko-cli/src/worker/cloud.rs::CloudExecution", "crates/roko-cli/src/worker/mod.rs::run_worker", "crates/roko-serve/src/deploy/mod.rs::bearer_is_worker_token", "crates/roko-serve/src/routes/deployments.rs::proxy_task", "crates/roko-cli/src/commands/server.rs::railway_worker_env"]
links = { depends_on = [], blocks = [], related = ["bug-144e17", "gap-46c6b6", "bug-444a34"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn task_and_status_need_the_task_token' crates/roko-cli/src/worker/handler.rs && grep -qw 'fn a_repository_that_is_a_path_is_refused_before_any_filesystem_call' crates/roko-cli/src/worker/handler.rs && grep -qw 'fn the_task_log_names_the_params_and_holds_no_value' crates/roko-cli/src/worker/handler.rs && grep -qw 'fn deployments_task_proxy_needs_the_worker_s_task_token' crates/roko-serve/src/routes/deployments.rs && cargo test -p roko-cli --lib worker:: && cargo test -p roko-serve --lib deploy && cargo test -p roko-cli --bin roko railway_"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:11:28Z"
commit = "4d2c95caf"
forced = false
evidence = "The worker POST /task and GET /status need Authorization: Bearer ROKO_WORKER_TOKEN, compared in constant time (roko_serve::deploy::bearer_is_worker_token); roko worker --bind (default 0.0.0.0) refuses a non-loopback address without a token and its startup line says when loopback admits any local caller; create_deployment and roko deploy railway --workers mint a token per worker (deploy::mint_worker_token), serve keeps it in memory only (Deployment::task_token) and proxy_task sends it (409 after a restart). A task naming github_mcp_command, github_mcp_args, workspace_dir or plan_dir is refused (the worker env ROKO_WORKER_GITHUB_MCP_COMMAND, ROKO_WORKER_GITHUB_MCP_ARGS and ROKO_WORKER_WORKSPACE_DIR set them; the plan is plan_slug in the clone plans dir); github_owner, github_repo (or repo_url) and plan_slug must match the plain-name pattern, checked in the handler before any filesystem call; the log names params only; the GITHUB_TOKEN fallback is now the explicit ROKO_WORKER_GITHUB_TOKEN. Red first: the 11 new worker tests failed on a scaffold keeping the old behaviour (422 instead of 401, the github_pat canary in the info log, /tmp/x and the four params accepted). Green: rcargo test -p roko-cli --lib worker:: 29 passed and --bin roko railway_ 5; roko-core and roko-serve full libs 1981 and 954; api_integration 72, route_coverage_matrix 5, cli_fallback 27, runner_v2_guard 3; clippy -D warnings on the three crates and nightly fmt clean. Filed bug-444a34 (the PR server gets no GitHub token)."
+++

## Problem

The cloud worker (`roko worker`) served `POST /task` and `GET /status` with no authentication, on `0.0.0.0:$PORT`
(a Railway worker is on a public domain). Anyone who reached the port could:

- run a plan on the worker: the request named the repository and the plan, and the plan's authored `verify`
  commands run on the worker, with its provider keys in reach (`/proc/<ppid>/environ` on Linux);
- run any program as the worker's user: `github_mcp_command`/`github_mcp_args` came from the request body and were
  spawned as the GitHub MCP server after a successful push;
- delete a directory: `workspace_dir` and `github_repo` came from the body, and `<workspace_dir>/<github_repo>`
  was removed as the job's stale clone (`git_cleanup` = `remove_dir_all`). An absolute `github_repo` replaced the
  root, so `{"github_repo": "/home/app"}` deleted `/home/app`; `plan_dir` (and `plan_slug`) chose the plan's path;
- borrow the worker's `GITHUB_TOKEN`: a task with no `github_token` silently used the worker's own.

The handler also logged `params = ?req.params` at info, `github_token` included (a fine-grained `github_pat_…`
matches none of the log scrubber's patterns).

## Why it matters

Unauthenticated remote command execution on a deployed worker (p0, `release` goal: no open auth hole). It undid
what bug-144e17 and gap-46c6b6 hardened (the token only in git's environment).

## Where

- `crates/roko-cli/src/worker/mod.rs::run_worker`: bind address, token, startup line.
- `crates/roko-cli/src/worker/handler.rs::build_router`, `run_task`: routes, the token check, the param refusal and
  the log line.
- `crates/roko-cli/src/worker/cloud.rs::CloudExecution::from_params`, `CloudSettings`, `run_code_implementer_cloud`.
- `crates/roko-serve/src/deploy/mod.rs`: `WORKER_TOKEN_ENV`, `mint_worker_token`, `bearer_is_worker_token`,
  `Deployment::task_token`.
- `crates/roko-serve/src/routes/deployments.rs::create_deployment`, `proxy_task`: serve mints, keeps and sends it.
- `crates/roko-cli/src/commands/server.rs::railway_worker_env`: `roko deploy railway --workers` mints and sets it.

## Current state

Found by the round-3 safety audit (SR2-01, `tmp/refactor-2026-12-09/r3/audit/safety-r2.md`), pre-existing, not a
round-2 regression. Re-checked against 552af8dad: confirmed as written. Fixed on branch `work/r3-worker-auth`
following the lead's decisions:

1. `POST /task` and `GET /status` need `Authorization: Bearer <ROKO_WORKER_TOKEN>`, compared in constant time
   (roko-serve's `constant_time_eq`, through `deploy::bearer_is_worker_token`); `GET /health` stays open.
2. The worker binds `--bind` (default `0.0.0.0`) and refuses to start on an address that is not loopback without a
   token; on loopback it may, and its startup line (printed and logged) says any local caller is admitted.
3. Whatever starts a worker mints a token for that worker alone (`rkwt_` + 244 random bits) and sets it: serve's
   `create_deployment` (kept in `Deployment::task_token`, `#[serde(skip)]`, like the callback token's plaintext;
   `proxy_task` sends it and answers 409 after a restart) and `roko deploy railway --workers` (prints where the
   token is, never the token). `roko deploy fly` and `docker` deploy serve and start no worker.
4. The body can no longer choose a command or a path: a task that sets `github_mcp_command`, `github_mcp_args`,
   `workspace_dir` or `plan_dir` is refused with 400, for every template. They come from the worker's
   environment (`ROKO_WORKER_GITHUB_MCP_COMMAND`, `ROKO_WORKER_GITHUB_MCP_ARGS`, `ROKO_WORKER_WORKSPACE_DIR`); the
   plan is `<the clone's plans dir>/<plan_slug>` (`plans/`, or `.roko/plans/`).
5. `github_owner`, `github_repo` (also from `repo_url`) and `plan_slug` must each match
   `^[A-Za-z0-9][A-Za-z0-9._-]*$` (so never `.` or `..`), checked while the task is parsed, before any filesystem
   call; the refusal names the param, never its value.
6. The log names the params, never their values; `Debug` of the task and settings withholds the tokens.
7. A task with no `github_token` uses the worker's own token only from `ROKO_WORKER_GITHUB_TOKEN` (explicit, said
   in the startup line and when used); `GITHUB_TOKEN` is never read.

## Plan

Done as above. Tests, red first against a scaffold that kept the old behaviour.

## Done when

The `[[verify]]` passes: the worker's tests (401 without the token, the command and path params refused, an
absolute `github_repo` refused with the directory it names intact, no token value in the info log, the bind
rule, the startup line, the name rule, the token fallback), serve's deploy tests (minting, the bearer check, the
proxy sending the token and refusing without it, no plaintext on disk) and the Railway env tests.

## Notes

- Any external caller of a worker's `/task` must now send the token; a worker deployed before this change, or
  proxied by a serve that restarted, must be redeployed.
- Not fixed here, filed separately: the GitHub MCP server the worker spawns gets no GitHub token (the default
  credential scrub strips `GITHUB_TOKEN`, and the job's token is never passed), so the PR step cannot succeed.
