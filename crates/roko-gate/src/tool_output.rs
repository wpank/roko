//! Reading what build and test tools print (find-03b24a).
//!
//! A check's verdict, its retry feedback, the conductor's advice and the
//! sibling blame all read the same tool output: libtest's summaries and
//! failed tests, rustc's diagnostics, rustfmt's diff headers, pytest's and
//! unittest's summaries, and where a compiler, linter or test runner
//! reported an error. Each format is read here, once, so a fix to one reader
//! reaches every caller and one output cannot be judged passed by one path
//! and failed by another.
//!
//! - [`libtest`]: `cargo test`'s summary lines, counts and failed tests
//!   (`roko_core::libtest`, re-exported: the crates below roko-gate read
//!   libtest through it as well);
//! - [`test_counts`]: the passed, failed and ignored counts of a run of any
//!   build system's test runner;
//! - [`python`]: unittest's and pytest's summaries and failed tests;
//! - [`rustc`]: the compiler's diagnostics, from cargo's JSON messages or its
//!   human-readable text;
//! - [`rustfmt`]: the files a `cargo fmt --check` shows a diff of;
//! - [`locations`]: where in which file a tool reported an error;
//! - [`relative_to`]: a path a tool printed, made relative to the working
//!   tree, through symlinks.
//!
//! The readers are pure: they take the text a tool printed and return what it
//! says, and never run a tool themselves.

use std::path::{Path, PathBuf};

pub use roko_core::libtest;
pub mod locations;
pub mod python;
pub mod rustc;
pub mod rustfmt;
pub mod test_counts;

/// The absolute `path` relative to the working tree `root`, when it lies
/// inside it.
///
/// A tool names a file by its directory as the operating system
/// resolved it, which is canonical (rustfmt prints `/private/var/...` for
/// macOS's `/var/...`), so a tree reached through a symlink is a prefix of
/// what it prints only in its canonical form (bug-c049fb). The two are
/// compared as given, then with `root` canonical, then both canonical, which
/// needs `path` to exist. `None` for a path outside `root`, and for a
/// relative one: that is relative to the directory the tool ran in, which
/// only the caller knows.
#[must_use]
pub fn relative_to(path: &Path, root: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    if let Ok(relative) = path.strip_prefix(root) {
        return Some(relative.to_path_buf());
    }
    let root = root.canonicalize().ok()?;
    if let Ok(relative) = path.strip_prefix(&root) {
        return Some(relative.to_path_buf());
    }
    let path = path.canonicalize().ok()?;
    path.strip_prefix(&root).ok().map(Path::to_path_buf)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A directory `real` in `temp` and a symlink `link` to it, which is
    /// returned.
    fn linked_dir(temp: &Path) -> PathBuf {
        std::fs::create_dir(temp.join("real")).expect("a directory");
        std::os::unix::fs::symlink("real", temp.join("link")).expect("a symlink to it");
        temp.join("link")
    }

    /// [`relative_to`] finds a path in the tree whichever side names it
    /// through the symlink; a relative path, or one outside the tree, is not
    /// in it.
    #[test]
    fn relative_to_compares_canonical_paths_through_a_symlink() {
        let temp = tempfile::tempdir().expect("tempdir");
        let linked = linked_dir(temp.path());
        std::fs::create_dir(linked.join("src")).expect("a directory");
        std::fs::write(linked.join("src/lib.rs"), "").expect("a file");
        std::fs::write(temp.path().join("outside.rs"), "").expect("a file outside");
        let canonical = linked.canonicalize().expect("the canonical tree");
        let lib = Some(PathBuf::from("src/lib.rs"));

        assert_eq!(relative_to(&linked.join("src/lib.rs"), &linked), lib);
        assert_eq!(relative_to(&canonical.join("src/lib.rs"), &linked), lib);
        assert_eq!(relative_to(&linked.join("src/lib.rs"), &canonical), lib);
        assert_eq!(relative_to(Path::new("src/lib.rs"), &linked), None);
        assert_eq!(relative_to(&temp.path().join("outside.rs"), &linked), None);
    }
}
