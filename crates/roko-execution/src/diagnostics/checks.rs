//! Individual check functions for the shared diagnostic service.
//!
//! Each function corresponds to exactly one [`DiagnosticCheckId`] and returns
//! one or more [`DiagnosticFinding`] values. No check starts an unbounded
//! server/provider process or mutates git/config during `run`.

use super::types::{
    DiagnosticCheckId, DiagnosticFinding, DiagnosticRemediation, DiagnosticSeverity,
};
use std::collections::BTreeMap;
use std::path::Path;

// ── config ───────────────────────────────────────────────────────────────

/// Check whether a config file is present and parseable at the workspace root.
pub fn check_config(workdir: &Path) -> Vec<DiagnosticFinding> {
    let toml_path = workdir.join("roko.toml");
    if !toml_path.exists() {
        // Also check for global config.
        let global = global_config_path();
        if global.as_ref().is_some_and(|p| p.is_file()) {
            return vec![DiagnosticFinding {
                check_id: DiagnosticCheckId::Config,
                code: "config_project_missing".into(),
                severity: DiagnosticSeverity::Warning,
                message: "project roko.toml not found; using global config only".into(),
                remediation: Some(DiagnosticRemediation {
                    summary: "create a project config".into(),
                    command: Some("roko init".into()),
                    mutation_required: true,
                }),
                evidence: evidence([("path", toml_path.display().to_string())]),
            }];
        }
        return vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Config,
            code: "config_missing".into(),
            severity: DiagnosticSeverity::Error,
            message: format!("roko.toml not found at {}", toml_path.display()),
            remediation: Some(DiagnosticRemediation {
                summary: "initialize workspace config".into(),
                command: Some("roko init".into()),
                mutation_required: true,
            }),
            evidence: evidence([("path", toml_path.display().to_string())]),
        }];
    }

    // Try to parse.
    match std::fs::read_to_string(&toml_path) {
        Ok(text) => {
            if toml::from_str::<toml::Value>(&text).is_err() {
                return vec![DiagnosticFinding {
                    check_id: DiagnosticCheckId::Config,
                    code: "config_parse_error".into(),
                    severity: DiagnosticSeverity::Error,
                    message: "roko.toml exists but cannot be parsed".into(),
                    remediation: Some(DiagnosticRemediation {
                        summary: "fix TOML syntax errors".into(),
                        command: None,
                        mutation_required: true,
                    }),
                    evidence: evidence([("path", toml_path.display().to_string())]),
                }];
            }
            // Config present and parseable.
            vec![DiagnosticFinding {
                check_id: DiagnosticCheckId::Config,
                code: "config_ok".into(),
                severity: DiagnosticSeverity::Info,
                message: format!("roko.toml loaded from {}", workdir.display()),
                remediation: None,
                evidence: evidence([("path", toml_path.display().to_string())]),
            }]
        }
        Err(e) => vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Config,
            code: "config_read_error".into(),
            severity: DiagnosticSeverity::Error,
            message: format!("cannot read roko.toml: {e}"),
            remediation: Some(DiagnosticRemediation {
                summary: "check file permissions".into(),
                command: None,
                mutation_required: false,
            }),
            evidence: evidence([("path", toml_path.display().to_string())]),
        }],
    }
}

// ── credentials ──────────────────────────────────────────────────────────

/// Check that at least one LLM provider has usable credentials.
pub fn check_credentials(workdir: &Path) -> Vec<DiagnosticFinding> {
    let _ = workdir; // Credentials come from the environment, not the workspace.
    vec![credentials_finding(&available_credentials())]
}

/// The provider credentials this machine has: each well-known API key variable that is set,
/// and a `claude` CLI on PATH.
#[must_use]
pub fn available_credentials() -> Vec<String> {
    let known_keys = [
        ("ANTHROPIC_API_KEY", "anthropic"),
        ("OPENAI_API_KEY", "openai"),
        ("GEMINI_API_KEY", "gemini"),
        ("ZAI_API_KEY", "zhipu"),
        ("PERPLEXITY_API_KEY", "perplexity"),
    ];
    let mut available: Vec<String> = known_keys
        .iter()
        .filter(|(env_var, _)| std::env::var(env_var).is_ok_and(|value| !value.is_empty()))
        .map(|(_, label)| (*label).to_string())
        .collect();
    if command_exists("claude") {
        available.push("claude-cli".to_string());
    }
    available
}

/// The credentials finding for these credential sources: `credentials_none`, an error, when
/// there are none. `roko doctor` passes fixed sources here in tests (dec-01be49).
#[must_use]
pub fn credentials_finding(available: &[String]) -> DiagnosticFinding {
    if available.is_empty() {
        DiagnosticFinding {
            check_id: DiagnosticCheckId::Credentials,
            code: "credentials_none".into(),
            severity: DiagnosticSeverity::Error,
            message:
                "no provider has credentials -- set an API key env var or install a CLI provider"
                    .into(),
            remediation: Some(DiagnosticRemediation {
                summary: "set a provider API key".into(),
                command: Some("export ANTHROPIC_API_KEY=sk-...".into()),
                mutation_required: false,
            }),
            evidence: BTreeMap::new(),
        }
    } else {
        DiagnosticFinding {
            check_id: DiagnosticCheckId::Credentials,
            code: "credentials_ok".into(),
            severity: DiagnosticSeverity::Info,
            message: format!("provider(s) available: {}", available.join(", ")),
            remediation: None,
            evidence: evidence([("providers", available.join(", "))]),
        }
    }
}

