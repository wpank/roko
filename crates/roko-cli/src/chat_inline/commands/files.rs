//! The commands that read the workspace's files: one file, a search, a
//! name match and a tree.

use super::{push_shell_output, shell_output, usage_line};
use crate::chat_inline::scrollback::Scrollback;
use crate::chat_inline::types::ChatSession;
use crate::inline::styled;
use crate::tui::Theme;

/// `/file <path>`: a file's first 40 lines.
pub(super) fn file(
    arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if arg.is_empty() {
        return usage_line(term, theme, "/file <path>");
    }
    match std::fs::read_to_string(arg) {
        Ok(content) => push_shell_output(term, theme, &format!("file: {arg}"), &content, 40),
        Err(e) => term.push_lines(&[styled::continuation(
            theme,
            "error",
            &format!("{arg}: {e}"),
            None,
        )]),
    }
}

/// `/search <pattern>`: the workspace's Rust, TOML and Markdown lines that
/// match `pattern`.
pub(super) fn search(
    arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if arg.is_empty() {
        return usage_line(term, theme, "/search <pattern>");
    }
    let output = shell_output(
        "grep",
        &[
            "-rn",
            "--include=*.rs",
            "--include=*.toml",
            "--include=*.md",
            arg,
            ".",
        ],
    );
    if output.trim().is_empty() {
        return term.push_lines(&[styled::continuation(
            theme,
            "search",
            &format!("no matches for '{arg}'"),
            None,
        )]);
    }
    push_shell_output(term, theme, &format!("search: {arg}"), &output, 25)
}

/// `/find <pattern>`: the workspace's files whose name matches `pattern`.
pub(super) fn find(
    arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if arg.is_empty() {
        return usage_line(term, theme, "/find <pattern>");
    }
    let output = shell_output(
        "find",
        &[
            ".",
            "-name",
            arg,
            "-not",
            "-path",
            "*/target/*",
            "-not",
            "-path",
            "*/.git/*",
        ],
    );
    if output.trim().is_empty() {
        return term.push_lines(&[styled::continuation(
            theme,
            "find",
            &format!("no files matching '{arg}'"),
            None,
        )]);
    }
    push_shell_output(term, theme, &format!("find: {arg}"), &output, 25)
}

/// `/tree [path]`: three levels of `path` (the workspace).
pub(super) fn tree(
    arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let path = if arg.is_empty() { "." } else { arg };
    let output = shell_output(
        "find",
        &[
            path,
            "-maxdepth",
            "3",
            "-not",
            "-path",
            "*/target/*",
            "-not",
            "-path",
            "*/.git/*",
        ],
    );
    push_shell_output(term, theme, &format!("tree: {path}"), &output, 30)
}
