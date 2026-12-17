//! The workspace's commands: its status and health, and its checkout's git
//! state. A view never writes (bug-399240): the git reads here leave
//! `.git/index` as it is.

use std::path::Path;

use super::{end_line, push_shell_output, shell_output, shell_output_in};
use crate::chat_inline::scrollback::Scrollback;
use crate::chat_inline::types::ChatSession;
use crate::inline::styled;
use crate::inline::symbols;
use crate::tui::Theme;

/// `/git`'s `git status --short` in `dir`. `--no-optional-locks` keeps git
/// from writing back the stat data it refreshes, a write under `index.lock`
/// that can fail the person's own git command (bug-2b0db2).
fn git_status_short(dir: &Path) -> String {
    shell_output_in(dir, "git", &["--no-optional-locks", "status", "--short"])
}

/// `/diff`'s `git diff --stat` in `dir`, which never writes `.git/index`
/// either: `git diff` ignores `--no-optional-locks`, and
/// `diff.autoRefreshIndex=false` stops its refresh. A `--stat` diff still
/// shows only files whose content changed.
fn git_diff_stat(dir: &Path) -> String {
    shell_output_in(
        dir,
        "git",
        &[
            "-c",
            "diff.autoRefreshIndex=false",
            "diff",
            "--stat",
            "--color=never",
        ],
    )
}

