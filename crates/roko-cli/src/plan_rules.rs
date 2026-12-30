//! The plan rules: every finding `roko plan validate`, plan generation, the
//! editor's save and the runner's plan loader can report about a plan, in
//! one table ([`ALL`]).
//!
//! A plan is checked by several checks: the lint (`plan_validate`, with the
//! checks it runs from `task_parser` and `plan_generate`), the execution
//! policy (`plan_policy`) and roko-gate's acceptance-contract shape checks.
//! The lint runs the others, and every layer that asks "can this plan run?"
//! asks it through the lint's per-plan check (`plan_validate`'s
//! `validate_plan_text`, and the directory validation built on it). Each
//! check reports a finding as one of the rules below, so that a rule id is
//! spelled in one place, its severity and whether it stops a run are decided
//! in one place, and a consumer that treats a rule specially names the rule,
//! not a string.
//!
//! Invariants:
//! - A rule's `id` is the string `rule_id` holds in `plan validate --json`,
//!   in serve's plan validation JSON and in the portal: it never changes.
//! - [`PlanRule::severity`] is the severity a finding has unless its check
//!   says otherwise for that case (a [`Diagnostic::with_severity`] call
//!   beside it); a rule whose findings can be errors has `Error` here.
//! - [`PlanRule::blocks_run`] is what refuses a plan: `plan run`'s
//!   preflight, serve's run, the editor's save (serve's validate, save and
//!   create routes, `roko plan revise`) and the runner's plan loader refuse
//!   it on exactly the error-severity findings of rules that block
//!   ([`PlanDiagnostics::blocking`]), and show every other finding as a
//!   warning, which the portal's run button reads. `plan validate` exits 1
//!   on any error, and with `--strict` on any warning, whatever the rule.
//!
//! [`Diagnostic::with_severity`]: crate::plan_validate::Diagnostic::with_severity
//! [`PlanDiagnostics::blocking`]: crate::plan_validate::PlanDiagnostics::blocking

use serde::Serialize;

/// How bad a finding is: an error, or a warning that only `--strict` (or a
/// rule's own consumer) treats as one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// Which check reports a rule's findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    /// `task_parser`'s own checks, as the lint reports them: the plan parses
    /// at run time, meets the task schema, and gives each task's role the
    /// tools its `files` need.
    Parser,
    /// The lint's checks of the plan's text (`plan_validate`).
    Lint,
    /// Plan generation's checks of a plan's verify steps, files and sources
    /// (`plan_generate`), which the lint runs when it has a workspace.
    Generation,
    /// The execution policy (`plan_policy`): budgets and declared context,
    /// which the lint runs when it has a workspace.
    Policy,
    /// roko-gate's acceptance-contract shape checks, which the lint runs on a
    /// task's `acceptance_contract`.
    Contract,
}

impl Layer {
    /// The layer's name, as the rules table in `docs/v3/28-CLI.md` gives it.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Parser => "parser",
            Self::Lint => "lint",
            Self::Generation => "generation",
            Self::Policy => "policy",
            Self::Contract => "contract",
        }
    }
}

/// One rule a plan is checked against.
#[derive(Debug)]
pub struct PlanRule {
    /// The rule id findings carry, as `PLAN_052`.
    pub id: &'static str,
    /// The severity of its findings; see the module docs.
    pub severity: Severity,
    /// Which check reports it.
    pub layer: Layer,
    /// Whether an error-severity finding of it keeps the plan from running.
    pub blocks_run: bool,
    /// The rules the lint reports this rule's findings as, when it reports
    /// them as another's: the lint then leaves this rule out, so one finding
    /// is not shown twice, and a plan is still refused on it when it blocks.
    /// A refusal lists such a finding as this rule and leaves out the lint's
    /// form of it, which names the same task and file
    /// ([`as_refusal`](crate::plan_validate::PlanDiagnostics::as_refusal)).
    pub lint_reports_as: &'static [&'static PlanRule],
    /// Whether the rule asks whether the plan's tasks.toml is saved, which a
    /// check of the text in hand answers by holding it.
    pub checks_saved_file: bool,
    /// What a finding of it says is wrong, in one line.
    pub summary: &'static str,
}

impl PlanRule {
    /// A rule of `layer` whose findings have `severity`; one that can be an
    /// error blocks a run.
    const fn new(
        id: &'static str,
        severity: Severity,
        layer: Layer,
        summary: &'static str,
    ) -> Self {
        Self {
            id,
            severity,
            layer,
            blocks_run: matches!(severity, Severity::Error),
            lint_reports_as: &[],
            checks_saved_file: false,
            summary,
        }
    }

