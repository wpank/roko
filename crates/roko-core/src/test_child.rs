//! Test support: run one test of this test binary in a child process of its own.
//!
//! A test that needs a process to itself (an environment variable, a umask,
//! a resource limit, signal handlers, or a forced exit, all of them the whole
//! process's) runs its own test binary again with `--exact <path>`, and a
//! child test, which does nothing outside that process, does the work. Two
//! mistakes pass silently there: `--exact` with a path that names no test
//! runs nothing and exits 0 (bug-d62cf8, a bare name inside `mod tests`),
//! and a module move renames every path. So the parent checks the child ran:
//! [`assert_ran`] reads libtest's summary, through roko-core's one reader of
//! it ([`roko_core::libtest`]), for exactly one test passed, and [`run`]
//! runs a child and checks it.
//!
//! One file serves every crate's tests: roko-core compiles it as a test
//! module, and the other crates include it by path (`#[path]`), as roko-cli
//! does roko-gate's `check_env_probe.rs`. A file rather than a roko-core
//! feature, so test builds and normal builds share one roko-core build; it
//! names roko-core as `roko_core`, which roko-core's own test build aliases
//! to itself.

// Each crate that includes this file uses only part of it.
#![allow(dead_code)]

use std::process::{Command, Output};

/// The arguments that run test `path` (its full module path,
/// `module::tests::name`; an integration test's is its bare name) alone,
/// with its output shown.
pub fn args(path: &str) -> [&str; 3] {
    ["--exact", path, "--nocapture"]
}

/// A command that runs test `path` of this test binary alone ([`args`]).
/// Pass `--ignored` too for a child that is `#[ignore]`d.
pub fn command(path: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().expect("the test binary"));
    command.args(args(path));
    command
}

/// Run test `path` alone in a child process that `configure` sets up, and
/// check that it ran and passed ([`assert_ran`]).
pub fn run(path: &str, configure: impl FnOnce(&mut Command)) -> Output {
    let mut command = command(path);
    configure(&mut command);
    let output = command.output().expect("run the child test");
    assert_ran(path, &output);
    output
}

/// Assert that `output`, a child test process's, ran test `path` and it
/// passed: the process succeeded and libtest counted one test passed and
/// none failed or ignored. With `--exact`, the one test that can pass is
/// `path`.
pub fn assert_ran(path: &str, output: &Output) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "the child test {path} failed ({}):\n{stdout}\n{stderr}",
        output.status
    );
    assert_eq!(
        roko_core::libtest::counts(&stdout),
        Some(roko_core::TestCount::new(1, 0, 0)),
        "the child test {path} did not run:\n{stdout}"
    );
}
