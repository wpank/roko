//! Secret scrubbing from tool output (§36.50).
//!
//! Runs over `ToolResult::Ok { content, .. }` before the content is
//! handed to the LLM, replacing secrets with a fixed redaction marker.
//! The default pattern set is roko's one table of credential formats,
//! roko-core's [`secret_shapes`] (vendor key prefixes such as `sk-`,
//! `ghp_`, `github_pat_`, `AKIA`, `AIza`, `xoxb-`; JWTs; PEM private keys),
//! which roko-core's log scrubber redacts too, and one rule of its own:
//! `.env`-style `SECRET=…`, `TOKEN=…`, `PASSWORD=…` assignments, whose value
//! it replaces.
//!
//! The scrubber is **pure**: it allocates a new `String` and never
//! mutates shared state. Callers apply it per-result in the dispatcher.

use std::sync::OnceLock;

use regex::{Regex, RegexBuilder};
use roko_core::obs::scrub::{holds_secret_shape, secret_shapes};

// ─── Public constants ──────────────────────────────────────────────────────

/// Marker used to replace detected secrets.
pub const SCRUB_MARKER: &str = "[REDACTED]";

// ─── Default pattern set ───────────────────────────────────────────────────

/// A compiled regex paired with whether the whole match (`None`) or a
/// specific capture group (1-indexed `Some(n)`) should be replaced.
struct Pattern {
    re: Regex,
    /// `None` → replace the whole match. `Some(n)` → replace group `n`
    /// only (leaving the rest of the match in-place).
    replace_group: Option<usize>,
}

/// Lazy-initialised default pattern set. Compiled exactly once per process.
static DEFAULT_PATTERNS: OnceLock<Vec<Pattern>> = OnceLock::new();

/// Return the default pattern list, compiling on first call: every one of
/// roko-core's [`secret_shapes`], then the `NAME = value` assignment rule.
///
/// # Panics
///
/// Panics if the hard-coded assignment regex fails to compile (this is a
/// programming error and will surface immediately in tests).
#[allow(clippy::expect_used)] // compile-time constants; compile failures are bugs, not user errors
fn default_patterns() -> &'static Vec<Pattern> {
    DEFAULT_PATTERNS.get_or_init(|| {
        // Env-file assignments for high-risk keys (replace value only).
        // Group 1: key  Group 2: value
        let assignment = Pattern {
            re: RegexBuilder::new(
                r#"(?:^|[\s{\[,;:])[\"']?([A-Z0-9_]*(?:PASSWORD|SECRET|TOKEN|API_KEY|APIKEY|PRIVATE_KEY|DATABASE_URL))[\"']?\s*[:=]\s*(\"[^\"]*\"|'[^']*'|[^\s,\"'}\]]+)"#,
            )
            .case_insensitive(true)
            .multi_line(true)
            .build()
            .expect("env assignment regex compiles"),
            replace_group: Some(2),
        };
        secret_shapes()
            .iter()
            .map(|shape| Pattern {
                re: shape.regex.clone(),
                replace_group: None,
            })
            .chain(std::iter::once(assignment))
            .collect()
    })
}

// ─── React ────────────────────────────────────────────────────────────────

/// Rules describing which patterns to scrub.
#[derive(Debug, Clone, Default)]
pub struct ScrubPolicy {
    /// Additional regex patterns the caller wants to treat as secrets.
    /// Each is compiled per-call; invalid patterns are silently skipped.
    pub extra_patterns: Vec<String>,
    /// When `true`, the default pattern set (the credential shapes and the
    /// `NAME = value` rule) is skipped. Only `extra_patterns` are applied.
    /// Rarely used; primarily for tests.
    pub disable_defaults: bool,
}

// ─── Core function ─────────────────────────────────────────────────────────

/// Scrub secrets from a content string, returning a new `String`.
///
/// Applies every enabled pattern in order, replacing matches with
/// [`SCRUB_MARKER`]. For env-file assignment patterns, only the VALUE
/// portion is replaced so that `KEY=[REDACTED]` remains readable.
///
/// If no pattern matches, a fresh allocation of `content` is returned.
#[must_use]
pub fn scrub_secrets(content: &str, policy: &ScrubPolicy) -> String {
    let mut result = content.to_string();

    if !policy.disable_defaults {
        for pattern in default_patterns() {
            result = apply_pattern(&result, pattern);
        }
    }

    for raw in &policy.extra_patterns {
        let Ok(re) = Regex::new(raw) else {
            // Silently skip invalid user-supplied patterns.
            continue;
        };
        let extra = Pattern {
            re,
            replace_group: None,
        };
        result = apply_pattern(&result, &extra);
    }

    result
}

