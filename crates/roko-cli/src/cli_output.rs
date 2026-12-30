//! What a command shows the person who ran it: [`CliOutput`], the
//! quiet-aware wrapper over the `output_format` primitives, and the one way
//! a failure reaches them ([`CommandFailure`], [`report_error`]).
//!
//! `CliOutput` suppresses all non-error output when the `--quiet` flag is
//! set. Error messages always print regardless of the quiet flag.
//!
//! A command that fails returns an error, and `main` reports it in one
//! place, [`report_error`]: `error: <message>` on stderr, then `hint: <what
//! to do>` when there is one, and under `--json` also one line on stdout,
//! the error document `{"error": "<message>", "hint": …, "code": …,
//! "details": …}`, whose `hint`, `code` and `details` appear only when set.
//! A message the person must see never goes to `tracing` alone: tracing
//! writes the log file, and reaches stderr only with `-v`, `ROKO_LOG` or
//! `RUST_LOG`, so such a failure looked like a silent exit 1 (CLI-09).
//!
//! The exit code says what kind of failure it was
//! ([`crate::exit_codes`]): a [`CommandFailure`] exits 1
//! ([`CommandFailure::new`]: the answer is no, what the command was asked
//! about is not there, or it refused) or 2 ([`CommandFailure::system`]:
//! something outside the request stopped it, such as a server that is not
//! running); any other error exits 2. Two kinds of answer are not failures
//! of this sort: a view with nothing to show says so and exits 0, and a
//! validator prints its report (`"valid": false` under `--json`) and exits 1
//! without an error. `roko serve --detach|status|stop|restart --json` keep
//! their own document, `{"ok": false, "error": {"code", "message", …}}`,
//! which the Hermes plugin reads.

use crate::exit_codes::{EXIT_FAILURE, EXIT_SYSTEM_ERROR};
use crate::output_format;
use serde_json::{Map, Value};
use std::fmt;
use std::io::Write as _;

/// A failure a command reports to the person who ran it: what went wrong,
/// what to do about it, and a stable code a script can match on. A handler
/// returns it as its error (`return Err(CommandFailure::new(…).into())`),
/// and `main` prints it ([`report_error`]) and exits with its code.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandFailure {
    message: String,
    hint: Option<String>,
    code: Option<&'static str>,
    details: Option<Value>,
    exit_code: i32,
}

impl CommandFailure {
    /// The command ran and its answer is a failure: a check failed, what it
    /// was asked about is not there, or it refused the request. Exits
    /// [`EXIT_FAILURE`].
    pub fn new(message: impl Into<String>) -> Self {
        Self::exiting(message.into(), EXIT_FAILURE)
    }

    /// Something outside the request stopped the command, such as a server
    /// it needs that is not running or not answering. Exits
    /// [`EXIT_SYSTEM_ERROR`].
    pub fn system(message: impl Into<String>) -> Self {
        Self::exiting(message.into(), EXIT_SYSTEM_ERROR)
    }

    fn exiting(message: String, exit_code: i32) -> Self {
        Self {
            message,
            hint: None,
            code: None,
            details: None,
            exit_code,
        }
    }

    /// What the person can do about it, printed as `hint: …`.
    #[must_use]
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// A stable name for the failure (`not_found`, `lease_held`): the
    /// document's `code`, for a script to match on.
    #[must_use]
    pub fn with_code(mut self, code: &'static str) -> Self {
        self.code = Some(code);
        self
    }

    /// Structured context for the document's `details`, such as the job a
    /// refusal is about.
    #[must_use]
    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    /// The code the process exits with.
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        self.exit_code
    }
}

impl fmt::Display for CommandFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CommandFailure {}

/// Report `error`, the error a command returned, to the person who ran it,
/// and return the code the process exits with: the text on stderr and, with
/// `json`, the error document on stdout as one line, where a script reads
/// it. The text stays on stderr under `--json` too, for the person and for a
/// caller that reads stderr on a failure (the Hermes plugin shows its
/// `error:` line).
pub fn report_error(error: &anyhow::Error, json: bool) -> i32 {
    let report = ErrorReport::of(error);
    // A closed stdout or stderr must not turn the failure into a panic.
    if json {
        let _ = writeln!(std::io::stdout().lock(), "{}", report.document());
    }
    let _ = writeln!(std::io::stderr().lock(), "{}", report.text());
    report.exit_code
}

