//! unittest's and pytest's output (gap-161be1, bug-5089fb).
//!
//! - `python -m unittest`: an `ERROR:` or `FAIL:` header per failed test,
//!   then `Ran N tests` and `FAILED (failures=…, errors=…)`. A test module
//!   that cannot be imported fails as a test of its own, named after the
//!   module.
//! - `pytest`: a `FAILED <node>` or `ERROR <node>` line per failure in its
//!   short summary, then its counts. A test module that cannot be imported
//!   stops the whole run ("Interrupted: N errors during collection"), so no
//!   test of it is known to pass or fail.
//!
//! Output that does not name every failure it counts names none: a caller
//! then cannot tell one failure from another. The lenient pytest count of a
//! gate's verdict is [`super::test_counts`]'s.

use std::collections::BTreeSet;

// ── unittest ─────────────────────────────────────────────────────────────

/// unittest's closing lines: how many tests ran, and its counts of
/// failures, errors, unexpected successes, skipped tests and expected
/// failures.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct UnittestSummary {
    /// Tests that ran.
    pub ran: u32,
    /// Failures.
    pub failures: u32,
    /// Errors.
    pub errors: u32,
    /// Unexpected successes.
    pub unexpected: u32,
    /// Skipped tests.
    pub skipped: u32,
    /// Expected failures.
    pub expected: u32,
}

impl UnittestSummary {
    /// Tests that failed: failures, errors and unexpected successes.
    #[must_use]
    pub const fn failed(&self) -> u32 {
        self.failures + self.errors + self.unexpected
    }

    /// Tests that passed: those that ran less the failed, skipped and
    /// expected failures.
    #[must_use]
    pub const fn passed(&self) -> u32 {
        self.ran
            .saturating_sub(self.failed() + self.skipped + self.expected)
    }
}

/// unittest's summary in `output`: `Ran N tests in …s`, then `OK`, `OK
/// (skipped=1)` or `FAILED (failures=1, errors=2, skipped=1)`; `None`
/// without both.
#[must_use]
pub fn unittest_summary(output: &str) -> Option<UnittestSummary> {
    let mut summary = None;
    for line in output.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("Ran ") {
            let mut words = rest.split_whitespace();
            let ran = words.next().and_then(|count| count.parse().ok());
            let tests = words.next().is_some_and(|word| word.starts_with("test"));
            if let (Some(ran), true) = (ran, tests) {
                summary = Some((
                    UnittestSummary {
                        ran,
                        ..UnittestSummary::default()
                    },
                    false,
                ));
            }
            continue;
        }
        let Some((summary, ended)) = summary.as_mut().filter(|(_, ended)| !*ended) else {
            continue;
        };
        if line == "OK" {
            *ended = true;
        } else if let Some(counts) = line
            .strip_prefix("OK (")
            .or_else(|| line.strip_prefix("FAILED ("))
            .and_then(|counts| counts.strip_suffix(')'))
        {
            for count in counts.split(", ") {
                let Some((label, value)) = count.split_once('=') else {
                    continue;
                };
                let value = value.parse().unwrap_or(0);
                match label {
                    "failures" => summary.failures = value,
                    "errors" => summary.errors = value,
                    "unexpected successes" => summary.unexpected = value,
                    "skipped" => summary.skipped = value,
                    "expected failures" => summary.expected = value,
                    _ => {}
                }
            }
            *ended = true;
        }
    }
    summary
        .filter(|(_, ended)| *ended)
        .map(|(summary, _)| summary)
}

/// How unittest names a failed test: by its id (`test_env.EnvTest.test_x`;
/// Python before 3.11 prints the class, `test_env.EnvTest`, so the method
/// is added), or by the module's name for a module that could not be
/// imported or loaded (`unittest.loader._FailedTest.test_osc`).
fn unittest_name(name: &str, id: &str) -> String {
    if id.starts_with("unittest.loader.") || id.starts_with("unittest.suite.") {
        name.to_string()
    } else if id == name || id.ends_with(&format!(".{name}")) {
        id.to_string()
    } else {
        format!("{id}.{name}")
    }
}

