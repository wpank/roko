//! Reading a JSONL log from its end.
//!
//! A reader that wants a log's newest records, such as roko serve's look at
//! the last few hundred episodes, need not parse the whole log:
//! [`lines_newest_first`] yields its lines newest first. It reads the live
//! file backwards, a block of [`BLOCK`] bytes at a time, then each rotated
//! archive ([`crate::log_rotation::discover_archives_sync`]), newest first.
//! The reader stops when it has what it needs, and what lies before is never
//! read.
//!
//! A line is what lies between two newlines, as `str::lines` splits a file: a
//! `\r` before the newline is dropped, and an empty line is skipped. The live
//! file's last line comes back as it stands, so a line a writer is still
//! appending comes back incomplete, as a whole-file read would give it; a
//! reader that parses it skips it. Each file is read through one handle, so a
//! file that a rotation renames away mid-read still reads whole.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// How many bytes a reader takes from a file at a time, from its end.
pub const BLOCK: usize = 64 * 1024;

/// The lines of the JSONL log at `live_path` and its rotated archives, newest
/// first (see the module docs). A file that does not exist holds no lines.
///
/// # Errors
///
/// The log's directory cannot be listed. Reading a file can fail later, as an
/// item of the iterator, which then ends.
pub fn lines_newest_first(live_path: &Path) -> io::Result<NewestFirst> {
    NewestFirst::with_block(live_path, BLOCK)
}

/// The lines of a rotated JSONL log, newest first: [`lines_newest_first`].
#[derive(Debug)]
pub struct NewestFirst {
    /// The files not yet opened, oldest first: the next one read is the last.
    files: Vec<PathBuf>,
    /// The file being read.
    current: Option<Backward>,
    block: usize,
    /// The bytes read from every file so far.
    bytes_read: u64,
}

impl NewestFirst {
    fn with_block(live_path: &Path, block: usize) -> io::Result<Self> {
        let mut files = crate::log_rotation::discover_archives_sync(live_path)?;
        files.push(live_path.to_path_buf());
        Ok(Self {
            files,
            current: None,
            block,
            bytes_read: 0,
        })
    }

    /// How many bytes the reader has read so far, over every file.
    #[must_use]
    pub const fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    fn next_line(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            if let Some(file) = &mut self.current {
                if let Some(line) = file.next_line(self.block, &mut self.bytes_read)? {
                    return Ok(Some(line));
                }
                self.current = None;
            }
            let Some(path) = self.files.pop() else {
                return Ok(None);
            };
            self.current = Backward::open(&path)?;
        }
    }
}

impl Iterator for NewestFirst {
    type Item = io::Result<Vec<u8>>;

    fn next(&mut self) -> Option<Self::Item> {
        match self.next_line() {
            Ok(line) => line.map(Ok),
            Err(error) => {
                self.current = None;
                self.files.clear();
                Some(Err(error))
            }
        }
    }
}

/// One file, read from its end.
#[derive(Debug)]
struct Backward {
    file: File,
    /// How many bytes from the file's start are still unread.
    unread: u64,
    /// The start of the earliest line read so far, which may begin before
    /// `unread`.
    partial: Vec<u8>,
    /// The whole lines of the bytes read so far, in file order: the next one
    /// returned is the last.
    lines: Vec<Vec<u8>>,
}

impl Backward {
    /// The file at `path`, from its end; `None` when there is no file, as
    /// when a rotation or a prune removed it after the log was listed.
    fn open(path: &Path) -> io::Result<Option<Self>> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let unread = file.metadata()?.len();
        Ok(Some(Self {
            file,
            unread,
            partial: Vec::new(),
            lines: Vec::new(),
        }))
    }

    fn next_line(&mut self, block: usize, bytes_read: &mut u64) -> io::Result<Option<Vec<u8>>> {
        loop {
            if let Some(line) = self.lines.pop() {
                return Ok(Some(line));
            }
            if self.unread == 0 {
                // The file's first line, which the start of the file ends
                // before.
                let first = line(std::mem::take(&mut self.partial));
                return Ok(first);
            }
            self.read_block(block, bytes_read)?;
        }
    }

    /// Read the block before `unread` and split off the whole lines it
    /// completes.
    fn read_block(&mut self, block: usize, bytes_read: &mut u64) -> io::Result<()> {
        let size = self.unread.min(block as u64);
        let start = self.unread - size;
        let mut bytes = vec![0; usize::try_from(size).unwrap_or(block)];
        self.file.seek(SeekFrom::Start(start))?;
        self.file.read_exact(&mut bytes)?;
        *bytes_read += size;
        self.unread = start;
        bytes.append(&mut self.partial);
        // What comes before the first newline may begin in the block before.
        let Some(first_newline) = bytes.iter().position(|byte| *byte == b'\n') else {
            self.partial = bytes;
            return Ok(());
        };
        self.lines.extend(
            bytes[first_newline + 1..]
                .split(|byte| *byte == b'\n')
                .filter_map(|bytes| line(bytes.to_vec())),
        );
        bytes.truncate(first_newline);
        self.partial = bytes;
        Ok(())
    }
}