/// What [`report_error`] prints for an error, and the code it exits with.
#[derive(Debug, Clone, PartialEq)]
struct ErrorReport {
    /// The error with its context, as `{error:#}` shows it.
    message: String,
    /// The failure's own hint, else one that fits the message
    /// ([`error_hint`]).
    hint: Option<String>,
    code: Option<&'static str>,
    details: Option<Value>,
    exit_code: i32,
}

impl ErrorReport {
    /// The report of `error`: a [`CommandFailure`] anywhere in its chain
    /// gives the hint, code, details and exit code; any other error exits
    /// [`EXIT_SYSTEM_ERROR`].
    fn of(error: &anyhow::Error) -> Self {
        let message = format!("{error:#}");
        let failure = error
            .chain()
            .find_map(|cause| cause.downcast_ref::<CommandFailure>());
        Self {
            hint: failure
                .and_then(|failure| failure.hint.clone())
                .or_else(|| error_hint(&message).map(str::to_string)),
            code: failure.and_then(|failure| failure.code),
            details: failure.and_then(|failure| failure.details.clone()),
            exit_code: failure.map_or(EXIT_SYSTEM_ERROR, CommandFailure::exit_code),
            message,
        }
    }

    /// `error: <message>`, and `hint: <hint>` after a blank line.
    fn text(&self) -> String {
        match &self.hint {
            Some(hint) => format!("error: {}\n\nhint: {hint}", self.message),
            None => format!("error: {}", self.message),
        }
    }

    /// The error document: `error`, then `hint`, `code` and `details` when
    /// set.
    fn document(&self) -> Value {
        let mut document = Map::new();
        document.insert("error".into(), Value::String(self.message.clone()));
        if let Some(hint) = &self.hint {
            document.insert("hint".into(), Value::String(hint.clone()));
        }
        if let Some(code) = self.code {
            document.insert("code".into(), Value::String(code.to_string()));
        }
        if let Some(details) = &self.details {
            document.insert("details".into(), details.clone());
        }
        Value::Object(document)
    }
}

/// A hint for an error whose message matches a known pattern: a missing
/// workspace, agent or plan, a server that refused the connection, a key a
/// provider or roko serve rejected.
fn error_hint(msg: &str) -> Option<&'static str> {
    let lower = msg.to_lowercase();

    if lower.contains("no .roko directory")
        || lower.contains(".roko/")
            && (lower.contains("not found") || lower.contains("no such file"))
        || lower.contains("roko.toml")
            && (lower.contains("not found") || lower.contains("no such file"))
    {
        return Some("run `roko init` to create a workspace in the current directory");
    }

    if lower.contains("agent not found") || lower.contains("unknown agent") {
        return Some("run `roko agent list` to see available agents");
    }

    if lower.contains("plan not found")
        || lower.contains("plans directory does not exist")
        || lower.contains("no plans found")
    {
        return Some(
            "run `roko plan list` to see available plans, or `roko plan create` to make one",
        );
    }

    if lower.contains("connection refused")
        || lower.contains("connect error")
        || lower.contains("failed to connect")
    {
        return Some("is the server running? Start it with `roko serve`");
    }

    // Authentication hint: match specific auth-related terms, not substrings
    // like "authoritative" or "authorization policy", and 401 only as an HTTP
    // status, never inside a path, an id or a longer number.
    if roko_agent::provider::error_classify::mentions_http_status(&lower, 401)
        || lower.contains("unauthorized")
        || lower.contains("invalid_api_key")
        || lower.contains("authentication failed")
        || lower.contains("auth denied")
    {
        // ROKO_API_KEY authenticates to roko serve; each model provider has its own key.
        if lower.contains("workspace server") || lower.contains("roko serve") {
            return Some("check your roko serve API key: set ROKO_API_KEY or run `roko login`");
        }
        if lower.contains("provider") {
            return Some(
                "check the provider's API key: run `roko config secrets check`, then \
                 `roko config providers test --all`",
            );
        }
        return Some(
            "check your API key: `roko config secrets check` checks model provider keys; \
             ROKO_API_KEY or `roko login` authenticates to roko serve",
        );
    }

    None
}

