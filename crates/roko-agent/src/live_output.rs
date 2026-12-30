//! Live agent event types and the tool-step target projection (§03c T15).
//!
//! [`LiveAgentEvent`] is the discriminated union that a portal UI or any
//! consumer receives over an [`mpsc`] channel while an agent is running.
//! [`LiveOutput`] is the cheap, `Clone`able handle that agent internals hold
//! to emit those events.
//!
//! [`tool_step_target`] extracts the single human-readable "what is this call
//! touching" string from a tool's JSON input object, makes a path inside the
//! workspace relative to it, scrubs secrets from it, collapses whitespace, and
//! truncates to 120 characters.
//!
//! `wait_said_queued` is how a model call that waits for a turn the run
//! itself holds it back for says so: the attempt's stall watchdog and its
//! rung's time bound skip a wait said as [`LiveAgentEvent::Queued`], and count
//! a silent one as a stalled agent's try time.

use std::future::Future;
use std::path::{Component, Path};
use std::time::Duration;

use tokio::sync::mpsc;

use crate::{
    safety::scrub::{ScrubPolicy, scrub_secrets},
    tool_loop::StreamEventKind,
};

// ─── Public types ─────────────────────────────────────────────────────────────

/// An event emitted by the agent runtime while a run is in progress.
#[derive(Debug, Clone)]
pub enum LiveAgentEvent {
    /// A tool call is about to be (or is being) dispatched.
    ///
    /// Only the identity and target of the call are exposed here; the full
    /// arguments are intentionally excluded so that secrets that might appear
    /// in other fields never leak into the live feed.
    ToolStep {
        /// The tool-use ID assigned by the model.
        id: String,
        /// The tool name (e.g. `"Write"`, `"Bash"`).
        name: String,
        /// The projected, scrubbed, and truncated target string produced by
        /// [`tool_step_target`].
        target: String,
    },

    /// A raw streaming event that has not been screened for display safety.
    ///
    /// Consumers that want to render live token output should handle this
    /// variant but must be prepared for it to contain sensitive content.
    Unscreened(StreamEventKind),

    /// The run waits for a turn at its provider that it holds its own call
    /// back for (one of the provider's `[providers.<id>] max_concurrent`
    /// permits, a slot of its requests a minute, a place among the calls at
    /// once its rate limits showed it takes) or, with `waiting: false`, has
    /// just got it and starts. A run waiting on its provider is queued, not
    /// silent.
    Queued {
        /// `true` while the run waits for its turn.
        waiting: bool,
    },
}

/// A cheap, cloneable handle that agent code holds to emit [`LiveAgentEvent`]s.
///
/// When `trusted` is `false` the consumer should treat [`LiveAgentEvent::Unscreened`]
/// events as potentially sensitive and may choose to suppress them.
#[derive(Debug, Clone)]
pub struct LiveOutput {
    /// Channel to send events on.
    pub sink: mpsc::Sender<LiveAgentEvent>,
    /// `true` when the receiver is a trusted local consumer (e.g. the
    /// developer's TUI); `false` for remote / portal consumers.
    pub trusted: bool,
}

// ─── Waits said as queued ─────────────────────────────────────────────────────

/// How often a call that waits for its turn at its provider says again that
/// it is queued (bug-33a61f): the run's own last events reach the live output
/// through the immune boundary's buffer, and one that lands after the first
/// would end the queue there.
pub(crate) const QUEUED_REPEAT: Duration = Duration::from_millis(250);

/// Say on `live_output`, if any, whether a call is `waiting` for its turn at
/// its provider. The output's channel is never waited on: an event that does
/// not fit is dropped.
pub(crate) fn say_queued(live_output: Option<&LiveOutput>, waiting: bool) {
    if let Some(live_output) = live_output {
        let _ = live_output
            .sink
            .try_send(LiveAgentEvent::Queued { waiting });
    }
}