/// `bytes`, the bytes between two newlines, as a line: without a final `\r`,
/// and `None` when nothing is left.
fn line(mut bytes: Vec<u8>) -> Option<Vec<u8>> {
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    (!bytes.is_empty()).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    /// The lines of the log at `path`, newest first, read `block` bytes at a
    /// time.
    fn newest_first(path: &Path, block: usize) -> Vec<String> {
        NewestFirst::with_block(path, block)
            .expect("list the log")
            .map(|line| String::from_utf8(line.expect("read a line")).expect("utf-8"))
            .collect()
    }

    #[test]
    fn a_file_reads_newest_line_first_whatever_the_block_size() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("episodes.jsonl");
        let text = "{\"n\":1}\n\n{\"n\":2}\r\n{\"n\":3, \"long\": \"0123456789abcdef\"}\n{\"n\":4}";
        std::fs::write(&path, text).expect("write the log");
        let expected: Vec<String> = text
            .lines()
            .rev()
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
        assert_eq!(expected.len(), 4);
        for block in [1, 2, 3, 7, 8, 16, BLOCK] {
            assert_eq!(newest_first(&path, block), expected, "block {block}");
        }
    }

    #[test]
    fn the_live_file_reads_before_its_archives_newest_first() {
        let dir = tempfile::tempdir().expect("tempdir");
        let live = dir.path().join("episodes.jsonl");
        std::fs::write(
            dir.path().join("episodes.20261201T000000Z.jsonl"),
            "a1\na2\n",
        )
        .expect("write the oldest archive");
        std::fs::write(
            dir.path().join("episodes.20261215T000000Z.jsonl"),
            "b1\nb2\n",
        )
        .expect("write the newer archive");
        assert_eq!(newest_first(&live, 4), ["b2", "b1", "a2", "a1"]);
        std::fs::write(&live, "c1\nc2\n").expect("write the live file");
        assert_eq!(newest_first(&live, 4), ["c2", "c1", "b2", "b1", "a2", "a1"]);
    }

    #[test]
    fn no_log_holds_no_lines() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(newest_first(&dir.path().join("episodes.jsonl"), BLOCK).is_empty());
        assert!(newest_first(&dir.path().join("missing/episodes.jsonl"), BLOCK).is_empty());
    }

    /// PERF-09: the newest lines of a long log cost a block, not the log.
    #[test]
    fn the_newest_lines_of_a_long_log_read_only_its_last_block() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("episodes.jsonl");
        let mut file = File::create(&path).expect("create the log");
        for n in 0..10_000 {
            writeln!(file, "{{\"n\":{n},\"pad\":\"{}\"}}", "x".repeat(200)).expect("write");
        }
        drop(file);
        let size = std::fs::metadata(&path).expect("the log").len();

        let mut lines = lines_newest_first(&path).expect("list the log");
        let newest: Vec<String> = lines
            .by_ref()
            .take(3)
            .map(|line| String::from_utf8(line.expect("read")).expect("utf-8"))
            .collect();
        assert!(newest[0].starts_with("{\"n\":9999,"), "{newest:?}");
        assert!(newest[2].starts_with("{\"n\":9997,"), "{newest:?}");
        assert_eq!(lines.bytes_read(), BLOCK as u64, "a {size}-byte log");
        assert_eq!(lines.count(), 9_997);
    }
}
