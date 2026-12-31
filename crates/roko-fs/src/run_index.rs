//! Safe filesystem names for per-run append-only indexes.
//!
//! Run identifiers are never interpolated into paths. The validated identifier
//! is hashed and the digest is used as the only variable path component. This
//! keeps the writer and read-only HTTP surfaces in agreement without exposing
//! identifiers in directory listings or permitting traversal.
//!
//! An index is opened without following a link, in directories that
//! [`roko_core::roko_dir`] judges: the global log's directory (`.roko`) and
//! the index directory beside it.

use std::fmt::Write as _;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Maximum accepted UTF-8 byte length for a run or task identifier.
pub const MAX_SCOPED_ID_BYTES: usize = 128;

/// Validate an identifier used to select run-scoped observability data.
///
/// IDs are deliberately narrower than a general filesystem segment. Existing
/// UUID, slug, plan, and task identifiers fit this grammar; control characters,
/// whitespace, separators, and shell punctuation do not.
pub fn validate_scoped_id(value: &str) -> Result<(), &'static str> {
    if value.is_empty() {
        return Err("must not be empty");
    }
    if value.len() > MAX_SCOPED_ID_BYTES {
        return Err("is too long");
    }
    if !value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
    {
        return Err("contains unsupported characters");
    }
    if value == "." || value == ".." || value.contains("..") {
        return Err("contains a traversal marker");
    }
    Ok(())
}

/// Resolve the per-run JSONL index beside a global JSONL log.
///
/// For `.roko/events.jsonl`, this returns
/// `.roko/events-by-run/<sha256(run_id)>.jsonl`. The same rule maps
/// `runtime-events.jsonl` to `runtime-events-by-run/`.
pub fn run_index_path(global_log: &Path, run_id: &str) -> Result<PathBuf, &'static str> {
    validate_scoped_id(run_id)?;

    let directory = run_index_dir(global_log)?;
    let digest = Sha256::digest(run_id.as_bytes());
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut encoded, "{byte:02x}");
    }

    Ok(directory.join(format!("{encoded}.jsonl")))
}

/// The directory of the per-run indexes beside a global JSONL log:
/// `.roko/events-by-run/` for `.roko/events.jsonl`.
pub fn run_index_dir(global_log: &Path) -> Result<PathBuf, &'static str> {
    let stem = global_log
        .file_stem()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .ok_or("global log has no UTF-8 file stem")?;
    let parent = global_log.parent().ok_or("global log has no parent")?;
    Ok(parent.join(format!("{stem}-by-run")))
}

/// Open a derived run index for append without following a replaced directory
/// or file symlink. The global log's parent must already be a real directory.
pub fn open_run_index_append(global_log: &Path, run_id: &str) -> io::Result<(PathBuf, File)> {
    let path = run_index_path(global_log, run_id).map_err(io::Error::other)?;
    let file = open_index_file(global_log, &path, true)?;
    Ok((path, file))
}

