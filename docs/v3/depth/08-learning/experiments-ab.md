# 08-learning/21 -- Prompt Experiments (A/B Testing)

> Randomized A/B testing for prompt section variants. Each attempt draws its
> variant uniformly at random and logs the draw's propensity. An experiment
> concludes when confidence sequences on the differences between its variants
> put one variant above every other; the sequences stay valid however often
> they are read. Wilson score intervals report each variant's pass rate.

**Parent:** [08-LEARNING](../../08-LEARNING.md) section 8

**Source:** `crates/roko-learn/src/prompt_experiment.rs` (`ExperimentStore`,
`PromptVariant`, `VariantStats`, `ExperimentArchive`),
`crates/roko-cli/src/graph_task_dispatch/prompt_experiment.rs`,
`crates/roko-cli/src/dispatch/prompt_builder.rs`

---

## 1. Purpose

The prompt experiment system treats prompt optimization as an online
learning problem rather than a static compilation problem. Where DSPy
(Khattab et al. 2024) generates many variants and evaluates them on a
test set to find a static winner, Roko's experiments run during live
execution: each attempt of a Graph run draws its variant at random, and
the attempt's outcome judges it.

This online approach has three advantages over static prompt optimization:

1. **No separate test set.** Every production task contributes evaluation
   data, eliminating the need for a held-out benchmark.
2. **Non-stationarity tolerance.** The best prompt variant may change as
   the codebase, task mix, or model provider evolves. Online experiments
   track these shifts automatically.
3. **Valid at every look.** The conclusion rule is a confidence sequence,
   valid at every stopping time, so the experiment is judged after each
   outcome without manufacturing a winner.

---

## 2. Experiment Structure

### 2.1 PromptVariant

```rust
pub struct PromptVariant {
    /// Unique identifier (e.g. "concise-v2").
    pub id: String,
    /// Human-readable label.
    pub name: String,
    /// Prompt section this replaces (e.g. "constraints").
    pub section_name: String,
    /// Actual prompt text content.
    pub content: String,
    /// Optional slug a concluded winner reports in place of its content.
    pub slug: Option<String>,
    /// Whether this variant is still eligible.
    pub active: bool,
}
```

Each variant replaces one canonical prompt section. When an attempt draws it,
the prompt builder swaps the variant's `content` in for the section's content
and leaves the section's id, priority, cache layer, placement and cap as the
role builder set them (`apply_prompt_experiment_assignments` in
`crates/roko-cli/src/dispatch/prompt_builder.rs`). Every arm is a variant: the
section's own text takes part only as a variant that carries it.

### 2.2 VariantStats

```rust
pub struct VariantStats {
    /// Total assignments.
    pub trials: u64,
    /// Successful outcomes (gate pass).
    pub successes: u64,
}
```

The per-variant outcome tracker is deliberately minimal: trial count and
success count. The success rate and the Wilson interval come from these two
counters. The conclusion rule reads the experiment's `observations` instead:
each one a `VariantObservation` with the variant, the outcome, and the
propensity its draw logged.

---

## 3. Variant Selection: Uniform Draws

`PromptExperiment::draw_variant` picks a running experiment's variant for one
attempt, uniformly over its active variants in id order. It goes through
roko-learn's assignment draw (`telemetry::assign::draw`) on the
`prompt_variant` layer, with the experiment id as the draw's epoch and the
attempt as its unit:

```rust
pub fn draw_variant(&self, attempt_key: &PromptAttemptKey) -> Option<(&PromptVariant, f64)> {
    let arms = self.arms();
    let unit = AssignmentUnit::Attempt.unit_key(&AttemptKey::from(attempt_key.clone()));
    let (index, propensity) =
        draw_uniform(PROMPT_VARIANT_LAYER, &self.experiment_id, &unit, arms.len())?;
    Some((arms[index], propensity))
}
```