/// Wait for `turn`, a turn at `provider` the run holds its own call back for
/// (`what` names it in the log: one of the provider's `max_concurrent`
/// permits, a slot of its requests a minute), said on `live_output`: queued
/// on every look ([`QUEUED_REPEAT`]) until the turn comes, then not queued.
/// A turn that is free at once says nothing.
pub(crate) async fn wait_said_queued<F: Future>(
    live_output: Option<&LiveOutput>,
    provider: &str,
    what: &str,
    turn: F,
) -> F::Output {
    tokio::pin!(turn);
    if let std::task::Poll::Ready(output) = futures::poll!(turn.as_mut()) {
        return output;
    }
    let since = std::time::Instant::now();
    tracing::info!(%provider, "a call waits for {what}");
    let output = loop {
        say_queued(live_output, true);
        if let Ok(output) = tokio::time::timeout(QUEUED_REPEAT, turn.as_mut()).await {
            break output;
        }
    };
    say_queued(live_output, false);
    tracing::info!(
        %provider,
        waited_ms = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX),
        "a call got {what}"
    );
    output
}

// ─── Tool step target projection ─────────────────────────────────────────────

/// Maximum byte length for the target string (before the `…` suffix is added).
const TARGET_MAX_CHARS: usize = 120;

/// Extract the single "what is this call touching" value from a tool's JSON
/// input object.
///
/// The fields are checked in this priority order and the first present
/// non-empty string value wins:
///
/// 1. `file_path`
/// 2. `notebook_path`
/// 3. `path`
/// 4. `command` — only the **first line** is kept
/// 5. `pattern`
/// 6. `url`
/// 7. `query`
/// 8. `description`
///
/// An absolute path from one of the three path fields, or an absolute
/// `pattern`, that lies inside `workspace_root` (the dispatch working
/// directory) is shown relative to it, `.` for the root itself, so a step does
/// not carry the absolute workspace path. In a `command`, each occurrence of
/// the root as a whole path is rewritten the same way. Paths outside the root
/// are kept as they are.
///
/// The result is then:
/// - scrubbed for secrets via [`scrub_secrets`] with the default [`ScrubPolicy`];
/// - whitespace-collapsed (runs of `\t`, `\n`, `\r`, etc. → single space, then trimmed);
/// - truncated to 120 characters on a char boundary, with a trailing `…` when cut.
///
/// If none of the fields are present or all are empty, an empty string is returned.
/// Nothing else from `input` is allowed to appear in the output.
#[must_use]
pub fn tool_step_target(
    _name: &str,
    input: &serde_json::Value,
    workspace_root: Option<&Path>,
) -> String {
    // Priority-ordered field names.
    const FIELDS: &[&str] = &[
        "file_path",
        "notebook_path",
        "path",
        "command",
        "pattern",
        "url",
        "query",
        "description",
    ];
    // Fields holding one path; a Glob `pattern` may be an absolute one.
    const PATH_FIELDS: &[&str] = &["file_path", "notebook_path", "path", "pattern"];

    let raw: Option<String> = FIELDS.iter().find_map(|&field| {
        let s = input.get(field)?.as_str()?;
        if s.is_empty() {
            return None;
        }
        // For `command`, keep only the first line.
        if field == "command" {
            let first = s.lines().next().unwrap_or("").trim();
            if first.is_empty() {
                return None;
            }
            Some(match workspace_root {
                Some(root) => command_workspace_relative(first, root),
                None => first.to_string(),
            })
        } else if PATH_FIELDS.contains(&field)
            && let Some(relative) = workspace_root.and_then(|root| workspace_relative(s, root))
        {
            Some(relative)
        } else {
            Some(s.to_string())
        }
    });

    let raw = match raw {
        Some(v) => v,
        None => return String::new(),
    };

    // Scrub secrets.
    let scrubbed = scrub_secrets(&raw, &ScrubPolicy::default());

    // Collapse whitespace: replace each run of whitespace chars with a single
    // space, then trim leading/trailing spaces.
    let collapsed: String = scrubbed.split_whitespace().collect::<Vec<_>>().join(" ");

    // Truncate to TARGET_MAX_CHARS characters on a char boundary.
    if collapsed.chars().count() <= TARGET_MAX_CHARS {
        collapsed
    } else {
        // Find the byte offset of the TARGET_MAX_CHARS-th char.
        let cut = collapsed
            .char_indices()
            .nth(TARGET_MAX_CHARS)
            .map(|(i, _)| i)
            .unwrap_or(collapsed.len());
        let mut out = collapsed[..cut].to_string();
        out.push('…');
        out
    }
}

