//! Clack-style output primitives for CLI progress rendering.
//!
//! Each primitive's text comes from [`line`], which renders it, and the
//! function of the same name here prints it. [`crate::cli_output::CliOutput`]
//! takes the rendered lines, so its tests can read what a call printed.

use crate::inline::symbols;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";

const FG_GREEN: &str = "\x1b[32m";
const FG_RED: &str = "\x1b[31m";
const FG_YELLOW: &str = "\x1b[33m";
const FG_CYAN: &str = "\x1b[36m";
const FG_GRAY: &str = "\x1b[90m";

/// Whether stdout gets colour: roko's terminal style decides, once per
/// process (gap-cf3940). A pipe, `NO_COLOR` or `--color never` gets none.
fn colour() -> bool {
    static COLOUR: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *COLOUR.get_or_init(|| crate::term_style::Style::stdout().colour())
}

fn paint(codes: &[&str], s: &str) -> String {
    if colour() {
        format!("{}{s}{RESET}", codes.concat())
    } else {
        s.to_string()
    }
}

pub fn bold(s: &str) -> String {
    paint(&[BOLD], s)
}

pub fn dim(s: &str) -> String {
    paint(&[DIM, FG_GRAY], s)
}

pub fn green(s: &str) -> String {
    paint(&[FG_GREEN], s)
}

pub fn red(s: &str) -> String {
    paint(&[FG_RED], s)
}

pub fn yellow(s: &str) -> String {
    paint(&[FG_YELLOW], s)
}

pub fn cyan(s: &str) -> String {
    paint(&[FG_CYAN], s)
}

/// The primitives' lines, as the printers below print them (without the
/// newline).
pub mod line {
    use super::{bold, dim, green, red, symbols, yellow};

    /// The intro line: `◆  <title>` in bold.
    pub fn intro(title: &str) -> String {
        format!("{} {}", symbols::START, bold(title))
    }

    /// A step line: `◇  <label>`, and `<value>` dimmed after it unless it is
    /// empty.
    pub fn step(label: &str, value: &str) -> String {
        if value.is_empty() {
            format!("{} {}", symbols::START_EMPTY, bold(label))
        } else {
            format!("{} {}  {}", symbols::START_EMPTY, bold(label), dim(value))
        }
    }

    /// A continuation line: `│  <text>`.
    pub fn bar(text: &str) -> String {
        format!("{}  {}", symbols::BAR, text)
    }

    /// A note line: `│  <text>` in dim style.
    pub fn note(text: &str) -> String {
        format!("{}  {}", symbols::BAR, dim(text))
    }

    /// A success line: `✔  <msg>` in green.
    pub fn success(msg: &str) -> String {
        format!("{}  {}", green(symbols::PASS), green(msg))
    }

    /// An error line: `✖  <msg>` in red.
    pub fn error(msg: &str) -> String {
        format!("{}  {}", red(symbols::FAIL), red(msg))
    }

    /// A warning line: `⚠  <msg>` in yellow.
    pub fn warning(msg: &str) -> String {
        format!("{}  {}", yellow(symbols::WARN), yellow(msg))
    }

    /// An empty `│` line (visual spacer between sections).
    pub fn divider() -> String {
        symbols::BAR.to_string()
    }

    /// A branch line: `├  <text>`.
    pub fn branch(text: &str) -> String {
        format!("{}  {}", symbols::BRANCH, text)
    }

    /// An end line: `└  <text>`.
    pub fn end(text: &str) -> String {
        format!("{}  {}", symbols::END, text)
    }
}

/// Print the intro line: `◆  <title>` in bold.
pub fn intro(title: &str) {
    println!("{}", line::intro(title));
}

/// Print a step line: `◇  <label>` with an optional value.
pub fn step(label: &str, value: &str) {
    println!("{}", line::step(label, value));
}

/// Print a continuation line: `│  <text>`.
pub fn bar(text: &str) {
    println!("{}", line::bar(text));
}

/// Print a note line: `│  <text>` in dim style.
pub fn note(text: &str) {
    println!("{}", line::note(text));
}

/// Print a success line: `✔  <msg>` in green.
pub fn success(msg: &str) {
    println!("{}", line::success(msg));
}

/// Print an error line: `✖  <msg>` in red.
pub fn error(msg: &str) {
    println!("{}", line::error(msg));
}

/// Print a warning line: `⚠  <msg>` in yellow.
pub fn warning(msg: &str) {
    println!("{}", line::warning(msg));
}

/// Print an empty `│` line (visual spacer between sections).
pub fn divider() {
    println!("{}", line::divider());
}

/// Print a branch line: `├  <text>`.
pub fn branch(text: &str) {
    println!("{}", line::branch(text));
}

/// Print an end line: `└  <text>`.
pub fn end(text: &str) {
    println!("{}", line::end(text));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each line is its glyph, then its text; colour, when stdout takes it,
    /// wraps them and adds nothing else.
    #[test]
    fn each_line_is_its_glyph_then_its_text() {
        let plain = |line: String| {
            let mut text = line;
            for code in [RESET, BOLD, DIM, FG_GREEN, FG_RED, FG_YELLOW, FG_GRAY] {
                text = text.replace(code, "");
            }
            text
        };
        assert_eq!(plain(line::intro("Plan")), "◆ Plan");
        assert_eq!(plain(line::step("Model", "sonnet")), "◇ Model  sonnet");
        assert_eq!(plain(line::step("Running", "")), "◇ Running");
        assert_eq!(plain(line::bar("cost  $0.04")), "│  cost  $0.04");
        assert_eq!(plain(line::note("12 facts loaded")), "│  12 facts loaded");
        assert_eq!(plain(line::success("Build passed")), "✔  Build passed");
        assert_eq!(plain(line::error("it broke")), "✖  it broke");
        assert_eq!(plain(line::warning("heads up")), "⚠  heads up");
        assert_eq!(plain(line::divider()), "│");
        assert_eq!(plain(line::branch("tasks 3/3")), "├  tasks 3/3");
        assert_eq!(plain(line::end("run-id")), "└  run-id");
    }
}