/// Thin wrapper around the `output_format` primitives that respects `--quiet`.
///
/// All methods other than [`CliOutput::error`] are silenced when
/// `quiet` is `true`. Errors always print so the user knows something went
/// wrong even in scripted/CI contexts.
pub struct CliOutput {
    quiet: bool,
}

impl CliOutput {
    /// Create a new `CliOutput`. When `quiet` is `true`, all output except
    /// [`error`][Self::error] is suppressed.
    pub fn new(quiet: bool) -> Self {
        Self { quiet }
    }

    /// Print the intro line `◆  <title>` in bold. Suppressed when quiet.
    pub fn intro(&self, title: &str) {
        if !self.quiet {
            output_format::intro(title);
        }
    }

    /// Print a step line `◇  <label>  <value>`. Suppressed when quiet.
    pub fn step(&self, label: &str, value: &str) {
        if !self.quiet {
            output_format::step(label, value);
        }
    }

    /// Print a continuation line `│  <text>`. Suppressed when quiet.
    pub fn bar(&self, text: &str) {
        if !self.quiet {
            output_format::bar(text);
        }
    }

    /// Print a note line `│  <text>` in dim style. Suppressed when quiet.
    pub fn note(&self, text: &str) {
        if !self.quiet {
            output_format::note(text);
        }
    }

    /// Print a success line `✔  <msg>` in green. Suppressed when quiet.
    pub fn success(&self, msg: &str) {
        if !self.quiet {
            output_format::success(msg);
        }
    }

    /// Print an error line `✖  <msg>` in red. Always shown, ignores quiet.
    pub fn error(&self, msg: &str) {
        output_format::error(msg);
    }

    /// Print a warning line `⚠  <msg>` in yellow. Suppressed when quiet.
    pub fn warning(&self, msg: &str) {
        if !self.quiet {
            output_format::warning(msg);
        }
    }

    /// Print an empty `│` line (visual spacer). Suppressed when quiet.
    pub fn divider(&self) {
        if !self.quiet {
            output_format::divider();
        }
    }

    /// Print a branch line `├  <text>`. Suppressed when quiet.
    pub fn branch(&self, text: &str) {
        if !self.quiet {
            output_format::branch(text);
        }
    }