// ── disk ──────────────────────────────────────────────────────────────────

/// Minimum free disk space required (2 GB). `roko doctor`'s own disk line
/// fails below it too.
pub const MIN_FREE_DISK_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Check that there is at least 2 GB of free disk space.
pub fn check_disk(workdir: &Path) -> Vec<DiagnosticFinding> {
    match get_available_disk_bytes(workdir) {
        Some(avail) if avail >= MIN_FREE_DISK_BYTES => vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Disk,
            code: "disk_ok".into(),
            severity: DiagnosticSeverity::Info,
            message: format!("{:.1} GB free", avail as f64 / (1024.0 * 1024.0 * 1024.0)),
            remediation: None,
            evidence: evidence([("free_bytes", avail.to_string())]),
        }],
        Some(avail) => vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Disk,
            code: "disk_low".into(),
            severity: DiagnosticSeverity::Error,
            message: format!(
                "only {:.1} GB free (need >= 2 GB)",
                avail as f64 / (1024.0 * 1024.0 * 1024.0)
            ),
            remediation: Some(DiagnosticRemediation {
                summary: "free up disk space".into(),
                command: Some("cargo clean".into()),
                mutation_required: true,
            }),
            evidence: evidence([("free_bytes", avail.to_string())]),
        }],
        None => vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Disk,
            code: "disk_unknown".into(),
            severity: DiagnosticSeverity::Warning,
            message: "could not determine free disk space".into(),
            remediation: None,
            evidence: BTreeMap::new(),
        }],
    }
}

// ── git ──────────────────────────────────────────────────────────────────

/// Check git working directory state.
pub fn check_git(workdir: &Path) -> Vec<DiagnosticFinding> {
    // Check if inside a git repo.
    let git_check = std::process::Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(workdir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output();

    match git_check {
        Ok(out) if out.status.success() => {}
        _ => {
            return vec![DiagnosticFinding {
                check_id: DiagnosticCheckId::Git,
                code: "git_not_repo".into(),
                severity: DiagnosticSeverity::Warning,
                message: "not inside a git repository".into(),
                remediation: Some(DiagnosticRemediation {
                    summary: "initialize a git repo".into(),
                    command: Some("git init".into()),
                    mutation_required: true,
                }),
                evidence: evidence([("workdir", workdir.display().to_string())]),
            }];
        }
    }

    // Check for uncommitted changes. `-z` keeps each path as it is, unquoted. The check only
    // reads (`run()` with `allow_repairs = false`): without `--no-optional-locks`, `git status`
    // writes the stat data it refreshes back to `.git/index` under `index.lock`, in the
    // person's own checkout, where their git command can then fail.
    let dirty = std::process::Command::new("git")
        .args(["--no-optional-locks", "status", "--porcelain", "-z"])
        .current_dir(workdir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output();

    match dirty {
        Ok(out) if out.status.success() => {
            let paths = porcelain_paths(&out.stdout);
            if paths.is_empty() {
                vec![DiagnosticFinding {
                    check_id: DiagnosticCheckId::Git,
                    code: "git_clean".into(),
                    severity: DiagnosticSeverity::Info,
                    message: "working tree is clean".into(),
                    remediation: None,
                    evidence: BTreeMap::new(),
                }]
            } else {
                vec![git_dirty_finding(workdir, &paths)]
            }
        }
        _ => vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Git,
            code: "git_status_error".into(),
            severity: DiagnosticSeverity::Warning,
            message: "could not determine git status".into(),
            remediation: None,
            evidence: BTreeMap::new(),
        }],
    }
}

/// Up to this many uncommitted paths, the `git_dirty` fix is a `git add` that names them.
const DIRTY_PATHS_IN_COMMAND: usize = 3;

/// How many uncommitted paths the `git_dirty` message lists before "and N more".
const DIRTY_PATHS_SHOWN: usize = 10;