    const fn error(id: &'static str, layer: Layer, summary: &'static str) -> Self {
        Self::new(id, Severity::Error, layer, summary)
    }

    const fn warning(id: &'static str, layer: Layer, summary: &'static str) -> Self {
        Self::new(id, Severity::Warning, layer, summary)
    }
}

/// Two rules are the same rule when their ids are.
impl PartialEq for PlanRule {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for PlanRule {}

impl std::fmt::Display for PlanRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id)
    }
}

/// The rule whose id is `id`, if one is.
#[must_use]
pub fn by_id(id: &str) -> Option<&'static PlanRule> {
    ALL.iter().copied().find(|rule| rule.id == id)
}

/// Whether an error-severity finding with rule id `id` keeps a plan from
/// running. An id no rule has blocks: a finding nothing knows is refused.
#[must_use]
pub fn blocks_run(id: &str) -> bool {
    by_id(id).is_none_or(|rule| rule.blocks_run)
}

use Layer::{Contract, Generation, Lint, Parser, Policy};

// ---- The lint (plan_validate) ------------------------------------------------

pub static PLAN_001: PlanRule = PlanRule::error("PLAN_001", Lint, "tasks.toml is not valid TOML");
pub static PLAN_002: PlanRule = PlanRule::error("PLAN_002", Lint, "the plan has no [[task]]");
pub static PLAN_003: PlanRule = PlanRule::error(
    "PLAN_003",
    Lint,
    "a task is missing a required field: id, title or role",
);
pub static PLAN_004: PlanRule = PlanRule::error("PLAN_004", Lint, "two tasks share an id");
pub static PLAN_005: PlanRule = PlanRule::error(
    "PLAN_005",
    Lint,
    "a task depends on a task the plan does not have",
);
pub static PLAN_006: PlanRule =
    PlanRule::error("PLAN_006", Lint, "tasks depend on each other in a cycle");
pub static PLAN_007: PlanRule = PlanRule::error(
    "PLAN_007",
    Lint,
    "a task's gate_rung is not an integer in 0..=6",
);
pub static PLAN_008: PlanRule =
    PlanRule::warning("PLAN_008", Lint, "a task's role has no prompt template");
pub static PLAN_009: PlanRule = PlanRule::warning(
    "PLAN_009",
    Lint,
    "a task names a model roko.toml does not configure",
);
pub static PLAN_010: PlanRule =
    PlanRule::warning("PLAN_010", Lint, "a task is reachable from no root task");
