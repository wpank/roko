//! Following `.roko/events.jsonl` for the standalone dashboard.
//!
//! `roko dashboard` with no hub to mirror builds an in-process StateHub: it
//! bootstraps it from the workspace, folds the event log into it once, and
//! then follows the log as runs in other processes append to it. Applying an
//! event adds to the snapshot's totals (spend, tokens, gate counts,
//! episodes), so the one rule here is that every complete line of the log is
//! applied exactly once:
//!
//! - The follower starts where its first read stopped, and reads only lines
//!   that end in a newline: a line still being written is read whole later.
//! - Before reading on, it checks that the last line it read still ends where
//!   it left off. When it does not, the file was replaced or rewritten:
//!   serve's hub compacts the log to its newest half in a new file, and a
//!   lifecycle rotation renames it away so a new one starts. The follower then
//!   finds its place again by the last lines it read and goes on after them;
//!   a file without them, a rotated one, is read from its start.
//!
//! Finding its place by content can misjudge only lines that repeat exactly:
//! when the lines after its place repeat the last [`RECENT_LINES`] it read,
//! it takes the later copy as its place and passes over the earlier one.

use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;

use crate::state_hub::StateHub;

/// How many of the last lines read the follower keeps, to find its place in
/// a replaced file.
const RECENT_LINES: usize = 16;

/// One line the follower has read: its length without the newline, and a
/// hash of its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LineMark {
    len: usize,
    hash: u64,
}

impl LineMark {
    fn of(line: &[u8]) -> Self {
        let mut hasher = DefaultHasher::new();
        line.hash(&mut hasher);
        Self {
            len: line.len(),
            hash: hasher.finish(),
        }
    }
}

/// Where the standalone dashboard is in `.roko/events.jsonl`.
#[derive(Debug)]
pub(crate) struct EventLogFollower {
    path: PathBuf,
    /// Just past the last complete line read.
    offset: u64,
    /// The last lines read, oldest first, at most [`RECENT_LINES`].
    recent: VecDeque<LineMark>,
}

impl EventLogFollower {
    /// Fold the log at `path` into `hub` and return a follower placed after
    /// what it read. A hub bootstrapped from `state-snapshot.json` already
    /// holds what the log says up to now, so the lines there now are passed
    /// over, not applied.
    pub(crate) fn start(hub: &StateHub, path: PathBuf) -> Self {
        let mut follower = Self {
            path,
            offset: 0,
            recent: VecDeque::new(),
        };
        let covered = hub
            .current_snapshot_with_provenance()
            .provenance
            .runner
            .is_some_and(|runner| {
                runner.source == roko_runtime::RunnerProjectionSource::StateSnapshot
            });
        if covered {
            if let Err(error) = follower.read_new_lines() {
                follower.warn(&error);
            }
        } else {
            let count = follower.follow(hub);
            if count > 0 {
                tracing::info!(count, path = %follower.path.display(), "replayed events from log");
            }
        }
        follower
    }

    /// Apply to `hub` the lines appended since the last read, and return how
    /// many events they held.
    pub(crate) fn follow(&mut self, hub: &StateHub) -> usize {
        match self.read_new_lines() {
            Ok(lines) if lines.is_empty() => 0,
            Ok(lines) => {
                let text = String::from_utf8_lossy(&lines);
                hub.replay_events_from_reader(&mut text.as_bytes())
            }
            Err(error) => {
                self.warn(&error);
                0
            }
        }
    }

    fn warn(&self, error: &io::Error) {
        tracing::warn!(%error, path = %self.path.display(), "dashboard could not read the event log");
    }

    /// The complete lines appended since the last read, newlines included.
    fn read_new_lines(&mut self) -> io::Result<Vec<u8>> {
        let mut file = match File::open(&self.path) {
            Ok(file) => file,
            // Rotated away and not started again yet.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        if self.still_in_place(&mut file)? {
            file.seek(SeekFrom::Start(self.offset))?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            bytes.truncate(complete_len(&bytes));
            self.offset += bytes.len() as u64;
            self.remember(&bytes);
            return Ok(bytes);
        }
        file.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        bytes.truncate(complete_len(&bytes));
        let resume = self.place_in(&bytes);
        self.offset = bytes.len() as u64;
        let new = bytes.split_off(resume);
        self.remember(&new);
        Ok(new)
    }

    /// Whether the last line read still ends at `offset` in `file`.
    fn still_in_place(&self, file: &mut File) -> io::Result<bool> {
        let Some(last) = self.recent.back() else {
            return Ok(self.offset == 0);
        };
        let Some(start) = self.offset.checked_sub(last.len as u64 + 1) else {
            return Ok(false);
        };
        if file.metadata()?.len() < self.offset {
            return Ok(false);
        }
        let mut tail = vec![0; last.len + 1];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut tail)?;
        Ok(tail.pop() == Some(b'\n') && LineMark::of(&tail) == *last)
    }

    /// Where to go on in `bytes`, a replaced file's complete lines: just past
    /// the latest run of lines that matches the last ones read (only as many
    /// as fit before it, for a run at the file's start), or 0.
    fn place_in(&self, bytes: &[u8]) -> usize {
        let mut ends = Vec::new();
        let mut marks = Vec::new();
        let mut start = 0;
        for (index, byte) in bytes.iter().enumerate() {
            if *byte == b'\n' {
                marks.push(LineMark::of(&bytes[start..index]));
                ends.push(index + 1);
                start = index + 1;
            }
        }
        (1..=marks.len())
            .rev()
            .find(|&end| {
                let run = self.recent.len().min(end);
                run > 0
                    && marks[end - run..end]
                        .iter()
                        .eq(self.recent.iter().skip(self.recent.len() - run))
            })
            .map_or(0, |end| ends[end - 1])
    }

    /// Note the complete lines in `bytes` as the last ones read.
    fn remember(&mut self, bytes: &[u8]) {
        for line in bytes.split_inclusive(|byte| *byte == b'\n') {
            let line = line.strip_suffix(b"\n").unwrap_or(line);
            self.recent.push_back(LineMark::of(line));
            if self.recent.len() > RECENT_LINES {
                self.recent.pop_front();
            }
        }
    }
}

/// The length of the complete lines at the start of `bytes`.
fn complete_len(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |index| index + 1)
}