/// The `git_dirty` finding for the uncommitted `paths` (bug-8bafc0).
///
/// It names the paths and, for a few of them, gives a `git add` of exactly those; past
/// [`DIRTY_PATHS_IN_COMMAND`] it says to commit or remove them and gives no command. It never
/// suggests `git add -A`, which would also commit files nobody meant to, such as a checkout's
/// local-only untracked files.
fn git_dirty_finding(workdir: &Path, paths: &[String]) -> DiagnosticFinding {
    // `git status` names paths from the top of the repository; the fix runs in `workdir`.
    let to_top = std::process::Command::new("git")
        .args(["rev-parse", "--show-cdup"])
        .current_dir(workdir)
        .stderr(std::process::Stdio::null())
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_default();
    let paths: Vec<String> = paths.iter().map(|path| format!("{to_top}{path}")).collect();
    let changed = paths.len();
    let mut listed = paths[..changed.min(DIRTY_PATHS_SHOWN)].join(", ");
    if changed > DIRTY_PATHS_SHOWN {
        listed = format!("{listed} and {} more", changed - DIRTY_PATHS_SHOWN);
    }
    let (advice, summary, command) = if changed <= DIRTY_PATHS_IN_COMMAND {
        let words: Vec<String> = paths.iter().map(|path| shell_word(path)).collect();
        (
            "consider committing",
            "commit the changes",
            Some(format!("git add -- {} && git commit", words.join(" "))),
        )
    } else {
        ("commit or remove these", "commit or remove these", None)
    };
    DiagnosticFinding {
        check_id: DiagnosticCheckId::Git,
        code: "git_dirty".into(),
        severity: DiagnosticSeverity::Warning,
        message: format!(
            "working tree has {changed} uncommitted change(s): {listed} \u{2014} {advice} \
             before a plan run to avoid worktree merge conflicts"
        ),
        remediation: Some(DiagnosticRemediation {
            summary: summary.into(),
            command,
            mutation_required: true,
        }),
        evidence: evidence([("changed_count", changed.to_string())]),
    }
}

/// The paths of the entries in `git status --porcelain -z` output.
///
/// A rename or copy's entry is followed by the path it came from, which is skipped.
fn porcelain_paths(stdout: &[u8]) -> Vec<String> {
    let mut fields = stdout.split(|byte| *byte == 0);
    let mut paths = Vec::new();
    while let Some(entry) = fields.next() {
        // An entry is "XY path"; X or Y is R for a rename, C for a copy.
        let Some((status, path)) = entry.split_at_checked(3) else {
            continue;
        };
        if status.contains(&b'R') || status.contains(&b'C') {
            fields.next();
        }
        paths.push(String::from_utf8_lossy(path).into_owned());
    }
    paths
}

// ── plans ─────────────────────────────────────────────────────────────────

/// Check that the plans directory exists and contains tasks.toml files.
pub fn check_plans(workdir: &Path) -> Vec<DiagnosticFinding> {
    let plans_dir = workdir.join("plans");

    if !plans_dir.exists() {
        // Also check .roko/plans/.
        let dot_plans = roko_core::layout::RokoLayout::for_project(workdir).plans_dir();
        if dot_plans.is_dir() {
            return vec![DiagnosticFinding {
                check_id: DiagnosticCheckId::Plans,
                code: "plans_ok".into(),
                severity: DiagnosticSeverity::Info,
                message: format!("plans found at {}", dot_plans.display()),
                remediation: None,
                evidence: evidence([("path", dot_plans.display().to_string())]),
            }];
        }
        return vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Plans,
            code: "plans_dir_missing".into(),
            severity: DiagnosticSeverity::Warning,
            message: format!("plans directory does not exist: {}", plans_dir.display()),
            remediation: Some(DiagnosticRemediation {
                summary: "create a plan".into(),
                command: Some("roko plan create <name>".into()),
                mutation_required: true,
            }),
            evidence: evidence([("path", plans_dir.display().to_string())]),
        }];
    }

    // Count tasks.toml files.
    let direct = plans_dir.join("tasks.toml");
    if direct.is_file() {
        return vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Plans,
            code: "plans_ok".into(),
            severity: DiagnosticSeverity::Info,
            message: format!("found tasks.toml in {}", plans_dir.display()),
            remediation: None,
            evidence: evidence([("path", plans_dir.display().to_string())]),
        }];
    }

    let task_count = std::fs::read_dir(&plans_dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|e| e.path().is_dir() && e.path().join("tasks.toml").is_file())
                .count()
        })
        .unwrap_or(0);

    if task_count == 0 {
        vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Plans,
            code: "plans_empty".into(),
            severity: DiagnosticSeverity::Warning,
            message: format!(
                "no tasks.toml found in {} or its subdirectories",
                plans_dir.display()
            ),
            remediation: Some(DiagnosticRemediation {
                summary: "create or generate a plan".into(),
                command: Some("roko plan create <name>".into()),
                mutation_required: true,
            }),
            evidence: evidence([("path", plans_dir.display().to_string())]),
        }]
    } else {
        vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Plans,
            code: "plans_ok".into(),
            severity: DiagnosticSeverity::Info,
            message: format!("{task_count} plan(s) found in {}", plans_dir.display()),
            remediation: None,
            evidence: evidence([
                ("path", plans_dir.display().to_string()),
                ("count", task_count.to_string()),
            ]),
        }]
    }
}

// ── toolchain ────────────────────────────────────────────────────────────

