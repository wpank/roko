//! The on-disk JSONL logs a [`StateHub`](crate::state_hub::StateHub) keeps,
//! `.roko/events.jsonl` and its projection history, each written by a thread
//! of its own.
//!
//! A hub publishes from tokio worker threads while it holds its publish lock,
//! and other roko processes write the same file. Writing the line there made
//! every publish wait for the disk, and while another process held the file's
//! lock it parked the worker, and every request that needed the publish lock
//! behind it (ASYNC-02). So publishing only queues the line
//! ([`EventLog::append`]), and the log's thread writes it:
//!
//! - It takes the sibling `<log>.lock` advisory lock that every writer of the
//!   file takes (roko-cli's run event writer, `roko_fs::log_rotation`) once
//!   per batch of lines, and opens the file by path each time, so a rotation
//!   that renamed the file between batches is never written into.
//! - Lines reach the file in the order they were queued. A hub queues them
//!   under its publish lock, so that is the order it published them in.
//! - The queue holds at most [`QUEUE_BYTES`] of lines (or one line of any
//!   size). A line that does not fit is dropped and counted: the log is
//!   best-effort, and a publisher never waits for it.
//! - The thread counts the file's lines incrementally, reading only what was
//!   appended since its last count unless the file was replaced (another
//!   process rotated it), and compacts the file to its newest half once it
//!   holds more than its cap, rewriting a window of whole lines atomically, so
//!   a replay never reads half a line. Only compaction reads the whole file.
//! - [`EventLog::flush`] waits, for at most the time it is given, until every
//!   line queued before it has been written. Dropping the last handle does the
//!   same, so a clean exit keeps the last lines; the thread then ends.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fs2::FileExt;

/// Default cap on the complete JSONL lines a log keeps; compaction keeps the
/// newest half of it.
pub(crate) const EVENT_LOG_MAX_LINES: usize = 50_000;

/// How many appended lines pass between two counts of the file, which notice
/// what other processes appended.
const COUNT_INTERVAL: usize = 500;

/// The most bytes of lines a log's queue holds before it drops lines.
pub(crate) const QUEUE_BYTES: usize = 8 * 1024 * 1024;

/// The most lines the thread writes under one take of the lock.
const BATCH_LINES: usize = 1024;

/// How long dropping the last handle waits for the queued lines.
const DROP_FLUSH_WAIT: Duration = Duration::from_secs(2);

/// A handle on one JSONL log's writer thread. Clones share the thread.
#[derive(Clone)]
pub(crate) struct EventLog {
    handle: Arc<Handle>,
}

struct Handle {
    path: PathBuf,
    queue: Mutex<Queue>,
    progress: Arc<Progress>,
    /// The most bytes of lines the queue holds.
    queue_bytes: usize,
}

/// The sending end of the thread's channel, with how many lines went in. The
/// two change together under one lock, so a count read under it covers a
/// prefix of the channel.
struct Queue {
    tx: Sender<String>,
    queued: u64,
}

/// What the thread has done, shared with the handles.
struct Progress {
    state: Mutex<ProgressState>,
    changed: Condvar,
    /// Bytes of lines queued and not yet written.
    queued_bytes: AtomicUsize,
    /// Lines dropped because the queue was full or the thread had ended.
    dropped: AtomicU64,
}

struct ProgressState {
    /// Lines the thread has taken from the queue and written, or failed to.
    handled: u64,
    /// Whether the thread still runs.
    running: bool,
}

impl EventLog {
    /// Create the log at `path` (and its directory) if it is missing, and
    /// start its writer thread. `max_lines` caps the complete lines the file
    /// keeps; 0 means no cap.
    ///
    /// # Errors
    ///
    /// When the file or its directory cannot be created, or the thread cannot
    /// be started.
    pub(crate) fn open(path: &Path, max_lines: usize) -> std::io::Result<Self> {
        Self::open_with_queue(path, max_lines, QUEUE_BYTES)
    }

    fn open_with_queue(path: &Path, max_lines: usize, queue_bytes: usize) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        OpenOptions::new().create(true).append(true).open(path)?;

