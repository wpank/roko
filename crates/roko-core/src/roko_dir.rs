//! The security of roko's workspace directory, `.roko`.
//!
//! roko keeps its event logs and per-run event indexes under `.roko`, and
//! opens them without following a symbolic link and only in a directory no
//! other user can change (`roko_fs::run_index`, `roko_runtime::JsonlLogger`).
//! This module owns that directory's security: the code that creates `.roko`
//! creates it here, and those opens judge their directories here, so a
//! `.roko` made anywhere else is made private, or refused, where it matters.
//!
//! # Invariant
//!
//! `.roko`, and each per-run index directory in it (`events-by-run/`,
//! `runtime-events-by-run/`), is a real directory owned by the effective user
//! that neither its group nor the world can write. Three rules keep it:
//!
//! - **Create private.** [`create_dir_all`] creates a missing `.roko`, and
//!   every directory it creates inside `.roko`, with mode 0700 whatever the
//!   umask. The code that creates `.roko` calls it in place of
//!   [`std::fs::create_dir_all`].
//! - **Tighten roko's own.** A directory named `.roko`, or inside one, that
//!   the user owns but its group or the world can write is set to 0700, and
//!   one warning names it and its old mode: [`create_dir_all`] does this for
//!   `.roko`, [`open_dir`] and [`open_dir_at`] for the directory they open.
//!   This is the `.roko` that `mkdir -p` or [`std::fs::create_dir_all`] makes
//!   0775 under umask 002, Ubuntu's default for a user with their own group,
//!   whichever code made it.
//! - **Refuse the rest.** [`open_dir`] and [`open_dir_at`] refuse a symbolic
//!   link, a directory another user owns, and a directory outside `.roko`
//!   that others can write, with an error that names the path and the fix.
//!   [`check_file`] judges a file opened in such a directory.
//!
//! [`create_dir_all`] never fails because it cannot make `.roko` private: a
//! `.roko` that another user owns, that is a symbolic link, or whose file
//! system ignores modes stays as it is, and only the opens refuse it.
//!
//! Tightening rather than refusing is the decision of 2026-11-19 (bug-02f151):
//! `.roko` is roko's own directory, and the opens cannot use one that others
//! can write, so tightening it breaks no setup that works. roko changes the
//! mode of `.roko`, and of what lies inside it, only: never of a directory
//! that a log's path merely names.
//!
//! The module is in roko-core because roko-fs and roko-runtime both judge
//! `.roko`, and roko-runtime is below roko-fs in the crate layers.

use std::ffi::OsStr;
use std::io;
use std::path::Path;

#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::os::fd::OwnedFd;

/// The name of roko's workspace directory.
const ROKO_DIR_NAME: &str = ".roko";

/// The `.roko` directory that `path` is or lies inside: its innermost
/// component named `.roko`.
fn roko_root(path: &Path) -> Option<&Path> {
    path.ancestors()
        .find(|ancestor| ancestor.file_name() == Some(OsStr::new(ROKO_DIR_NAME)))
}

/// Create `dir` and every missing directory above it, as
/// [`std::fs::create_dir_all`] does, keeping the module's invariant.
///
/// When `dir` is `.roko` or lies inside it, a missing `.roko` and every
/// directory made inside it get mode 0700 whatever the umask, and an existing
/// `.roko` that the user owns but others can write is tightened to 0700. The
/// directories above `.roko`, and a `dir` outside any `.roko`, are created as
/// [`std::fs::create_dir_all`] creates them.
///
/// # Errors
///
/// The error of creating a directory, as [`std::fs::create_dir_all`] returns
/// it. A `.roko` that this cannot make private is not an error: the secure
/// opens refuse it (see the module docs).
pub fn create_dir_all(dir: &Path) -> io::Result<()> {
    let Some(root) = roko_root(dir) else {
        return std::fs::create_dir_all(dir);
    };
    make_private(root)?;
    private_dir_builder(true).create(dir)
}

/// A [`std::fs::DirBuilder`] that makes directories with mode 0700.
fn private_dir_builder(recursive: bool) -> std::fs::DirBuilder {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(recursive);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}

/// Create `.roko` at `root` with mode 0700, or tighten it when the user owns
/// it and others can write it. A `.roko` this cannot change is left alone.
fn make_private(root: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(root) {
        Ok(metadata) => {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            tighten_if_shared(root, &metadata);
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            let _ = metadata;
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if let Some(parent) = root.parent() {
                std::fs::create_dir_all(parent)?;
            }
            match private_dir_builder(false).create(root) {
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
                _ => Ok(()),
            }
        }
        Err(error) => Err(error),
    }
}

