+++
id = "bug-144e17"
kind = "bug"
title = "The cloud worker puts GITHUB_TOKEN in the URLs it clones and pushes with and stores it in the clone's origin"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/worker"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "ec8f88914"
source = "refactor round 2 (R2-N1 docs) while writing docs/v3 pages for gap-de6f67"
discovered_from = "gap-de6f67"
anchors = ["crates/roko-cli/src/worker/cloud.rs::rewrite_git_https_url"]
links = { depends_on = [], blocks = [], related = ["gap-de6f67"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'x-access-token:{token}@' crates/roko-cli/src/worker/cloud.rs"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:57:57Z"
commit = "ec8f88914"
by = "R2-9 sec (refactor round 2)"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:58Z"
forced = false
evidence = "ec8f88914: the token reaches git only as an http.extraheader for the repo host in the clone and push environment (GIT_CONFIG_COUNT); origin keeps the plain URL, set-url is gone, the push goes to the job's URL with hooks off. Red first: the_github_token_stays_out_of_git_arguments_and_the_clone found the token in the clone's .git/config, passes now with no token in .git/config or in git's GIT_TRACE of every command."
+++

## Problem

`rewrite_git_https_url` (`crates/roko-cli/src/worker/cloud.rs`) turns the repository URL into
`https://x-access-token:<token>@...`. The worker runs `git clone` with it (the token is in the process's arguments,
visible to `ps`), runs `git remote set-url origin` with it (the token is stored in the clone's `.git/config`), and
pushes to it.

## Why it matters

The delivery path keeps tokens out of git arguments; the worker is the one place roko pushes, and it leaves the
credential in argv and on disk in a workspace an agent then works in.

## Where

`crates/roko-cli/src/worker/cloud.rs` (`rewrite_git_https_url`, the clone, `remote set-url`, the push).

## Plan

Pass the token through a credential helper or `GIT_ASKPASS` for the clone and push only, and keep the plain URL as
the origin.

## Done when

The verify passes, and a test shows the clone's origin and the spawned git argv carry no token.
