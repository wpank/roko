//! Quiet-aware output wrapper for CLI commands.
//!
//! `CliOutput` prints `output_format`'s lines and suppresses all non-error
//! output when the `--quiet` flag is set. Error messages always print
//! regardless of the quiet flag.

use std::sync::Mutex;

use crate::output_format::line;

/// Thin wrapper around the `output_format` primitives that respects `--quiet`.
///
/// All methods other than [`CliOutput::error`] are silenced when
/// `quiet` is `true`. Errors always print so the user knows something went
/// wrong even in scripted/CI contexts.
pub struct CliOutput {
    quiet: bool,
    /// The lines printed so far, when a test keeps them instead of writing
    /// them to stdout.
    captured: Option<Mutex<Vec<String>>>,
}

impl CliOutput {
    /// Create a new `CliOutput`. When `quiet` is `true`, all output except
    /// [`error`][Self::error] is suppressed.
    pub fn new(quiet: bool) -> Self {
        Self {
            quiet,
            captured: None,
        }
    }

    /// A `CliOutput` that keeps the lines it prints, for [`Self::printed`],
    /// instead of writing them to stdout.
    #[cfg(test)]
    pub(crate) fn capturing(quiet: bool) -> Self {
        Self {
            quiet,
            captured: Some(Mutex::default()),
        }
    }

    /// The lines a [`Self::capturing`] output printed, in order.
    #[cfg(test)]
    pub(crate) fn printed(&self) -> Vec<String> {
        self.captured
            .as_ref()
            .map(|lines| lines.lock().expect("the captured lines").clone())
            .unwrap_or_default()
    }

    /// Print the intro line `◆  <title>` in bold. Suppressed when quiet.
    pub fn intro(&self, title: &str) {
        self.show(|| line::intro(title));
    }

    /// Print a step line `◇  <label>  <value>`. Suppressed when quiet.
    pub fn step(&self, label: &str, value: &str) {
        self.show(|| line::step(label, value));
    }

    /// Print a continuation line `│  <text>`. Suppressed when quiet.
    pub fn bar(&self, text: &str) {
        self.show(|| line::bar(text));
    }

    /// Print a note line `│  <text>` in dim style. Suppressed when quiet.
    pub fn note(&self, text: &str) {
        self.show(|| line::note(text));
    }

    /// Print a success line `✔  <msg>` in green. Suppressed when quiet.
    pub fn success(&self, msg: &str) {
        self.show(|| line::success(msg));
    }

    /// Print an error line `✖  <msg>` in red. Always shown, ignores quiet.
    pub fn error(&self, msg: &str) {
        self.print(line::error(msg));
    }

    /// Print a warning line `⚠  <msg>` in yellow. Suppressed when quiet.
    pub fn warning(&self, msg: &str) {
        self.show(|| line::warning(msg));
    }

    /// Print an empty `│` line (visual spacer). Suppressed when quiet.
    pub fn divider(&self) {
        self.show(line::divider);
    }

    /// Print a branch line `├  <text>`. Suppressed when quiet.
    pub fn branch(&self, text: &str) {
        self.show(|| line::branch(text));
    }

    /// Print an end line `└  <text>`. Suppressed when quiet.
    pub fn end(&self, text: &str) {
        self.show(|| line::end(text));
    }

    /// Print the line `render` makes, unless `--quiet` silences it.
    fn show(&self, render: impl FnOnce() -> String) {
        if !self.quiet {
            self.print(render());
        }
    }

    /// Print `text` and a newline, whatever `--quiet` says.
    pub(crate) fn print(&self, text: String) {
        match &self.captured {
            Some(lines) => lines.lock().expect("the captured lines").push(text),
            None => println!("{text}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One call of each method, in this order.
    fn call_every_method(out: &CliOutput) {
        out.intro("Plan complete");
        out.step("Complexity", "standard (auto-detected)");
        out.step("Running", "");
        out.bar("cost  $0.04");
        out.note("12 facts loaded");
        out.success("Build passed");
        out.warning("No snapshot found, starting fresh");
        out.error("something went wrong");
        out.divider();
        out.branch("tasks    3/3");
        out.end("run-id: abc123");
    }

    #[test]
    fn quiet_silences_every_line_but_errors() {
        let out = CliOutput::capturing(true);
        call_every_method(&out);
        assert_eq!(out.printed(), [line::error("something went wrong")]);
    }

    #[test]
    fn without_quiet_each_method_prints_its_line() {
        let out = CliOutput::capturing(false);
        call_every_method(&out);
        assert_eq!(
            out.printed(),
            [
                line::intro("Plan complete"),
                line::step("Complexity", "standard (auto-detected)"),
                line::step("Running", ""),
                line::bar("cost  $0.04"),
                line::note("12 facts loaded"),
                line::success("Build passed"),
                line::warning("No snapshot found, starting fresh"),
                line::error("something went wrong"),
                line::divider(),
                line::branch("tasks    3/3"),
                line::end("run-id: abc123"),
            ]
        );
    }
}