/// Check that `rustc` is on PATH and at least [`MIN_RUSTC`]. Every finding is a
/// warning at worst (see [`toolchain_finding`]).
pub fn check_toolchain(_workdir: &Path) -> Vec<DiagnosticFinding> {
    match std::process::Command::new("rustc")
        .arg("--version")
        .output()
    {
        Ok(output) if output.status.success() => {
            vec![toolchain_finding(
                String::from_utf8_lossy(&output.stdout).trim(),
            )]
        }
        Ok(_) => vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Toolchain,
            code: "toolchain_broken".into(),
            severity: DiagnosticSeverity::Warning,
            message: "rustc found but returned non-zero -- toolchain may be broken".into(),
            remediation: Some(DiagnosticRemediation {
                summary: "reinstall Rust toolchain".into(),
                command: Some("rustup update stable".into()),
                mutation_required: true,
            }),
            evidence: BTreeMap::new(),
        }],
        Err(_) => vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Toolchain,
            code: "toolchain_missing".into(),
            severity: DiagnosticSeverity::Warning,
            message: "rustc not found on PATH -- gate checks that compile will fail".into(),
            remediation: Some(DiagnosticRemediation {
                summary: "install Rust".into(),
                command: Some("rustup update stable".into()),
                mutation_required: true,
            }),
            evidence: BTreeMap::new(),
        }],
    }
}

/// The oldest rustc that builds roko itself (`rust-toolchain.toml` pins the
/// version roko is built with).
const MIN_RUSTC: (u32, u32) = (1, 91);

/// The toolchain finding for `rustc --version` output: `toolchain_ok` from
/// [`MIN_RUSTC`] on, and a warning, never an error, for an older or unreadable
/// version. Only building roko from source needs 1.91; a prebuilt roko never
/// compiles Rust, and a project's own checks need whatever rustc the project
/// needs, so an old rustc must not fail `roko doctor`.
fn toolchain_finding(version_str: &str) -> DiagnosticFinding {
    let version = version_str.split_whitespace().nth(1).and_then(major_minor);
    match version {
        Some(version) if version >= MIN_RUSTC => DiagnosticFinding {
            check_id: DiagnosticCheckId::Toolchain,
            code: "toolchain_ok".into(),
            severity: DiagnosticSeverity::Info,
            message: version_str.to_string(),
            remediation: None,
            evidence: evidence([("version", format!("{}.{}", version.0, version.1))]),
        },
        Some(_) => DiagnosticFinding {
            check_id: DiagnosticCheckId::Toolchain,
            code: "toolchain_version_low".into(),
            severity: DiagnosticSeverity::Warning,
            message: format!(
                "Rust version below 1.91 ({version_str}): building roko from source needs 1.91 or \
                 newer"
            ),
            remediation: Some(DiagnosticRemediation {
                summary: "update Rust toolchain".into(),
                command: Some("rustup update stable".into()),
                mutation_required: true,
            }),
            evidence: evidence([("version", version_str.to_string())]),
        },
        None => DiagnosticFinding {
            check_id: DiagnosticCheckId::Toolchain,
            code: "toolchain_version_unknown".into(),
            severity: DiagnosticSeverity::Warning,
            message: format!("could not read the Rust version from `{version_str}`"),
            remediation: None,
            evidence: evidence([("version", version_str.to_string())]),
        },
    }
}

/// `(major, minor)` of a version such as `1.96.1` or `1.97.0-nightly`.
fn major_minor(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.split(['.', '-']);
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

// ── lock ──────────────────────────────────────────────────────────────────

/// Check the workspace lock, `.roko/runtime/roko.lock`.
///
/// It is absent or empty, held by this process, held exclusively by another
/// (a conflict), or names a PID that holds no lock (stale, whether or not a
/// process has that PID now).
pub fn check_lock(workdir: &Path) -> Vec<DiagnosticFinding> {
    let lock_path = roko_core::layout::RokoLayout::for_project(workdir).lock_file();
    if !lock_path.exists() {
        return vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Lock,
            code: "lock_absent".into(),
            severity: DiagnosticSeverity::Info,
            message: "no existing workspace lock".into(),
            remediation: None,
            evidence: BTreeMap::new(),
        }];
    }

    let pid_str = match std::fs::read_to_string(&lock_path) {
        Ok(s) => s.trim().to_string(),
        Err(_) => {
            return vec![DiagnosticFinding {
                check_id: DiagnosticCheckId::Lock,
                code: "lock_unreadable".into(),
                severity: DiagnosticSeverity::Warning,
                message: format!("lock file exists but unreadable: {}", lock_path.display()),
                remediation: None,
                evidence: evidence([("path", lock_path.display().to_string())]),
            }];
        }
    };

    if pid_str.is_empty() {
        return vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Lock,
            code: "lock_empty".into(),
            severity: DiagnosticSeverity::Info,
            message: "lock file exists but is empty (clean shutdown)".into(),
            remediation: None,
            evidence: BTreeMap::new(),
        }];
    }

    let pid: u32 = match pid_str.parse() {
        Ok(p) => p,
        Err(_) => {
            return vec![DiagnosticFinding {
                check_id: DiagnosticCheckId::Lock,
                code: "lock_invalid_pid".into(),
                severity: DiagnosticSeverity::Warning,
                message: format!("lock file contains non-numeric PID: {pid_str:?}"),
                remediation: None,
                evidence: evidence([("pid_raw", pid_str)]),
            }];
        }
    };

    // Current process owns the lock.
    if pid == std::process::id() {
        return vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Lock,
            code: "lock_self".into(),
            severity: DiagnosticSeverity::Info,
            message: "workspace lock held by current process".into(),
            remediation: None,
            evidence: evidence([("pid", pid.to_string())]),
        }];
    }

    vec![lock_holder_finding(&lock_path, pid)]
}

