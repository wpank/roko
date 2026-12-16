//! libtest's output, as `cargo test` prints it.
//!
//! Each test binary prints `running N tests`, a `test <name> ... ok|FAILED`
//! line per test, and a summary, `test result: ok. 3 passed; 1 failed; 0
//! ignored; ...`; cargo names each binary on stderr before it runs
//! (`Running unittests src/lib.rs (target/debug/deps/demo-0f1e2d)`, or
//! `Doc-tests demo`). Forge (Foundry) prints the same summary as `Test
//! result:`.

use std::collections::BTreeSet;

use roko_core::TestCount;

/// The summary line's prefix, lower-cased: `test result:`.
const SUMMARY: &str = "test result:";

/// A failed run's summary, lower-cased: `test result: failed`.
const FAILED_SUMMARY: &str = "test result: failed";

/// The passed, failed and ignored tests of every `test result:` line in
/// `output`, summed (cargo prints one per test binary); `None` without one.
#[must_use]
pub fn counts(output: &str) -> Option<TestCount> {
    let mut total = TestCount::default();
    let mut saw_summary = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with(SUMMARY) {
            continue;
        }
        saw_summary = true;
        total.passed += extract_count(trimmed, "passed");
        total.failed += extract_count(trimmed, "failed");
        total.ignored += extract_count(trimmed, "ignored");
    }
    saw_summary.then_some(total)
}

/// Whether a summary in `output` says the run failed: a line holding `test
/// result: FAILED`, in any case (Forge capitalises `Test`).
#[must_use]
pub fn failed(output: &str) -> bool {
    output
        .lines()
        .any(|line| line.to_ascii_lowercase().contains(FAILED_SUMMARY))
}

/// The number before `label` in a summary line: `<digits> <label>`, one of
/// its `;`-separated parts.
fn extract_count(line: &str, label: &str) -> u32 {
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
        } else if line.starts_with(SUMMARY) {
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
    fn extract_count_reads_labeled_numbers() {
        assert_eq!(
            extract_count("test result: ok. 5 passed; 2 failed", "passed"),
            5
        );
        assert_eq!(
            extract_count("test result: ok. 5 passed; 2 failed", "failed"),
            2
        );
        assert_eq!(
            extract_count("test result: ok. 0 passed; 0 failed", "passed"),
            0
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
