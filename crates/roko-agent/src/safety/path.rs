//! The dispatcher's worktree path policy (§36.46).
//!
//! [`SafetyLayer`](super::SafetyLayer) and the sandbox check a file tool's
//! path argument here before its handler runs. The resolution is roko-std's
//! ([`roko_std::tool::builtin::sandbox::resolve_path`]): the same function
//! the file tools call in their own check
//! ([`require_within_worktree`](roko_std::tool::builtin::sandbox::require_within_worktree)),
//! so the dispatcher and the handler judge the same file, and a symlink,
//! live or dangling, is judged by where it points. Its module docs give the
//! algorithm and what it leaves open.
//!
//! What this module adds is the policy: [`PathPolicy::prevent_escapes`]
//! (on by default) refuses a path that resolves outside the worktree;
//! provider key files, roko config files that hold a secret and the audit
//! vault are refused whatever the policy.

use std::path::{Path, PathBuf};

use roko_core::tool::ToolError;
use roko_std::tool::builtin::sandbox::resolve_path;

// ─── Types ────────────────────────────────────────────────────────────────

/// Outcome of validating a path argument against a worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalPath {
    /// The path with every symlink resolved: the file a tool reaches.
    /// Inside the worktree when [`PathPolicy::prevent_escapes`] is `true`.
    pub absolute: PathBuf,
    /// [`Self::absolute`] relative to the resolved worktree root (no leading
    /// `/` and no `..`), or the absolute path when it escapes and escapes
    /// are allowed.
    pub relative: PathBuf,
}

/// How strictly a path argument is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathPolicy {
    /// If `true`, the resolved path must live inside the resolved worktree
    /// root. Default: `true`.
    pub prevent_escapes: bool,
}

impl Default for PathPolicy {
    fn default() -> Self {
        Self {
            prevent_escapes: true,
        }
    }
}

// ─── Public API ───────────────────────────────────────────────────────────

/// Resolve `arg_path` under `worktree` and check it against `policy`.
///
/// # Errors
///
/// - [`ToolError::KeyFileBlocked`] when the path, as given or resolved, is a
///   provider key file or a roko config file that holds a secret, whatever
///   the policy; [`ToolError::PermissionDenied`] for the audit vault or a
///   symlink loop.
/// - [`ToolError::PathOutsideWorktree`] when `prevent_escapes` is set and the
///   resolved path sits outside the resolved worktree.
pub fn canonicalize_with_policy(
    worktree: &Path,
    arg_path: &str,
    policy: &PathPolicy,
) -> Result<CanonicalPath, ToolError> {
    let path = resolve_path(worktree, arg_path)?;
    path.refuse_secret()?;
    let relative = match path.within(worktree) {
        Ok(relative) => relative,
        Err(escape) if policy.prevent_escapes => return Err(escape),
        Err(_) => path.physical.clone(),
    };
    Ok(CanonicalPath {
        absolute: path.physical,
        relative,
    })
}

/// Returns `true` iff `candidate`, with symlinks resolved, sits under
/// `worktree`. Useful for post-hoc audits (e.g. "did this tool invocation
/// produce an artifact inside the sandbox?"); a symlink loop is outside.
#[must_use]
pub fn is_within_worktree(worktree: &Path, candidate: &Path) -> bool {
    resolve_path(worktree, candidate).is_ok_and(|path| path.within(worktree).is_ok())
}

/// The file `arg_path` names, as a file tool opens it: joined to
/// `worktree` when relative, `.` and `..` folded lexically (as roko's file
/// tools fold them), then symlinks resolved as far as the path exists.
///
/// Two path arguments name the same file when their resolved forms are
/// equal, however each was spelled (`./a.rs`, `src/../a.rs`, an absolute
/// path, a symlink). `RequireToolBeforeEdit` compares a read with an edit
/// this way (gap-78cf31). Nothing is refused here: whether a path may be
/// used is [`canonicalize_with_policy`]'s question. A path in a symlink loop
/// resolves to its lexical form.
pub(crate) fn resolve_file(worktree: &Path, arg_path: &str) -> PathBuf {
    resolve_path(worktree, arg_path).map_or_else(
        |_| {
            let candidate = Path::new(arg_path);
            if candidate.is_absolute() {
                candidate.to_path_buf()
            } else {
                worktree.join(candidate)
            }
        },
        |path| path.physical,
    )
}