/// `path` relative to `root` when it is absolute and lies inside it, `.` for
/// the root itself. The root matches as given or canonicalized, since a
/// provider may report either form (on macOS `/tmp` is `/private/tmp`).
fn workspace_relative(path: &str, root: &Path) -> Option<String> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return None;
    }
    let relative = path
        .strip_prefix(root)
        .ok()
        .or_else(|| path.strip_prefix(root.canonicalize().ok()?).ok())?;
    if relative.components().any(|c| c == Component::ParentDir) {
        return None;
    }
    if relative.as_os_str().is_empty() {
        return Some(".".to_string());
    }
    Some(relative.to_string_lossy().into_owned())
}

/// `command` with each whole-path occurrence of `root` made relative to it:
/// `<root>/rest` becomes `rest` and the bare root becomes `.`. An occurrence
/// counts only when the start or a [`separates_path`] character comes before
/// it, and `/`, a separator or the end comes after it, so a sibling sharing
/// the root's name as a prefix (`<root>-other/…`) and a longer path that
/// merely contains the root are left alone. The root matches as given or
/// canonicalized, as in [`workspace_relative`].
///
/// The result is for display only and must never be run.
fn command_workspace_relative(command: &str, root: &Path) -> String {
    let canonical = root.canonicalize().ok().filter(|c| c != root);
    let mut command = command.to_string();
    for root in std::iter::once(root).chain(canonical.as_deref()) {
        if !root.is_absolute() {
            continue;
        }
        let Some(root) = root.to_str().map(|root| root.trim_end_matches('/')) else {
            continue;
        };
        if !root.is_empty() {
            command = relative_root_occurrences(&command, root);
        }
    }
    command
}

/// One spelling of the root, rewritten as [`command_workspace_relative`]
/// describes.
fn relative_root_occurrences(command: &str, root: &str) -> String {
    let mut out = String::with_capacity(command.len());
    let mut copied = 0;
    for (at, _) in command.match_indices(root) {
        // A match inside the slashes that the previous one consumed, or in
        // the middle of a longer path.
        if at < copied || command[..at].ends_with(|c: char| !separates_path(c)) {
            continue;
        }
        let after = &command[at + root.len()..];
        let rest = after.trim_start_matches('/');
        let ends_path = rest.chars().next().is_none_or(separates_path);
        // `<root>-other`, `<root>2`, …: another path.
        if rest.len() == after.len() && !ends_path {
            continue;
        }
        out.push_str(&command[copied..at]);
        out.push_str(if ends_path { "." } else { "" });
        copied = command.len() - rest.len();
    }
    out.push_str(&command[copied..]);
    out
}

/// Whether `c` ends one path in a command and can start the next: whitespace,
/// a quote, a shell operator (`;&|()<>`), or the `=` and `:` of `NAME=path`
/// and `a:b` lists.
fn separates_path(c: char) -> bool {
    c.is_whitespace() || "'\";&|()<>=:".contains(c)
}

