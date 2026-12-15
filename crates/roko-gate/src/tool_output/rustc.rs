//! rustc's diagnostics, as cargo prints them: one JSON message per line with
//! `--message-format=json`, human-readable text otherwise.
//!
//! [`diagnostics`] reads either: the JSON messages when the output holds any,
//! the text otherwise. Each error keeps its code, message and primary span;
//! compile_errors classifies them, and a check's retry feedback, its failure
//! class and the conductor's `compile-fail-repeat` read what this returns.

use crate::compile_errors::{CompileError, CompileErrorSummary};

/// The compiler's errors and warnings in `output`: from cargo's JSON messages
/// when it holds any, else from its human-readable text.
#[must_use]
pub fn diagnostics(output: &str) -> CompileErrorSummary {
    let summary = parse_cargo_json(output);
    if summary.error_count > 0 || summary.warning_count > 0 {
        summary
    } else {
        parse_plain_stderr(output)
    }
}

/// Parse cargo JSON diagnostic output into structured errors.
///
/// Input: the stderr from `cargo check --message-format=json`.
/// Each line is a JSON message; we extract `compiler-message` entries.
pub fn parse_cargo_json(stderr: &str) -> CompileErrorSummary {
    let mut summary = CompileErrorSummary::default();

    for line in stderr.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        let Ok(msg) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };

        // cargo emits {"reason": "compiler-message", "message": {...}}
        if msg.get("reason").and_then(|r| r.as_str()) != Some("compiler-message") {
            continue;
        }

        let Some(message) = msg.get("message") else {
            continue;
        };

        let level = message.get("level").and_then(|l| l.as_str()).unwrap_or("");
        let text = message
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("");
        let code_str = message
            .get("code")
            .and_then(|c| c.get("code"))
            .and_then(|c| c.as_str());

        if level == "warning" {
            summary.warning_count += 1;
            continue;
        }

        if level != "error" {
            continue;
        }

        summary.error_count += 1;

        // Extract location from primary span.
        let (file, line_num, col) = message
            .get("spans")
            .and_then(|s| s.as_array())
            .and_then(|spans| {
                spans
                    .iter()
                    .find(|s| s.get("is_primary") == Some(&serde_json::Value::Bool(true)))
            })
            .map(|span| {
                (
                    span.get("file_name")
                        .and_then(|f| f.as_str())
                        .map(String::from),
                    span.get("line_start")
                        .and_then(|l| l.as_u64())
                        .and_then(|l| u32::try_from(l).ok()),
                    span.get("column_start")
                        .and_then(|c| c.as_u64())
                        .and_then(|c| u32::try_from(c).ok()),
                )
            })
            .unwrap_or((None, None, None));

        // Extract suggestion from children.
        let suggestion = message
            .get("children")
            .and_then(|c| c.as_array())
            .and_then(|children| {
                children.iter().find_map(|child| {
                    let level = child.get("level").and_then(|l| l.as_str())?;
                    if level == "help" || level == "suggestion" {
                        child
                            .get("message")
                            .and_then(|m| m.as_str())
                            .map(String::from)
                    } else {
                        None
                    }
                })
            });

        let category = code_str.map_or_else(
            || crate::compile_errors::classify_message(text),
            crate::compile_errors::classify_error_code,
        );

        *summary.categories.entry(category.clone()).or_insert(0) += 1;

        summary.errors.push(CompileError {
            category,
            code: code_str.map(String::from),
            message: text.to_string(),
            file,
            line: line_num,
            column: col,
            suggestion,
        });
    }

    summary
}

/// Parse plain-text stderr (non-JSON) into structured errors.
///
/// Fallback for when `--message-format=json` isn't used. An error is located
/// by the first `--> path:line:col` line under its header; a warning's
/// header, or the next error's, ends that search.
pub fn parse_plain_stderr(stderr: &str) -> CompileErrorSummary {
    let mut summary = CompileErrorSummary::default();
    // The error whose location the next `-->` line gives, if any.
    let mut unlocated: Option<usize> = None;

    for line in stderr.lines() {
        let trimmed = line.trim_start();
        if let Some(span) = trimmed.strip_prefix("--> ") {
            if let Some(error) = unlocated.take().and_then(|at| summary.errors.get_mut(at)) {
                locate(error, span);
            }
            continue;
        }

        if trimmed.starts_with("error[") {
            summary.error_count += 1;

            // Parse "error[E0308]: mismatched types"
            let code = trimmed
                .get(6..)
                .and_then(|s| s.find(']').map(|i| &s[..i]))
                .map(String::from);

            let message = trimmed
                .find("]: ")
                .map(|i| trimmed[i + 3..].to_string())
                .unwrap_or_else(|| trimmed.to_string());

            let category = code.as_ref().map_or_else(
                || crate::compile_errors::classify_message(&message),
                |c| crate::compile_errors::classify_error_code(c),
            );

            *summary.categories.entry(category.clone()).or_insert(0) += 1;

            unlocated = Some(summary.errors.len());
            summary.errors.push(CompileError {
                category,
                code,
                message,
                file: None,
                line: None,
                column: None,
                suggestion: None,
            });
        } else if let Some(rest) = trimmed.strip_prefix("error:") {
            summary.error_count += 1;
            let message = rest.trim().to_string();
            let category = crate::compile_errors::classify_message(&message);

            *summary.categories.entry(category.clone()).or_insert(0) += 1;

            unlocated = Some(summary.errors.len());
            summary.errors.push(CompileError {
                category,
                code: None,
                message,
                file: None,
                line: None,
                column: None,
                suggestion: None,
            });
        } else if trimmed.starts_with("warning:") || trimmed.starts_with("warning[") {
            summary.warning_count += 1;
            unlocated = None;
        }
    }

    summary
}

