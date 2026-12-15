//! Where a compiler, linter or test runner reported an error.
//!
//! The reader knows rustc's `--> path:line:col` under an `error` header (not a
//! warning's, nor a secondary `:::` span), tsc's `path(line,col): error`,
//! eslint's stylish file-then-`line:col error` blocks, and the
//! `path:line:col` of eslint's compact format, vitest and panics.
//!
//! roko-cli's sibling blame (`graph_task_dispatch/sibling_settle.rs`) reads
//! a failed verify step's output through it: a failure whose every error
//! lies in a file a sibling task is writing waits for that sibling.

use std::sync::LazyLock;

use regex::Regex;

/// Where a compiler, linter, or test runner reported an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorLocation {
    /// The file, as the tool named it.
    pub path: String,
    /// The line, from 1.
    pub line: u32,
    /// The column, from 1.
    pub column: u32,
}

impl std::fmt::Display for ErrorLocation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}:{}:{}", self.path, self.line, self.column)
    }
}

/// The error locations in `output`, first seen first.
///
/// tsc's `path(line,col): error`, rustc's and cargo's `--> path:line:col`
/// under an `error` (not a `warning`) header, eslint's default
/// file-then-`line:col error` blocks, and the `path:line:col` of eslint,
/// vitest and panics.
#[must_use]
pub fn error_locations(output: &str) -> Vec<ErrorLocation> {
    static ANSI: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").expect("valid ANSI regex"));
    static TSC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*(\S+?)\((\d+),(\d+)\): error\b").expect("valid tsc regex")
    });
    static RUSTC_HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(error|warning)(\[\w+\])?:").expect("valid rustc header regex")
    });
    static RUSTC_SPAN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*--> (.+?):(\d+):(\d+)\s*$").expect("valid rustc span regex")
    });
    static STYLISH_FILE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([^\s:]+\.[A-Za-z]\w*)$").expect("valid eslint file regex"));
    static STYLISH_ERROR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s+(\d+):(\d+)\s+error\s").expect("valid eslint entry regex")
    });
    static PATH_LINE_COL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|[^\w./@~+-])([\w./@~+-]*\.[A-Za-z]\w*):(\d+):(\d+)")
            .expect("valid path:line:col regex")
    });

    let output = ANSI.replace_all(output, "");
    let mut locations = Vec::new();
    let mut rustc_warning = false;
    let mut stylish_file: Option<&str> = None;
    for line in output.lines() {
        if let Some(header) = RUSTC_HEADER.captures(line) {
            rustc_warning = &header[1] == "warning";
        } else if let Some(span) = RUSTC_SPAN.captures(line) {
            if !rustc_warning {
                push_location(&mut locations, &span[1], &span[2], &span[3]);
            }
        } else if line.trim_start().starts_with(":::") {
            // rustc's secondary spans point at related code, not the error.
        } else if let Some(tsc) = TSC.captures(line) {
            push_location(&mut locations, &tsc[1], &tsc[2], &tsc[3]);
        } else if let Some((file, entry)) = stylish_file.zip(STYLISH_ERROR.captures(line)) {
            push_location(&mut locations, file, &entry[1], &entry[2]);
        } else if let Some(file) = STYLISH_FILE.captures(line).and_then(|file| file.get(1)) {
            stylish_file = Some(file.as_str());
        } else {
            for found in PATH_LINE_COL.captures_iter(line) {
                push_location(&mut locations, &found[1], &found[2], &found[3]);
            }
        }
    }
    locations
}

fn push_location(locations: &mut Vec<ErrorLocation>, path: &str, line: &str, column: &str) {
    let (Ok(line), Ok(column)) = (line.parse(), column.parse()) else {
        return;
    };
    let location = ErrorLocation {
        path: path.to_string(),
        line,
        column,
    };
    if !locations.contains(&location) {
        locations.push(location);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN_VIEW_ERROR: &str = "src/components/stage/PlanView.tsx(448,24): error TS2304: \
                                   Cannot find name 'formatDuration'.";

    fn location(path: &str, line: u32, column: u32) -> ErrorLocation {
        ErrorLocation {
            path: path.to_string(),
            line,
            column,
        }
    }

    #[test]
    fn parses_tsc_error_locations() {
        let output = format!(
            "{PLAN_VIEW_ERROR}\n\
             app/(dashboard)/page.tsx(3,1): error TS1005: ';' expected.\n\
             \n\
             Found 2 errors in 2 files.\n\
             \n\
             Errors  Files\n     \
             1  src/components/stage/PlanView.tsx:448\n"
        );

        assert_eq!(
            error_locations(&output),
            vec![
                location("src/components/stage/PlanView.tsx", 448, 24),
                location("app/(dashboard)/page.tsx", 3, 1),
            ]
        );
    }

    #[test]
    fn parses_rustc_error_spans_but_not_warnings_or_secondary_spans() {
        let output = "warning: unused import: `std::fmt`\n \
                      --> crates/roko-cli/src/own.rs:3:5\n  \
                      |\n\
                      error[E0425]: cannot find function `format_duration` in this scope\n  \
                      --> crates/roko-cli/src/sibling.rs:12:9\n   \
                      |\n\
                      12 |         format_duration(elapsed)\n   \
                      |         ^^^^^^^^^^^^^^^ not found in this scope\n  \
                      ::: crates/roko-core/src/time.rs:40:1\n\
                      \x1b[1m\x1b[31merror\x1b[0m: aborting due to 1 previous error\n";

        assert_eq!(
            error_locations(output),
            vec![location("crates/roko-cli/src/sibling.rs", 12, 9)]
        );
    }

    #[test]
    fn parses_eslint_and_vitest_locations() {
        let output = "/repo/web/src/a.ts:3:7: 'unused' is assigned but never used [Error/no-unused-vars]\n\
                      /repo/web/src/b.ts\n  \
                      12:5  error    'x' is not defined     no-undef\n  \
                      13:1  warning  Unexpected console     no-console\n\
                      \x20FAIL  src/utils/format.test.ts > formatDuration > formats minutes\n\
                      \x20\u{276f} src/utils/format.test.ts:14:22\n\
                      \x20  Duration  12:34:56\n";

        assert_eq!(
            error_locations(output),
            vec![
                location("/repo/web/src/a.ts", 3, 7),
                location("/repo/web/src/b.ts", 12, 5),
                location("src/utils/format.test.ts", 14, 22),
            ]
        );
    }
}