The draw returns the variant and its propensity, 1/k over the k active
variants, which the assignment logs. The same attempt always draws the same
variant, and an outstanding reservation never steers a later draw.

### 3.1 Selection Algorithm

```
On prompt assembly for attempt A (run, plan, task, attempt number):
    For each canonical section S of A's prompt:
        E = the experiment on S whose role is unset or A's role
            (two such experiments are a conflict: the prompt is
             assembled again without treatments)
        If E is running:   V, p = draw_variant(E, A)     -- p = 1/k
        If E is concluded: V, p = E's winner, 1          -- never a trial
        Record the assignment (A, E, V, p) as Prepared
```

### 3.2 Reservation Tracking

Each assignment is a durable receipt in the experiment store, keyed by the
attempt (`PromptAttemptKey`: run, plan, task and attempt number). It starts
`Prepared` and ends `Observed` (after `Dispatched`) or `Abandoned`:

- Preparing the same attempt again returns the same receipts.
- Immediately before the provider launch, the treatments that survived
  composition are marked `Dispatched`, bound to the hash of the exact final
  prompt (`LaunchedTreatments::bind`).
- The attempt's feedback settles them once. When the attempt has an outcome,
  a dispatched treatment of a running experiment counts one trial with it; a
  treatment still `Prepared`, or any treatment of an attempt without an
  outcome, is abandoned and counts none.

A retry is a new attempt with a key of its own, so it draws again and counts
its own outcome.

---

## 4. Conclusion Criteria: Confidence Sequences

An experiment concludes when one variant's lead over every other is
established by confidence sequences (CS), which stay valid however often they
are read (`ConclusionRule` in `prompt_experiment.rs`, over roko-learn's
`loop_audit::cs::DifferenceCs`).

### 4.1 The Rule

For each pair of active variants, a betting CS bounds the difference of their
success rates. It is fed, in observation order, the inverse-propensity
increments of the randomized observations:

```
Observation of variant i with outcome y (1 pass, 0 fail) and propensity 1/k:
    For each pair that contains i:
        increment = +2y when i is the pair's first arm, -2y when its second
        (uniform draws give each arm of a pair conditional propensity 1/2)
    Skipped: an observation of a variant outside the arms, or one drawn
             over another number of arms (propensity * k != 1)

Winner: the variant v such that, against every other variant w,
    the CS on (rate_v - rate_w) lies above 0, and
    the estimated lead (the mean increment) is at least min_effect_size
```

An outcome recorded without a logged propensity (`record_outcome`, and
receipts written before propensities were logged) counts as a trial but never
reaches the rule.

### 4.2 Conclusion Thresholds

| Parameter | Default | Purpose |
|-----------|---------|---------|
| `min_trials_per_variant` | 10 | Trials every active variant needs before the rule is read |
| `min_effect_size` | 0.1 | Smallest estimated lead a winner needs over each other variant |
| `alpha` | 0.05 (`EXPERIMENT_ALPHA`) | The experiment's error level, split over its pairs of variants |

An experiment with a single active variant concludes at its first recorded
outcome, since there is nothing to compare it with.

The store splits `EXPERIMENT_ALPHA` over the experiments running at once:
each running experiment's `alpha` drops to 0.05 over their count and never
rises again (`split_alpha`). Within an experiment, each pair's CS runs at
`alpha` over the number of pairs.

### 4.3 Why Confidence Sequences (Not a Repeated Chi-Square Test)

The store reads the rule after every recorded observation. A fixed-sample
test such as chi-square holds its error rate for one look at a sample size
fixed in advance; a confidence sequence holds its coverage at every stopping
time, so monitoring after each outcome cannot manufacture a winner. In
prompt experiments, chi-square remains in two places: the archive's p-value
(section 7.3) and `roko learn experiments report` (section 5.2).

---

## 5. Confidence Intervals: Wilson Score