pub static PLAN_011: PlanRule = PlanRule::warning(
    "PLAN_011",
    Lint,
    "a task sets gate_rung = 0 but has no verify steps",
);
pub static PLAN_012: PlanRule = PlanRule::error(
    "PLAN_012",
    Lint,
    "a task's acceptance_contract does not parse (an error), or it names a model by an alias \
     (a warning)",
);
pub static PLAN_020: PlanRule = PlanRule::error(
    "PLAN_020",
    Lint,
    "an architecture queue task declares no depends_on array",
);
pub static PLAN_021: PlanRule = PlanRule::error(
    "PLAN_021",
    Lint,
    "an architecture queue task declares no context.read_files",
);
pub static PLAN_022: PlanRule = PlanRule::error(
    "PLAN_022",
    Lint,
    "an architecture queue task declares no files",
);
pub static PLAN_023: PlanRule = PlanRule::error(
    "PLAN_023",
    Lint,
    "an architecture queue task declares no verify steps",
);
pub static PLAN_024: PlanRule = PlanRule::error(
    "PLAN_024",
    Lint,
    "an architecture queue task declares no checked acceptance",
);
pub static PLAN_025: PlanRule = PlanRule::error(
    "PLAN_025",
    Lint,
    "an architecture queue task declares no required parity ledger rows",
);
pub static PLAN_026: PlanRule = PlanRule::error(
    "PLAN_026",
    Lint,
    "an architecture queue task's deferral metadata is incomplete",
);
pub static PLAN_030: PlanRule = PlanRule::warning(
    "PLAN_030",
    Lint,
    "a task reads a file in a crate or package the workspace does not have",
);
pub static PLAN_031: PlanRule = PlanRule::warning(
    "PLAN_031",
    Lint,
    "a task reads a file that does not exist and that no task it waits for creates",
);
pub static PLAN_032: PlanRule = PlanRule::error(
    "PLAN_032",
    Lint,
    "a task proposes creating a crate the workspace already has",
);
pub static PLAN_033: PlanRule = PlanRule::error(
    "PLAN_033",
    Lint,
    "a task claims a greenfield start in a workspace that has crates",
);
pub static PLAN_034: PlanRule = PlanRule::error(
    "PLAN_034",
    Parser,
    "the plan does not parse as plan run reads it",
);
pub static PLAN_035: PlanRule = PlanRule::error(
    "PLAN_035",
    Parser,
    "a task fails the task schema (a field its role requires is missing)",
);
pub static PLAN_036: PlanRule = PlanRule::error(
    "PLAN_036",
    Parser,
    "a task's role cannot write the files it declares",
);
pub static PLAN_037: PlanRule = PlanRule::error(
    "PLAN_037",
    Lint,
    "a task has no verify steps, so it can only end unverified (a warning under [meta] \
     allow_unverified)",
);
pub static PLAN_038: PlanRule = PlanRule::error(
    "PLAN_038",
    Lint,
    "a [task.accept] entry is malformed or its test is missing from the plan (an error), or a \
     verify step copies a test out of accept/ by hand (a warning)",
);
pub static PLAN_039: PlanRule = PlanRule::warning(
    "PLAN_039",
    Lint,
    "a task sets hints plan run parses but does not act on",
);
pub static PLAN_040: PlanRule = PlanRule::error(
    "PLAN_040",
    Lint,
    "a task's rung hint is not a rung of its routing ladder",
);
pub static PLAN_041: PlanRule = PlanRule::warning(
    "PLAN_041",
    Lint,
    "a task on the routing ladder pins a model",
);
pub static PLAN_042: PlanRule = PlanRule::warning(
    "PLAN_042",
    Lint,
    "a verify step passes only while some text is absent (a negated grep)",
);
pub static PLAN_043: PlanRule =
    PlanRule::warning("PLAN_043", Lint, "a table sets a key plan run ignores");
pub static PLAN_044: PlanRule = PlanRule::error(
    "PLAN_044",
    Lint,
    "a verify step covers a criterion its task does not define (an error), or a criterion no \
     step covers (a warning)",
);
pub static PLAN_045: PlanRule = PlanRule::error("PLAN_045", Lint, "a task has open questions");
pub static PLAN_046: PlanRule = PlanRule::warning(
    "PLAN_046",
    Lint,
    "a task's only acceptance is an acceptance_contract, which nothing enforces",
);
pub static PLAN_047: PlanRule = PlanRule::warning(
    "PLAN_047",
    Lint,
    "a task sets speed_priority = \"latency\", which routes nothing",
);
pub static PLAN_048: PlanRule = PlanRule::error(
    "PLAN_048",
    Lint,
    "a scratch_dir task names no data in files",
);
pub static PLAN_049: PlanRule = PlanRule::error(
    "PLAN_049",
    Lint,
    "a scratch_dir task names files git tracks",
);
pub static PLAN_050: PlanRule =
    PlanRule::warning("PLAN_050", Lint, "a check hides its test runner's output");
pub static PLAN_051: PlanRule = PlanRule::warning(
    "PLAN_051",
    Lint,
    "no verify step has a phase gate learning observes",
);

// ---- Plan generation's checks (plan_generate), run by the lint ---------------

pub static PLAN_052: PlanRule = PlanRule::warning(
    "PLAN_052",
    Generation,
    "a task creates a file its tools cannot write",
);
pub static PLAN_053: PlanRule = PlanRule::warning(
    "PLAN_053",
    Generation,
    "a task uses a module another task writes without depending on it",
);
pub static PLAN_054: PlanRule = PlanRule::error(
    "PLAN_054",
    Generation,
    "a check reads only files no task writes, and fails: it can never pass",
);
pub static PLAN_055: PlanRule = PlanRule::warning(
    "PLAN_055",
    Generation,
    "a check reads only files no task writes, and passes: it checks nothing its task does",
);
pub static PLAN_056: PlanRule =
    PlanRule::warning("PLAN_056", Generation, "a check reads roko's own state");