        let (tx, rx) = std::sync::mpsc::channel();
        let progress = Arc::new(Progress {
            state: Mutex::new(ProgressState {
                handled: 0,
                running: true,
            }),
            changed: Condvar::new(),
            queued_bytes: AtomicUsize::new(0),
            dropped: AtomicU64::new(0),
        });
        let writer = Writer {
            path: path.to_path_buf(),
            max_lines,
            lines: 0,
            counted_to: 0,
            counted_file: None,
            appended: 0,
        };
        let thread_progress = Arc::clone(&progress);
        std::thread::Builder::new()
            .name("roko-event-log".to_string())
            .spawn(move || writer.run(&rx, &thread_progress))?;
        Ok(Self {
            handle: Arc::new(Handle {
                path: path.to_path_buf(),
                queue: Mutex::new(Queue { tx, queued: 0 }),
                progress,
                queue_bytes,
            }),
        })
    }

    /// Queue one serialized JSONL record (without its newline). It never
    /// waits: a record that does not fit in the queue behind the records
    /// already in it is dropped and counted; into an empty queue any record
    /// fits. The writer redacts the process's secrets from it before writing
    /// it.
    pub(crate) fn append(&self, line: String) {
        let handle = &self.handle;
        let len = line.len();
        let mut queue = handle.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let queued_bytes = handle.progress.queued_bytes.load(Ordering::Acquire);
        if queued_bytes > 0 && queued_bytes.saturating_add(len) > handle.queue_bytes {
            drop(queue);
            handle.dropped_one();
            return;
        }
        // Counted before it is sent, so the thread's release of its bytes
        // always follows.
        handle
            .progress
            .queued_bytes
            .fetch_add(len, Ordering::AcqRel);
        if queue.tx.send(line).is_err() {
            handle
                .progress
                .queued_bytes
                .fetch_sub(len, Ordering::AcqRel);
            drop(queue);
            handle.dropped_one();
            return;
        }
        queue.queued += 1;
    }

    /// Wait at most `wait` until every line queued before this call has been
    /// written (or failed to be). Returns whether it was; `false` when the
    /// time ran out or the writer thread has ended.
    pub(crate) fn flush(&self, wait: Duration) -> bool {
        self.handle.flush(wait)
    }

    /// Lines dropped so far.
    #[cfg(test)]
    pub(crate) fn dropped(&self) -> u64 {
        self.handle.progress.dropped.load(Ordering::Acquire)
    }
}

impl Handle {
    fn flush(&self, wait: Duration) -> bool {
        let target = self
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .queued;
        self.progress.wait_for(target, wait)
    }

    /// Count a dropped line, and say so at the first drop and at each power
    /// of two after it, so a long stall logs a few lines, not one per event.
    fn dropped_one(&self) {
        let dropped = self.progress.dropped.fetch_add(1, Ordering::AcqRel) + 1;
        if dropped.is_power_of_two() {
            tracing::warn!(
                path = %self.path.display(),
                dropped,
                "the event log's writer is behind; dropping lines"
            );
        }
    }
}

impl Drop for Handle {
    /// The queued lines are written before the last handle goes, within
    /// [`DROP_FLUSH_WAIT`]; the channel then closes and the thread ends.
    fn drop(&mut self) {
        if !self.flush(DROP_FLUSH_WAIT) {
            tracing::debug!(
                path = %self.path.display(),
                "the event log's last lines were not written before it closed"
            );
        }
    }
}

impl Progress {
    fn handled(&self, lines: usize, bytes: usize) {
        self.queued_bytes.fetch_sub(bytes, Ordering::AcqRel);
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.handled = state
            .handled
            .saturating_add(u64::try_from(lines).unwrap_or(u64::MAX));
        self.changed.notify_all();
    }

    fn stopped(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .running = false;
        self.changed.notify_all();
    }