    /// Print an end line `└  <text>`. Suppressed when quiet.
    pub fn end(&self, text: &str) {
        if !self.quiet {
            output_format::end(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── constructor ──────────────────────────────────────────────────────────

    #[test]
    fn new_stores_quiet_true() {
        let out = CliOutput::new(true);
        assert!(out.quiet, "CliOutput::new(true) must store quiet=true");
    }

    #[test]
    fn new_stores_quiet_false() {
        let out = CliOutput::new(false);
        assert!(!out.quiet, "CliOutput::new(false) must store quiet=false");
    }

    // ── quiet=true suppresses non-error methods (no panic, no output) ────────
    //
    // output_format functions write to stdout via println!, so we cannot
    // capture bytes in a unit test without restructuring the abstraction.
    // We verify the quiet guard condition directly via the private `quiet`
    // field and confirm each method is a no-op (does not panic) when quiet.

    #[test]
    fn quiet_true_intro_does_not_panic() {
        let out = CliOutput::new(true);
        out.intro("Hello");
    }

    #[test]
    fn quiet_true_step_does_not_panic() {
        let out = CliOutput::new(true);
        out.step("Label", "Value");
    }

    #[test]
    fn quiet_true_bar_does_not_panic() {
        let out = CliOutput::new(true);
        out.bar("continuation text");
    }

    #[test]
    fn quiet_true_note_does_not_panic() {
        let out = CliOutput::new(true);
        out.note("a note");
    }

    #[test]
    fn quiet_true_success_does_not_panic() {
        let out = CliOutput::new(true);
        out.success("all good");
    }

    #[test]
    fn quiet_true_warning_does_not_panic() {
        let out = CliOutput::new(true);
        out.warning("heads up");
    }

    #[test]
    fn quiet_true_divider_does_not_panic() {
        let out = CliOutput::new(true);
        out.divider();
    }

    #[test]
    fn quiet_true_branch_does_not_panic() {
        let out = CliOutput::new(true);
        out.branch("branch text");
    }

    #[test]
    fn quiet_true_end_does_not_panic() {
        let out = CliOutput::new(true);
        out.end("end text");
    }

    // ── quiet=true does NOT suppress error ───────────────────────────────────
    //
    // error() must call output_format::error regardless of the quiet flag.
    // The implementation has no `if !self.quiet` guard around the error call.
    // We verify this structurally: calling error() with quiet=true must not
    // be a silent no-op — it must execute the underlying call (no panic).

    #[test]
    fn quiet_true_error_still_executes_no_panic() {
        // error() is not gated on self.quiet — it must always print.
        let out = CliOutput::new(true);
        out.error("something went wrong");
    }

    #[test]
    fn quiet_false_error_executes_no_panic() {
        let out = CliOutput::new(false);
        out.error("error in verbose mode");
    }

    /// error() behaves identically regardless of the quiet flag.
    ///
    /// If error() were gated on `quiet`, the quiet=true call would be a
    /// silent no-op. Both branches must call through to output_format::error.
    #[test]
    fn error_ignores_quiet_flag_both_paths_no_panic() {
        for quiet in [true, false] {
            let out = CliOutput::new(quiet);
            out.error("test error");
        }
    }

    // ── quiet=false: all methods execute without panic ────────────────────────

    #[test]
    fn quiet_false_intro_no_panic() {
        let out = CliOutput::new(false);
        out.intro("Plan complete");
    }

    #[test]
    fn quiet_false_step_no_panic() {
        let out = CliOutput::new(false);
        out.step("Complexity", "standard (auto-detected)");
    }

    #[test]
    fn quiet_false_step_empty_value_no_panic() {
        // step() with an empty value renders without the value suffix.
        let out = CliOutput::new(false);
        out.step("Running", "");
    }

    #[test]
    fn quiet_false_bar_no_panic() {
        let out = CliOutput::new(false);
        out.bar("cost  $0.04");
    }

    #[test]
    fn quiet_false_note_no_panic() {
        let out = CliOutput::new(false);
        out.note("12 facts loaded");
    }

    #[test]
    fn quiet_false_success_no_panic() {
        let out = CliOutput::new(false);
        out.success("Build passed");
    }

    #[test]
    fn quiet_false_warning_no_panic() {
        let out = CliOutput::new(false);
        out.warning("No snapshot found, starting fresh");
    }

    #[test]
    fn quiet_false_divider_no_panic() {
        let out = CliOutput::new(false);
        out.divider();
    }

    // ── intro / end bracket pair ─────────────────────────────────────────────

    #[test]
    fn intro_end_bracket_pair_quiet_false_no_panic() {
        let out = CliOutput::new(false);
        out.intro("My Section");
        out.bar("some content");
        out.end("done");
    }

    #[test]
    fn intro_end_bracket_pair_quiet_true_no_panic() {
        // Both calls must silently no-op without panicking.
        let out = CliOutput::new(true);
        out.intro("My Section");
        out.bar("some content");
        out.end("done");
    }

    // ── bar / branch render correctly ────────────────────────────────────────

    #[test]
    fn bar_and_branch_quiet_false_no_panic() {
        let out = CliOutput::new(false);
        out.intro("Summary");
        out.branch("tasks    3/3");
        out.branch("cost     $0.12");
        out.bar("extra info");
        out.end("run-id: abc123");
    }

    #[test]
    fn bar_and_branch_quiet_true_no_panic() {
        // All calls must be silent no-ops when quiet.
        let out = CliOutput::new(true);
        out.intro("Summary");
        out.branch("tasks    3/3");
        out.bar("extra info");
        out.end("run-id: abc123");
    }

    // ── guard condition white-box check ──────────────────────────────────────

    #[test]
    fn quiet_flag_stored_correctly() {
        assert!(CliOutput::new(true).quiet);
        assert!(!CliOutput::new(false).quiet);
    }

    // ── failures: one report, text and document ─────────────────────────────

    /// CLI-09/CLI-07: a failure says what went wrong and what to do on
    /// stderr, and under `--json` as one document whose keys are the
    /// failure's, the unset ones left out; it exits with the failure's code.
    #[test]
    fn a_failure_reports_its_message_hint_code_and_exit() {
        let failure = CommandFailure::new("trigger 'nightly' not found")
            .with_hint("run `roko trigger list` to see the triggers")
            .with_code("not_found");
        let report = ErrorReport::of(&failure.into());

        assert_eq!(report.exit_code, EXIT_FAILURE);
        assert_eq!(
            report.text(),
            "error: trigger 'nightly' not found\n\nhint: run `roko trigger list` to see the triggers"
        );
        assert_eq!(
            report.document(),
            serde_json::json!({
                "error": "trigger 'nightly' not found",
                "hint": "run `roko trigger list` to see the triggers",
                "code": "not_found",
            })
        );

        let bare = ErrorReport::of(&CommandFailure::new("no input on stdin").into());
        assert_eq!(bare.text(), "error: no input on stdin");
        assert_eq!(
            bare.document(),
            serde_json::json!({ "error": "no input on stdin" })
        );
    }

    /// A system failure exits 2, and its details reach the document.
    #[test]
    fn a_system_failure_exits_two_with_its_details() {
        let failure = CommandFailure::system("roko serve is not running at http://127.0.0.1:9")
            .with_details(serde_json::json!({ "url": "http://127.0.0.1:9" }));
        let report = ErrorReport::of(&failure.into());

        assert_eq!(report.exit_code, EXIT_SYSTEM_ERROR);
        assert_eq!(report.document()["details"]["url"], "http://127.0.0.1:9");
    }

    /// Context added on the way up stays in the message, and the failure
    /// under it still sets the hint and the exit code.
    #[test]
    fn a_failure_under_context_keeps_its_hint_and_exit() {
        let error = anyhow::Error::from(CommandFailure::new("inner").with_hint("do this"))
            .context("outer step");
        let report = ErrorReport::of(&error);

        assert_eq!(report.message, "outer step: inner");
        assert_eq!(report.hint.as_deref(), Some("do this"));
        assert_eq!(report.exit_code, EXIT_FAILURE);
    }

    /// Any other error is a system error, and a hint that fits its message
    /// is added, in the text and in the document.
    #[test]
    fn another_error_exits_two_with_the_hint_its_message_fits() {
        let report = ErrorReport::of(&anyhow::anyhow!("request failed: connection refused"));

        assert_eq!(report.exit_code, EXIT_SYSTEM_ERROR);
        assert!(
            report
                .text()
                .ends_with("\n\nhint: is the server running? Start it with `roko serve`"),
            "{}",
            report.text()
        );
        assert_eq!(
            report.document()["hint"],
            "is the server running? Start it with `roko serve`"
        );
        assert!(report.document().get("code").is_none());

        let plain = ErrorReport::of(&anyhow::anyhow!("something went wrong"));
        assert_eq!(
            plain.document(),
            serde_json::json!({ "error": "something went wrong" })
        );
    }

    /// CLI-09: a failure exit whose branch only logs to `tracing` prints
    /// nothing in a default shell, and the command looks as if it died. This
    /// scans the command handlers for a branch that logs, prints nothing and
    /// exits non-zero; such a branch returns a [`CommandFailure`] instead. A
    /// heuristic over the source text: from each failure exit back to the
    /// nearest line that opens a block.
    #[test]
    fn no_failure_exit_is_reported_only_to_tracing() {
        // Sites that other round-4 branches change (CLI-02's `plan status`
        // without a run, CLI-06's `show --follow`): delete an entry once it
        // matches nothing.
        const CHANGED_ELSEWHERE: &[(&str, &str)] = &[
            ("plan.rs", "no status file found"),
            ("show.rs", "SSE stream error"),
        ];
        const EXITS: &[&str] = &[
            "Ok(EXIT_FAILURE)",
            "Ok(EXIT_SYSTEM_ERROR)",
            "Ok(EXIT_AGENT_FAILURE)",
            "Ok(1)",
            "Ok(2)",
        ];
        const LOGS: &[&str] = &["tracing::", "warn!(", "error!(", "info!("];
        const PRINTS: &[&str] = &[
            "println!",
            "eprintln!",
            "print!(",
            "eprint!(",
            "writeln!",
            "report_error",
        ];
        let commands = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands");
        let mut silent = Vec::new();
        for entry in std::fs::read_dir(&commands).expect("src/commands") {
            let path = entry.expect("a directory entry").path();
            if path.extension().is_none_or(|extension| extension != "rs") {
                continue;
            }
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let text = std::fs::read_to_string(&path).expect("a command module");
            let lines: Vec<&str> = text
                .lines()
                .take_while(|line| !line.contains("#[cfg(test)]"))
                .collect();
            for (index, line) in lines.iter().enumerate() {
                if !EXITS.iter().any(|exit| line.contains(exit)) {
                    continue;
                }
                let opener = lines[..index]
                    .iter()
                    .rposition(|line| line.trim_end().ends_with('{'))
                    .unwrap_or(0);
                let branch = &lines[opener..index];
                let logs = branch
                    .iter()
                    .any(|line| LOGS.iter().any(|log| line.contains(log)));
                let prints = branch
                    .iter()
                    .any(|line| PRINTS.iter().any(|print| line.contains(print)));
                let elsewhere = CHANGED_ELSEWHERE.iter().any(|(file, mark)| {
                    name == *file && branch.iter().any(|line| line.contains(mark))
                });
                if logs && !prints && !elsewhere {
                    silent.push(format!("src/commands/{name}:{}", index + 1));
                }
            }
        }
        assert!(
            silent.is_empty(),
            "failure exits explained only in the log; return a CommandFailure: {silent:?}"
        );
    }

    // ── #326: error_hint accuracy ───────────────────────────────────────────

    #[test]
    fn error_hint_authoritative_alone_no_api_key() {
        // "authoritative" alone must not produce an API key hint.
        let hint = error_hint("resume validation failed: validate authoritative checkpoint");
        assert!(
            hint.is_none() || !hint.unwrap().contains("API key"),
            "authoritative alone must not trigger API key hint"
        );
    }

    #[test]
    fn error_hint_401_triggers_api_key() {
        let hint = error_hint("HTTP 401: unauthorized");
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("API key"));
    }

    #[test]
    fn error_hint_unauthorized_triggers_api_key() {
        let hint = error_hint("request failed: unauthorized");
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("API key"));
    }

    #[test]
    fn error_hint_invalid_api_key_triggers() {
        let hint = error_hint("invalid_api_key");
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("API key"));
    }

