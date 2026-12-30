+++
id = "find-2630b0"
kind = "finding"
title = "roko-learn's SkillLibrary and PlaybookRules stores have no production caller: nothing outside their own tests opens either, though each persists itself"
status = "done"
triage = "verified"
severity = "p3"
size = "M"
subsystem = ["roko-learn"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "c58b9dbd4"
source = "found while fixing bug-c5c5c5 (work/r3-small-followups, 2026-12-28)"
discovered_from = "item:bug-c5c5c5"
anchors = ["crates/roko-learn/src/skill_library.rs::SkillLibrary", "crates/roko-learn/src/playbook_rules.rs::PlaybookRules", "crates/roko-learn/src/playbook.rs::match_with_rules"]
links = { depends_on = [], blocks = [], related = ["bug-c5c5c5"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'pub struct (SkillLibrary|PlaybookRules) [{]' crates/roko-learn/src && grep -q 'pub struct Skill [{]' crates/roko-learn/src/skill_library.rs && grep -q 'pub struct Rule [{]' crates/roko-learn/src/playbook_rules.rs && cargo check -p roko-learn -p roko-compose -p roko-cli --all-targets"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T16:33:27Z"
commit = "3d68b73e5"
executor = "claude-agent"
via = "manual"
size = "M"
claimed_at = "2026-12-30T13:38:51Z"
forced = false
evidence = "3d68b73e5 deleted both stores (-4,213 lines net of code): SkillLibrary with SkillLibraryError, SkillQuery, the LLM-judged extraction (SkillExtractionRequest, SkillCandidate, extract_skill_candidates, PatternGenerator and its helpers) and Skill::normalize; PlaybookRules with MatchContext, ExtractionConfig, rule extraction and matching, its TOML file format, PlaybookStore::match_with_rules and playbook_conflicts. Kept for their users: Skill and its builders (roko-compose, the TUI), SkillUpdate and evolve_skills with the episode helpers they use, Rule and Triggers (hindsight relabelling) with the demurrage methods and tests. Checked first: no caller in the chain workspace or behind a parked feature, no held item names either store. globset left roko-learn (Cargo.toml, Cargo.lock). Docs: roko-learn README and lib doc, 08-LEARNING.md, playbook-store.md, skill-library-voyager.md, 8-missing-feedback-loops.md (loop 5 was marked Wired), event-log-and-episodes.md. Added a verify (the stores gone, Skill and Rule kept, check passes); static part passes; rcargo check --workspace --all-targets 0 warnings, clippy -D warnings clean, fmt clean; roko-learn tests 1124 passed, roko-compose 160 passed, roko-cli lib 3624 passed (one known load flake, bug-5c77d6, passes alone)."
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