/// Open an existing derived run index without following directory/file
/// symlinks. `NotFound` remains distinguishable to callers.
pub fn open_existing_run_index(path: &Path) -> io::Result<File> {
    let index_dir = path
        .parent()
        .ok_or_else(|| io::Error::other("run index has no parent"))?;
    let global_parent = index_dir
        .parent()
        .ok_or_else(|| io::Error::other("run index directory has no parent"))?;
    open_index_file(&global_parent.join("index-source.jsonl"), path, false)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn open_index_file(global_log: &Path, path: &Path, create: bool) -> io::Result<File> {
    let global_parent = global_log
        .parent()
        .ok_or_else(|| io::Error::other("global log has no parent"))?;
    let index_dir = path
        .parent()
        .ok_or_else(|| io::Error::other("run index has no parent"))?;
    if index_dir.parent() != Some(global_parent) {
        return Err(io::Error::other("run index is not beside its global log"));
    }
    let directory_name = index_dir
        .file_name()
        .ok_or_else(|| io::Error::other("run index directory has no name"))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::other("run index has no filename"))?;
    let root_fd = roko_core::roko_dir::open_dir(global_parent)?;
    let index_fd =
        roko_core::roko_dir::open_dir_at(&root_fd, global_parent, directory_name, create)?;
    let flags = if create {
        rustix::fs::OFlags::WRONLY
            | rustix::fs::OFlags::CREATE
            | rustix::fs::OFlags::APPEND
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::CLOEXEC
    } else {
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC
    };
    let fd = rustix::fs::openat(
        &index_fd,
        file_name,
        flags,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
    )
    .map_err(io::Error::from)?;
    roko_core::roko_dir::check_file(&fd, path)?;
    Ok(File::from(fd))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn open_index_file(_global_log: &Path, path: &Path, create: bool) -> io::Result<File> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("run index has no parent"))?;
    if create {
        match std::fs::create_dir(parent) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    let metadata = std::fs::symlink_metadata(parent)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(io::Error::other(
            "run index parent must be a real directory",
        ));
    }
    if let Ok(metadata) = std::fs::symlink_metadata(path)
        && (metadata.file_type().is_symlink() || !metadata.is_file())
    {
        return Err(io::Error::other("run index must be a real regular file"));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(!create).create(create).append(create);
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("run index must be a regular file"));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_uses_digest_not_identifier() {
        let path =
            run_index_path(Path::new("/tmp/.roko/events.jsonl"), "run-123").expect("valid path");
        assert_eq!(
            path.parent().and_then(Path::file_name),
            Some("events-by-run".as_ref())
        );
        assert!(!path.to_string_lossy().contains("run-123"));
        assert_eq!(
            path.extension().and_then(|value| value.to_str()),
            Some("jsonl")
        );
    }

    #[test]
    fn rejects_unsafe_or_unbounded_ids() {
        for value in ["", "../escape", "a/b", "a b", "line\nbreak"] {
            assert!(validate_scoped_id(value).is_err(), "accepted {value:?}");
        }
        assert!(validate_scoped_id(&"a".repeat(MAX_SCOPED_ID_BYTES + 1)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn append_rejects_symlinked_index_directory_and_file() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let global = root.path().join("events.jsonl");
        std::fs::write(&global, b"").unwrap();
        symlink(outside.path(), root.path().join("events-by-run")).unwrap();
        assert!(open_run_index_append(&global, "run-1").is_err());

        std::fs::remove_file(root.path().join("events-by-run")).unwrap();
        std::fs::create_dir(root.path().join("events-by-run")).unwrap();
        let path = run_index_path(&global, "run-1").unwrap();
        let outside_file = outside.path().join("outside.jsonl");
        std::fs::write(&outside_file, b"keep").unwrap();
        symlink(&outside_file, &path).unwrap();
        assert!(open_run_index_append(&global, "run-1").is_err());
        assert_eq!(std::fs::read(&outside_file).unwrap(), b"keep");
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// bug-02f151: under umask 002 `create_dir_all` makes `.roko` and an
    /// index directory 0775. The writer makes both private and appends;
    /// it does not refuse roko's own directory.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn append_tightens_a_shared_roko_dir() {
        use std::io::Write as _;
        let workspace = tempfile::tempdir().unwrap();
        let roko = workspace.path().join(".roko");
        std::fs::create_dir_all(roko.join("events-by-run")).unwrap();
        set_mode(&roko, 0o775);
        set_mode(&roko.join("events-by-run"), 0o775);
        let global = roko.join("events.jsonl");

        let (path, mut file) = open_run_index_append(&global, "run-1").expect("append");
        file.write_all(b"{}\n").unwrap();

        assert_eq!(mode_of(&roko), 0o700);
        assert_eq!(mode_of(&roko.join("events-by-run")), 0o700);
        assert_eq!(std::fs::read(path).unwrap(), b"{}\n");
    }

    /// bug-02f151: serve's reader makes a shared `.roko` private too, so a
    /// run indexed before it was tightened is still found.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn reader_tightens_a_shared_roko_dir() {
        use std::io::Read as _;
        let workspace = tempfile::tempdir().unwrap();
        let roko = workspace.path().join(".roko");
        let global = roko.join("events.jsonl");
        std::fs::create_dir(&roko).unwrap();
        let (path, mut file) = open_run_index_append(&global, "run-1").expect("append");
        std::io::Write::write_all(&mut file, b"{}\n").unwrap();
        set_mode(&roko, 0o775);
        set_mode(path.parent().unwrap(), 0o777);

        let mut text = String::new();
        open_existing_run_index(&path)
            .expect("the index")
            .read_to_string(&mut text)
            .unwrap();

        assert_eq!(text, "{}\n");
        assert_eq!(mode_of(&roko), 0o700);
        assert_eq!(mode_of(path.parent().unwrap()), 0o700);
    }

    /// roko changes the mode of its own directory only: a shared directory
    /// that is not `.roko` is refused, and left as it was.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn append_refuses_a_shared_directory_outside_roko() {
        let workspace = tempfile::tempdir().unwrap();
        let logs = workspace.path().join("logs");
        std::fs::create_dir(&logs).unwrap();
        set_mode(&logs, 0o775);

        let error = open_run_index_append(&logs.join("events.jsonl"), "run-1")
            .expect_err("a shared directory outside .roko");

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(mode_of(&logs), 0o775);
    }
}