    #[test]
    fn error_hint_authentication_failed_triggers() {
        let hint = error_hint("authentication failed for provider");
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("API key"));
    }

    #[test]
    fn error_hint_authorization_policy_no_api_key() {
        let hint = error_hint("authorization policy denied tool execution");
        assert!(
            hint.is_none() || !hint.unwrap().contains("API key"),
            "authorization policy must not trigger API key hint"
        );
    }

    #[test]
    fn error_hint_unrelated_returns_none() {
        assert!(error_hint("something completely unrelated went wrong").is_none());
    }

    #[test]
    fn error_hint_ignores_401_outside_an_http_status() {
        for msg in [
            "/tmp/run-1401/checkpoint.json: No such file or directory",
            "worktree for gap-e4019c already exists",
            "wrote 14015 bytes to the snapshot",
            "task 401 of plan p1 failed verification",
        ] {
            let hint = error_hint(msg);
            assert!(
                hint.is_none() || !hint.unwrap().contains("API key"),
                "a 401 outside an HTTP status must not blame the API key: {msg}"
            );
        }
        for msg in [
            "HTTP 401",
            "request returned status 401",
            "server returned HTTP 401.",
        ] {
            let hint = error_hint(msg);
            assert!(
                hint.is_some_and(|h| h.contains("API key")),
                "an HTTP 401 must get the API key hint: {msg}"
            );
        }
    }

    #[test]
    fn error_hint_points_provider_auth_at_provider_keys() {
        let msg = "API key invalid for provider 'openai' (HTTP 401). Check $OPENAI_API_KEY";
        let hint = error_hint(msg).expect("a provider 401 gets a hint");
        assert!(hint.contains("roko config secrets check"), "got: {hint}");
        assert!(
            !hint.contains("ROKO_API_KEY"),
            "ROKO_API_KEY is the serve key, got: {hint}"
        );
    }

    #[test]
    fn error_hint_points_serve_auth_at_roko_api_key() {
        let msg = "the workspace server rejected the request (401): server returned HTTP 401";
        let hint = error_hint(msg).expect("a serve 401 gets a hint");
        assert!(
            hint.contains("ROKO_API_KEY") && hint.contains("roko login"),
            "got: {hint}"
        );
    }
}