/// `/changes`: the files in `dir` whose content differs from the last
/// commit, one per line with the lines it adds and deletes (`binary` for a
/// binary file). It never writes `.git/index` (bug-6a3ff4):
/// `diff.autoRefreshIndex=false` stops the stat refresh `git diff` would
/// write back, and a `--numstat` diff compares contents, so a file whose
/// time alone moved is not listed, as a `--name-status` diff would list it
/// once the refresh is off. Lines that are not numstat rows, such as git's
/// error when `dir` is no repository, are passed on as they are.
fn git_changes(dir: &Path) -> String {
    let numstat = shell_output_in(
        dir,
        "git",
        &[
            "-c",
            "diff.autoRefreshIndex=false",
            "diff",
            "--numstat",
            "HEAD",
        ],
    );
    numstat
        .lines()
        .map(|line| match line.splitn(3, '\t').collect::<Vec<_>>()[..] {
            ["-", "-", path] => format!("{path}  binary"),
            [added, deleted, path] => format!("{path}  +{added} -{deleted}"),
            _ => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `/status`: whether the workspace is initialized, its branch and what its
/// logs hold.
pub(super) fn status(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let has_roko = Path::new(".roko").exists();
    let signal_count = std::fs::read_to_string(".roko/engrams.jsonl")
        .map(|s| s.lines().count())
        .unwrap_or(0);
    let episode_count = std::fs::read_to_string(".roko/episodes.jsonl")
        .map(|s| s.lines().count())
        .unwrap_or(0);
    let plan_count = std::fs::read_dir(".roko/plans")
        .map(|d| d.count())
        .unwrap_or(0);
    let branch = shell_output("git", &["branch", "--show-current"]);
    term.push_lines(&[
        styled::section_start(theme, "status", "", None),
        styled::continuation(
            theme,
            ".roko",
            if has_roko { "initialized" } else { "not found" },
            None,
        ),
        styled::continuation(theme, "branch", branch.trim(), None),
        styled::continuation(theme, "signals", &signal_count.to_string(), None),
        styled::continuation(theme, "episodes", &episode_count.to_string(), None),
        styled::section_end(theme, "plans", &plan_count.to_string()),
    ])
}

/// `/doctor`: the workspace's config, workspace, git and credential checks.
pub(super) fn doctor(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    use roko_execution::diagnostics::{
        DiagnosticCheckId, DiagnosticRequest, DiagnosticService, DiagnosticSeverity,
    };

    let selected = [
        DiagnosticCheckId::Config,
        DiagnosticCheckId::Workspace,
        DiagnosticCheckId::Git,
        DiagnosticCheckId::Credentials,
    ]
    .into_iter()
    .collect();

    let report = DiagnosticService::run(&DiagnosticRequest {
        workdir: std::env::current_dir().unwrap_or_default(),
        selected,
        profile: None,
        allow_repairs: false,
    });

    let mut lines = vec![styled::section_start(
        theme,
        "doctor",
        "workspace health",
        None,
    )];
    for finding in &report.findings {
        let icon = match finding.severity {
            DiagnosticSeverity::Info => symbols::PASS,
            DiagnosticSeverity::Warning => symbols::WARN,
            DiagnosticSeverity::Error => symbols::FAIL,
        };
        let label = format!("{}: {}", finding.check_id, finding.message);
        lines.push(styled::continuation(theme, icon, &label, None));
    }
    lines.push(end_line(theme));
    term.push_lines(&lines)
}

/// `/diff`: the checkout's diff, as a stat.
pub(super) fn diff(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let output = git_diff_stat(Path::new("."));
    if output.trim().is_empty() {
        return term.push_lines(&[styled::continuation(theme, "diff", "no changes", None)]);
    }
    push_shell_output(term, theme, "diff", &output, 30)
}

/// `/git`: the checkout's status.
pub(super) fn git_status(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let output = git_status_short(Path::new("."));
    if output.trim().is_empty() {
        return term.push_lines(&[styled::continuation(
            theme,
            "git",
            "clean working tree",
            None,
        )]);
    }
    push_shell_output(term, theme, "git", &output, 25)
}

/// `/log [n]`: the last `n` commits (5).
pub(super) fn log(
    arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let n = arg.parse::<usize>().unwrap_or(5);
    let output = shell_output("git", &["log", &format!("-{n}"), "--oneline", "--decorate"]);
    push_shell_output(term, theme, "log", &output, n + 1)
}

/// `/branch`: the checkout's branches.
pub(super) fn branch(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let output = shell_output("git", &["branch", "-v", "--color=never"]);
    push_shell_output(term, theme, "branch", &output, 15)
}

/// `/changes`: the files changed since the last commit.
pub(super) fn changes(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let output = git_changes(Path::new("."));
    if output.trim().is_empty() {
        return term.push_lines(&[styled::continuation(
            theme,
            "changes",
            "no changes since last commit",
            None,
        )]);
    }
    push_shell_output(term, theme, "changes", &output, 30)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A checkout whose index holds stale stat data for its two committed
    /// files, `README.md` and `roko.toml`: their times moved and their bytes
    /// did not. A plain `git status` or `git diff` refreshes that stat data
    /// and writes it back to `.git/index` under `index.lock`.
    #[cfg(unix)]
    fn stale_checkout() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(args)
                .current_dir(repo)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .env_remove("GIT_OPTIONAL_LOCKS")
                .status()
                .expect("run git");
            assert!(status.success(), "git {args:?} failed");
        };
        git(&["init", "-q"]);
        for file in ["README.md", "roko.toml"] {
            std::fs::write(repo.join(file), "x = 1\n").expect("write");
        }
        git(&["add", "README.md", "roko.toml"]);
        git(&["commit", "-q", "-m", "init"]);
        for file in ["README.md", "roko.toml"] {
            std::fs::File::options()
                .write(true)
                .open(repo.join(file))
                .expect("open")
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
                .expect("set its time");
        }
        dir
    }

    /// `.git/index`'s bytes, inode and time: a rewrite changes at least one.
    #[cfg(unix)]
    fn index_state(repo: &Path) -> (Vec<u8>, u64, std::time::SystemTime) {
        use std::os::unix::fs::MetadataExt;

        let index = repo.join(".git/index");
        let metadata = std::fs::metadata(&index).expect("index metadata");
        (
            std::fs::read(&index).expect("read index"),
            metadata.ino(),
            metadata.modified().expect("index time"),
        )
    }

    /// bug-2b0db2: chat's git reads, `/git`, `/diff`, `/changes` and the chat
    /// host's roko.toml check, only read the person's checkout (bug-399240's
    /// rule, a view never writes). Each read of a [`stale_checkout`] sees a
    /// clean tree, and `.git/index` keeps its bytes, its inode and its time.
    #[cfg(unix)]
    #[test]
    fn chat_git_reads_write_nothing() {
        let reads: [(&str, fn(&Path) -> String); 4] = [
            ("/git", git_status_short),
            ("/diff", git_diff_stat),
            ("/changes", git_changes),
            ("roko_toml_uncommitted", |repo| {
                crate::chat_host::roko_toml_uncommitted(repo).to_string()
            }),
        ];
        let mut writers = Vec::new();
        for (read, run) in reads {
            let dir = stale_checkout();
            let before = index_state(dir.path());
            let output = run(dir.path());
            assert!(
                output.trim().is_empty() || output == "false",
                "{read}: {output}"
            );
            if before != index_state(dir.path()) {
                writers.push(read);
            }
        }
        assert!(writers.is_empty(), "these rewrote .git/index: {writers:?}");
    }

    /// bug-6a3ff4: `/changes` on a checkout with stale stat data leaves
    /// `.git/index` as it was, and names the file whose content changed but
    /// not the one whose time alone moved.
    #[cfg(unix)]
    #[test]
    fn chat_changes_writes_nothing() {
        let dir = stale_checkout();
        std::fs::write(dir.path().join("roko.toml"), "x = 2\n").expect("change roko.toml");
        let before = index_state(dir.path());
        let output = git_changes(dir.path());
        assert_eq!(
            before,
            index_state(dir.path()),
            "/changes rewrote .git/index"
        );
        assert!(output.contains("roko.toml"), "{output}");
        assert!(!output.contains("README.md"), "{output}");
    }
}