/// What the lock file at `lock_path`, which names `pid`, another process,
/// says. The PID names who last took the lock, not who holds it: a clean
/// release empties the file, but a crashed holder leaves its PID behind, and
/// the OS later gives that number to an unrelated process (bug-ae2a69). Only
/// a refused lock attempt says the lock is held; the PID's liveness decides
/// alone when the file cannot be probed.
fn lock_holder_finding(lock_path: &Path, pid: u32) -> DiagnosticFinding {
    let alive = is_pid_alive(pid);
    if !held_exclusively(lock_path).unwrap_or(alive) {
        return DiagnosticFinding {
            check_id: DiagnosticCheckId::Lock,
            code: "lock_stale".into(),
            severity: DiagnosticSeverity::Warning,
            message: format!(
                "stale lock: PID {pid} holds no lock -- it will be replaced on lock acquisition"
            ),
            remediation: Some(DiagnosticRemediation {
                summary: "remove stale lock".into(),
                command: Some(format!("rm {}", lock_path.display())),
                mutation_required: true,
            }),
            evidence: evidence([("pid", pid.to_string())]),
        };
    }
    // Held: by the PID in the file when it runs; otherwise by a process the
    // file does not name, which no `kill` can point at.
    let (message, remediation) = if alive {
        (
            format!(
                "another roko process is running (PID {pid}) -- wait for it to finish or kill it"
            ),
            Some(DiagnosticRemediation {
                summary: "wait or kill the other process".into(),
                command: Some(format!("kill {pid}")),
                mutation_required: true,
            }),
        )
    } else {
        (
            format!(
                "another process holds the workspace lock, and the PID its file names ({pid}) \
                 is not running -- wait for it to finish"
            ),
            None,
        )
    };
    DiagnosticFinding {
        check_id: DiagnosticCheckId::Lock,
        code: "lock_conflict".into(),
        severity: DiagnosticSeverity::Error,
        message,
        remediation,
        evidence: evidence([("pid", pid.to_string())]),
    }
}

/// Whether some process holds the lock file at `lock_path` exclusively, as a
/// plan runner or a serve holds the workspace lock: a shared lock attempt,
/// which only an exclusive holder refuses, the probe roko-cli's
/// `workspace_lock::workspace_lock_is_held` makes. It takes nothing it keeps
/// and changes nothing. `None` when the file cannot be probed.
fn held_exclusively(lock_path: &Path) -> Option<bool> {
    let file = std::fs::File::open(lock_path).ok()?;
    match file.try_lock_shared() {
        Ok(()) => {
            let _ = file.unlock();
            Some(false)
        }
        Err(std::fs::TryLockError::WouldBlock) => Some(true),
        Err(std::fs::TryLockError::Error(_)) => None,
    }
}

// ── workspace ────────────────────────────────────────────────────────────

/// Check that the `.roko/` workspace layout exists with required subdirectories.
pub fn check_workspace(workdir: &Path) -> Vec<DiagnosticFinding> {
    let roko_dir = roko_core::layout::RokoLayout::for_project(workdir)
        .root()
        .to_path_buf();

    if !roko_dir.is_dir() {
        return vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Workspace,
            code: "workspace_missing".into(),
            severity: DiagnosticSeverity::Error,
            message: "missing .roko directory".into(),
            remediation: Some(DiagnosticRemediation {
                summary: "initialize workspace".into(),
                command: Some("roko init".into()),
                mutation_required: true,
            }),
            evidence: evidence([("path", roko_dir.display().to_string())]),
        }];
    }

    // Check key subdirectories.
    let expected_dirs = ["state", "learn", "memory"];
    let mut missing = Vec::new();
    for dir_name in &expected_dirs {
        let dir_path = roko_dir.join(dir_name);
        if !dir_path.is_dir() {
            missing.push(*dir_name);
        }
    }

    if missing.is_empty() {
        vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Workspace,
            code: "workspace_ok".into(),
            severity: DiagnosticSeverity::Info,
            message: ".roko layout basics are present".into(),
            remediation: None,
            evidence: evidence([("path", roko_dir.display().to_string())]),
        }]
    } else {
        vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Workspace,
            code: "workspace_incomplete".into(),
            severity: DiagnosticSeverity::Warning,
            message: format!(
                "required .roko layout paths are missing: {}",
                missing.join(", ")
            ),
            remediation: Some(DiagnosticRemediation {
                summary: "reinitialize workspace".into(),
                command: Some("roko init".into()),
                mutation_required: true,
            }),
            evidence: evidence([
                ("path", roko_dir.display().to_string()),
                ("missing", missing.join(", ")),
            ]),
        }]
    }
}

// ── schema_version ───────────────────────────────────────────────────────

