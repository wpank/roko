+++
id = "find-cd9cad"
kind = "finding"
title = "roko serve's gateway refined its model pick with a UcbBandit loaded from .roko/learn/model-bandit.json, which nothing writes, so the branch never ran; UcbBandit, BanditBank and ThompsonSampler had no other caller"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-learn/bandits"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "9f00ef686"
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-03"
anchors = ["crates/roko-serve/src/routes/gateway.rs::select_model_via_router", "crates/roko-learn/src/bandits.rs::EwcRegularizer"]
links = { depends_on = [], blocks = [], related = ["find-3d8bd4", "gap-47356e"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'UcbBandit|BanditBank|ThompsonSampler|model-bandit' crates/ && grep -q 'pub struct EwcRegularizer' crates/roko-learn/src/bandits.rs && cargo test -p roko-learn --lib bandits"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:40:49Z"
commit = "9f00ef686"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "9f00ef686: the gateway's A4 bandit block and UcbBandit, BanditArm, BanditBank and ThompsonSampler are deleted; bandits.rs keeps the held EwcRegularizer. The grep in [[verify]] is empty; roko-serve and roko-learn tests pass."
+++

## Problem

roko serve's gateway (`routes/gateway.rs::select_model_via_router`) ended with an "A4 bandit refinement": it loaded a
`UcbBandit` from `.roko/learn/model-bandit.json` and let its pick override the cascade router's when it had any pulls.
Nothing writes that file, and `UcbBandit::load` returns a fresh, untrained bandit for a missing file, so the branch
never ran: the gateway always returned the cascade pick. It was the only production use of `bandits.rs`'s
`UcbBandit`; `BanditBank` and `ThompsonSampler` had no caller outside the module's own tests.

## Why it matters

A reader of the gateway believed a UCB policy refined model choice, and three bandit implementations with no caller
added to "which bandit is the real one". Audit finding LEARN-03.

## Where

`crates/roko-serve/src/routes/gateway.rs::select_model_via_router`, `crates/roko-learn/src/bandits.rs`.

## Current state

Deleted on branch work/refactor-learn: the gateway block, its import and doc lines; `UcbBandit`, `BanditArm`,
`BanditBank` and `ThompsonSampler` with their tests. `bandits.rs` keeps `EwcRegularizer`, which the LinUCB router's arms
carry (`model_router.rs`): LinUCB and EWC are held (find-3d8bd4, gap-47356e, whose text points at bandits.rs), so the
regularizer stays where it is, with a module doc that says what the file now holds and where roko's bandits are.

## Plan

Done as above. The gateway's response cannot change: the removed branch never ran.

## Done when

`[[verify]]` passes.

## Notes

`crates/roko-learn/README.md` still lists `bandits` as "Thompson sampling for model/prompt selection" until LEARN-14's
README pass.