/// Whether `content` holds a secret by its exact format: one of roko-core's
/// [`secret_shapes`], an API key with a vendor prefix, a JWT or a
/// private-key block.
///
/// Unlike [`scrub_secrets`], it leaves out the `NAME = value` rule, which
/// also matches code such as `let token = next()` or
/// `api_key: Option<String>`. A match here is worth blocking on.
#[must_use]
pub fn high_confidence_secret(content: &str) -> bool {
    holds_secret_shape(content)
}

/// Apply a single `Pattern` to `text`, returning the result.
fn apply_pattern(text: &str, pattern: &Pattern) -> String {
    let Some(group) = pattern.replace_group else {
        // No target group — replace the whole match.
        return pattern.re.replace_all(text, SCRUB_MARKER).into_owned();
    };

    // Replace only the specified capture group, leaving everything
    // else in the match verbatim (e.g. `KEY=VALUE` → `KEY=[REDACTED]`).
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;
    for caps in pattern.re.captures_iter(text) {
        // Group 0 (whole match) is always present for a successful match.
        let Some(whole) = caps.get(0) else { continue };
        out.push_str(&text[last..whole.start()]);

        // Group `group` must exist for our hard-coded patterns; skip if not.
        let Some(group_match) = caps.get(group) else {
            out.push_str(&text[whole.start()..whole.end()]);
            last = whole.end();
            continue;
        };

        // text between start of whole match and start of group
        out.push_str(&text[whole.start()..group_match.start()]);
        out.push_str(SCRUB_MARKER);
        // text between end of group and end of whole match
        out.push_str(&text[group_match.end()..whole.end()]);

        last = whole.end();
    }
    out.push_str(&text[last..]);
    out
}