/// Check config and storage schema version compatibility.
#[allow(clippy::too_many_lines)]
pub fn check_schema_version(workdir: &Path) -> Vec<DiagnosticFinding> {
    let mut findings = Vec::new();

    // Check .roko/VERSION file.
    let version_path = roko_core::layout::RokoLayout::for_project(workdir).version_file();
    if version_path.is_file() {
        let version_str = std::fs::read_to_string(&version_path)
            .unwrap_or_default()
            .trim()
            .to_string();
        match version_str.parse::<u32>() {
            Ok(3) => {
                findings.push(DiagnosticFinding {
                    check_id: DiagnosticCheckId::SchemaVersion,
                    code: "schema_version_current".into(),
                    severity: DiagnosticSeverity::Info,
                    message: "storage layout is V3 (current)".into(),
                    remediation: None,
                    evidence: evidence([("version", version_str)]),
                });
            }
            Ok(v) => {
                findings.push(DiagnosticFinding {
                    check_id: DiagnosticCheckId::SchemaVersion,
                    code: "schema_version_outdated".into(),
                    severity: DiagnosticSeverity::Warning,
                    message: format!("storage layout is V{v} (outdated)"),
                    remediation: Some(DiagnosticRemediation {
                        summary: "run migration".into(),
                        command: Some("roko init".into()),
                        mutation_required: true,
                    }),
                    evidence: evidence([("version", version_str)]),
                });
            }
            Err(_) => {
                findings.push(DiagnosticFinding {
                    check_id: DiagnosticCheckId::SchemaVersion,
                    code: "schema_version_invalid".into(),
                    severity: DiagnosticSeverity::Warning,
                    message: format!(".roko/VERSION contains unrecognized value: {version_str:?}"),
                    remediation: Some(DiagnosticRemediation {
                        summary: "reinitialize workspace".into(),
                        command: Some("roko init".into()),
                        mutation_required: true,
                    }),
                    evidence: evidence([("raw_value", version_str)]),
                });
            }
        }
    } else if roko_core::layout::RokoLayout::for_project(workdir)
        .root()
        .is_dir()
    {
        findings.push(DiagnosticFinding {
            check_id: DiagnosticCheckId::SchemaVersion,
            code: "schema_version_missing".into(),
            severity: DiagnosticSeverity::Warning,
            message: ".roko/VERSION file is missing".into(),
            remediation: Some(DiagnosticRemediation {
                summary: "create version file".into(),
                command: Some("roko init".into()),
                mutation_required: true,
            }),
            evidence: BTreeMap::new(),
        });
    }

    // Check config_version in roko.toml.
    let toml_path = workdir.join("roko.toml");
    if let Ok(text) = std::fs::read_to_string(&toml_path)
        && let Ok(value) = toml::from_str::<toml::Value>(&text)
    {
        if let Some(cv) = value.get("config_version").and_then(|v| v.as_integer()) {
            findings.push(DiagnosticFinding {
                check_id: DiagnosticCheckId::SchemaVersion,
                code: "config_version_present".into(),
                severity: DiagnosticSeverity::Info,
                message: format!("config_version: {cv}"),
                remediation: None,
                evidence: evidence([("config_version", cv.to_string())]),
            });
        }
        if let Some(sv) = value.get("schema_version").and_then(|v| v.as_integer()) {
            findings.push(DiagnosticFinding {
                check_id: DiagnosticCheckId::SchemaVersion,
                code: "schema_version_config".into(),
                severity: DiagnosticSeverity::Info,
                message: format!("schema_version: {sv}"),
                remediation: None,
                evidence: evidence([("schema_version", sv.to_string())]),
            });
        }
    }

    if findings.is_empty() {
        findings.push(DiagnosticFinding {
            check_id: DiagnosticCheckId::SchemaVersion,
            code: "schema_version_unavailable".into(),
            severity: DiagnosticSeverity::Warning,
            message: "no version information available".into(),
            remediation: Some(DiagnosticRemediation {
                summary: "initialize workspace".into(),
                command: Some("roko init".into()),
                mutation_required: true,
            }),
            evidence: BTreeMap::new(),
        });
    }

    findings
}

// ── providers ────────────────────────────────────────────────────────────