    fn wait_for(&self, target: u64, wait: Duration) -> bool {
        let deadline = Instant::now().checked_add(wait);
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if state.handled >= target {
                return true;
            }
            if !state.running {
                return false;
            }
            let left = match deadline {
                Some(deadline) => match deadline.checked_duration_since(Instant::now()) {
                    Some(left) if !left.is_zero() => left,
                    _ => return false,
                },
                None => Duration::from_hours(1),
            };
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// Marks the writer stopped when its thread ends, a panic included, so a
/// flush does not wait for a thread that is gone.
struct Stopped<'a>(&'a Progress);

impl Drop for Stopped<'_> {
    fn drop(&mut self) {
        self.0.stopped();
    }
}

/// The identity of a file, which a rename-and-recreate changes.
type FileId = (u64, u64);

#[cfg(unix)]
fn file_id(metadata: &std::fs::Metadata) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    Some((metadata.dev(), metadata.ino()))
}

/// Without a file identity every count reads the whole file.
#[cfg(not(unix))]
fn file_id(_metadata: &std::fs::Metadata) -> Option<FileId> {
    None
}

/// The writer thread's state: what it knows of the file.
struct Writer {
    path: PathBuf,
    /// Cap on the complete lines kept; 0 means no cap.
    max_lines: usize,
    /// Complete non-blank lines in the file up to `counted_to`.
    lines: usize,
    /// The offset `lines` counts to, just past a newline.
    counted_to: u64,
    /// The file `counted_to` is an offset into.
    counted_file: Option<FileId>,
    /// Lines this writer appended since the last count.
    appended: usize,
}

impl Writer {
    fn run(mut self, rx: &Receiver<String>, progress: &Progress) {
        let _stopped = Stopped(progress);
        // A log left oversized by an earlier process is bounded before the
        // first new line, so the cap holds right after a restart.
        self.settle();
        let mut batch = Vec::new();
        while let Ok(line) = rx.recv() {
            batch.push(line);
            while batch.len() < BATCH_LINES {
                match rx.try_recv() {
                    Ok(line) => batch.push(line),
                    Err(_) => break,
                }
            }
            self.write_batch(&batch);
            let bytes = batch.iter().map(String::len).sum();
            progress.handled(batch.len(), bytes);
            batch.clear();
        }
    }

    fn settle(&mut self) {
        if self.max_lines == 0 {
            return;
        }
        let Some(lock) = self.lock() else {
            return;
        };
        self.count_and_compact();
        drop(lock);
    }

    fn lock(&self) -> Option<File> {
        lock_log(&self.path)
            .inspect_err(|error| {
                tracing::debug!(%error, path = %self.path.display(), "event log: failed to lock");
            })
            .ok()
    }

    fn write_batch(&mut self, batch: &[String]) {
        let Some(lock) = self.lock() else {
            return;
        };
        match append_lines(&self.path, batch) {
            Ok(()) => self.appended = self.appended.saturating_add(batch.len()),
            Err(error) => {
                tracing::debug!(%error, path = %self.path.display(), "event log append failed");
            }
        }
        if self.max_lines > 0
            && (self.appended >= COUNT_INTERVAL
                || self.lines.saturating_add(self.appended) > self.max_lines)
        {
            self.count_and_compact();
        }
        drop(lock);
    }

    /// Count the file's lines, and compact it when it holds more than the
    /// cap. The caller holds the lock.
    fn count_and_compact(&mut self) {
        if let Err(error) = self.count() {
            tracing::debug!(%error, path = %self.path.display(), "event log: failed to count lines");
            return;
        }
        if self.lines > self.max_lines {
            self.compact();
        }
    }

    /// Bring `lines` up to date: read on from `counted_to` when the file is
    /// the one counted before and has not shrunk, else count it all.
    fn count(&mut self) -> std::io::Result<()> {
        let mut file = File::open(&self.path)?;
        let metadata = file.metadata()?;
        let id = file_id(&metadata);
        let same_file = id.is_some() && id == self.counted_file;
        let (from, counted) = if same_file && metadata.len() >= self.counted_to {
            (self.counted_to, self.lines)
        } else {
            (0, 0)
        };
        let (lines, end) = count_complete_lines(&mut file, from)?;
        self.lines = counted.saturating_add(lines);
        self.counted_to = end;
        self.counted_file = id;
        self.appended = 0;
        Ok(())
    }

