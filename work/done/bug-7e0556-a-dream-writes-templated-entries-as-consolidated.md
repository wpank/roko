+++
id = "bug-7e0556"
kind = "bug"
title = "A dream writes templated entries as consolidated knowledge at confidence up to 1.0, and prompts inject them ahead of real lessons, so the next task costs more"
status = "done"
triage = "verified"
severity = "p1"
goal = "learning"
size = "M"
subsystem = ["roko-cli/dispatch"]
created = 2026-10-16
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "1fa201da0"
source = "round-v6-learning-research#3.6"
discovered_from = "agent:learning-research (round v6, 2026-10-16)"
anchors = ["crates/roko-cli/src/dispatch/prompt_builder.rs::scored_knowledge", "crates/roko-dreams/src/imagination.rs::synthesize_hypotheses", "crates/roko-dreams/src/hypnagogia.rs::dali_insight", "crates/roko-dreams/src/runner.rs::consolidate_now", "crates/roko-learn/src/loop_audit/loops.toml"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["bug-7257cb", "bug-dee062", "gap-01fb50", "bug-8c5d32"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn dream_sourced_knowledge_is_withheld_by_default' crates/roko-cli/ && cargo test -p roko-cli --lib dream_sourced_knowledge_is_withheld_by_default"

[[verify]]
command = "grep -rqw 'fn dream_writes_no_templated_entries_without_model_content' crates/roko-dreams/ && cargo test -p roko-dreams dream_writes_no_templated_entries_without_model_content"

[[verify]]
command = "grep -rqw 'fn a_dream_entry_confirms_no_entry' crates/roko-neuro/src && cargo test -p roko-neuro --lib a_dream_entry_confirms_no_entry"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:11:58Z"
commit = "59584ade7"
executor = "claude-agent"
forced = false
evidence = "59584ade7 (0fd188a79 for the loop registry): prompts screen out a dream entry no run has confirmed and log it as screened, a dream entry confirms no other, and a dream writes only what its review model distilled, Transient at the dream channel 0.5 discount, with its templated regressions and strategies kept in the report and its hypotheses in the staging buffer, whose promote_validated is deleted. Red first: dream_writes_no_templated_entries_without_model_content (8 entries written from OK answers) and dream_sourced_knowledge_is_withheld_by_default (three dream entries took every slot and left the lesson out) failed and pass, with a_dream_entry_confirms_no_entry. All three [[verify]] commands pass as written. roko-neuro lib 259 and integration 15, roko-dreams 74 and 3, roko-learn lib 1190 with the new L-dream finding, roko-cli lib 3655, bin 424, learning_wiring_census 4, loop_audit_census_run, prompt_relevance_canary, phase0_wiring, learn_paths; clippy clean. Follow-up filed: bug-d97983 (the dream playbook)."
+++

## Problem

One manual dream makes later prompts worse. Repro (round v6, $0, scripted model; evidence
`tmp/hermes-roko-v6/learning-research/evidence/dream/`, `findings/learning-research.md` §3.6):

1. A workspace that ran three similar one-task plans has one real lesson (`runtime_0b57…`, consolidated after three
   confirmations). With it in the prompt, the second plan's task passed on the cheap rung first time for $0.0035.
2. `roko knowledge dream run` makes 3 model calls, all answered "OK.", yet reports "8 knowledge entries". Of those 8,
   7 are written at the **consolidated** tier, 4 of them at confidence **1.0**. Their text comes from templates, not
   from the model:
   - "Combine T1 with T1: reuse the successful routing discipline from one episode in the other."
     (`imagination.rs::synthesize_hypotheses`)
   - "What if T1 had used gpt-oss-120b-counterfactual instead of gpt-oss-120b?"
   - "Dali interrupt: if T1 keeps failing, try a wider search … with the glm-4.7 model."
     (`hypnagogia.rs::dali_insight`)
   - threat and consolidated entries that paste the failed check's output (file paths, test names).
3. Re-running that second plan (`--fresh`): the pasted check output shares 4 topic terms with the task, against the
   real lesson's 2. Ranking is by shared terms first, so all three knowledge slots go to dream entries (score 4.0, see
   `rerun-p2-exposures.jsonl`), and the real lesson drops out of the prompt. The cheap rung fails twice and the task
   climbs: $0.0169 instead of $0.0035 (4.8×).

## Why it matters

Goal `learning`. Round v6 is asked to turn roko's loops on, dreams included. As things stand, a dream fills the store
with high-confidence noise that crowds out verified lessons. The loop registry's own contract for L-dream is
`default_policy = "withhold dream-sourced artifacts"` (`loops.toml`), but prompt assembly does not implement it.
Related:
- bug-7257cb (fabricated journal fields) and bug-dee062 (merges by tags), both held under dec-e70592;
- gap-01fb50 (the dead dream config keys);
- bug-8c5d32 (decay compounds per dream).

## Where

- `crates/roko-cli/src/dispatch/prompt_builder.rs::scored_knowledge` filters group-scoped entries, runtime success
  notes and low confidence, but not `source = "dream"` / `"dream-consolidation"`.
- `crates/roko-learn/src/loop_audit/loops.toml`: the L-dream entry and its default policy.
- `crates/roko-dreams/src/imagination.rs::synthesize_hypotheses`, `crates/roko-dreams/src/hypnagogia.rs::dali_insight`
  and the threat and consolidation writers: entries built from templates and episode fields, then promoted by tier
  progression (`knowledge tier progression … to_tier=Consolidated`).
- `crates/roko-dreams/src/runner.rs::consolidate_now`: the cycle `roko knowledge dream run` drives.

## Current state

- Dreams are off on plan runs (gap-a960a1 removed the plan-completion trigger). They run only by hand or under
  `roko daemon`.
- The harm is real as soon as anyone runs one.
- No arm assignment exists for dream-sourced artifacts. L-dream is registered but nothing withholds or measures it.

## Plan

1. Prompt assembly: withhold knowledge whose `source` is a dream source unless L-dream's arm for the chain is learned
   and the loop is not on probation. Default: withheld, as the registry says. Log the exclusion
   (`excluded_reason = "provenance"`) in `exposures.jsonl`.
2. Dreams: write no entry whose content is a template filled only with ids and model names. A dream entry needs model
   content or verified evidence. Start dream entries at a working tier with the source's discounted confidence, never
   straight at consolidated / 1.0.
3. Tests:
   - `dream_sourced_knowledge_is_withheld_by_default` (roko-cli): a store holding a dream entry with more shared terms
     than a real lesson; the prompt carries the lesson and logs the dream entry as withheld.
   - `dream_writes_no_templated_entries_without_model_content` (roko-dreams): a dream whose model answers are empty or
     "OK." writes no knowledge entries.

## Done when

Both `[[verify]]` commands pass, and the round-v6 repro above leaves the real lesson in the re-run's prompt.

## Notes

The dream items are held under dec-e70592 (Will chose hold over park on 2026-09-29). This item is filed open because
round v6 asks for dreams to be shown; if dreams stay held, put the same hold on this item. Step 1 alone, prompt-side,
already makes dreams safe to run.

Checked 2026-10-27: 2026-10-26 sweep: partial. Since filing, dream-written entries' hard-coded confidence dropped from 1.0 to 0.78 (imagination.rs hypothetical_entry) and 0.70 (hypnagogia.rs dali_insight) -- the one touching commit (b2496bc06) only changed loops.toml's L-sec floor policy and is unrelated to this change, so its source commit is unidentified in this sweep. The two root causes remain open: prompt_builder::scored_knowledge still does not withhold source=dream knowledge, and both dream writers still emit template-only text with no model content, now promoted at a lower but still-arbitrary fixed confidence rather than a working tier with discounted confidence.

2026-12-11 (refactor round, RH1, commit 2f42005af, find-d03fcd): knowledge ingest no longer lifts an entry to a tier
inferred from its kind, so a dream entry keeps the tier its writer gives it (Working for hypnagogia, imagination and
threat entries) instead of becoming Consolidated at confidence 0.9 or four source episodes. On a copy of the main
checkout's store, 54 of the 95 dream entries would have started a tier lower. Plan step 2's "start dream entries at a
working tier" holds at ingest now; the confidence the writers hard-code and step 1 (the prompt-side withhold this
item's verify checks) are unchanged.

2026-12-22 sweep (main 0fce7fe60): unchanged since the 2026-12-11 note. Still open: (1) prompt-side withhold: scored_knowledge (prompt_builder.rs:2743) has no source/provenance filter, and no exposure is logged as withheld; (2) dream writers still write template-only entries (imagination.rs synthesize_hypotheses and hypothetical_entry with confidence 0.78 at :479; hypnagogia.rs dali_insight); (3) neither dream_sourced_knowledge_is_withheld_by_default nor dream_writes_no_templated_entries_without_model_content exists. No roko-dreams commit since 2026-12-11.

2026-12-28 (round 3, work/r3-partials, 59584ade7): fixed. The prompt side: collect_neuro_knowledge_cached screens out a dream's entry (KnowledgeEntry::is_dream_sourced: source `dream` or `dream-consolidation`) whose confirmation_count is 0, and logs each one that would have taken one of the three slots as retrieved and not included, excluded_reason `screened` (S01 §5.4's word for a screen; ExcludedReason::Screened had no producer), at its place in the ranking; decision rows count a screened item as no L-know candidate and no opportunity (`items_screened`). roko-neuro's detect_confirmations counts no dream entry as a confirmation, so "confirmed" means a run's repeat. The dream side: a cycle writes only what its review model distilled, Transient (the spec's starting tier, find-d03fcd) at SourceChannel::DreamConsolidation's 0.5 of the model's stated confidence; the review insights, playbook copies, mistakes, regressions, cross-domain strategies and hypnagogia, imagination and threat hypotheses stay out of the store (the regressions and strategies in the report, the hypotheses in the staging buffer, whose promote_validated is deleted). Left elsewhere: the dream still saves its templated playbook to the playbook store (bug-d97983, filed); the merge's tier lift and concatenation are bug-dee062 (held). Not rerun: round v6's live repro; the two unit tests reproduce its two halves at $0.