/// Set `error`'s location from a `-->` line's `path:line:col`.
fn locate(error: &mut CompileError, span: &str) {
    let mut parts = span.trim().rsplitn(3, ':');
    let (Some(column), Some(line), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
        return;
    };
    let (Ok(line), Ok(column)) = (line.parse(), column.parse()) else {
        return;
    };
    error.file = Some(path.to_string());
    error.line = Some(line);
    error.column = Some(column);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile_errors::ErrorCategory;

    #[test]
    fn parse_plain_stderr_basic() {
        let stderr = "\
warning: unused variable
error[E0433]: failed to resolve: use of undeclared crate
error: aborting due to 1 previous error
";
        let summary = parse_plain_stderr(stderr);
        assert_eq!(summary.error_count, 2);
        assert_eq!(summary.warning_count, 1);
        assert_eq!(summary.errors.len(), 2);
        assert_eq!(summary.errors[0].category, ErrorCategory::UnresolvedImport);
        assert_eq!(summary.errors[0].code.as_deref(), Some("E0433"));
    }

    #[test]
    fn parse_cargo_json_basic() {
        let json_line = r#"{"reason":"compiler-message","message":{"message":"cannot find value `foo`","code":{"code":"E0425","explanation":null},"level":"error","spans":[{"file_name":"src/main.rs","byte_start":0,"byte_end":3,"line_start":1,"line_end":1,"column_start":1,"column_end":4,"is_primary":true}],"children":[{"message":"consider importing this","level":"help"}]}}"#;
        let summary = parse_cargo_json(json_line);
        assert_eq!(summary.error_count, 1);
        assert_eq!(summary.errors[0].category, ErrorCategory::UnresolvedImport);
        assert_eq!(summary.errors[0].code.as_deref(), Some("E0425"));
        assert_eq!(summary.errors[0].file.as_deref(), Some("src/main.rs"));
        assert_eq!(summary.errors[0].line, Some(1));
        assert_eq!(
            summary.errors[0].suggestion.as_deref(),
            Some("consider importing this")
        );
    }

    #[test]
    fn parse_cargo_json_warnings_only() {
        let json_line = r#"{"reason":"compiler-message","message":{"message":"unused variable","code":null,"level":"warning","spans":[],"children":[]}}"#;
        let summary = parse_cargo_json(json_line);
        assert_eq!(summary.error_count, 0);
        assert_eq!(summary.warning_count, 1);
        assert!(summary.errors.is_empty());
    }

    #[test]
    fn summary_tracks_category_distribution() {
        let stderr = "\
error[E0433]: failed to resolve
error[E0433]: unresolved import
error[E0308]: mismatched types
";
        let summary = parse_plain_stderr(stderr);
        assert_eq!(
            summary.categories.get(&ErrorCategory::UnresolvedImport),
            Some(&2)
        );
        assert_eq!(
            summary.categories.get(&ErrorCategory::TypeMismatch),
            Some(&1)
        );
    }

    /// A text error is located by the `-->` line under its header; a
    /// warning's span locates nothing, and cargo's own errors have none.
    #[test]
    fn text_errors_are_located_by_their_primary_span() {
        let stderr = "\
warning: unused variable: `x`
 --> src/lib.rs:2:9
error[E0308]: mismatched types
 --> src/lib.rs:5:18
  |
5 |     let y: u32 = \"no\";
  |            ---   ^^^^ expected `u32`, found `&str`
error: could not compile `demo` (lib) due to 1 previous error
";
        let summary = parse_plain_stderr(stderr);
        assert_eq!(summary.warning_count, 1);
        let located: Vec<_> = summary
            .errors
            .iter()
            .map(|error| (error.file.as_deref(), error.line, error.column))
            .collect();
        assert_eq!(
            located,
            [(Some("src/lib.rs"), Some(5), Some(18)), (None, None, None)]
        );
        // diagnostics() reads text when there is no JSON message.
        assert_eq!(diagnostics(stderr).errors.len(), 2);
    }
}