/// Tighten `root` when `metadata` (not following a link) shows a directory
/// of the user that others can write. Anything else, and a failure, is left
/// to the secure opens to refuse.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn tighten_if_shared(root: &Path, metadata: &std::fs::Metadata) {
    use std::os::unix::fs::MetadataExt as _;
    let shared = metadata.is_dir()
        && metadata.mode() & 0o022 != 0
        && metadata.uid() == rustix::process::geteuid().as_raw();
    if shared && let Ok(fd) = open_no_follow(root) {
        let _ = judge(&fd, root);
    }
}

/// Open the directory `dir` for roko's secure opens, without following a
/// symbolic link at its last component, and judge it (see the module docs).
///
/// # Errors
///
/// [`io::ErrorKind::NotFound`] when `dir` does not exist;
/// [`io::ErrorKind::PermissionDenied`], naming the path and the fix, when
/// another user owns it or it lies outside `.roko` and others can write it;
/// the error of opening it otherwise, naming the path.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn open_dir(dir: &Path) -> io::Result<OwnedFd> {
    let fd = open_no_follow(dir)?;
    judge(&fd, dir)?;
    Ok(fd)
}

/// [`open_dir`] for the entry `name` of the directory `parent`, which was
/// opened at `parent_path`, creating it with mode 0700 first when `create`
/// is set and it is missing. Opening it relative to `parent` keeps it inside
/// the directory already judged, whatever happens to `parent_path`.
///
/// # Errors
///
/// As [`open_dir`]; with `create`, also the error of creating it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn open_dir_at(
    parent: &OwnedFd,
    parent_path: &Path,
    name: &OsStr,
    create: bool,
) -> io::Result<OwnedFd> {
    let dir = parent_path.join(name);
    if create {
        match rustix::fs::mkdirat(parent, name, rustix::fs::Mode::RWXU) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => {}
            Err(errno) => return Err(open_error(errno, &dir)),
        }
    }
    let fd = rustix::fs::openat(parent, name, directory_flags(), rustix::fs::Mode::empty())
        .map_err(|errno| open_error(errno, &dir))?;
    judge(&fd, &dir)?;
    Ok(fd)
}