/// The failed tests in a unittest run's output, from its `ERROR:`, `FAIL:`
/// and `UNEXPECTED SUCCESS:` headers. `None` unless its summary counts
/// exactly the failures the headers name.
#[must_use]
pub fn unittest_failed_tests(output: &str) -> Option<BTreeSet<String>> {
    let summary = unittest_summary(output)?;
    let mut failed = BTreeSet::new();
    let mut named = 0;
    for line in output.lines().map(str::trim_end) {
        let Some(header) = ["ERROR: ", "FAIL: ", "UNEXPECTED SUCCESS: "]
            .iter()
            .find_map(|kind| line.strip_prefix(kind))
        else {
            continue;
        };
        let (name, id) = header.rsplit_once(" (")?;
        failed.insert(unittest_name(name, id.strip_suffix(')')?));
        named += 1;
    }
    (named == summary.failed()).then_some(failed)
}

// ── pytest ───────────────────────────────────────────────────────────────

/// pytest's closing counts, and whether it stopped at collection.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PytestSummary {
    /// Tests that passed.
    pub passed: u32,
    /// Tests that failed.
    pub failed: u32,
    /// Errors.
    pub errors: u32,
    /// "Interrupted: N errors during collection": no test ran.
    pub interrupted: bool,
}

/// pytest's summary in `output`, and whether it was interrupted.
///
/// The summary is its last count line: `2 failed, 1 passed, 1 error in
/// 0.02s`, plain with `-q`, between `=` runs otherwise, or `no tests ran in
/// …s`. `None` without one.
#[must_use]
pub fn pytest_summary(output: &str) -> Option<PytestSummary> {
    let mut summary = None;
    let mut interrupted = false;
    for line in output.lines() {
        let line = line.trim().trim_matches('=').trim();
        if line.contains("Interrupted: ") {
            interrupted = true;
            continue;
        }
        let Some((counts, time)) = line.rsplit_once(" in ") else {
            continue;
        };
        let time = time.split_whitespace().next().unwrap_or_default();
        if !time.ends_with('s') || time.trim_end_matches('s').parse::<f64>().is_err() {
            continue;
        }
        let mut found = PytestSummary::default();
        let mut counted = false;
        for count in counts.split(", ") {
            let (value, label) = match count.split_once(' ') {
                Some(("no", "tests ran")) => {
                    counted = true;
                    continue;
                }
                Some(pair) => pair,
                None => continue,
            };
            let Ok(value) = value.parse::<u32>() else {
                continue;
            };
            counted = true;
            match label {
                "passed" => found.passed = value,
                "failed" => found.failed = value,
                "error" | "errors" => found.errors = value,
                _ => {}
            }
        }
        if counted {
            summary = Some(found);
        }
    }
    summary.map(|summary| PytestSummary {
        interrupted,
        ..summary
    })
}

/// The failed tests in a pytest run's output, by the node ids of its short
/// summary's `FAILED` and `ERROR` lines. `None` for a run interrupted at
/// collection, and unless its counts match the lines.
#[must_use]
pub fn pytest_failed_tests(output: &str) -> Option<BTreeSet<String>> {
    let summary = pytest_summary(output).filter(|summary| !summary.interrupted)?;
    let mut failed = BTreeSet::new();
    let (mut failures, mut errors) = (0, 0);
    for line in output.lines() {
        let (node, count) = if let Some(rest) = line.strip_prefix("FAILED ") {
            (rest, &mut failures)
        } else if let Some(rest) = line.strip_prefix("ERROR ") {
            (rest, &mut errors)
        } else {
            continue;
        };
        let node = node.split(" - ").next().unwrap_or(node).trim();
        if node.is_empty() {
            return None;
        }
        failed.insert(node.to_string());
        *count += 1;
    }
    (failures == summary.failed && errors == summary.errors).then_some(failed)
}
