//! Atomic file replacement and JSONL appends: the one implementation every
//! crate writes through.
//!
//! # Atomic writes
//!
//! [`atomic_write_bytes`] is roko's way to replace a file so that a reader
//! sees either the old contents or the new, never a mix, even across a crash
//! or power loss. [`atomic_write_json`], [`atomic_write_owner_only`] and
//! [`atomic_write_bytes_async`] are thin wrappers over it, and roko-fs
//! re-exports them (`roko_fs::atomic`). It lives here rather than in roko-fs
//! because roko-core's own writers (the secrets file, the recipe store) need
//! it, and roko-fs depends on roko-core.
//!
//! Crash-durability contract (backlog #36 verification, 2026-09-03), in this
//! order:
//!   1. create the parent directory (`create_dir_all`);
//!   2. exclusively create a unique sibling staging file (`create_new`, named
//!      `<target>.tmp.<pid>.<sequence>`; mode `0600` for
//!      [`atomic_write_owner_only`] on Unix);
//!   3. `write_all` the payload and `sync_all` the staging file;
//!   4. close it and `rename` it over the target (atomic on one POSIX
//!      filesystem, which a sibling guarantees);
//!   5. `sync_all` the parent directory (Unix only, [`sync_dir`]), so the
//!      rename itself survives a power loss.
//!
//! On Apple targets a plain `fsync` leaves the data in the drive's cache;
//! `fcntl(F_FULLFSYNC)` flushes it. Rust's std already issues
//! `F_FULLFSYNC` for both `File::sync_all` and `File::sync_data` there
//! (`library/std/src/sys/fs/unix.rs`, `fsync` and `datasync`, in the
//! toolchain `rust-toolchain.toml` pins), so no roko writer issues it
//! itself (bug-4026d8).
//!
//! The staging name is unique per call and created exclusively, so two
//! writers of one target, threads or processes, never share staging state:
//! neither can truncate the other's half-written file or rename it into
//! place. On an error before the rename only this call's staging file is
//! removed; the target and any older debris (a crashed writer's, possibly
//! with a reused pid) are left alone for their owner to deal with.
//!
//! # JSONL appends
//!
//! JSONL appenders write each row with [`append_jsonl`], [`append_jsonl_line`]
//! or [`write_jsonl_line`]: the row and its newline in one write, so rows
//! appended at once never interleave.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

/// Atomically replace the file at `path` with `data`, durably (see the
/// [module docs](self) for the exact contract). Parent directories are
/// created if they don't exist.
///
/// # Errors
///
/// Any error creating the directory or the staging file, writing or syncing
/// it, renaming it over `path`, or syncing the parent directory.
pub fn atomic_write_bytes(path: &Path, data: &[u8]) -> io::Result<()> {
    replace_file(path, data, StagingMode::Default)
}

/// [`atomic_write_bytes`] for a file only its owner may read or write: the
/// staging file, and so the published file, is created with mode `0600` on
/// Unix (the process umask can only narrow it). Elsewhere it is
/// [`atomic_write_bytes`].
///
/// # Errors
///
/// As [`atomic_write_bytes`].
pub fn atomic_write_owner_only(path: &Path, data: &[u8]) -> io::Result<()> {
    replace_file(path, data, StagingMode::OwnerOnly)
}

/// Atomically replace the file at `path` with `value` as pretty-printed
/// JSON ([`atomic_write_bytes`]).
///
/// # Errors
///
/// An [`io::ErrorKind::InvalidData`] error if `value` cannot be serialized,
/// else as [`atomic_write_bytes`].
pub fn atomic_write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    atomic_write_bytes(path, &json)
}