    /// Keep the newest half of the cap, so a busy writer does not rewrite
    /// the whole log on every line after the first compaction. The caller
    /// holds the lock.
    fn compact(&mut self) {
        let content = match std::fs::read_to_string(&self.path) {
            Ok(content) => content,
            Err(error) => {
                tracing::debug!(%error, "event log compact: failed to read");
                return;
            }
        };
        let lines = complete_jsonl_lines(&content);
        if lines.len() <= self.max_lines {
            return;
        }
        let retain = (self.max_lines / 2).max(1);
        let kept = lines[lines.len() - retain..].join("\n") + "\n";
        // A sibling temp file renamed over the log: a reader sees the old
        // file or the new one, never half of one.
        let tmp_path = self.path.with_extension("jsonl.tmp");
        if let Err(error) = std::fs::write(&tmp_path, &kept) {
            tracing::debug!(%error, "event log compact: failed to write tmp");
            return;
        }
        if let Err(error) = std::fs::rename(&tmp_path, &self.path) {
            tracing::debug!(%error, "event log compact: failed to rename");
            let _ = std::fs::remove_file(&tmp_path);
            return;
        }
        self.lines = retain;
        self.counted_to = u64::try_from(kept.len()).unwrap_or(u64::MAX);
        self.counted_file = std::fs::metadata(&self.path)
            .ok()
            .as_ref()
            .and_then(file_id);
        self.appended = 0;
        tracing::debug!(
            retained = retain,
            dropped = lines.len().saturating_sub(retain),
            "event log compacted"
        );
    }
}

/// Append `lines` to the log at `path`, opened by path, each with its
/// newline, after redacting the process's secrets from it, as the runner's
/// own event log writer does (`roko_fs::log_rotation`): an agent's output can
/// quote a key, and under `roko serve` this is the writer that keeps
/// `.roko/events.jsonl` (bug-a9788a).
fn append_lines(path: &Path, lines: &[String]) -> std::io::Result<()> {
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    let mut out = BufWriter::with_capacity(64 * 1024, file);
    for line in lines {
        out.write_all(roko_core::obs::scrub_secrets_in_jsonl(line).as_bytes())?;
        out.write_all(b"\n")?;
    }
    out.flush()
}

/// Hold the sibling advisory lock that runner JSONL appenders and log
/// rotation take. Keeping it on a separate inode makes it survive a
/// rename-and-recreate of the log.
fn lock_log(path: &Path) -> std::io::Result<File> {
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path.with_extension("jsonl.lock"))?;
    lock.lock_exclusive()?;
    Ok(lock)
}

/// The complete non-blank lines of `file` from offset `from`, and the offset
/// just past the last newline (`from` when there is none). A last line with
/// no newline yet is not counted: its writer has not finished it.
fn count_complete_lines(file: &mut File, from: u64) -> std::io::Result<(usize, u64)> {
    file.seek(SeekFrom::Start(from))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let (mut lines, mut offset, mut end) = (0usize, from, from);
    let mut blank = true;
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        for &byte in chunk {
            offset += 1;
            if byte == b'\n' {
                if !blank {
                    lines += 1;
                }
                blank = true;
                end = offset;
            } else if !byte.is_ascii_whitespace() {
                blank = false;
            }
        }
        let read = chunk.len();
        reader.consume(read);
    }
    Ok((lines, end))
}

