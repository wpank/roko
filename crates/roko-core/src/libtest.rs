//! libtest's output, as `cargo test` prints it.
//!
//! Each test binary prints `running N tests`, a `test <name> ... ok|FAILED`
//! line per test, and a summary, `test result: ok. 3 passed; 1 failed; 0
//! ignored; ...`; cargo names each binary on stderr before it runs
//! (`Running unittests src/lib.rs (target/debug/deps/demo-0f1e2d)`, or
//! `Doc-tests demo`). Forge (Foundry) prints the same summary for each test
//! suite, as `Suite result:` (forge 1.x) or `Test result:` (before 2024),
//! and calls its ignored tests `skipped`; its closing `Ran 2 test suites …`
//! tally is no summary line, so no suite is counted twice.
//!
//! This is roko's one reader of that output (find-03b24a, find-d0ac78). It
//! lives in roko-core, below every crate that reads it: roko-gate re-exports
//! it as `roko_gate::tool_output::libtest` beside its other tool readers, and
//! the crates roko-gate depends on (roko-std's `run_tests` tool, roko-learn's
//! failure text, roko-conductor's diagnosis) read summaries through it too,
//! so an agent's tool, the gate that judges its work and the conductor
//! agree on what a run's summary said. The readers are pure: they take the
//! text and never run a tool.

use std::collections::BTreeSet;

use crate::TestCount;

/// The summary lines' prefixes, lower-cased: libtest's (and older Forge's)
/// `test result:`, and Forge 1.x's per-suite `suite result:`.
const SUMMARIES: [&str; 2] = ["test result:", "suite result:"];

/// A failed run's summary, lower-cased: `test result: failed`. A line holds
/// it or [`FAILED_SUITE_SUMMARY`], in any case, exactly when [`failed`]
/// reads it as a failed run; a substring matcher that lower-cases its input
/// can match either as it is.
pub const FAILED_SUMMARY: &str = "test result: failed";

/// A failed Forge suite's summary, lower-cased: `suite result: failed`, the
/// other line [`failed`] reads as a failed run.
pub const FAILED_SUITE_SUMMARY: &str = "suite result: failed";

/// Whether `line` is a run's summary line, `test result: …` or Forge's
/// `Suite result: …`, in any case (Forge capitalises them), leading and
/// trailing space aside.
#[must_use]
pub fn is_summary_line(line: &str) -> bool {
    let line = line.trim();
    SUMMARIES.iter().any(|summary| {
        line.get(..summary.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(summary))
    })
}

/// The passed, failed and ignored tests of every summary line in `output`
/// ([`is_summary_line`]), summed (cargo prints one per test binary); `None`
/// without one. Forge's `skipped` tests are its ignored ones.
#[must_use]
pub fn counts(output: &str) -> Option<TestCount> {
    let mut total = TestCount::default();
    let mut saw_summary = false;
    for line in output.lines().filter(|line| is_summary_line(line)) {
        saw_summary = true;
        total.passed += summary_count(line, "passed");
        total.failed += summary_count(line, "failed");
        total.ignored += summary_count(line, "ignored") + summary_count(line, "skipped");
    }
    saw_summary.then_some(total)
}

/// Whether a summary in `output` says the run failed: a line holding `test
/// result: FAILED` or Forge's `Suite result: FAILED`, in any case.
#[must_use]
pub fn failed(output: &str) -> bool {
    output.lines().any(|line| {
        let line = line.to_ascii_lowercase();
        line.contains(FAILED_SUMMARY) || line.contains(FAILED_SUITE_SUMMARY)
    })
}

/// The number before `label` in a summary line: `<digits> <label>`, one of
/// its `;`-separated parts; 0 without one. Forge's per-suite `Suite result:
/// ok. 1 passed; 1 failed; 0 skipped` lines have the same shape.
#[must_use]
pub fn summary_count(line: &str, label: &str) -> u32 {
    for part in line.split(';') {
        let p = part.trim();
        if let Some(rest) = p.strip_suffix(label).map(str::trim_end)
            && let Some(num_str) = rest.split_whitespace().last()
            && let Ok(n) = num_str.parse::<u32>()
        {
            return n;
        }
    }
    0
}

/// The test target a cargo header line names: `Running unittests src/lib.rs
/// (target/debug/deps/demo-0f1e2d)` names `unittests src/lib.rs`, without
/// the build hash, which differs between checkouts, and `Doc-tests demo`
/// names `doc-tests demo`.
fn test_target(line: &str) -> Option<String> {
    if let Some(running) = line.strip_prefix("Running ") {
        let (source, binary) = running.rsplit_once(" (")?;
        binary.ends_with(')').then(|| source.to_string())
    } else {
        line.strip_prefix("Doc-tests ")
            .map(|name| format!("doc-tests {name}"))
    }
}

