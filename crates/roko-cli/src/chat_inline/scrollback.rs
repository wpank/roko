//! Where chat output goes.
//!
//! The chat writes finished blocks (replies, slash-command output, errors)
//! as styled lines. On a terminal they go into the inline terminal's
//! scrollback above the live viewport; in the line view, `roko agent chat`
//! piped or with `--text`, they go to stdout as plain text. Slash commands
//! and turn output write through [`Scrollback`], so both views show the same
//! lines, and tests read them from a [`Vec<String>`].

use std::io::Write as _;

use ratatui::text::Line;

use crate::inline::terminal::InlineTerminal;

/// A sink for the chat's finished lines.
pub(crate) trait Scrollback {
    /// Push styled lines after what was pushed before.
    fn push_lines(&mut self, lines: &[Line<'_>]) -> std::io::Result<()>;

    /// Push one empty line.
    fn push_blank(&mut self) -> std::io::Result<()> {
        self.push_lines(&[Line::raw("")])
    }

    /// How many blank lines `/clear` pushes to clear what is on screen.
    fn clear_height(&self) -> u16;
}

impl Scrollback for InlineTerminal {
    fn push_lines(&mut self, lines: &[Line<'_>]) -> std::io::Result<()> {
        InlineTerminal::push_lines(self, lines)
    }

    fn push_blank(&mut self) -> std::io::Result<()> {
        InlineTerminal::push_blank(self)
    }

    fn clear_height(&self) -> u16 {
        self.viewport_height()
    }
}

/// The line view's sink: each line's text, without styles, on stdout.
pub(crate) struct PlainScrollback;

impl Scrollback for PlainScrollback {
    fn push_lines(&mut self, lines: &[Line<'_>]) -> std::io::Result<()> {
        let mut stdout = std::io::stdout().lock();
        stdout.write_all(crate::inline::lines_to_plain(lines).as_bytes())?;
        stdout.flush()
    }

    fn clear_height(&self) -> u16 {
        0
    }
}

/// Tests read what the chat pushed as one string per line.
#[cfg(test)]
impl Scrollback for Vec<String> {
    fn push_lines(&mut self, lines: &[Line<'_>]) -> std::io::Result<()> {
        self.extend(
            crate::inline::lines_to_plain(lines)
                .lines()
                .map(str::to_string),
        );
        Ok(())
    }

    fn clear_height(&self) -> u16 {
        3
    }
}