/// Check that configured LLM providers are available.
pub fn check_providers(workdir: &Path) -> Vec<DiagnosticFinding> {
    let toml_path = workdir.join("roko.toml");
    let text = match std::fs::read_to_string(&toml_path) {
        Ok(t) => t,
        Err(_) => {
            // No config; check for common env vars.
            let any = ["ANTHROPIC_API_KEY", "OPENAI_API_KEY", "GEMINI_API_KEY"]
                .iter()
                .any(|k| std::env::var(k).ok().filter(|v| !v.is_empty()).is_some());
            let cli = command_exists("claude");
            if any || cli {
                return vec![DiagnosticFinding {
                    check_id: DiagnosticCheckId::Providers,
                    code: "providers_detected".into(),
                    severity: DiagnosticSeverity::Info,
                    message: "provider(s) detected via environment/CLI (no roko.toml)".into(),
                    remediation: None,
                    evidence: BTreeMap::new(),
                }];
            }
            return vec![DiagnosticFinding {
                check_id: DiagnosticCheckId::Providers,
                code: "providers_none".into(),
                severity: DiagnosticSeverity::Warning,
                message: "no providers detected -- no API keys set and no CLI tools found".into(),
                remediation: Some(DiagnosticRemediation {
                    summary: "configure a provider".into(),
                    command: Some("roko config init".into()),
                    mutation_required: true,
                }),
                evidence: BTreeMap::new(),
            }];
        }
    };

    let value: toml::Value = match toml::from_str(&text) {
        Ok(v) => v,
        Err(_) => {
            return vec![DiagnosticFinding {
                check_id: DiagnosticCheckId::Providers,
                code: "providers_config_error".into(),
                severity: DiagnosticSeverity::Warning,
                message: "cannot parse roko.toml to check providers".into(),
                remediation: None,
                evidence: BTreeMap::new(),
            }];
        }
    };

    let provider_count = value
        .get("providers")
        .and_then(|v| v.as_table())
        .map_or(0, |t| t.len());

    if provider_count == 0 {
        // Still check for env-based providers.
        let has_key = ["ANTHROPIC_API_KEY", "OPENAI_API_KEY", "GEMINI_API_KEY"]
            .iter()
            .any(|k| std::env::var(k).ok().filter(|v| !v.is_empty()).is_some());
        if has_key || command_exists("claude") {
            return vec![DiagnosticFinding {
                check_id: DiagnosticCheckId::Providers,
                code: "providers_implicit".into(),
                severity: DiagnosticSeverity::Info,
                message: "no providers in config but env/CLI providers detected".into(),
                remediation: None,
                evidence: evidence([("configured", "0".into())]),
            }];
        }
        return vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Providers,
            code: "providers_none_configured".into(),
            severity: DiagnosticSeverity::Warning,
            message: "no providers configured in roko.toml".into(),
            remediation: Some(DiagnosticRemediation {
                summary: "add a provider".into(),
                command: Some("roko config init".into()),
                mutation_required: true,
            }),
            evidence: BTreeMap::new(),
        }];
    }

    vec![DiagnosticFinding {
        check_id: DiagnosticCheckId::Providers,
        code: "providers_ok".into(),
        severity: DiagnosticSeverity::Info,
        message: format!("{provider_count} provider(s) configured"),
        remediation: None,
        evidence: evidence([("count", provider_count.to_string())]),
    }]
}

// ── models ───────────────────────────────────────────────────────────────

/// Check that a default model is configured and valid.
pub fn check_models(workdir: &Path) -> Vec<DiagnosticFinding> {
    let toml_path = workdir.join("roko.toml");
    let text = match std::fs::read_to_string(&toml_path) {
        Ok(t) => t,
        Err(_) => {
            return vec![DiagnosticFinding {
                check_id: DiagnosticCheckId::Models,
                code: "models_no_config".into(),
                severity: DiagnosticSeverity::Warning,
                message: "config unavailable; default model not evaluated".into(),
                remediation: None,
                evidence: BTreeMap::new(),
            }];
        }
    };

    let value: toml::Value = match toml::from_str(&text) {
        Ok(v) => v,
        Err(_) => {
            return vec![DiagnosticFinding {
                check_id: DiagnosticCheckId::Models,
                code: "models_config_error".into(),
                severity: DiagnosticSeverity::Warning,
                message: "cannot parse roko.toml to check models".into(),
                remediation: None,
                evidence: BTreeMap::new(),
            }];
        }
    };

    // The canonical TOML key is `agent.default_model`; `agent.model` is the
    // legacy alias accepted by serde but not written by `roko config set` or
    // `roko init`. Check both so the doctor passes on standard workspaces.
    let agent_section = value.get("agent");
    let model_key = agent_section
        .and_then(|a| a.get("default_model").or_else(|| a.get("model")))
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .trim();

    if model_key.is_empty() {
        return vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Models,
            code: "models_no_default".into(),
            severity: DiagnosticSeverity::Warning,
            message: "no default_model configured under [agent]".into(),
            remediation: Some(DiagnosticRemediation {
                summary: "set default model".into(),
                command: Some("roko config set agent.default_model <model-name>".into()),
                mutation_required: true,
            }),
            evidence: BTreeMap::new(),
        }];
    }

    // Check if model exists in the models table.
    let in_table = value
        .get("models")
        .and_then(|m| m.as_table())
        .is_some_and(|t| t.contains_key(model_key));

    if in_table {
        vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Models,
            code: "models_ok".into(),
            severity: DiagnosticSeverity::Info,
            message: format!("default_model \"{model_key}\" found in models table"),
            remediation: None,
            evidence: evidence([("model", model_key.to_string())]),
        }]
    } else {
        // Could be a built-in model; this is not necessarily an error.
        vec![DiagnosticFinding {
            check_id: DiagnosticCheckId::Models,
            code: "models_implicit".into(),
            severity: DiagnosticSeverity::Info,
            message: format!(
                "default_model \"{model_key}\" not in models table (may be a built-in)"
            ),
            remediation: None,
            evidence: evidence([("model", model_key.to_string())]),
        }]
    }
}

// ── Utility helpers ──────────────────────────────────────────────────────