// ─── Tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// Create a temp dir and canonicalize its path so comparisons match
    /// the symlink-resolved form returned by the policy (macOS puts
    /// tempdirs under `/var` which is a symlink to `/private/var`).
    fn tempdir() -> (TempDir, PathBuf) {
        let dir = TempDir::new().expect("create tempdir");
        let canonical = dir.path().canonicalize().expect("canonicalize tempdir");
        (dir, canonical)
    }

    /// The resolved absolute path of `arg` under `root`, default policy.
    fn canonicalize_under(root: &Path, arg: &str) -> Result<PathBuf, ToolError> {
        canonicalize_with_policy(root, arg, &PathPolicy::default()).map(|path| path.absolute)
    }

    #[test]
    fn accepts_simple_relative_path() {
        let (_dir, root) = tempdir();
        std::fs::write(root.join("a.txt"), b"hi").expect("write");
        let got = canonicalize_under(&root, "a.txt").expect("ok");
        assert_eq!(got, root.join("a.txt"));
    }

    #[test]
    fn accepts_nested_relative_path() {
        let (_dir, root) = tempdir();
        std::fs::create_dir_all(root.join("a/b")).expect("mkdir");
        std::fs::write(root.join("a/b/c.txt"), b"hi").expect("write");
        let got = canonicalize_under(&root, "a/b/c.txt").expect("ok");
        assert_eq!(got, root.join("a").join("b").join("c.txt"));
    }

    #[test]
    fn rejects_parent_escape() {
        let (_dir, root) = tempdir();
        let err = canonicalize_under(&root, "../../etc/passwd").expect_err("escape");
        assert!(
            matches!(err, ToolError::PathOutsideWorktree(_)),
            "expected PathOutsideWorktree, got {err:?}"
        );
    }

    #[test]
    fn rejects_absolute_path_outside() {
        let (_dir, root) = tempdir();
        let err = canonicalize_under(&root, "/etc/passwd").expect_err("escape");
        assert!(
            matches!(err, ToolError::PathOutsideWorktree(_)),
            "expected PathOutsideWorktree, got {err:?}"
        );
    }

    #[test]
    fn accepts_absolute_path_inside_worktree() {
        let (_dir, root) = tempdir();
        std::fs::write(root.join("inside.txt"), b"hi").expect("write");
        let abs = root.join("inside.txt");
        let abs_str = abs.to_str().expect("utf8");
        let got = canonicalize_under(&root, abs_str).expect("ok");
        assert_eq!(got, abs);
    }

    #[test]
    fn canonical_path_has_stripped_relative_form() {
        let (_dir, root) = tempdir();
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        std::fs::write(root.join("src/lib.rs"), b"hi").expect("write");
        let got =
            canonicalize_with_policy(&root, "src/lib.rs", &PathPolicy::default()).expect("ok");
        assert_eq!(got.absolute, root.join("src").join("lib.rs"));
        assert_eq!(got.relative, PathBuf::from("src").join("lib.rs"));
        assert!(!got.relative.is_absolute());
    }

    #[test]
    fn is_within_worktree_true_for_inside_path() {
        let (_dir, root) = tempdir();
        std::fs::create_dir_all(root.join("nested")).expect("mkdir");
        let candidate = root.join("nested");
        assert!(is_within_worktree(&root, &candidate));
    }

    #[test]
    fn is_within_worktree_false_for_outside_path() {
        let (_dir, root) = tempdir();
        let outside = Path::new("/etc");
        assert!(!is_within_worktree(&root, outside));
    }

    #[test]
    fn is_within_worktree_false_for_sibling_dir() {
        let (_parent_guard, _) = tempdir();
        let (_a_guard, a) = tempdir();
        let (_b_guard, b) = tempdir();
        // Two distinct temp dirs — b is not within a.
        assert_ne!(a, b);
        assert!(!is_within_worktree(&a, &b));
    }

    #[test]
    fn prevent_escapes_false_allows_escape() {
        let (_dir, root) = tempdir();
        let policy = PathPolicy {
            prevent_escapes: false,
        };
        // `../outside.txt` would normally escape — with the policy
        // disabled we get a `CanonicalPath` back.
        let got =
            canonicalize_with_policy(&root, "../outside.txt", &policy).expect("escape allowed");
        assert!(got.absolute.ends_with("outside.txt"));
    }

    /// A symlink inside the worktree to a file inside it is followed: the
    /// result is its target, which is what a tool reads or writes.
    #[cfg(unix)]
    #[test]
    fn a_symlink_inside_the_worktree_resolves_to_its_target() {
        use std::os::unix::fs::symlink;
        let (_dir, root) = tempdir();
        std::fs::create_dir_all(root.join("real")).expect("mkdir");
        std::fs::write(root.join("real/file.txt"), b"hi").expect("write");
        symlink(root.join("real"), root.join("dir_link")).expect("symlink");
        symlink("real/file.txt", root.join("link.txt")).expect("symlink");

        for arg in ["dir_link/file.txt", "link.txt"] {
            let got = canonicalize_with_policy(&root, arg, &PathPolicy::default()).expect("inside");
            assert_eq!(got.absolute, root.join("real").join("file.txt"), "{arg}");
            assert_eq!(
                got.relative,
                PathBuf::from("real").join("file.txt"),
                "{arg}"
            );
        }
        // A new file under a linked directory resolves under its target.
        let got = canonicalize_under(&root, "dir_link/new.txt").expect("inside");
        assert_eq!(got, root.join("real").join("new.txt"));
    }

    /// A symlink loop cannot be resolved, so it is refused.
    #[cfg(unix)]
    #[test]
    fn a_symlink_loop_is_refused() {
        use std::os::unix::fs::symlink;
        let (_dir, root) = tempdir();
        symlink("b", root.join("a")).expect("symlink");
        symlink("a", root.join("b")).expect("symlink");
        let err = canonicalize_under(&root, "a/x.txt").expect_err("loop");
        assert!(matches!(err, ToolError::PermissionDenied(_)), "{err:?}");
        assert!(!is_within_worktree(&root, &root.join("a")));
    }

    #[test]
    fn nonexistent_leaf_canonicalizes_via_parent() {
        let (_dir, root) = tempdir();
        // File doesn't exist yet — write_file would do this.
        let got = canonicalize_under(&root, "doesnotexist.txt").expect("ok");
        assert_eq!(got, root.join("doesnotexist.txt"));
    }

    #[test]
    fn nonexistent_nested_leaf_canonicalizes_via_existing_ancestor() {
        let (_dir, root) = tempdir();
        std::fs::create_dir_all(root.join("sub")).expect("mkdir");
        let got = canonicalize_under(&root, "sub/new.txt").expect("ok");
        assert_eq!(got, root.join("sub").join("new.txt"));
    }

    #[test]
    fn path_policy_denies_provider_key_files() {
        let (_dir, root) = tempdir();
        std::fs::create_dir_all(root.join(".roko")).expect("mkdir");
        std::fs::write(root.join(".roko/.env"), b"OPENAI_API_KEY=sk-test-not-real").expect("write");
        std::fs::write(root.join(".roko/state.json"), b"{}").expect("write");
        let loose = PathPolicy {
            prevent_escapes: false,
        };

        for policy in [PathPolicy::default(), loose] {
            // The operator's checkout is the default worktree, so its key
            // files are inside it.
            for arg in [".roko/.env", ".roko/secrets.toml", "sub/../.roko/.env"] {
                let err = canonicalize_with_policy(&root, arg, &policy).expect_err("key file");
                assert!(
                    matches!(err, ToolError::KeyFileBlocked(_)),
                    "{arg}: expected KeyFileBlocked, got {err:?}"
                );
            }
            canonicalize_with_policy(&root, ".roko/state.json", &policy)
                .expect("the rest of .roko stays readable");
        }

        // The key files of another .roko directory, such as ~/.roko, even
        // when escapes are allowed, but not the rest of it. The check only
        // resolves the path; it never opens the file.
        let (_home_guard, home) = tempdir();
        for (name, is_key) in [
            (".env", true),
            ("credentials.json", true),
            ("config.toml", true),
            ("daemon.log", false),
        ] {
            let path = home.join(".roko").join(name);
            let arg = path.to_str().expect("utf8 path");
            let result = canonicalize_with_policy(&root, arg, &loose);
            assert_eq!(
                matches!(result, Err(ToolError::KeyFileBlocked(_))),
                is_key,
                "{arg}: {result:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn path_policy_denies_a_symlink_to_a_key_file() {
        use std::os::unix::fs::symlink;
        let (_dir, root) = tempdir();
        std::fs::create_dir_all(root.join(".roko")).expect("mkdir");
        std::fs::write(root.join(".roko/secrets.toml"), b"[llm]").expect("write");
        symlink(root.join(".roko/secrets.toml"), root.join("notes.txt")).expect("symlink");

        let err = canonicalize_under(&root, "notes.txt").expect_err("resolves to a key file");
        assert!(matches!(err, ToolError::KeyFileBlocked(_)), "{err:?}");
    }

    /// A dangling symlink is judged by where it points, not by its own
    /// name: `gone -> <outside>/missing` is an escape although `gone`
    /// itself sits in the worktree, and so is a chain through it.
    #[cfg(unix)]
    #[test]
    fn a_dangling_symlink_out_of_the_worktree_is_an_escape() {
        use std::os::unix::fs::symlink;
        let (_dir, root) = tempdir();
        let (_out, outside) = tempdir();
        symlink(outside.join("missing"), root.join("gone")).expect("symlink");
        symlink(outside.join("missing-dir"), root.join("gone-dir")).expect("symlink");
        symlink("gone", root.join("chain")).expect("symlink");

        for arg in ["gone", "gone-dir/new.txt", "chain"] {
            let err = canonicalize_with_policy(&root, arg, &PathPolicy::default())
                .expect_err("dangling escape");
            assert!(
                matches!(err, ToolError::PathOutsideWorktree(ref p) if p.starts_with(&outside)),
                "{arg}: expected PathOutsideWorktree under {}, got {err:?}",
                outside.display()
            );
        }

        // A dangling link to a key file is refused as one.
        std::fs::create_dir(root.join(".roko")).expect("mkdir");
        symlink(".roko/.env", root.join("notes.txt")).expect("symlink");
        let err = canonicalize_with_policy(&root, "notes.txt", &PathPolicy::default())
            .expect_err("key file");
        assert!(matches!(err, ToolError::KeyFileBlocked(_)), "{err:?}");
    }

    #[test]
    fn default_policy_prevents_escapes() {
        assert!(PathPolicy::default().prevent_escapes);
    }

    #[test]
    fn canonical_path_debug_includes_both_fields() {
        let got = CanonicalPath {
            absolute: PathBuf::from("/tmp/wt/a.txt"),
            relative: PathBuf::from("a.txt"),
        };
        let dbg = format!("{got:?}");
        assert!(dbg.contains("absolute"));
        assert!(dbg.contains("relative"));
    }
}