/// The complete non-blank JSONL records of `content`, without their line
/// endings. A last record with no newline is left out.
pub(crate) fn complete_jsonl_lines(content: &str) -> Vec<&str> {
    content
        .split_inclusive('\n')
        .filter_map(|record| record.strip_suffix('\n'))
        .map(|record| record.strip_suffix('\r').unwrap_or(record))
        .filter(|record| !record.trim().is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(index: usize) -> String {
        format!("{{\"line\":{index}}}")
    }

    fn lines_of(path: &Path) -> Vec<String> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn hold_lock(path: &Path) -> File {
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path.with_extension("jsonl.lock"))
            .expect("the lock file");
        lock.lock_exclusive().expect("hold the lock");
        lock
    }

    /// Appending never waits, even while another writer holds the lock; a
    /// line that does not fit in the queue is dropped and counted, and the
    /// lines that fit reach the file in order once the lock is free.
    #[test]
    fn a_full_queue_drops_lines_instead_of_waiting() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("events.jsonl");
        let held = hold_lock(&path);
        // Room for three of the ten lines.
        let log = EventLog::open_with_queue(&path, 0, 3 * line(0).len()).expect("open the log");
        let started = Instant::now();
        for index in 0..10 {
            log.append(line(index));
        }
        assert!(started.elapsed() < Duration::from_secs(1), "append waited");
        assert_eq!(log.dropped(), 7);
        assert!(
            !log.flush(Duration::from_millis(50)),
            "nothing is written while the lock is held"
        );

        drop(held);
        assert!(log.flush(Duration::from_secs(5)));
        assert_eq!(lines_of(&path), [line(0), line(1), line(2)]);
    }

    /// Lines from many threads land whole, one per line, and a flush covers
    /// every line queued before it.
    #[test]
    fn flush_covers_every_line_queued_before_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("events.jsonl");
        let log = EventLog::open(&path, 0).expect("open the log");
        let threads: Vec<_> = (0..4)
            .map(|thread| {
                let log = log.clone();
                std::thread::spawn(move || {
                    for index in 0..250 {
                        log.append(line(thread * 1000 + index));
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().expect("an appending thread");
        }
        assert!(log.flush(Duration::from_secs(5)));
        let written = lines_of(&path);
        assert_eq!(written.len(), 1000);
        assert!(
            written
                .iter()
                .all(|line| serde_json::from_str::<serde_json::Value>(line).is_ok())
        );
    }

    /// Dropping the last handle writes the queued lines first.
    #[test]
    fn dropping_the_last_handle_writes_the_queued_lines() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("events.jsonl");
        let log = EventLog::open(&path, 0).expect("open the log");
        for index in 0..100 {
            log.append(line(index));
        }
        drop(log);
        assert_eq!(lines_of(&path).len(), 100);
    }

    /// The count reads on from where it stopped while the file is the same
    /// one, and counts a replaced file afresh; lines another writer appended
    /// count too, and a last line with no newline does not.
    #[test]
    fn the_count_follows_appends_and_replacements() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("events.jsonl");
        std::fs::write(&path, "{\"a\":1}\n\n{\"a\":2}\n{\"partial\":").expect("seed the log");
        let mut writer = Writer {
            path: path.clone(),
            max_lines: 100,
            lines: 0,
            counted_to: 0,
            counted_file: None,
            appended: 0,
        };
        writer.count().expect("count");
        assert_eq!(writer.lines, 2);
        assert_eq!(writer.counted_to, 17, "just past the second record");

        // Another writer finishes the partial line and adds one.
        let mut file = OpenOptions::new().append(true).open(&path).expect("open");
        file.write_all(b"3}\n{\"a\":4}\n").expect("append");
        drop(file);
        writer.count().expect("count");
        assert_eq!(writer.lines, 4);

        // A rotation renames the log away and starts a new one.
        std::fs::rename(&path, dir.path().join("events.old.jsonl")).expect("rotate");
        std::fs::write(&path, "{\"b\":1}\n").expect("the new log");
        writer.count().expect("count");
        assert_eq!(writer.lines, 1);
    }

    /// Over its cap the log keeps the newest half, whole lines only, and
    /// counts on from there.
    #[test]
    fn a_log_over_its_cap_keeps_its_newest_half() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("events.jsonl");
        let log = EventLog::open(&path, 10).expect("open the log");
        for index in 0..11 {
            log.append(line(index));
        }
        assert!(log.flush(Duration::from_secs(5)));
        let kept = lines_of(&path);
        assert!(kept.len() <= 10, "{kept:?}");
        assert_eq!(kept.last(), Some(&line(10)));
        assert!(kept.contains(&line(6)), "{kept:?}");
    }
}