pub static PLAN_057: PlanRule = PlanRule::warning(
    "PLAN_057",
    Generation,
    "an implementer's checks run code, but its tools leave out a shell",
);
pub static PLAN_058: PlanRule = PlanRule::error(
    "PLAN_058",
    Generation,
    "a check needs a file a later task writes, so it cannot pass when its task ends (a warning \
     when the writer may run alongside, or the need is guessed)",
);
pub static PLAN_059: PlanRule = PlanRule::warning(
    "PLAN_059",
    Generation,
    "a check cannot pass as written, on any machine",
);
pub static PLAN_060: PlanRule = PlanRule::warning(
    "PLAN_060",
    Generation,
    "a check cannot run on this machine (`plan validate --dynamic`)",
);
pub static PLAN_061: PlanRule = PlanRule::warning(
    "PLAN_061",
    Generation,
    "a task does not read a document its plan is written from",
);
pub static PLAN_062: PlanRule = PlanRule::warning(
    "PLAN_062",
    Generation,
    "a file the plan's sources tell a task to delete or change is in no task's files",
);
pub static PLAN_063: PlanRule = PlanRule::warning(
    "PLAN_063",
    Generation,
    "the plan's sources delete files only in words",
);
pub static PLAN_064: PlanRule = PlanRule::warning(
    "PLAN_064",
    Generation,
    "the plan's sources give a task a tier its stated size is over",
);

// ---- The execution policy (plan_policy) --------------------------------------

pub static PLAN_TIER_SIZE: PlanRule = PlanRule::warning(
    "PLAN_TIER_SIZE",
    Policy,
    "a task is over its tier's size limits",
);
pub static PLAN_CONCURRENT_OVERLAP: PlanRule = PlanRule {
    // Such tasks run one after the other in a shared working tree, so the
    // finding costs the plan parallelism, not its run.
    blocks_run: false,
    ..PlanRule::error(
        "PLAN_CONCURRENT_OVERLAP",
        Policy,
        "two tasks that can run at the same time write overlapping files (a run still runs \
         them, one after the other)",
    )
};
pub static PLAN_BUDGET_TASKS: PlanRule = PlanRule::error(
    "PLAN_BUDGET_TASKS",
    Policy,
    "the plan has more tasks than its lane allows",
);
pub static PLAN_BUDGET_TOTAL: PlanRule = PlanRule::error(
    "PLAN_BUDGET_TOTAL",
    Policy,
    "meta.total is not the plan's task count",
);
pub static PLAN_BUDGET_PARALLEL: PlanRule = PlanRule::error(
    "PLAN_BUDGET_PARALLEL",
    Policy,
    "meta.max_parallel is 0, or more than the plan's tasks",
);
pub static PLAN_BUDGET_FILES: PlanRule = PlanRule::error(
    "PLAN_BUDGET_FILES",
    Policy,
    "a task declares more files than its lane allows",
);
pub static PLAN_BUDGET_READ_FILES: PlanRule = PlanRule::error(
    "PLAN_BUDGET_READ_FILES",
    Policy,
    "a task reads more files than its lane allows",
);
pub static PLAN_BUDGET_VERIFY: PlanRule = PlanRule::error(
    "PLAN_BUDGET_VERIFY",
    Policy,
    "a task has more verify steps than its lane allows",
);
pub static PLAN_VERIFY_OWNER: PlanRule = PlanRule::error(
    "PLAN_VERIFY_OWNER",
    Policy,
    "a task has fewer verify steps than its lane requires",
);
pub static PLAN_BUDGET_SYMBOLS: PlanRule = PlanRule::error(
    "PLAN_BUDGET_SYMBOLS",
    Policy,
    "a task declares more context.symbols than its lane allows",
);
pub static PLAN_BUDGET_ANTI_PATTERNS: PlanRule = PlanRule::error(
    "PLAN_BUDGET_ANTI_PATTERNS",
    Policy,
    "a task declares more context.anti_patterns than its lane allows",
);
pub static PLAN_BUDGET_PRIOR_FAILURES: PlanRule = PlanRule::error(
    "PLAN_BUDGET_PRIOR_FAILURES",
    Policy,
    "a task declares more context.prior_failures than its lane allows",
);
pub static PLAN_BUDGET_CONTEXT: PlanRule = PlanRule::error(
    "PLAN_BUDGET_CONTEXT",
    Policy,
    "a task's declared context is more bytes than its lane allows",
);
pub static PLAN_OUTPUT_PATH: PlanRule = PlanRule::error(
    "PLAN_OUTPUT_PATH",
    Policy,
    "a task's files entry is not a safe path in the repository",
);
pub static PLAN_VERIFY_DUPLICATE: PlanRule = PlanRule::error(
    "PLAN_VERIFY_DUPLICATE",
    Policy,
    "tasks repeat the same verify command (FAST lane)",
);
pub static PLAN_FRAGMENTED_OWNERSHIP: PlanRule = PlanRule::error(
    "PLAN_FRAGMENTED_OWNERSHIP",
    Policy,
    "a file is split across more serial tasks than the lane allows (FAST lane)",
);
pub static PLAN_CONTEXT_ROOT: PlanRule = PlanRule::error(
    "PLAN_CONTEXT_ROOT",
    Policy,
    "the workspace root does not resolve",
);
pub static PLAN_CONTEXT_PATH: PlanRule = PlanRule::error(
    "PLAN_CONTEXT_PATH",
    Policy,
    "a read_files entry is not a safe path in the repository",
);
pub static PLAN_CONTEXT_MISSING: PlanRule = PlanRule {
    lint_reports_as: &[&PLAN_030, &PLAN_031],
    ..PlanRule::error(
        "PLAN_CONTEXT_MISSING",
        Policy,
        "a read_files entry does not exist and no dependency creates it (the lint reports it as \
         PLAN_030 or PLAN_031)",
    )
};
pub static PLAN_CONTEXT_READ: PlanRule = PlanRule::error(
    "PLAN_CONTEXT_READ",
    Policy,
    "a read_files entry cannot be read as UTF-8 text",
);
pub static PLAN_CONTEXT_FILE_TYPE: PlanRule = PlanRule::error(
    "PLAN_CONTEXT_FILE_TYPE",
    Policy,
    "a read_files entry is not a regular file inside the workspace",
);
pub static PLAN_CONTEXT_RANGE: PlanRule = PlanRule::error(
    "PLAN_CONTEXT_RANGE",
    Policy,
    "a read_files line range is malformed or outside its file",
);
pub static PLAN_CONTEXT_RANGE_BUDGET: PlanRule = PlanRule::error(
    "PLAN_CONTEXT_RANGE_BUDGET",
    Policy,
    "a read_files line range spans more lines than the lane allows",
);
pub static PLAN_CONTEXT_SYMBOL: PlanRule = PlanRule::error(
    "PLAN_CONTEXT_SYMBOL",
    Policy,
    "an explicit symbol anchor is in none of the task's read_files",
);
pub static PLAN_ARTIFACT_MISSING: PlanRule = PlanRule {
    checks_saved_file: true,
    ..PlanRule::error(
        "PLAN_ARTIFACT_MISSING",
        Policy,
        "the plan directory has no tasks.toml",
    )
};