// ─── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn default_policy() -> ScrubPolicy {
        ScrubPolicy::default()
    }

    // ── 1. Anthropic API key ────────────────────────────────────────────────

    #[test]
    fn redacts_anthropic_key() {
        let key = "sk-ant-api03-".to_string() + &"A".repeat(80);
        let content = format!("use {key} to call Claude");
        let result = scrub_secrets(&content, &default_policy());
        assert!(
            result.contains(SCRUB_MARKER),
            "expected SCRUB_MARKER in: {result}"
        );
        assert!(
            !result.contains(&key),
            "key must not appear in output: {result}"
        );
    }

    // ── 2. OpenAI sk-proj- key ─────────────────────────────────────────────

    #[test]
    fn redacts_openai_key_sk_proj() {
        let key = "sk-proj-".to_string() + &"b".repeat(20);
        let content = format!("Authorization: Bearer {key}");
        let result = scrub_secrets(&content, &default_policy());
        assert!(result.contains(SCRUB_MARKER), "result: {result}");
        assert!(!result.contains(&key), "key must not appear: {result}");
    }

    // ── 3. OpenAI bare sk- key ─────────────────────────────────────────────

    #[test]
    fn redacts_openai_key_bare_sk() {
        let key = "sk-".to_string() + &"c".repeat(20);
        let content = format!("key={key}");
        let result = scrub_secrets(&content, &default_policy());
        assert!(result.contains(SCRUB_MARKER), "result: {result}");
        assert!(!result.contains(&key), "key must not appear: {result}");
    }

    // ── 4. AWS AKIA access key ─────────────────────────────────────────────

    #[test]
    fn redacts_aws_access_key_akia() {
        let key = "AKIA".to_string() + &"A".repeat(16);
        let content = format!("aws_access_key_id={key}");
        let result = scrub_secrets(&content, &default_policy());
        assert!(result.contains(SCRUB_MARKER), "result: {result}");
        assert!(!result.contains(&key), "key must not appear: {result}");
    }

    // ── 5. GitHub PAT ghp_ ────────────────────────────────────────────────

    #[test]
    fn redacts_github_pat_ghp() {
        let pat = "ghp_".to_string() + &"G".repeat(36);
        let content = format!("GITHUB_TOKEN={pat}");
        let result = scrub_secrets(&content, &default_policy());
        assert!(result.contains(SCRUB_MARKER), "result: {result}");
        assert!(!result.contains(&pat), "pat must not appear: {result}");
    }

    // ── 6. GitLab PAT ─────────────────────────────────────────────────────

    #[test]
    fn redacts_gitlab_pat() {
        let pat = "glpat-".to_string() + &"x".repeat(20);
        let content = format!("CI_JOB_TOKEN={pat}");
        let result = scrub_secrets(&content, &default_policy());
        assert!(result.contains(SCRUB_MARKER), "result: {result}");
        assert!(!result.contains(&pat), "pat must not appear: {result}");
    }

    // ── 7. Slack token ────────────────────────────────────────────────────

    #[test]
    fn redacts_slack_token() {
        let tok = "xoxb-".to_string() + &"1".repeat(10);
        let content = format!("slack token is {tok} use it");
        let result = scrub_secrets(&content, &default_policy());
        assert!(result.contains(SCRUB_MARKER), "result: {result}");
        assert!(!result.contains(&tok), "token must not appear: {result}");
    }

    // ── 8. JWT ────────────────────────────────────────────────────────────

    #[test]
    fn redacts_jwt() {
        // Three base64url segments, first two starting with eyJ (base64 of `{`)
        let jwt =
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1c2VyIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
        let content = format!("Bearer {jwt}");
        let result = scrub_secrets(&content, &default_policy());
        assert!(result.contains(SCRUB_MARKER), "result: {result}");
        assert!(!result.contains(jwt), "jwt must not appear: {result}");
    }

    // ── 9. RSA private key block ───────────────────────────────────────────

    #[test]
    fn redacts_private_key_block() {
        let content = "key follows:\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA0Z3V\n-----END RSA PRIVATE KEY-----\ndone";
        let result = scrub_secrets(&content, &default_policy());
        assert!(result.contains(SCRUB_MARKER), "result: {result}");
        assert!(
            !result.contains("BEGIN RSA PRIVATE KEY"),
            "key block must not appear: {result}"
        );
    }

    // ── 10. Env-file PASSWORD line (value replaced, key kept) ──────────────

    #[test]
    fn redacts_env_file_password_line() {
        let content = "PASSWORD=hunter2";
        let result = scrub_secrets(&content, &default_policy());
        assert!(
            result.contains("PASSWORD="),
            "KEY= prefix must be preserved: {result}"
        );
        assert!(
            result.contains(SCRUB_MARKER),
            "value must be redacted: {result}"
        );
        assert!(
            !result.contains("hunter2"),
            "plaintext value must not appear: {result}"
        );
    }

    #[test]
    fn redacts_prefixed_env_assignments_inside_nested_text() {
        let content = r#"prefix {"value":"CI_JOB_TOKEN=hunter2"} suffix"#;
        let result = scrub_secrets(content, &default_policy());
        assert!(result.contains("CI_JOB_TOKEN="), "result: {result}");
        assert!(result.contains(SCRUB_MARKER), "result: {result}");
        assert!(!result.contains("hunter2"), "result: {result}");
    }

    #[test]
    fn redacts_quoted_colon_assignments() {
        let content = r#"prefix {"password": "hunter2"} suffix"#;
        let result = scrub_secrets(content, &default_policy());
        assert!(result.contains(SCRUB_MARKER), "result: {result}");
        assert!(!result.contains("hunter2"), "result: {result}");
    }

    // ── 11. Env-file — case insensitive ────────────────────────────────────

    #[test]
    fn redacts_env_file_case_insensitive() {
        let content = "password=s3cr3t\nSECRET=abc123";
        let result = scrub_secrets(&content, &default_policy());
        assert!(!result.contains("s3cr3t"), "result: {result}");
        assert!(!result.contains("abc123"), "result: {result}");
        assert_eq!(
            result.matches(SCRUB_MARKER).count(),
            2,
            "expected 2 redactions: {result}"
        );
    }

    // ── 12. Multiple secrets in one string ────────────────────────────────

    #[test]
    fn multiple_secrets_in_one_string_all_redacted() {
        let gh_pat = "ghp_".to_string() + &"H".repeat(36);
        let aws = "AKIA".to_string() + &"B".repeat(16);
        let content = format!("github={gh_pat} aws={aws}");
        let result = scrub_secrets(&content, &default_policy());
        assert!(
            !result.contains(&gh_pat),
            "github pat must be gone: {result}"
        );
        assert!(!result.contains(&aws), "aws key must be gone: {result}");
        assert!(
            result.matches(SCRUB_MARKER).count() >= 2,
            "expected at least 2 redactions: {result}"
        );
    }

    // ── 13. Non-secret content passes through ─────────────────────────────

    #[test]
    fn non_secret_content_passes_through_unchanged() {
        let content = "the quick brown fox jumps over the lazy dog";
        let result = scrub_secrets(content, &default_policy());
        assert_eq!(result, content, "clean content must be unchanged");
    }

    // ── 14. disable_defaults skips all default patterns ───────────────────

    #[test]
    fn disable_defaults_flag_skips_all_patterns() {
        let key = "AKIA".to_string() + &"X".repeat(16);
        let content = format!("key={key}");
        let policy = ScrubPolicy {
            disable_defaults: true,
            extra_patterns: Vec::new(),
        };
        let result = scrub_secrets(&content, &policy);
        // With defaults disabled and no extras, key must survive.
        assert!(
            result.contains(&key),
            "key should survive when defaults disabled: {result}"
        );
    }

    // ── 15. Extra patterns are applied ────────────────────────────────────

    #[test]
    fn extra_patterns_are_applied() {
        let policy = ScrubPolicy {
            disable_defaults: true,
            extra_patterns: vec![r"CUSTOM-\d+".to_string()],
        };
        let content = "value is CUSTOM-12345 here";
        let result = scrub_secrets(content, &policy);
        assert!(result.contains(SCRUB_MARKER), "result: {result}");
        assert!(!result.contains("CUSTOM-12345"), "result: {result}");
    }

    // ── 16. Invalid extra pattern does not crash ──────────────────────────

    #[test]
    fn invalid_extra_pattern_does_not_crash() {
        let policy = ScrubPolicy {
            disable_defaults: false,
            extra_patterns: vec!["[".to_string()], // malformed regex
        };
        // Must not panic.
        let result = scrub_secrets("hello world", &policy);
        // The malformed pattern is skipped; clean content passes through.
        assert_eq!(result, "hello world");
    }

    // ── 17. Default policy has defaults enabled ───────────────────────────

    #[test]
    fn default_policy_has_defaults_enabled() {
        let p = ScrubPolicy::default();
        assert!(
            !p.disable_defaults,
            "disable_defaults must be false by default"
        );
        assert!(
            p.extra_patterns.is_empty(),
            "extra_patterns must be empty by default"
        );
    }

    /// SR2-07 (gap-ad42f5): the tool-output scrubber redacts the shapes of
    /// roko-core's one table that its own table lacked (a fine-grained
    /// GitHub PAT, a GitHub OAuth token of another length, Google,
    /// Perplexity and Cerebras keys, a Slack app token, a PEM key cut off
    /// before its END line), and an output holding one is blocked on.
    #[test]
    fn redacts_and_blocks_on_every_shared_secret_shape() {
        let pem_line = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj";
        for secret in [
            format!("github_pat_11{}_{}", "A".repeat(20), "b".repeat(59)),
            "gho_ABCDEFGHIJKLMNOPQRSTUVwxyz".to_string(),
            "AIzaSyA-abcdefghijklmnopqrstuvwxyz01234".to_string(),
            format!("pplx-{}", "a1b2c3d4".repeat(6)),
            format!("csk-{}", "e5f6g7h8".repeat(6)),
            "xapp-1-A0123456789-1234567890123-0123456789abcdef".to_string(),
            format!("-----BEGIN RSA PRIVATE KEY-----\n{pem_line}\n{pem_line}"),
        ] {
            let content = format!("the tool printed {secret} here");
            assert!(high_confidence_secret(&content), "{secret}");
            assert_eq!(
                scrub_secrets(&content, &default_policy()),
                "the tool printed [REDACTED] here",
                "{secret}"
            );
        }
    }

    #[test]
    fn high_confidence_secrets_leave_out_name_value_code() {
        let anthropic = "sk-ant-api03-".to_string() + &"A".repeat(80);
        let github = "ghp_".to_string() + &"a".repeat(36);
        assert!(high_confidence_secret(&anthropic));
        assert!(high_confidence_secret(&github));

        let code = "The config gains api_key: Option<String>, and the client does \
                    let token = next();";
        assert!(!high_confidence_secret(code));
        assert_ne!(
            scrub_secrets(code, &default_policy()),
            code,
            "the full policy still scrubs the NAME = value matches"
        );
    }
}