The Wilson score interval provides confidence bounds on the estimated
success rate of each variant. roko has one Wilson formula,
`roko_core::stats::wilson` (`crates/roko-core/src/stats.rs`), which the gate
audits, the homeostasis estimates and the sizing view share. Prompt
experiments read it through `wilson_95`, at z = 1.96:

```rust
pub fn wilson_95(successes: u64, trials: u64) -> (f64, f64) {
    if trials == 0 {
        return (0.0, 0.0);
    }
    let n = trials as f64;
    wilson(successes as f64 / n, n, 1.96).unwrap_or((0.0, 0.0))
}
```

`wilson(p, n, z)` returns `center ± half`, where
`center = (p + z²/2n) / (1 + z²/n)` and
`half = z·sqrt(p(1 − p)/n + z²/4n²) / (1 + z²/n)`, clamped to [0, 1]: the
lower end is exactly 0 at p = 0 and the upper end exactly 1 at p = 1.

### 5.1 Why Wilson (Not Wald)

The standard "Wald" confidence interval (`p +/- z * sqrt(p*(1-p)/n)`) has
two problems:

1. **Boundary bias.** When p is near 0 or 1, the Wald interval can extend
   below 0 or above 1, producing meaningless bounds.
2. **Poor coverage.** For small n, the Wald interval has actual coverage
   significantly below the nominal 95%.

The Wilson score interval corrects both problems by solving a different
equation: instead of `|p - p_hat| < z * SE`, it solves the quadratic
`(p - p_hat)^2 < z^2 * p*(1-p)/n`. The result is an interval that:
- Never extends below 0 or above 1
- Has near-nominal coverage for all n >= 5
- Shrinks toward the center when n is small (a Bayesian-flavored correction)

### 5.2 Use in Diagnostics

`roko learn experiments report <name>` prints each variant's Wilson interval
and, once there are two variants and ten observations, a chi-square test
between the two leading variants:

```
Experiment: constraints-v2
  Section:  constraints
  Status:   "running"
  Total observations: 45

  Variant                 Trials  Successes  Win Rate     95% CI (Wilson)
  --------------------  --------  ---------  --------  ------------------
  concise                     25         18     72.0%  [0.524, 0.857]
  verbose                     20         10     50.0%  [0.299, 0.701]

  Chi-squared test (concise vs verbose):
    statistic = 2.2878
    p-value   = 0.1304 (not significant)
    effect size (|Δ win rate|) = 0.2200
    Cohen's h = 0.4556
```

The report is a diagnostic: the experiment concludes by the rule of section 4
alone. The dashboard's experiment winners (`ExperimentStore::winner_summaries`)
carry the winner's Wilson interval too.

---

## 6. Early Stopping

roko has no futility stop for an experiment whose variants perform alike: it
runs until the rule declares a winner or `roko learn experiments conclude
<name>` ends it (section 7.2).

---

## 7. Experiment Lifecycle

### 7.1 States

```rust
pub enum ExperimentStatus {
    Running,     // Actively assigning variants
    Concluded,   // Winner identified
}
```

### 7.2 Full Lifecycle

```
1. CREATE
    roko learn experiments create --name concise-vs-verbose --section constraints --variants concise,verbose
    -> Registers a running experiment with one variant per id (at least two)
    -> Each variant's content starts empty: the text a variant swaps in is
       its `content` in .roko/learn/experiments.json

2. ASSIGN (automatic, per attempt of a Graph run)
    When the store holds a prompt experiment and [learning] is not frozen:
        -> The prompt builder prepares the attempt's treatments (section 3.1)
        -> Each assigned variant's content replaces its canonical section
        -> The treatments in the final prompt are marked Dispatched

3. RECORD (automatic, per attempt)
    The attempt's learning label settles its treatments:
        a pass, or a failure of the agent's work -> Observed: one trial,
                                                    and one observation
        no label (unverified, a provider or harness failure)
                                                 -> Abandoned: no trial
    An attempt that ends before its feedback abandons its treatments

4. CHECK (automatic, on every recorded observation)
    Read the rule (section 4):
        If it declares a winner:
            -> Status = Concluded, winner_id set
            -> Archive final stats (ExperimentArchive)

5. SETTLE
    A concluded experiment's winner fills its section in every later prompt
    of a Graph run: a treatment with propensity 1 that counts no trial.
    `roko learn experiments conclude <name>` concludes a running experiment
    by hand, with the active variant of the highest success rate (ties
    broken by variant id).
```