// ---- roko-gate's acceptance-contract shape checks ----------------------------

pub static ACCEPT_001: PlanRule = PlanRule::error(
    "ACCEPT_001",
    Contract,
    "an acceptance_contract's version is not 1",
);
pub static ACCEPT_002: PlanRule = PlanRule::error(
    "ACCEPT_002",
    Contract,
    "an acceptance_contract gate is missing its id",
);
pub static ACCEPT_003: PlanRule = PlanRule::error(
    "ACCEPT_003",
    Contract,
    "an acceptance_contract gate is missing its command",
);
pub static ACCEPT_004: PlanRule = PlanRule::error(
    "ACCEPT_004",
    Contract,
    "an acceptance_contract no-stub requirement names no production path",
);
pub static ACCEPT_005: PlanRule = PlanRule::error(
    "ACCEPT_005",
    Contract,
    "an acceptance_contract structured-output requirement has no schema",
);
pub static ACCEPT_006: PlanRule = PlanRule::error(
    "ACCEPT_006",
    Contract,
    "an acceptance_contract review requirement has no reviewer_role_id",
);
pub static ACCEPT_007: PlanRule = PlanRule::error(
    "ACCEPT_007",
    Contract,
    "an acceptance_contract review min_confidence is outside 0.0..=1.0",
);
pub static ACCEPT_008: PlanRule = PlanRule::error(
    "ACCEPT_008",
    Contract,
    "an acceptance_contract recovery requirement requires no evidence",
);
pub static ACCEPT_009: PlanRule = PlanRule::error(
    "ACCEPT_009",
    Contract,
    "an acceptance_contract parity ledger requirement declares no row",
);
pub static ACCEPT_010: PlanRule = PlanRule::error(
    "ACCEPT_010",
    Contract,
    "an acceptance_contract parity ledger row has no requirement_id",
);
pub static ACCEPT_011: PlanRule = PlanRule::error(
    "ACCEPT_011",
    Contract,
    "an acceptance_contract parity ledger row has no implementation evidence",
);
pub static ACCEPT_012: PlanRule = PlanRule::error(
    "ACCEPT_012",
    Contract,
    "an acceptance_contract parity ledger row has no source_ref",
);