/// Check the file `fd`, opened without following a link in a directory
/// [`open_dir`] or [`open_dir_at`] opened: a regular file with a single link,
/// owned by the user, that neither its group nor the world can write. Files
/// are never tightened: roko creates its own with mode 0600.
///
/// # Errors
///
/// [`io::ErrorKind::PermissionDenied`], naming `path`, when it is not such a
/// file; the error of reading its status otherwise.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn check_file(fd: &OwnedFd, path: &Path) -> io::Result<()> {
    let stat = rustix::fs::fstat(fd)?;
    if rustix::fs::FileType::from_raw_mode(stat.st_mode) != rustix::fs::FileType::RegularFile
        || stat.st_uid as u32 != rustix::process::geteuid().as_raw()
        || stat.st_nlink != 1
        || (stat.st_mode as u32) & 0o022 != 0
    {
        return Err(refusal(format!(
            "{} must be a single-link, user-owned regular file without group/world write access",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn directory_flags() -> rustix::fs::OFlags {
    rustix::fs::OFlags::RDONLY
        | rustix::fs::OFlags::DIRECTORY
        | rustix::fs::OFlags::NOFOLLOW
        | rustix::fs::OFlags::CLOEXEC
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn open_no_follow(dir: &Path) -> io::Result<OwnedFd> {
    rustix::fs::open(dir, directory_flags(), rustix::fs::Mode::empty())
        .map_err(|errno| open_error(errno, dir))
}

/// Judge the directory `fd`, opened at `dir`: refuse it when another user
/// owns it; when its group or the world can write it, tighten it to 0700 if
/// it is `.roko` or lies inside it, and refuse it otherwise.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn judge(fd: &OwnedFd, dir: &Path) -> io::Result<()> {
    let user = rustix::process::geteuid().as_raw();
    let stat = rustix::fs::fstat(fd)?;
    let owner = stat.st_uid as u32;
    if owner != user {
        return Err(refusal(format!(
            "{path} belongs to uid {owner}, not to uid {user} that roko runs as, and roko keeps its \
             logs only in a directory of its own user: run roko as uid {owner}, or give the \
             directory to uid {user} with `sudo chown -R {user} {path}`",
            path = dir.display(),
        )));
    }
    let mode = (stat.st_mode as u32) & 0o7777;
    if mode & 0o022 == 0 {
        return Ok(());
    }
    if roko_root(dir).is_none() {
        return Err(refusal(format!(
            "{path} can be written by other users (mode {mode:04o}), and roko keeps its logs only \
             in a directory no one else can change: `chmod go-w {path}`",
            path = dir.display(),
        )));
    }
    rustix::fs::fchmod(fd, rustix::fs::Mode::RWXU).map_err(|errno| {
        let error = io::Error::from(errno);
        io::Error::new(
            error.kind(),
            format!("make {} private (0700): {error}", dir.display()),
        )
    })?;
    let tightened = (rustix::fs::fstat(fd)?.st_mode as u32) & 0o7777;
    if tightened & 0o022 != 0 {
        return Err(refusal(format!(
            "{path} stays writable by other users (mode {tightened:04o}) after roko set it to \
             0700: its file system ignores modes, and roko keeps its logs only in a directory no \
             one else can change",
            path = dir.display(),
        )));
    }
    tracing::warn!(
        path = %dir.display(),
        "made {} private (mode 0700): it was mode {mode:04o}, writable by other users",
        dir.display()
    );
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn refusal(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

/// The error of opening or creating the directory `dir`, naming it. A link,
/// or a file where a directory should be, gets the fix.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn open_error(errno: rustix::io::Errno, dir: &Path) -> io::Error {
    let error = io::Error::from(errno);
    let message = if matches!(errno, rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR) {
        format!(
            "{} is a symbolic link or not a directory ({error}), and roko opens its logs without \
             following links: make it a real directory",
            dir.display()
        )
    } else {
        format!("{}: {error}", dir.display())
    };
    io::Error::new(error.kind(), message)
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    }

    fn set_mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// A workspace directory with mode 0775, as `mkdir` makes one under
    /// umask 002.
    fn shared_workspace() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("project");
        std::fs::create_dir(&workspace).unwrap();
        set_mode(&workspace, 0o775);
        (tmp, workspace)
    }

    #[test]
    fn roko_root_is_the_innermost_roko_component() {
        assert_eq!(
            roko_root(Path::new("/home/u/.roko/ws/p/.roko/events-by-run")),
            Some(Path::new("/home/u/.roko/ws/p/.roko"))
        );
        assert_eq!(
            roko_root(Path::new(".roko/state")),
            Some(Path::new(".roko"))
        );
        assert_eq!(roko_root(Path::new("/p/plans/x")), None);
        assert_eq!(roko_root(Path::new("/p/not.roko")), None);
    }

    #[test]
    fn create_dir_all_makes_roko_and_what_it_creates_inside_private() {
        let (_tmp, workspace) = shared_workspace();
        let graph = workspace.join(".roko/state/graph");

        create_dir_all(&graph).unwrap();

        assert_eq!(mode(&workspace.join(".roko")), 0o700);
        assert_eq!(mode(&workspace.join(".roko/state")), 0o700);
        assert_eq!(mode(&graph), 0o700);
        // The project above `.roko` is the user's.
        assert_eq!(mode(&workspace), 0o775);
    }

    #[test]
    fn create_dir_all_tightens_a_shared_roko() {
        let (_tmp, workspace) = shared_workspace();
        let roko = workspace.join(".roko");
        std::fs::create_dir_all(roko.join("learn")).unwrap();
        set_mode(&roko, 0o775);
        set_mode(&roko.join("learn"), 0o775);

        create_dir_all(&roko.join("learn")).unwrap();

        assert_eq!(mode(&roko), 0o700);
        // Only `.roko` itself: what is inside it already is left as it is.
        assert_eq!(mode(&roko.join("learn")), 0o775);
    }

    #[test]
    fn create_dir_all_leaves_directories_outside_roko_alone() {
        let (_tmp, workspace) = shared_workspace();
        let nested = workspace.join("plans/p1");

        create_dir_all(&nested).unwrap();

        assert!(nested.is_dir());
        assert_eq!(mode(&workspace), 0o775);
    }

    #[test]
    fn create_dir_all_does_not_refuse_a_roko_it_cannot_make_private() {
        let (_tmp, workspace) = shared_workspace();
        let elsewhere = workspace.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        set_mode(&elsewhere, 0o775);
        std::os::unix::fs::symlink(&elsewhere, workspace.join(".roko")).unwrap();

        create_dir_all(&workspace.join(".roko/state")).unwrap();

        assert!(elsewhere.join("state").is_dir());
        assert_eq!(mode(&elsewhere), 0o775);
        assert!(open_dir(&workspace.join(".roko")).is_err());
    }

    #[test]
    fn create_dir_all_fails_as_std_does_where_a_file_is_in_the_way() {
        let (_tmp, workspace) = shared_workspace();
        std::fs::write(workspace.join(".roko"), b"").unwrap();

        assert!(create_dir_all(&workspace.join(".roko")).is_err());
        assert!(create_dir_all(&workspace.join(".roko/state")).is_err());
    }

    #[test]
    fn open_dir_tightens_a_shared_directory_inside_roko() {
        let (_tmp, workspace) = shared_workspace();
        let roko = workspace.join(".roko");
        let index = roko.join("events-by-run");
        std::fs::create_dir_all(&index).unwrap();
        set_mode(&roko, 0o777);
        set_mode(&index, 0o775);

        let root = open_dir(&roko).unwrap();
        open_dir_at(&root, &roko, OsStr::new("events-by-run"), false).unwrap();

        assert_eq!(mode(&roko), 0o700);
        assert_eq!(mode(&index), 0o700);
    }

    #[test]
    fn open_dir_at_creates_a_missing_directory_private() {
        let (_tmp, workspace) = shared_workspace();
        let roko = workspace.join(".roko");
        create_dir_all(&roko).unwrap();

        let root = open_dir(&roko).unwrap();
        open_dir_at(&root, &roko, OsStr::new("runtime-events-by-run"), true).unwrap();
        let missing = open_dir_at(&root, &roko, OsStr::new("absent"), false)
            .expect_err("not created without create");

        assert_eq!(mode(&roko.join("runtime-events-by-run")), 0o700);
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        assert!(missing.to_string().contains("absent"), "{missing}");
    }

    #[test]
    fn open_dir_refuses_a_shared_directory_outside_roko() {
        let (_tmp, workspace) = shared_workspace();

        let error = open_dir(&workspace).expect_err("a shared directory outside .roko");

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        let message = error.to_string();
        assert!(
            message.contains(&workspace.display().to_string()),
            "{message}"
        );
        assert!(message.contains("chmod go-w"), "{message}");
        assert_eq!(mode(&workspace), 0o775);
    }

    #[test]
    fn open_dir_refuses_a_symbolic_link() {
        let (_tmp, workspace) = shared_workspace();
        let real = workspace.join("real");
        create_dir_all(&real).unwrap();
        set_mode(&real, 0o700);
        std::os::unix::fs::symlink(&real, workspace.join(".roko")).unwrap();

        let error = open_dir(&workspace.join(".roko")).expect_err("a link");

        assert!(error.to_string().contains("symbolic link"), "{error}");
    }

    #[test]
    fn open_dir_refuses_a_directory_of_another_user() {
        if rustix::process::geteuid().is_root() {
            return;
        }
        // `/` belongs to root.
        let error = open_dir(Path::new("/")).expect_err("root's directory");

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        let message = error.to_string();
        assert!(message.contains("uid 0"), "{message}");
        assert!(message.contains("sudo chown -R"), "{message}");
    }

    #[test]
    fn check_file_refuses_a_shared_or_linked_file() {
        let (_tmp, workspace) = shared_workspace();
        let roko = workspace.join(".roko");
        create_dir_all(&roko).unwrap();
        let open = |path: &Path| -> OwnedFd {
            rustix::fs::open(
                path,
                rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW,
                rustix::fs::Mode::empty(),
            )
            .unwrap()
        };
        let private = roko.join("private.jsonl");
        std::fs::write(&private, b"").unwrap();
        set_mode(&private, 0o600);
        assert!(check_file(&open(&private), &private).is_ok());

        set_mode(&private, 0o664);
        let error = check_file(&open(&private), &private).expect_err("a shared file");
        assert!(error.to_string().contains("private.jsonl"), "{error}");

        set_mode(&private, 0o600);
        std::fs::hard_link(&private, roko.join("second-link.jsonl")).unwrap();
        assert!(check_file(&open(&private), &private).is_err());
    }
}
