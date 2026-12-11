+++
id = "find-7356b9"
kind = "finding"
title = "The [retrieval] config section has no reader: its only readers were compose's deleted retrieval stack"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-core/config"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "agent:refactor-2026-12-09 RE2 (compose), found while deleting find-a403de"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-core/src/config/retrieval.rs::RetrievalConfig", "roko.toml"]
links = { depends_on = [], blocks = [], related = ["find-a403de"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-core/src/config/retrieval.rs && ! grep -rq 'RetrievalConfig' crates/roko-core/src && grep -q '\"retrieval\",' crates/roko-core/src/config/loader.rs && cargo test -p roko-core --lib unread_keys_removed_from_the_schema_still_load_and_are_reported"
+++

## Problem

`RetrievalConfig` (`[retrieval]`: `mode`, `max_results`, `min_results`, `min_score`, `token_budget`,
`enable_code_index`, `dense_embedding_enabled`, `rerank_enabled`, `role_token_budgets`) was read only by
roko-compose's context provider (`ContextBudgets::from_retrieval_config_for_role`), the unified retrieval bidder, the
reranker and the dense-embedding adapter, all deleted with find-a403de because nothing called them. The repo's own
roko.toml still sets `dense_embedding_enabled`.

## Why it matters

Keys an operator sets that change nothing. The core-crates refactor (RD1) deleted 21 such keys with "removed keys
still loading"; this section joins them.

## Where

`crates/roko-core/src/config/retrieval.rs`, its field on the config schema and loader (`role_token_budgets` handling
in loader.rs), `roko.toml`.

## Current state

Unchanged; the plan path's retrieval (prompt_builder.rs, roko-neuro) reads none of these keys.

## Plan

Delete `RetrievalConfig` and its schema field the way RD1 removed unread keys, so an existing `[retrieval]` table still
loads (ignored, or warned about once), and drop the section from roko.toml.

## Done when

`rg -n 'RetrievalConfig' crates` is empty, a roko.toml with a `[retrieval]` table still loads, and `cargo test -p
roko-core` passes.

## Notes

None.