/// [`atomic_write_bytes`] on the blocking thread pool, for async callers:
/// the file and directory syncs must not stall an async worker thread.
///
/// # Errors
///
/// As [`atomic_write_bytes`], or an error if the blocking task panicked.
pub async fn atomic_write_bytes_async(path: &Path, data: &[u8]) -> io::Result<()> {
    let (path, data) = (path.to_path_buf(), data.to_vec());
    tokio::task::spawn_blocking(move || atomic_write_bytes(&path, &data))
        .await
        .map_err(|error| io::Error::other(format!("atomic write task failed: {error}")))?
}

/// How a staging file is created.
#[derive(Clone, Copy)]
enum StagingMode {
    /// With the process's default permissions.
    Default,
    /// Readable and writable by its owner only (`0600` on Unix).
    OwnerOnly,
}

/// The one atomic-replace implementation behind every public writer here.
fn replace_file(path: &Path, data: &[u8], mode: StagingMode) -> io::Result<()> {
    let parent = parent_dir_for(path);
    std::fs::create_dir_all(parent)?;

    let (staging, mut file) = create_staging_file(path, mode)?;
    if let Err(error) = file.write_all(data).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&staging);
        return Err(error);
    }
    drop(file);

    if let Err(error) = std::fs::rename(&staging, path) {
        let _ = std::fs::remove_file(&staging);
        return Err(error);
    }

    // The file sync made the contents durable; syncing the directory makes
    // the rename durable across a power loss.
    sync_dir(parent)
}

