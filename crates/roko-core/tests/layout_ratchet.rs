//! A ratchet on hand-built `.roko/` paths (find-43c77f).
//!
//! `roko_core::layout::RokoLayout` is roko's one catalog of workspace paths:
//! when a file under `.roko/` moves, its accessor changes in one place, and
//! no reader is left looking where a writer stopped writing. A path built by
//! hand (`root.join(".roko").join("learn")`, `workdir.join(".roko/state")`)
//! is a second spelling the next move can miss. This test counts them in
//! each crate's production code and fails when a crate has more than the
//! table below allows, so a new one goes through the catalog instead: use an
//! accessor, or add one to `layout.rs` (named for the file, with a doc line
//! saying who writes it and who reads it).
//!
//! What counts: `.join(".roko")` and `.join(".roko/…")` in a crate's `src/`,
//! outside comments, before the file's `#[cfg(test)]` module, in files that
//! are not test modules themselves (`tests.rs`, `*_tests.rs`, anything under
//! a `tests/` directory); `layout.rs` itself is the catalog and does not
//! count. Lower a crate's entry when its count drops; the table should reach
//! zero as the crates migrate.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// The most hand-built `.roko` joins each crate's production code may hold.
/// A crate not listed may hold none.
const ALLOWED: &[(&str, usize)] = &[
    ("roko-acp", 26),
    ("roko-cli", 101),
    ("roko-compose", 1),
    ("roko-learn", 5),
    ("roko-serve", 39),
];

/// The hand-built path patterns the ratchet counts.
const PATTERNS: &[&str] = &[".join(\".roko\")", ".join(\".roko/"];

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("roko-core sits in crates/")
        .to_path_buf()
}

/// Whether `relative` (a path under a crate's `src/`) is a test module file.
fn is_test_file(relative: &Path) -> bool {
    let stem = relative
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    let in_tests_dir = relative
        .parent()
        .is_some_and(|parent| parent.components().any(|part| part.as_os_str() == "tests"));
    in_tests_dir || matches!(stem, "tests" | "test") || stem.ends_with("_tests")
}

/// Whether `line` is a `#[cfg(...)]` attribute whose predicate names `test`
/// (`#[cfg(test)]`, `#[cfg(all(test, unix))]`), quoted values aside.
fn is_test_cfg(line: &str) -> bool {
    let Some(predicate) = line.trim().strip_prefix("#[cfg(") else {
        return false;
    };
    let unquoted: String = predicate.split('"').step_by(2).collect();
    unquoted
        .split(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .any(|word| word == "test")
}

/// The lines of `source` before its test module (a `mod` under a `cfg` that
/// names `test`).
fn production_lines(source: &str) -> Vec<&str> {
    let lines: Vec<&str> = source.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        if !is_test_cfg(line) {
            continue;
        }
        let next = lines[index + 1..]
            .iter()
            .find(|line| !line.trim().is_empty() && !line.trim_start().starts_with("#["));
        let is_module = next.is_some_and(|next| {
            let item = next.trim_start();
            let item = item
                .strip_prefix("pub(crate) ")
                .or_else(|| item.strip_prefix("pub(super) "))
                .or_else(|| item.strip_prefix("pub "))
                .unwrap_or(item);
            item.starts_with("mod ")
        });
        if is_module {
            return lines[..index].to_vec();
        }
    }
    lines
}

/// Hand-built `.roko` joins in one file's production code.
fn count_in(source: &str) -> usize {
    production_lines(source)
        .iter()
        .filter(|line| !line.trim_start().starts_with("//"))
        .map(|line| {
            PATTERNS
                .iter()
                .map(|pattern| line.matches(pattern).count())
                .sum::<usize>()
        })
        .sum()
}

fn rust_files(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

/// Each crate's count of hand-built `.roko` joins, and where they are.
fn counts() -> BTreeMap<String, (usize, Vec<String>)> {
    let mut counts = BTreeMap::new();
    let Ok(crates) = fs::read_dir(crates_dir()) else {
        return counts;
    };
    for krate in crates.flatten() {
        let src = krate.path().join("src");
        if !src.is_dir() {
            continue;
        }
        let name = krate.file_name().to_string_lossy().into_owned();
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();
        let mut total = 0;
        let mut sites = Vec::new();
        for file in files {
            let relative = file.strip_prefix(&src).expect("under src").to_path_buf();
            if (name == "roko-core" && relative == Path::new("layout.rs"))
                || is_test_file(&relative)
            {
                continue;
            }
            let Ok(source) = fs::read_to_string(&file) else {
                continue;
            };
            let count = count_in(&source);
            if count > 0 {
                total += count;
                sites.push(format!("{} ({count})", relative.display()));
            }
        }
        if total > 0 {
            counts.insert(name, (total, sites));
        }
    }
    counts
}

#[test]
fn roko_dir_joins_do_not_grow() {
    let allowed: BTreeMap<&str, usize> = ALLOWED.iter().copied().collect();
    let mut grown = Vec::new();
    let mut shrunk = Vec::new();
    for (krate, (count, sites)) in counts() {
        let limit = allowed.get(krate.as_str()).copied().unwrap_or(0);
        if count > limit {
            grown.push(format!(
                "{krate}: {count} hand-built .roko joins, {limit} allowed: {}",
                sites.join(", ")
            ));
        } else if count < limit {
            shrunk.push(format!("{krate}: {count} (table: {limit})"));
        }
    }
    if !shrunk.is_empty() {
        eprintln!(
            "layout ratchet: lower these entries in ALLOWED: {}",
            shrunk.join("; ")
        );
    }
    assert!(
        grown.is_empty(),
        "build .roko paths through roko_core::layout::RokoLayout (add an accessor to layout.rs \
         when a file has none) instead of joining \".roko\" by hand:\n{}",
        grown.join("\n")
    );
}

/// What the ratchet counts, and what it leaves out.
#[test]
fn the_ratchet_counts_production_joins_only() {
    let source = "fn a(root: &Path) -> PathBuf {\n    root.join(\".roko\").join(\"learn\")\n}\n\
                  // root.join(\".roko\") in a comment\n\
                  fn b(root: &Path) -> PathBuf { root.join(\".roko/state\") }\n\
                  #[cfg(test)]\nmod tests {\n    fn c() { root.join(\".roko\"); }\n}\n";
    assert_eq!(count_in(source), 2);
    let unix_tests = source.replace("#[cfg(test)]", "#[cfg(all(test, unix))]");
    assert_eq!(count_in(&unix_tests), 2);
    let feature = source.replace("#[cfg(test)]", "#[cfg(feature = \"test-utils\")]");
    assert_eq!(
        count_in(&feature),
        3,
        "a feature named test-... is not a test module"
    );
    assert!(is_test_file(Path::new("tui/app/tests.rs")));
    assert!(is_test_file(Path::new("main_tests.rs")));
    assert!(is_test_file(Path::new("routes/tests/plans.rs")));
    assert!(!is_test_file(Path::new("graph_checkpoint.rs")));
}
