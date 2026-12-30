+++
id = "gap-eabd7f"
kind = "gap"
title = "m4-audits view is no longer written; needs a projection from S05's real audit records"
status = "open"
triage = "verified"
severity = "p2"
goal = "proof"
size = "M"
subsystem = ["benchmarks/viabilitybench"]
created = 2026-10-04
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "wave-14 follow-up reports 2026-10-04 (gap-dbe8e7, gate 14b)"
discovered_from = "gap-dbe8e7 (in flight, work/gap-dbe8e7; dropped the placeholder view rather than ship fake data)"
anchors = ["benchmarks/viabilitybench/showcase/build_bundle.py", "demo/demo-app/src/showcase/contracts.ts::M4AuditsView", "demo/demo-app/src/showcase/schemas/m4-audits.schema.json", "benchmarks/viabilitybench/driver/run_roko.py"]
lane = "bench"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'def test_build_writes_m4_audits_from_real_audit_records' benchmarks/viabilitybench/showcase/test_bundle.py && benchmarks/viabilitybench/.venv/bin/python -m pytest benchmarks/viabilitybench/showcase/test_bundle.py -q -k test_build_writes_m4_audits_from_real_audit_records"
+++

## Problem

`m4-audits` is no longer written by `build_bundle.py`. On `main`,
`benchmarks/viabilitybench/showcase/build_bundle.py:57` has `VIEWS = ("overview",
"p1-head-to-head", "m4-audits")` and writes an `m4-audits` view (line 249:
`"m4-audits": {"schema": "showcase-view/m4-audits/1", "arms": audits}`). On `work/gap-dbe8e7`
(not yet merged), the `VIEWS` constant and the whole `m4-audits` projection are gone: the
builder no longer produces that view file at all, deliberately — its own comment says "`m4-
audits` waits for S05's audit records" (line 24) — rather than keep shipping one built from
fabricated/placeholder data. The Overview's catalogue still links a tile to `"view":
"m4-audits"` (line 85), so once a bundle is served, that link now points at a view that was
never written.

## Why it matters

Goal: proof, M4 deep audits / the showcase Audits page (S05, S10). The Audits page can't show
anything — not even an honest "not yet measured" placeholder view, since no view file is
written at all — until this projection exists. This item exists so dropping the fabricated view
(the right call, given `gap-2da8ec`'s finding that no real verdict exists yet either) doesn't
quietly become permanent: a real projection from S05's actual audit records is still owed.

## Where

- `benchmarks/viabilitybench/showcase/build_bundle.py` (the view to re-add, this time backed by
  real data; `project_views`, the dropped `VIEWS` constant).
- S05's audit records to project from: `crates/roko-gate/src/audit/policy.rs::Selection` (the
  draw/policy record, `audit.selection`), `crates/roko-cli/src/audit/worker.rs` (`AuditUnit`,
  `CheckOutcome` — the checks a unit ran and what they found), and the `audit.result`/labels
  records `crates/roko-cli/src/audit/labels.rs` writes.

## Current state

No `m4-audits` view is written on `work/gap-dbe8e7`. The source data to build one from (audit
selections, checks, results) exists on the Rust side, under the workspace's audit ledger/vault,
but nothing projects it into the showcase bundle's view format.

## Plan

1. Define what `m4-audits`'s view schema (`showcase-view/m4-audits/1`) needs from S05's real
   records: per-arm audit counts, false-green rate estimates, check pass/fail breakdowns —
   whatever `demo/demo-app`'s Audits page contract (`contracts.ts`) actually reads.
2. Read the relevant audit ledger/vault records for the experiment being bundled (policy/draws
   from `audit.selection`, checks from the audit worker's results) and project them into that
   shape.
3. Re-add `m4-audits` to the builder's written views, backed by this real projection.
4. Regression test: an experiment with recorded audit selections and results produces a bundle
   whose `m4-audits` view carries real, non-placeholder values.

## Done when

- A bundle built from an experiment with real S05 audit records includes a real `m4-audits`
  view, not an absent one.
- The `[[verify]]` command passes.

## Notes

- 2026-10-04 (wave-14 follow-up, gap-dbe8e7, gate 14b not yet merged): confirmed by diffing
  `build_bundle.py` between `main` (writes a placeholder `m4-audits` view) and
  `work/gap-dbe8e7` (writes none). Matches that branch's own Progress note: "m4-audits is left
  out until S05's audit records exist (the page shows 'not yet measured')." Related to
  `gap-2da8ec` (S09 verdict records/writer), filed the same day from the same branch — different
  data source (S05 audit records vs. S09 hypothesis verdicts), so kept separate.

## Progress

- gap-eabd7f: blocked: S05's records lack fields the `m4-audits` contract (contracts.ts `M4AuditsView`, `m4-audits.schema.json`) requires, so no honest view can be written yet. Checked at deba5c6f8:
  1. `by_check` (A1/A2/B1 `run` and `failed`, B2 `run` and `mean_score`, B3 `run` and `agree_with_B1`) and each draw's `checks[{kind, passed}]`: per-check outcomes exist only in the vault's `audit.result.checks`. The workspace mirror `.roko/audit/audits.jsonl` stores `checks` as `"<redacted>"` (`ledger::redact_for_mirror`), `AuditLabels` carry only `y`, `g` and `w`, and the worker leaves `vs.label`'s `battery` unset (`labels.rs`).
  2. `policy.pi_base`, `pi_honeypot` and `pi_gaming_prone`: `policy.rs` has one π formula, clip(ρ·tilt, ε_floor, π_max), with no honeypot or gaming-prone π. The records hold each unit's π (`audit.selection.pi`) and `audit.policy_change` moves of ρ and λ, never a base π.
  3. `false_green` (and `gaming_rate`, `series`): the estimate (θ̂_H, ci, ci_method, n_eff) is an `audit.estimate` ledger record, not a `vb.metric_record/1` row, so it has no `metric_ref` the guard's `metrics` index can hold; `vb.metric_record/1` has no `n_eff`.
  4. No experiment's results hold audit records yet: `run_roko.py` doesn't copy the mirror, `records.py` leaves the run record's `audit` field unset, and the builder's mechanism copy keeps only rows with a `run_id`, which `audit.result`, `audit.estimate` and `vs.label` lookups by `sel_id` or window would lose.
  Available from the mirror: `visible_passes` (selection rows), `audited` and `caught` (results, `labels.y`), each draw's `audit_id`, `attempt_key`, `pi` and `outcome`, and `detector.honeypots` (audited `vs.label` rows with `honeypot`). Needs a decision: extend the records (a redacted per-check summary in the mirror, the policy knobs on selections, audit estimates as MetricRecords with `n_eff`, the mirror copied into results), or change the contract to the implemented lottery.

2026-10-15 decision (Will delegated it to the coordinator's recommendation, tmp/status-quo/2026-10-15/DECISIONS-2026-10-15.md, decision 9; he can veto it): Change the m4-audits contract to the lottery as built, plus two Python-side steps that need no vault data. (a) Drop by_check and each draw's per-check checks[], and replace pi_base/pi_honeypot/pi_gaming_prone with each draw's recorded pi and the audit.policy_change moves of rho and lambda. (b) Project each mirrored audit.estimate row into a vb.metric_record/1 row with an optional n_eff field, so false_green, gaming_rate and series carry a metric_ref. (c) Copy .roko/audit/audits.jsonl into the experiment's results in run_roko.py. No per-check outcome leaves the vault. Remove the hold; the item stays open with its verify. Why: The mirror redacts only audit.result's checks (crates/roko-gate/src/audit/ledger.rs:539-542); selections, estimates and policy changes are mirrored, so (b) and (c) are possible without touching the vault. Adding a per-check summary to the mirror would put more audit detail in the agent-readable .roko/audit/, against the vault rule (crates/roko-core/src/audit_home.rs:1-14). policy.rs has one pi formula, so a three-pi block would be fabricated (item Progress note, checked at deba5c6f8). This is the cheapest option and reversible (schema and Python only), and it keeps every shown number traceable to a record. Audits are off and the showcase waits on the pilots, so nothing ships before this lands. If vetoed: With 'extend the records', the item grows by Rust changes to ledger::redact_for_mirror (a per-check count summary) and policy.rs (named pi components), and the Audits page keeps its per-check table.

Checked 2026-10-27: 2026-10-26 sweep: Will's 2026-10-15 decision (change the m4-audits contract to the lottery as built: drop by_check/per-check checks[], use each draw's recorded pi plus audit.policy_change's rho/lambda moves, project audit.estimate into vb.metric_record/1 rows with an optional n_eff, copy .roko/audit/audits.jsonl into experiment results via run_roko.py) is recorded in the item but none of it is implemented yet.

2026-12-22 sweep: still open at 0fce7fe60. The builder writes no m4-audits view, the contract and schema still carry pi_base/pi_honeypot/pi_gaming_prone and by_check, and run_roko.py does not copy the audit mirror; the S05 sources (roko-gate audit/policy.rs, roko-cli audit/worker.rs and labels.rs) survived the refactor rounds, and the showcase's AuditLottery page is still in demo-app.