/// Every rule, in the order the rules table of `docs/v3/28-CLI.md` lists
/// them.
pub static ALL: &[&PlanRule] = &[
    &PLAN_001,
    &PLAN_002,
    &PLAN_003,
    &PLAN_004,
    &PLAN_005,
    &PLAN_006,
    &PLAN_007,
    &PLAN_008,
    &PLAN_009,
    &PLAN_010,
    &PLAN_011,
    &PLAN_012,
    &PLAN_020,
    &PLAN_021,
    &PLAN_022,
    &PLAN_023,
    &PLAN_024,
    &PLAN_025,
    &PLAN_026,
    &PLAN_030,
    &PLAN_031,
    &PLAN_032,
    &PLAN_033,
    &PLAN_034,
    &PLAN_035,
    &PLAN_036,
    &PLAN_037,
    &PLAN_038,
    &PLAN_039,
    &PLAN_040,
    &PLAN_041,
    &PLAN_042,
    &PLAN_043,
    &PLAN_044,
    &PLAN_045,
    &PLAN_046,
    &PLAN_047,
    &PLAN_048,
    &PLAN_049,
    &PLAN_050,
    &PLAN_051,
    &PLAN_052,
    &PLAN_053,
    &PLAN_054,
    &PLAN_055,
    &PLAN_056,
    &PLAN_057,
    &PLAN_058,
    &PLAN_059,
    &PLAN_060,
    &PLAN_061,
    &PLAN_062,
    &PLAN_063,
    &PLAN_064,
    &PLAN_TIER_SIZE,
    &PLAN_CONCURRENT_OVERLAP,
    &PLAN_BUDGET_TASKS,
    &PLAN_BUDGET_TOTAL,
    &PLAN_BUDGET_PARALLEL,
    &PLAN_BUDGET_FILES,
    &PLAN_BUDGET_READ_FILES,
    &PLAN_BUDGET_VERIFY,
    &PLAN_VERIFY_OWNER,
    &PLAN_BUDGET_SYMBOLS,
    &PLAN_BUDGET_ANTI_PATTERNS,
    &PLAN_BUDGET_PRIOR_FAILURES,
    &PLAN_BUDGET_CONTEXT,
    &PLAN_OUTPUT_PATH,
    &PLAN_VERIFY_DUPLICATE,
    &PLAN_FRAGMENTED_OWNERSHIP,
    &PLAN_CONTEXT_ROOT,
    &PLAN_CONTEXT_PATH,
    &PLAN_CONTEXT_MISSING,
    &PLAN_CONTEXT_READ,
    &PLAN_CONTEXT_FILE_TYPE,
    &PLAN_CONTEXT_RANGE,
    &PLAN_CONTEXT_RANGE_BUDGET,
    &PLAN_CONTEXT_SYMBOL,
    &PLAN_ARTIFACT_MISSING,
    &ACCEPT_001,
    &ACCEPT_002,
    &ACCEPT_003,
    &ACCEPT_004,
    &ACCEPT_005,
    &ACCEPT_006,
    &ACCEPT_007,
    &ACCEPT_008,
    &ACCEPT_009,
    &ACCEPT_010,
    &ACCEPT_011,
    &ACCEPT_012,
];

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fmt::Write as _;
    use std::path::{Path, PathBuf};

    use indexmap::IndexMap;

    use super::*;
    use crate::plan_policy::{PlanExecutionPolicy, PlanOutputs, validate_plan_context};
    use crate::task_parser::TasksFile;

    /// A plan that breaks many rules at once; two of its tasks have
    /// acceptance contracts that between them break every check roko-gate's
    /// contract shape check makes.
    const BROKEN_PLAN: &str = r#"
[meta]
plan = "broken"
queue_kind = "architecture_implementation"
colour = "red"

