+++
id = "gap-46c6b6"
kind = "gap"
title = "The cloud worker's push reads the clone's .git/config, which the agent that worked in the clone can write: a proxy, sslVerify = false or an insteadOf there reaches the authenticated push"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/worker"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "e704ffe8d"
source = "refactor round 2, R2-9 sec, 2026-12-16"
discovered_from = "bug-144e17"
anchors = ["crates/roko-cli/src/worker/cloud.rs::git_push"]
links = { depends_on = [], blocks = [], related = ["bug-144e17"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn the_push_ignores_the_clone_s_own_git_config' crates/roko-cli/src && cargo test -p roko-cli --lib the_push_ignores_the_clone_s_own_git_config"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:24:25Z"
commit = "e704ffe8d"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:39Z"
forced = false
evidence = "e704ffe8d: git_push fetches the branch into a bare repository roko makes (PushRepository, git init --template=, GIT_CONFIG_NOSYSTEM and an empty GIT_CONFIG_GLOBAL) and pushes from there; the_push_ignores_the_clone_s_own_git_config (worker/cloud.rs) was red (the push followed the clone insteadOf) and passes; rcargo test -p roko-cli --lib worker::cloud 13 pass"
+++

## Problem

bug-144e17 took the GitHub token out of git's arguments and the clone's config: the push gets it as an
`http.https://<host>/.extraheader` in its environment, runs no hooks, and goes to the job's repository URL. git still
reads the repository's own `.git/config` for the push, and the agent ran with write access to the clone: an
`http.<url>.proxy`, `http.<url>.sslVerify = false` or `url.<other>.insteadOf` there would route the authenticated push
through a host the agent chose.

## Why it matters

The worker pushes with a token that can write the repository; the agent should not be able to steer where it goes.

## Where

`crates/roko-cli/src/worker/cloud.rs` (`git_push`, `git_command`).

## Current state

Filed by R2-9 (refactor round 2) while fixing bug-144e17.

## Plan

Push from a configuration roko controls: for example copy the commit to a fresh bare repository roko made (`git
fetch` from the clone, which needs no credential), and push from there with `GIT_CONFIG_NOSYSTEM=1` and an empty global
config; or override the http, proxy and url settings for the push. Test with a clone whose `.git/config` sets a proxy.

## Done when

The verify passes.
