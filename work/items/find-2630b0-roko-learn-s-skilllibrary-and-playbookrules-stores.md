+++
id = "find-2630b0"
kind = "finding"
title = "roko-learn's SkillLibrary and PlaybookRules stores have no production caller: nothing outside their own tests opens either, though each persists itself"
status = "open"
triage = "verified"
severity = "p3"
size = "M"
subsystem = ["roko-learn"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "found while fixing bug-c5c5c5 (work/r3-small-followups, 2026-12-28)"
discovered_from = "item:bug-c5c5c5"
anchors = ["crates/roko-learn/src/skill_library.rs::SkillLibrary", "crates/roko-learn/src/playbook_rules.rs::PlaybookRules", "crates/roko-learn/src/playbook.rs::match_with_rules"]
links = { depends_on = [], blocks = [], related = ["bug-c5c5c5"], supersedes = [], duplicate_of = "" }
+++

## Problem

Two roko-learn stores have no production caller, though each persists itself:

- `crates/roko-learn/src/skill_library.rs::SkillLibrary` (the JSON-backed skill registry, about 2,000 of the file's
  2,765 lines with its tests): nothing outside its own tests calls `SkillLibrary::new`. Other crates use only its
  `Skill` type (roko-compose's prompt builders) and `evolve_skills` (episode_logger's tests).
- `crates/roko-learn/src/playbook_rules.rs::PlaybookRules` (the TOML-backed rule store: `open`, `save`, `select`,
  `upsert`, `record_outcome`, ...): nothing outside its own tests calls `PlaybookRules::open`; its one other user,
  `PlaybookStore::match_with_rules` (`playbook.rs`), has no caller either. `Rule` is used by `hindsight.rs`.

## Why it matters

Dead stores read as features: each looks like a learning loop that persists state, and each had a hand-rolled writer
that bug-c5c5c5 moved onto the shared atomic write without anything ever running it.

## Where

The two files above; the orphans audit (`tmp/refactor-2026-12-09/r3/audit/orphans.md`, ORPH-21) lists two dead items
in each file but not the stores themselves.

## Current state

Found while fixing bug-c5c5c5 (work/r3-small-followups, 2026-12-28): checked with a grep for every constructor and
for `skill_library::` / `playbook_rules::` uses across `crates/`, classifying each hit as test or production code.

## Plan

1. Confirm no caller in the chain workspace or behind a parked feature.
2. Either wire them (a decision for the lead: skills and rules were meant to feed prompts) or delete the stores and
   their tests, keeping the types other crates use (`Skill`, `Rule`, and what `hindsight.rs` needs).

## Done when

Each store has a production caller, or is gone with its tests.