/// Whether `line` starts a test binary's run: `running 3 tests`.
fn starts_test_run(line: &str) -> bool {
    line.strip_prefix("running ")
        .and_then(|rest| {
            rest.strip_suffix(" tests")
                .or_else(|| rest.strip_suffix(" test"))
        })
        .is_some_and(|count| !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The failed tests in a `cargo test` run's output.
///
/// Each is named by its test target (`unittests src/lib.rs: tests::adds`).
/// `None` unless every test binary that started printed its result, with its
/// failures named one by one, and the binaries pair up with cargo's target
/// headers.
///
/// Cargo prints the headers on stderr and the test binaries print on
/// stdout, which the gate output keeps apart, so they pair up in order.
#[must_use]
pub fn failed_tests(output: &str) -> Option<BTreeSet<String>> {
    let mut targets = Vec::new();
    // Per test binary that started: the tests it failed, and whether it
    // printed its result.
    let mut runs: Vec<(Vec<&str>, bool)> = Vec::new();
    for line in output.lines().map(str::trim) {
        if let Some(target) = test_target(line) {
            targets.push(target);
        } else if starts_test_run(line) {
            if runs.last().is_some_and(|(_, finished)| !finished) {
                return None;
            }
            runs.push((Vec::new(), false));
        } else if is_summary_line(line) {
            let (failed, finished) = runs.last_mut().filter(|(_, finished)| !*finished)?;
            let counts = counts(line)?;
            if counts.failed as usize != failed.len() {
                return None;
            }
            *finished = true;
        } else if let Some(name) = line
            .strip_prefix("test ")
            .and_then(|rest| rest.strip_suffix(" ... FAILED"))
        {
            let (failed, _) = runs.last_mut().filter(|(_, finished)| !*finished)?;
            failed.push(name);
        }
    }
    if runs.is_empty() || runs.len() != targets.len() || runs.iter().any(|(_, finished)| !finished)
    {
        return None;
    }
    Some(
        targets
            .iter()
            .zip(&runs)
            .flat_map(|(target, (failed, _))| {
                failed.iter().map(move |name| format!("{target}: {name}"))
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_cargo_counts_single_summary() {
        let out = "running 3 tests\ntest result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out";
        let counts = counts(out).expect("summary present");
        assert_eq!(counts, TestCount::new(3, 0, 0));
    }

    #[test]
    fn parse_cargo_counts_aggregates_multiple_summaries() {
        let out = "test result: ok. 10 passed; 0 failed; 2 ignored\n\
                   test result: FAILED. 5 passed; 3 failed; 0 ignored";
        let counts = counts(out).expect("summary present");
        assert_eq!(counts, TestCount::new(15, 3, 2));
    }

    #[test]
    fn parse_cargo_counts_none_when_no_summary() {
        let out = "running 5 tests\ntest foo ... ok\n";
        assert!(counts(out).is_none());
    }

    #[test]
    fn summary_count_reads_labeled_numbers() {
        assert_eq!(
            summary_count("test result: ok. 5 passed; 2 failed", "passed"),
            5
        );
        assert_eq!(
            summary_count("test result: ok. 5 passed; 2 failed", "failed"),
            2
        );
        assert_eq!(
            summary_count("test result: ok. 0 passed; 0 failed", "passed"),
            0
        );
        assert_eq!(
            summary_count("Suite result: ok. 1 passed; 1 failed; 2 skipped", "skipped"),
            2
        );
    }

    /// Forge (Foundry) capitalises its summary, `Test result:`, and calls
    /// its ignored tests `skipped` (bug-cb69cd): its counts are read as
    /// libtest's are. The run is Forge's own output for one suite.
    #[test]
    fn forge_summaries_give_counts() {
        assert_eq!(
            counts("Test result: ok. 3 passed; 1 failed; 2 skipped"),
            Some(TestCount::new(3, 1, 2))
        );
        let run = "Compiling 1 files with 0.8.21\n\
                   Solc 0.8.21 finished in 1.04s\n\
                   Compiler run successful!\n\
                   \n\
                   Running 3 tests for test/Counter.t.sol:CounterTest\n\
                   [FAIL. Reason: Assertion failed.] test_Decrement() (gas: 13226)\n\
                   [PASS] testFuzz_SetNumber(uint256) (runs: 256, μ: 27975, ~: 28409)\n\
                   [PASS] test_Increment() (gas: 28379)\n\
                   Test result: FAILED. 2 passed; 1 failed; 0 skipped; finished in 10.39ms\n\
                   \n\
                   Ran 1 test suites: 2 tests passed, 1 failed, 0 skipped (3 total tests)\n";
        assert_eq!(counts(run), Some(TestCount::new(2, 1, 0)));
        assert!(failed(run));
    }

    /// bug-b4eef4: Forge 1.x prints each suite's summary as `Suite result:`.
    /// The run is a real `forge test --offline` of forge 1.4.4: one suite,
    /// one failing test. Its last line, the run's own tally, is no summary
    /// line, so the suite is counted once.
    #[test]
    fn current_forge_suite_summaries_give_counts() {
        let run = "Ran 3 tests for test/Counter.t.sol:CounterTest\n\
                   [FAIL: assertion failed] test_Decrement() (gas: 2549)\n\
                   [PASS] test_Increment() (gas: 22553)\n\
                   [PASS] test_SetNumber() (gas: 22400)\n\
                   Suite result: FAILED. 2 passed; 1 failed; 0 skipped; finished in 3.65ms \
                   (2.87ms CPU time)\n\
                   \n\
                   Ran 1 test suite in 9.80ms (3.65ms CPU time): 2 tests passed, 1 failed, 0 \
                   skipped (3 total tests)\n";
        assert_eq!(counts(run), Some(TestCount::new(2, 1, 0)));
        assert!(failed(run));
        assert!(!is_summary_line(
            "Ran 1 test suite in 9.80ms (3.65ms CPU time): 2 tests passed, 1 failed, 0 skipped"
        ));

        // Two passing suites: their counts add up, and neither failed.
        let passing = "Suite result: ok. 2 passed; 0 failed; 1 skipped; finished in 1ms\n\
                       Suite result: ok. 3 passed; 0 failed; 0 skipped; finished in 1ms\n";
        assert_eq!(counts(passing), Some(TestCount::new(5, 0, 1)));
        assert!(!failed(passing));
        assert!(
            "Suite result: FAILED. 0 passed"
                .to_ascii_lowercase()
                .contains(FAILED_SUITE_SUMMARY)
        );
    }

    /// A summary line in libtest's case and Forge's, and lines that only
    /// mention a result.
    #[test]
    fn summary_lines_are_told_in_any_case() {
        assert!(is_summary_line("test result: ok. 3 passed; 0 failed"));
        assert!(is_summary_line("  Test result: FAILED. 0 passed; 1 failed"));
        assert!(!is_summary_line("the test result: was fine"));
        assert!(!is_summary_line("test resul"));
        assert!(
            "test result: FAILED. 1 passed"
                .to_ascii_lowercase()
                .contains(FAILED_SUMMARY)
        );
    }

    /// A failed run's summary, as libtest and Forge print it, and lines that
    /// only mention failing.
    #[test]
    fn a_failed_summary_is_told_from_other_failures() {
        assert!(failed(
            "running 2 tests\ntest a ... FAILED\n\ntest result: FAILED. 1 passed; 1 failed; 0 \
             ignored\n"
        ));
        assert!(failed("Test result: FAILED. 0 passed; 1 failed; 0 skipped"));
        assert!(!failed("test result: ok. 3 passed; 0 failed; 0 ignored"));
        assert!(!failed("error: test failed, to rerun pass `-p demo --lib`"));
    }

    /// cargo's output for a workspace run: two test binaries, one of which
    /// failed two tests, and the doc-tests. Headers come on stderr, results
    /// on stdout, as the gate keeps them.
    #[test]
    fn failed_tests_are_named_by_their_target() {
        let output = "running 2 tests\ntest tests::adds ... ok\ntest tests::subs ... FAILED\n\
             \ntest result: FAILED. 1 passed; 1 failed; 0 ignored\n\
             running 1 test\ntest it_works ... FAILED\n\
             \ntest result: FAILED. 0 passed; 1 failed; 0 ignored\n\
             running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored\n\
             ---stderr---\n\
             Running unittests src/lib.rs (target/debug/deps/demo-0f1e2d)\n\
             Running tests/it.rs (target/debug/deps/it-3a4b5c)\n\
             Doc-tests demo\n";
        let failed: Vec<String> = failed_tests(output)
            .expect("every binary named its failures")
            .into_iter()
            .collect();
        assert_eq!(
            failed,
            ["tests/it.rs: it_works", "unittests src/lib.rs: tests::subs"]
        );
        // A binary that counts a failure it does not name names none.
        let unnamed = output.replace("test it_works ... FAILED\n", "");
        assert_eq!(failed_tests(&unnamed), None);
        // A binary that never printed its result names none either.
        let cut = output.replace(
            "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored\n",
            "running 0 tests\n",
        );
        assert_eq!(failed_tests(&cut), None);
    }
}