/// The directory `path` is published in: its parent, or `.` for a bare
/// file name.
fn parent_dir_for(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// Exclusively create a fresh staging file beside `path`.
fn create_staging_file(path: &Path, mode: StagingMode) -> io::Result<(PathBuf, std::fs::File)> {
    // Process IDs are reused after a crash, so an owned-looking debris file
    // may already hold the first name. Never truncate it: take the next
    // sequence number instead.
    for _ in 0..64 {
        let staging = staging_path_for(path);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        apply_staging_mode(&mut options, mode);
        match options.open(&staging) {
            Ok(file) => return Ok((staging, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a unique atomic-write staging file",
    ))
}

#[cfg(unix)]
fn apply_staging_mode(options: &mut std::fs::OpenOptions, mode: StagingMode) {
    use std::os::unix::fs::OpenOptionsExt;
    if matches!(mode, StagingMode::OwnerOnly) {
        options.mode(0o600);
    }
}

#[cfg(not(unix))]
fn apply_staging_mode(_options: &mut std::fs::OpenOptions, _mode: StagingMode) {}

/// Process-wide sequence that makes each staging name unique within a
/// process; the pid makes it unique across processes.
static STAGING_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// A unique sibling staging path for `target`:
/// `<target file name>.tmp.<pid>.<sequence>`.
fn staging_path_for(target: &Path) -> PathBuf {
    let sequence = STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let mut name = target
        .file_name()
        .map(OsString::from)
        .unwrap_or_else(|| OsString::from("artifact"));
    name.push(format!(".tmp.{}.{sequence}", std::process::id()));
    target.with_file_name(name)
}

/// Sync directory `dir`, so that the entries created, renamed or removed in
/// it survive a power loss: what step 5 of the [module docs](self) does
/// after the rename, for a caller that renames files itself.
///
/// # Errors
///
/// Any error opening or syncing the directory.
#[cfg(unix)]
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

/// Sync directory `dir`: a no-op where a directory cannot be opened as a
/// file. The data files were synced; such platforms rely on rename's own
/// durability.
///
/// # Errors
///
/// None.
#[cfg(not(unix))]
pub fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

/// Read a file, returning `Ok(None)` for `NotFound` instead of `Err`.
///
/// This eliminates the TOCTOU race in the common pattern:
/// ```ignore
/// if path.exists() {
///     let s = fs::read_to_string(&path)?;
///     // ...
/// }
/// ```
pub fn read_optional(path: &Path) -> io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Async variant of [`read_optional`].
pub async fn read_optional_async(path: &Path) -> io::Result<Option<String>> {
    match tokio::fs::read_to_string(path).await {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Read bytes from a file, returning `Ok(None)` for `NotFound`.
pub fn read_optional_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Write `line`, one JSONL row without its newline, to `writer` together with
/// the newline in a single `write_all`.
///
/// On a file opened for appending, one write keeps the row whole while other
/// writers, in this process or another, append to the same file. `writeln!`
/// on a `File` writes the newline in a second call, so rows appended at once
/// can interleave, and their readers drop them as malformed (bug-8417d9).
pub fn write_jsonl_line(writer: &mut impl Write, line: &str) -> io::Result<()> {
    let mut row = String::with_capacity(line.len() + 1);
    row.push_str(line);
    row.push('\n');
    writer.write_all(row.as_bytes())
}

/// Append `line`, one JSONL row without its newline, to the file at `path`
/// in one write ([`write_jsonl_line`]). The file and its parent directories
/// are created if they don't exist.
///
/// It takes no lock, so it suits a file that nothing rotates. A file that a
/// writer rotates (`roko_fs::log_rotation::append_jsonl_line_sync`, which
/// takes the file's `<file>.lock`) must be appended to under that lock by
/// every writer: a row appended here while a rotation renames the file lands
/// in the archive. `.roko/learn/costs.jsonl` has one appender for this
/// reason, roko-learn's `CostsLog` (bug-cc81ce).
pub fn append_jsonl_line(path: &Path, line: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    write_jsonl_line(&mut file, line)
}

/// Serialize `value` and append it to the file at `path` as one JSONL row
/// ([`append_jsonl_line`]).
///
/// # Errors
///
/// Returns an [`io::ErrorKind::InvalidData`] error if `value` cannot be
/// serialized, and any error creating, opening or writing the file.
pub fn append_jsonl<T: Serialize + ?Sized>(path: &Path, value: &T) -> io::Result<()> {
    let line = serde_json::to_string(value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    append_jsonl_line(path, &line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// The staging files left beside `dir`'s entries.
    fn staging_files(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect()
    }

    #[test]
    fn atomic_write_bytes_creates_file_and_parent_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/b/c/test.txt");
        atomic_write_bytes(&path, b"nested").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "nested");
    }

    #[test]
    fn atomic_write_bytes_overwrites_existing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.txt");
        atomic_write_bytes(&path, b"first").unwrap();
        atomic_write_bytes(&path, b"second").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
        assert!(staging_files(dir.path()).is_empty());
    }

    #[test]
    fn atomic_write_json_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.json");
        let value = serde_json::json!({"key": "value", "num": 42});
        atomic_write_json(&path, &value).unwrap();
        let read_back: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(read_back, value);
        assert!(staging_files(dir.path()).is_empty());
    }

    #[test]
    fn a_bare_relative_target_syncs_the_current_directory() {
        assert_eq!(parent_dir_for(Path::new("state.json")), Path::new("."));
        assert_eq!(
            parent_dir_for(Path::new("nested/state.json")),
            Path::new("nested")
        );
    }

    #[test]
    fn staging_paths_are_unique_siblings() {
        let target = Path::new("/a/b/router.json");
        let first = staging_path_for(target);
        let second = staging_path_for(target);
        assert_eq!(first.parent(), target.parent());
        assert!(
            first
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("router.json.tmp.")
        );
        assert_ne!(first, second);
    }

    /// A crashed writer's staging file, even under this process's pid and
    /// the next sequence number, is left as it was.
    #[test]
    fn atomic_write_leaves_existing_staging_debris_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.bin");
        let sequence = STAGING_SEQUENCE.load(Ordering::Relaxed);
        let debris = path.with_file_name(format!("data.bin.tmp.{}.{sequence}", std::process::id()));
        fs::write(&debris, b"forensic debris").unwrap();

        atomic_write_bytes(&path, b"new state").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"new state");
        assert_eq!(fs::read(&debris).unwrap(), b"forensic debris");
    }

    #[test]
    fn concurrent_writers_never_publish_partial_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = std::sync::Arc::new(dir.path().join("data.bin"));
        let values: Vec<Vec<u8>> = (0_u8..8).map(|byte| vec![byte; 32 * 1024]).collect();
        let writers: Vec<_> = values
            .iter()
            .cloned()
            .map(|value| {
                let path = std::sync::Arc::clone(&path);
                std::thread::spawn(move || atomic_write_bytes(&path, &value))
            })
            .collect();
        for writer in writers {
            writer.join().unwrap().unwrap();
        }
        assert!(values.contains(&fs::read(&*path).unwrap()));
        assert!(staging_files(dir.path()).is_empty());
    }

    /// The published file is the owner's alone, even when it replaces one
    /// that others could read.
    #[cfg(unix)]
    #[test]
    fn atomic_write_owner_only_publishes_a_0600_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.toml");
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

        atomic_write_owner_only(&path, b"new").unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[tokio::test]
    async fn atomic_write_bytes_async_works() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("async_test.txt");
        atomic_write_bytes_async(&path, b"async hello")
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "async hello");
    }

    #[test]
    fn read_optional_returns_none_for_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nonexistent.txt");
        assert_eq!(read_optional(&path).unwrap(), None);
    }

    #[test]
    fn read_optional_returns_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.txt");
        fs::write(&path, "content").unwrap();
        assert_eq!(read_optional(&path).unwrap(), Some("content".to_owned()));
    }

    #[test]
    fn read_optional_bytes_returns_none_for_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nonexistent.bin");
        assert_eq!(read_optional_bytes(&path).unwrap(), None);
    }

    #[tokio::test]
    async fn read_optional_async_returns_none_for_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nonexistent.txt");
        assert_eq!(read_optional_async(&path).await.unwrap(), None);
    }

    /// A writer that records each `write` call it gets.
    struct Writes(Vec<Vec<u8>>);

    impl Write for Writes {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.push(buf.to_vec());
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_jsonl_row_and_its_newline_are_one_write() {
        let mut writes = Writes(Vec::new());
        write_jsonl_line(&mut writes, r#"{"id":1}"#).unwrap();
        assert_eq!(writes.0, [b"{\"id\":1}\n".to_vec()]);
    }

    /// bug-8417d9: rows that threads append to one file at once each land
    /// whole, on a line of their own.
    #[test]
    fn concurrent_jsonl_appends_never_interleave() {
        const WRITERS: u64 = 16;
        const ROWS: u64 = 50;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("learn/rows.jsonl");
        let start = std::sync::Arc::new(std::sync::Barrier::new(WRITERS as usize));
        let writers: Vec<_> = (0..WRITERS)
            .map(|writer| {
                let (path, start) = (path.clone(), std::sync::Arc::clone(&start));
                std::thread::spawn(move || {
                    start.wait();
                    for row in 0..ROWS {
                        let value = serde_json::json!({
                            "writer": writer,
                            "row": row,
                            "pad": "x".repeat(512),
                        });
                        append_jsonl(&path, &value).unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }

        let mut rows: Vec<(u64, u64)> = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| {
                let row: serde_json::Value = serde_json::from_str(line)
                    .unwrap_or_else(|error| panic!("a whole row, not {line:?}: {error}"));
                (
                    row["writer"].as_u64().unwrap(),
                    row["row"].as_u64().unwrap(),
                )
            })
            .collect();
        rows.sort_unstable();
        let expected: Vec<(u64, u64)> = (0..WRITERS)
            .flat_map(|writer| (0..ROWS).map(move |row| (writer, row)))
            .collect();
        assert_eq!(rows, expected);
    }

    #[tokio::test]
    async fn read_optional_async_returns_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.txt");
        tokio::fs::write(&path, "async content").await.unwrap();
        assert_eq!(
            read_optional_async(&path).await.unwrap(),
            Some("async content".to_owned())
        );
    }
}