// ─── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    // Helper: call with a dummy tool name and no workspace root.
    fn target(input: serde_json::Value) -> String {
        tool_step_target("dummy", &input, None)
    }

    // ── Write path ───────────────────────────────────────────────────────────

    #[test]
    fn write_path_returned() {
        let t = target(json!({ "file_path": "src/main.rs" }));
        assert_eq!(t, "src/main.rs");
    }

    // ── Read path ────────────────────────────────────────────────────────────

    #[test]
    fn read_path_returned() {
        let t = target(json!({ "file_path": "/etc/hosts" }));
        assert_eq!(t, "/etc/hosts");
    }

    // ── Edit path ────────────────────────────────────────────────────────────

    #[test]
    fn edit_path_returned() {
        // Edit tools pass file_path; path is the fallback.
        let t = target(json!({ "path": "lib/foo.rs" }));
        assert_eq!(t, "lib/foo.rs");
    }

    // ── Bash command — first line only ────────────────────────────────────────

    #[test]
    fn bash_command_first_line_only() {
        let t = target(json!({ "command": "echo hello\nrm -rf /tmp" }));
        assert_eq!(t, "echo hello");
    }

    // ── Bash command — truncated at 120 characters ────────────────────────────

    #[test]
    fn bash_command_truncated_at_120_chars() {
        // Build a command whose first line exceeds 120 characters.
        let long_cmd = "x".repeat(150);
        let t = target(json!({ "command": long_cmd }));
        // Should end with ellipsis and be 121 chars (120 + …).
        assert!(t.ends_with('…'), "expected '…' suffix, got: {t}");
        assert_eq!(
            t.chars().count(),
            TARGET_MAX_CHARS + 1,
            "expected {} chars + ellipsis, got: {} chars",
            TARGET_MAX_CHARS,
            t.chars().count()
        );
    }

    // ── API-key-shaped secret is scrubbed ─────────────────────────────────────

    #[test]
    fn api_key_in_command_is_scrubbed() {
        // sk- prefix with 20+ alphanumeric chars matches the OpenAI key pattern.
        let secret = "sk-".to_string() + &"A".repeat(25);
        let t = target(json!({ "command": format!("curl -H 'Authorization: {secret}'") }));
        assert!(!t.contains(&secret), "secret must be scrubbed: {t}");
        assert!(t.contains("[REDACTED]"), "expected [REDACTED] marker: {t}");
    }

    // ── Unknown tool gives empty string ───────────────────────────────────────

    #[test]
    fn unknown_tool_gives_empty_string() {
        let t = target(json!({ "foo": "bar", "baz": 42 }));
        assert_eq!(t, "", "expected empty string for unknown tool input");
    }

    // ── Multi-byte text is cut safely ─────────────────────────────────────────

    #[test]
    fn multibyte_text_cut_safely() {
        // Japanese characters are 3 bytes each in UTF-8.
        // Build a string of 130 × '文' (each 3 bytes).
        let long_text = "文".repeat(130);
        let t = target(json!({ "description": long_text }));
        assert!(t.ends_with('…'), "expected '…' suffix, got: {t}");
        // Must be valid UTF-8 (no panic, no mojibake).
        assert!(
            t.is_char_boundary(t.len()),
            "cut must land on char boundary"
        );
        assert_eq!(
            t.chars().count(),
            TARGET_MAX_CHARS + 1,
            "expected {} chars + ellipsis",
            TARGET_MAX_CHARS
        );
    }

    // ── Priority order ────────────────────────────────────────────────────────

    #[test]
    fn file_path_wins_over_path() {
        let t = target(json!({ "file_path": "a.rs", "path": "b.rs" }));
        assert_eq!(t, "a.rs");
    }

    // ── Empty field is skipped ────────────────────────────────────────────────

    #[test]
    fn empty_field_falls_through_to_next() {
        let t = target(json!({ "file_path": "", "path": "fallback.rs" }));
        assert_eq!(t, "fallback.rs");
    }

    // ── Workspace-relative paths ──────────────────────────────────────────────

    #[test]
    fn tool_step_target_is_workspace_relative() {
        // The targets of the 09 real-model run (`hello-world-real-run1`).
        let root = Path::new("/private/tmp/roko-hello-JdC7dN");
        let step = |input: serde_json::Value| tool_step_target("dummy", &input, Some(root));

        assert_eq!(
            step(json!({ "file_path": "/private/tmp/roko-hello-JdC7dN/src/main.rs" })),
            "src/main.rs"
        );
        assert_eq!(
            step(json!({ "notebook_path": "/private/tmp/roko-hello-JdC7dN/nb/a.ipynb" })),
            "nb/a.ipynb"
        );
        assert_eq!(
            step(json!({ "path": "/private/tmp/roko-hello-JdC7dN" })),
            "."
        );
        assert_eq!(
            step(json!({ "file_path": "hello/main.rs" })),
            "hello/main.rs"
        );

        // Outside the workspace, in a sibling sharing its name as a prefix,
        // or escaping it through `..`: kept absolute.
        for outside in [
            "/etc/hosts",
            "/private/tmp/roko-hello-JdC7dN-other/main.rs",
            "/private/tmp/roko-hello-JdC7dN/../secrets.txt",
        ] {
            assert_eq!(step(json!({ "file_path": outside })), outside);
        }

        // An absolute Glob pattern and a command are rewritten too
        // (`command_targets_are_workspace_relative` has the command cases),
        // and nothing is rewritten when no root is known.
        let glob = "/private/tmp/roko-hello-JdC7dN/src/**/*.rs";
        assert_eq!(step(json!({ "pattern": glob })), "src/**/*.rs");
        let absolute = "/private/tmp/roko-hello-JdC7dN/src/main.rs";
        let command = format!("cat {absolute}");
        assert_eq!(step(json!({ "command": command })), "cat src/main.rs");
        assert_eq!(target(json!({ "file_path": absolute })), absolute);
    }

    // Helper: the target of a shell step, run in `root` when one is known.
    fn command_target(command: &str, root: Option<&Path>) -> String {
        tool_step_target("Bash", &json!({ "command": command }), root)
    }

    #[test]
    fn command_targets_are_workspace_relative() {
        const ROOT: &str = "/private/tmp/roko-hello-JdC7dN";
        let root = Some(Path::new(ROOT));

        let cases = [
            (format!("cat {ROOT}/src/main.rs"), "cat src/main.rs"),
            (format!("cd {ROOT} && cargo test"), "cd . && cargo test"),
            (format!("cd {ROOT}/; ls"), "cd .; ls"),
            (format!("ls \"{ROOT}\""), "ls \".\""),
            (format!("diff {ROOT}/a '{ROOT}/b'"), "diff a 'b'"),
            (format!("PATH={ROOT}/bin:{ROOT} x"), "PATH=bin:. x"),
        ];
        for (command, expected) in cases {
            assert_eq!(command_target(&command, root), expected, "{command}");
        }

        // A sibling sharing the root's name as a prefix, a longer path that
        // contains the root, and a path outside it are kept as they are.
        for command in [
            format!("ls {ROOT}-other/main.rs"),
            format!("cat /mnt{ROOT}/main.rs"),
            "cat /etc/hosts".to_string(),
        ] {
            assert_eq!(command_target(&command, root), command);
        }

        // With no root, nothing changes.
        let command = format!("cat {ROOT}/src/main.rs");
        assert_eq!(command_target(&command, None), command);
    }

    #[cfg(unix)]
    #[test]
    fn command_targets_are_workspace_relative_under_the_canonical_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real = dir.path().join("real");
        std::fs::create_dir(&real).expect("mkdir");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");
        let canonical = real.canonicalize().expect("canonicalize");

        // The dispatch names the workspace through a symlink; the command
        // may spell it either way.
        for spelling in [&link, &canonical] {
            let command = format!("cat {}/src/main.rs", spelling.display());
            assert_eq!(command_target(&command, Some(&link)), "cat src/main.rs");
        }
    }

    #[cfg(unix)]
    #[test]
    fn tool_step_target_matches_the_canonical_workspace_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real = dir.path().join("real");
        std::fs::create_dir(&real).expect("mkdir");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");
        let canonical = real.canonicalize().expect("canonicalize");

        // The dispatch names the workspace through a symlink; the provider
        // reports the resolved path.
        let path = canonical.join("src/main.rs");
        let input = json!({ "file_path": path.to_str().expect("utf-8 path") });
        assert_eq!(
            tool_step_target("Write", &input, Some(&link)),
            "src/main.rs"
        );
    }
}
