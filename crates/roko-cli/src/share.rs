//! Secret scrubbing for run transcripts that leave the workspace.
//!
//! [`scrub_share_text`] is what [`crate::run::write_shared_workflow_run`]
//! applies to a run's prompt and output before it writes the shared
//! transcript: roko-core's [`LogScrubber::scrub_transcript`], the rule set
//! roko-serve's share route redacts by too (its patterns, then long hex and
//! base64 strings), with a scrubber that also holds the literal values in
//! `~/.roko/.env` and `.roko/.env`, loaded at first call, so a secret stored
//! there is redacted even when no pattern knows its prefix.

use std::sync::OnceLock;

use roko_core::obs::LogScrubber;

/// `text` with its secrets redacted for a shared transcript
/// ([`LogScrubber::scrub_transcript`]), by a scrubber that also holds the
/// values in `~/.roko/.env` and `.roko/.env`, so that secrets added with
/// `roko config secrets set` are redacted even when no pattern recognises
/// their prefix.
pub(crate) fn scrub_share_text(text: &str) -> String {
    static SCRUBBER: OnceLock<LogScrubber> = OnceLock::new();
    SCRUBBER
        .get_or_init(build_share_scrubber)
        .scrub_transcript(text)
}

/// Build the static [`LogScrubber`] used by [`scrub_share_text`].
///
/// Starts with built-in patterns and then adds literal redaction rules for
/// every key=value pair found in:
/// - `~/.roko/.env` (global operator secrets, lower priority)
/// - `.roko/.env` relative to the current working directory (project-local
///   secrets, higher priority)
///
/// Values shorter than 8 characters are skipped to avoid false-positive
/// redactions of short non-secret strings.
fn build_share_scrubber() -> LogScrubber {
    let scrubber = LogScrubber::new();
    // Load global ~/.roko/.env
    if let Some(home) = std::env::var_os("HOME") {
        let path = roko_fs::RokoLayout::for_project(std::path::PathBuf::from(home)).env_file_path();
        load_env_file_into_scrubber(&scrubber, &path);
    }
    // Load project-local .roko/.env (relative to cwd at call time)
    let local = std::path::PathBuf::from(".roko").join(".env");
    load_env_file_into_scrubber(&scrubber, &local);
    scrubber
}

/// Parse a `.env` file with [`dotenvy`] and register each value as a literal
/// redaction on `scrubber`.  Silently ignores missing or unreadable files.
fn load_env_file_into_scrubber(scrubber: &LogScrubber, path: &std::path::Path) {
    if !path.is_file() {
        return;
    }
    let iter = match dotenvy::from_path_iter(path) {
        Ok(it) => it,
        Err(_) => return,
    };
    for entry in iter {
        let (name, value) = match entry {
            Ok(pair) => pair,
            Err(_) => continue,
        };
        // Skip short values to avoid false-positive redactions.
        if value.len() < 8 {
            continue;
        }
        let _ = scrubber.add_literal_value(&value, &name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared run's scrubber redacts by roko-core's transcript rules,
    /// whose own table is `a_shared_transcript_loses_its_secrets`.
    #[test]
    fn scrub_share_text_redacts_by_the_transcript_rules() {
        let scrubbed = scrub_share_text("token: 0123456789abcdef0123456789abcdef end");
        assert_eq!(scrubbed, "token: [REDACTED] end");
        let clean = "Summarize the Q3 results for the engineering team.";
        assert_eq!(scrub_share_text(clean), clean);
    }

    /// Test that `load_env_file_into_scrubber` correctly adds literal values
    /// from a `.env`-format file into a [`LogScrubber`].
    #[test]
    fn load_env_file_into_scrubber_redacts_values() {
        let dir = tempfile::tempdir().unwrap();
        let env_path = dir.path().join(".env");
        std::fs::write(
            &env_path,
            "MY_SECRET=super-secret-value-xyz\nSHORT=hi\nANOTHER_KEY=long-key-value-9999\n",
        )
        .unwrap();

        let scrubber = LogScrubber::new();
        load_env_file_into_scrubber(&scrubber, &env_path);

        // Long values (>= 8 chars) must be redacted.
        let out = scrubber.scrub("leaked super-secret-value-xyz here");
        assert!(!out.contains("super-secret-value-xyz"), "long value leaked");
        assert!(out.contains("[REDACTED:MY_SECRET]"), "named tag missing");

        let out2 = scrubber.scrub("key long-key-value-9999 used");
        assert!(!out2.contains("long-key-value-9999"), "second value leaked");

        // Short values must NOT trigger redaction (too short, high false-positive risk).
        let out3 = scrubber.scrub("value hi found");
        assert!(out3.contains("hi"), "short value should not be redacted");
    }

    /// Test that `load_env_file_into_scrubber` is a no-op for missing files.
    #[test]
    fn load_env_file_into_scrubber_missing_file_is_noop() {
        let scrubber = LogScrubber::new();
        let baseline = scrubber.pattern_count();
        load_env_file_into_scrubber(&scrubber, std::path::Path::new("/nonexistent/.env"));
        assert_eq!(
            scrubber.pattern_count(),
            baseline,
            "missing file should not add patterns"
        );
    }
}