/// Check if a command exists on `PATH`.
fn command_exists(cmd: &str) -> bool {
    std::process::Command::new("which")
        .arg(cmd)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Check if a process with the given PID is alive (Unix only).
fn is_pid_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Query available disk bytes on the partition containing `path`.
fn get_available_disk_bytes(path: &Path) -> Option<u64> {
    let output = std::process::Command::new("df")
        .args(["-Pk"])
        .arg(path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let data_line = stdout.lines().nth(1)?;
    let avail_kb: u64 = data_line.split_whitespace().nth(3)?.parse().ok()?;
    Some(avail_kb * 1024)
}

/// Resolve the global config path (`~/.roko/config.toml`).
fn global_config_path() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME")?;
    if home.is_empty() {
        return None;
    }
    Some(
        roko_core::layout::RokoLayout::for_project(std::path::PathBuf::from(home))
            .config_toml_path(),
    )
}

/// Build a `BTreeMap` from an array of key-value pairs.
fn evidence<const N: usize>(pairs: [(&str, String); N]) -> BTreeMap<String, String> {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

/// `word` as one shell word: as it is when nothing in it is special, in single quotes otherwise.
fn shell_word(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/._-+:@%,=".contains(&byte));
    if plain {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An old rustc is a warning: a prebuilt roko never compiles Rust, and a
    /// project's own Rust version is its own business, so it must not fail
    /// `roko doctor` (MISC-07).
    #[test]
    fn an_old_rustc_is_a_warning() {
        let finding = toolchain_finding("rustc 1.80.0 (051478957 2024-07-21)");
        assert_eq!(finding.code, "toolchain_version_low");
        assert_eq!(finding.severity, DiagnosticSeverity::Warning);
    }

    #[test]
    fn a_newer_major_version_is_recent_enough() {
        let finding = toolchain_finding("rustc 2.0.0 (0123456ab 2030-01-01)");
        assert_eq!(finding.code, "toolchain_ok", "{finding:?}");
    }

    #[test]
    fn a_current_rustc_is_recent_enough() {
        for version in [
            "rustc 1.91.0 (f8297e351 2025-10-28)",
            "rustc 1.96.1 (0123456ab 2026-11-01)",
            "rustc 1.97.0-nightly (0123456ab 2026-11-20)",
        ] {
            assert_eq!(toolchain_finding(version).code, "toolchain_ok", "{version}");
        }
    }

    #[test]
    fn an_unreadable_version_is_a_warning() {
        let finding = toolchain_finding("rustc version unknown");
        assert_eq!(finding.severity, DiagnosticSeverity::Warning, "{finding:?}");
    }

    /// A workspace whose `.roko/runtime/roko.lock` holds `pid`.
    fn workspace_with_lock_pid(pid: u32) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let runtime = dir.path().join(".roko").join("runtime");
        std::fs::create_dir_all(&runtime).expect("runtime dir");
        let lock = runtime.join("roko.lock");
        std::fs::write(&lock, format!("{pid}\n")).expect("write lock");
        (dir, lock)
    }

    /// bug-ae2a69: a crashed holder leaves its PID in the lock file, and the
    /// OS later gives that number to an unrelated process. A live PID in a
    /// lock file nobody holds is stale: no conflict, and no `kill`.
    #[cfg(unix)]
    #[test]
    fn lock_check_ignores_a_live_pid_that_holds_no_lock() {
        let live = std::os::unix::process::parent_id();
        let (dir, _lock) = workspace_with_lock_pid(live);

        let findings = check_lock(dir.path());
        assert!(
            findings.iter().all(|f| f.code != "lock_conflict"),
            "{findings:?}"
        );
        let stale = findings
            .iter()
            .find(|f| f.code == "lock_stale")
            .expect("a stale lock finding");
        let command = stale
            .remediation
            .as_ref()
            .and_then(|r| r.command.as_deref());
        assert!(
            command.is_none_or(|command| !command.contains("kill")),
            "{stale:?}"
        );
    }

    /// The process that holds the lock exclusively is a conflict, named with
    /// its `kill` when the PID in the file is alive; when that PID is not, the
    /// holder is someone else, and no `kill` names it.
    #[cfg(unix)]
    #[test]
    fn lock_check_reports_an_exclusive_holder() {
        let live = std::os::unix::process::parent_id();
        for (pid, kill) in [(live, true), (999_999_999, false)] {
            let (dir, lock) = workspace_with_lock_pid(pid);
            let held = std::fs::File::open(&lock).expect("open lock");
            held.lock().expect("hold the lock exclusively");

            let findings = check_lock(dir.path());
            let conflict = findings
                .iter()
                .find(|f| f.code == "lock_conflict")
                .unwrap_or_else(|| panic!("PID {pid}: {findings:?}"));
            assert_eq!(conflict.severity, DiagnosticSeverity::Error);
            let command = conflict
                .remediation
                .as_ref()
                .and_then(|r| r.command.clone());
            assert_eq!(command, kill.then(|| format!("kill {pid}")), "{conflict:?}");
            held.unlock().expect("release the lock");
        }
    }
}