### 7.3 ExperimentArchive

```rust
pub struct ExperimentArchive {
    pub concluded_at: DateTime<Utc>,
    pub final_stats: HashMap<String, VariantStats>,
    pub p_value: f64,
    pub effect_size: f64,
}
```

The archive is an immutable snapshot of the experiment's final state at
conclusion time. It preserves the exact per-variant trial counts, success
counts, chi-square p-value, and effect size for auditability. Archives are
never modified after creation.

---

## 8. Static Overrides (Loop 8)

`ExperimentStore::apply_winners_to` writes the concluded winners whose
confidence is at least 0.95 to the file it is given: a flat map from the
parameter (the experiment's role, else its section) to the winning value (the
winner's `slug`, else its content):

```json
{
  "constraints": "Keep the change small and name each file you touch."
}
```

`CascadeRouter::load_static_overrides` reads such a map into the router's
static role table, for the keys that name a role. No production code calls
either, so no winner reaches a file or the router; the wrappers that wrote
`.roko/learn/static-overrides.json` (`apply_winners`, `promote_all_to_config`)
had no caller and were deleted (find-29396b). Loop 8 (Experiments -> Static)
closes through the experiment store instead: a concluded experiment keeps
serving its winner (section 7.2, step 5).

---

## 9. Where Experiments Run

Only Graph runs draw and settle prompt-experiment arms
(`crates/roko-cli/src/graph_task_dispatch/prompt_experiment.rs`), and only
with learning on: a frozen run (`[learning] frozen`) sets no experiment store
path, so its prompts take no treatment.

### 9.1 ACP Integration

An ACP prompt draws no arm and leaves the experiment store as it found it: a
prompt is a capture, with no check to settle a trial
(`crates/roko-acp/src/bridge_events/routing.rs`).

### 9.2 roko serve's Template Dispatch

`TemplateAgentDispatcher` (`crates/roko-serve/src/dispatch.rs`) reads no
experiment: a template serves its own system prompt (`bae2e8045`). The store's
read for a caller without an attempt key, `ExperimentStore::assign_variant_with_section`,
lost that caller with it and was deleted (find-29396b).

---

## 10. Diagnostics

`roko learn experiments` (the same as `roko learn experiments list`) prints
one row per experiment, and `--json` prints them as JSON. Best is a concluded
experiment's winner, else the variant with the highest success rate so far;
Win Rate is the winner's success rate:

```
$ roko learn experiments
Name                 Section          Status      Variants  Observations      Best    Win Rate
-------------------  -------------  --------  ------------  ------------  --------  ----------
constraints-v2       constraints     running             2            45   concise           -
format-instructions  output_format  concluded             3           180  structured       78.3%
```

`roko learn experiments report <name>` gives one experiment's detail
(section 5.2), and `roko learn all` counts the running and concluded
experiments in its Experiments section.

---

## References

- Khattab, O. et al. (2024). DSPy: Compiling Declarative Language Model
  Calls into Self-Improving Pipelines. *ICLR 2024*.
- Wilson, E.B. (1927). Probable inference, the law of succession, and
  statistical inference. *Journal of the American Statistical Association*
  22(158), 209-212.
- Pearson, K. (1900). On the criterion that a given system of deviations
  from the probable in the case of a correlated system of variables is
  such that it can be reasonably supposed to have arisen from random
  sampling. *Philosophical Magazine* 50(302), 157-175.
