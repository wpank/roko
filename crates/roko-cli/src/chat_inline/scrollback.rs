//! Where chat output goes.
//!
//! The chat writes finished blocks (replies, slash-command output, errors)
//! as styled lines. On a terminal they go into the inline terminal's
//! scrollback above the live viewport. Slash commands and turn output write
//! through [`Scrollback`], so tests read what a person would see from a
//! [`Vec<String>`].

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
