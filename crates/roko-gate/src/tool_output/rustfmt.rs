//! rustfmt's `cargo fmt --check` output: a `Diff in <path>:<line>:` header
//! (older rustfmt: `Diff in <path> at line <n>:`) per hunk of a file it would
//! change.

use std::collections::BTreeSet;
use std::path::Path;

/// The files a `cargo fmt --check` `output` shows a diff of.
///
/// They are read from its `Diff in <path>:<line>:` and older `Diff in <path>
/// at line <n>:` headers, relative to `workdir` when inside it. rustfmt names
/// each file by its canonical path, so the headers are read with
/// [`super::relative_to`].
#[must_use]
pub fn diff_paths(output: &str, workdir: &Path) -> BTreeSet<String> {
    output
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("Diff in "))
        .map(|rest| {
            let rest = rest.trim_end().trim_end_matches(':');
            let path = match rest.split_once(" at line ") {
                Some((path, _)) => path,
                None => rest
                    .rsplit_once(':')
                    .filter(|(_, line)| line.chars().all(|c| c.is_ascii_digit()))
                    .map_or(rest, |(path, _)| path),
            };
            super::relative_to(Path::new(path), workdir).map_or_else(
                || path.to_string(),
                |relative| relative.to_string_lossy().into_owned(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both header forms name a file; a path in the tree is made relative to
    /// it, and one outside it stays as printed.
    #[test]
    fn diff_headers_name_the_files_relative_to_the_tree() {
        let root = Path::new("/work/tree");
        let output = "Diff in /work/tree/crates/beta/src/lib.rs:32:\n     }\n-\n }\n\
                      Diff in /work/tree/crates/beta/src/old.rs at line 4:\n\
                      Diff in /elsewhere/src/x.rs:1:\n";
        assert_eq!(
            diff_paths(output, root),
            BTreeSet::from([
                "/elsewhere/src/x.rs".to_string(),
                "crates/beta/src/lib.rs".to_string(),
                "crates/beta/src/old.rs".to_string(),
            ])
        );
        assert!(diff_paths("error: rustfmt is not installed\n", root).is_empty());
    }
}