[[task]]
id = "T1"
title = "First"
role = "implementer"
gate_rung = 9
depends_on = ["T9"]
model = "sonnet"
speed_priority = "latency"
open_questions = ["Which one?"]
files = ["src/a.rs", "src/b.rs"]
verify = [{ phase = "build", command = "! grep -q TODO src/a.rs" }, { phase = "test", command = "cargo test 2>&1 | tail -5" }]
deferral = { rationale = "" }

[task.acceptance_contract]
version = 2
gates = [{ id = "", kind = "test" }]
no_stub = { production_paths = [] }
agent_output = { schema = "" }
review_verdict = { reviewer_role_id = "", min_confidence = 2.0 }
recovery = {}
parity_ledger = { rows = [] }

[[task]]
id = "T2"
title = "Second"
role = "implementer"
depends_on = ["T3"]
files = ["src/a.rs"]

[task.acceptance_contract]
version = 1
parity_ledger = { rows = [{ requirement_id = "", source_ref = "" }] }

[[task]]
id = "T3"
title = "Third"
role = "implementer"
depends_on = ["T2"]
files = ["src/a.rs"]
verify = [{ phase = "test", command = "cargo test -p demo" }]

[task.context]
read_files = [{ path = "docs/missing.md" }]
"#;

    /// Writes plan `id` with `tasks` under `plans`, and returns its dir.
    fn write_plan(plans: &Path, id: &str, tasks: &str) -> PathBuf {
        let dir = plans.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tasks.toml"), tasks).unwrap();
        dir
    }

    /// Every rule a check reports is in [`ALL`], whichever layer reports it:
    /// the lint and the checks it runs, the policy under the FAST lane's
    /// bounds, the editor's save, and roko-gate's contract check, the one
    /// layer that names its rules itself. And every rule this file defines
    /// is in [`ALL`], once.
    #[test]
    fn every_emitted_rule_is_registered() {
        let source = include_str!("plan_rules.rs");
        let defined: BTreeSet<&str> = source
            .lines()
            .filter_map(|line| line.strip_prefix("pub static "))
            .filter_map(|rest| rest.split_once(": PlanRule ="))
            .map(|(name, _)| name)
            .collect();
        let listed: BTreeSet<&str> = ALL.iter().map(|rule| rule.id).collect();
        assert_eq!(listed.len(), ALL.len(), "a rule is listed twice");
        assert_eq!(defined, listed, "every rule defined here is in ALL");

        let workspace = tempfile::tempdir().unwrap();
        let plans = workspace.path().join("plans");
        let plan_dir = write_plan(&plans, "broken", BROKEN_PLAN);
        write_plan(&plans, "unparsed", "[meta\nplan = ");
        write_plan(&plans, "empty", "[meta]\nplan = \"empty\"\n");
        write_plan(
            &plans,
            "untitled",
            "[meta]\nplan = \"untitled\"\n\n[[task]]\nid = \"T1\"\nrole = \"implementer\"\n",
        );
        let report = crate::plan_validate::validate_plans_dir_with_workdir(
            &plans,
            None,
            Some(workspace.path()),
        )
        .unwrap();
        let mut emitted: BTreeSet<String> = report
            .plans
            .iter()
            .flat_map(|plan| &plan.diagnostics)
            .map(|diagnostic| diagnostic.rule_id.clone())
            .collect();
        let tasks = TasksFile::parse_str(BROKEN_PLAN).unwrap();
        emitted.extend(
            validate_plan_context(
                &tasks,
                workspace.path(),
                &workspace.path().join("unsaved"),
                PlanExecutionPolicy::fast(),
                &PlanOutputs::new(),
                &PlanOutputs::new(),
            )
            .into_iter()
            .map(|violation| violation.rule.id.to_string()),
        );
        emitted.extend(
            crate::plan_authoring::validate_plan_source(
                workspace.path(),
                &plan_dir,
                "[meta",
                &IndexMap::new(),
            )
            .diagnostics
            .into_iter()
            .map(|diagnostic| diagnostic.rule_id),
        );

        let unregistered: Vec<&String> = emitted.iter().filter(|id| by_id(id).is_none()).collect();
        assert!(unregistered.is_empty(), "unregistered: {unregistered:?}");
        // The fixtures reach every layer, and every contract check.
        for layer in [Parser, Lint, Policy, Contract] {
            assert!(
                emitted
                    .iter()
                    .filter_map(|id| by_id(id))
                    .any(|rule| rule.layer == layer),
                "no finding of the {} layer: {emitted:?}",
                layer.label()
            );
        }
        for rule in ALL.iter().filter(|rule| rule.layer == Contract) {
            assert!(emitted.contains(rule.id), "{} {emitted:?}", rule.id);
        }
    }

    /// The special cases the layers used to spell as strings are properties
    /// of their rules: a finding the lint reports as another rule's still
    /// stops a run, and only overlapping writers leave a plan runnable.
    #[test]
    fn rule_properties_say_what_the_special_cases_were() {
        assert_eq!(PLAN_CONTEXT_MISSING.lint_reports_as, [&PLAN_030, &PLAN_031]);
        assert!(PLAN_CONTEXT_MISSING.blocks_run);
        assert!(PLAN_ARTIFACT_MISSING.checks_saved_file);
        let shown_as_other: Vec<&str> = ALL
            .iter()
            .filter(|rule| !rule.lint_reports_as.is_empty())
            .map(|rule| rule.id)
            .collect();
        assert_eq!(shown_as_other, ["PLAN_CONTEXT_MISSING"]);
        let advisory: Vec<&str> = ALL
            .iter()
            .filter(|rule| rule.severity == Severity::Error && !rule.blocks_run)
            .map(|rule| rule.id)
            .collect();
        assert_eq!(advisory, ["PLAN_CONCURRENT_OVERLAP"]);
        assert!(!blocks_run(PLAN_CONCURRENT_OVERLAP.id));
        assert!(blocks_run(PLAN_045.id));
        assert!(blocks_run("NOT_A_RULE"), "a finding nothing knows blocks");
    }

    /// No rule id is spelled outside this file in production code: a check
    /// names its rule here, so a new rule cannot reuse an id or skip the
    /// table.
    #[test]
    fn no_rule_id_is_spelled_outside_the_registry() {
        fn spelled(line: &str) -> bool {
            ["\"PLAN_", "\"ACCEPT_"].iter().any(|prefix| {
                line.match_indices(prefix).any(|(at, _)| {
                    let rest = &line[at + prefix.len()..];
                    let id_len = rest
                        .find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
                        .unwrap_or(rest.len());
                    id_len > 0 && rest[id_len..].starts_with('"')
                })
            })
        }
        fn production_lines(path: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(path).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if path.is_dir() {
                    if name != "tests" {
                        production_lines(&path, found);
                    }
                    continue;
                }
                if !name.ends_with(".rs") || name == "tests.rs" || name == "plan_rules.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let lines: Vec<&str> = text.lines().collect();
                for (index, line) in lines.iter().enumerate() {
                    // A file's tests module ends what it runs in production.
                    let test_module = line.starts_with("#[cfg(test)]")
                        && lines
                            .get(index + 1)
                            .is_some_and(|next| next.split_whitespace().any(|word| word == "mod"));
                    if test_module {
                        break;
                    }
                    if !line.trim_start().starts_with("//") && spelled(line) {
                        found.push(format!("{}:{}: {}", path.display(), index + 1, line.trim()));
                    }
                }
            }
        }
        let mut found = Vec::new();
        production_lines(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(
            found.is_empty(),
            "name these rules in plan_rules.rs:\n{}",
            found.join("\n")
        );
    }

    /// The rules table `docs/v3/28-CLI.md` gives under `roko plan validate`
    /// is [`ALL`].
    #[test]
    fn the_cli_docs_list_every_rule() {
        let mut table = String::from(
            "| Rule | Severity | Blocks a run | Layer | What it finds |\n|---|---|---|---|---|\n",
        );
        for rule in ALL {
            let severity = match rule.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            };
            let blocks = if rule.blocks_run { "yes" } else { "no" };
            let _ = writeln!(
                table,
                "| `{}` | {severity} | {blocks} | {} | {} |",
                rule.id,
                rule.layer.label(),
                rule.summary
            );
        }
        let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/v3/28-CLI.md");
        let docs = std::fs::read_to_string(docs).unwrap();
        let start = "<!-- plan-rules: generated from crates/roko-cli/src/plan_rules.rs -->\n";
        let listed = docs
            .split_once(start)
            .and_then(|(_, rest)| rest.split_once("<!-- /plan-rules -->"))
            .map(|(listed, _)| listed);
        assert_eq!(
            listed,
            Some(table.as_str()),
            "docs/v3/28-CLI.md's rules table should read:\n{start}{table}<!-- /plan-rules -->"
        );
    }
}
