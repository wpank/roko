//! The sidecar registry: `.roko/runtime/agents.json`, the `roko agent`
//! sidecars running in a workspace.
//!
//! `roko agent start` records the sidecar it spawns; the sidecar records its
//! bound URL once it listens and removes its own entry when it stops; `roko
//! agent stop`, `delete` and `list` drop entries whose process is gone.
//! `roko agent status`, `list` and `chat` read it to find a sidecar.
//!
//! Several processes change the file, so every change goes through
//! [`update`], which keeps these rules:
//!
//! - an exclusive advisory lock on the sibling `agents.json.lock` serializes
//!   the read-change-write of every writer, so two sidecars registering at
//!   once both stay listed (the lock file is its own inode, so the rename
//!   below never moves it);
//! - the file is read strictly: one that does not parse is moved aside to
//!   `agents.json.corrupt-<unix ms>` and the change fails, naming it. It is
//!   never read as an empty list and overwritten, which would drop every
//!   other sidecar without a word;
//! - the new list replaces the file atomically ([`roko_core::io`]), so a
//!   reader sees the old list or the new one, never half a file;
//! - a change that leaves the list as it was writes nothing.
//!
//! The format is the one older binaries read and write: a JSON array of
//! [`AgentEntry`] objects. An empty file, which an older binary can leave
//! mid-write, reads as no entries.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use fs2::FileExt as _;
use serde::{Deserialize, Serialize};

/// One running sidecar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentEntry {
    /// The agent's name (`--agent-id`).
    pub name: String,
    /// The sidecar's process id.
    pub pid: u32,
    /// Where it listens: the requested bind until the sidecar records the
    /// URL it bound.
    pub bind: String,
    /// The agent's domain from its manifest (`general` when unknown).
    pub domain: String,
    /// When it started, RFC 3339.
    pub started_at: String,
    /// The process's start fingerprint, so a recycled PID is never taken for
    /// the sidecar (absent in entries older binaries wrote).
    #[serde(default)]
    pub process_start_time: Option<u64>,
}

impl AgentEntry {
    /// The sidecar's base URL: [`Self::bind`], given an `http://` scheme
    /// when it has none.
    #[must_use]
    pub fn url(&self) -> String {
        if self.bind.starts_with("http") {
            self.bind.clone()
        } else {
            format!("http://{}", self.bind)
        }
    }
}

/// The registry file of the workspace at `workdir`.
#[must_use]
pub fn registry_path(workdir: &Path) -> PathBuf {
    roko_fs::RokoLayout::for_project(&workdir)
        .runtime_dir()
        .join("agents.json")
}

/// The sidecars the registry lists: none when the file does not exist.
///
/// # Errors
///
/// The file cannot be read, or does not parse.
pub fn read(workdir: &Path) -> Result<Vec<AgentEntry>> {
    let path = registry_path(workdir);
    match read_text(&path)? {
        Some(text) => parse(&path, &text),
        None => Ok(Vec::new()),
    }
}

/// Change the registry under its lock: `change` gets the current entries and
/// may edit them; when it returns `Ok` and the entries differ, they replace
/// the file atomically. When `change` fails, nothing is written.
///
/// # Errors
///
/// The lock cannot be taken, the file cannot be read or written, `change`
/// fails, or the file does not parse; in that last case it has been moved
/// aside to `agents.json.corrupt-<unix ms>` and the error names it.
pub fn update<R>(
    workdir: &Path,
    change: impl FnOnce(&mut Vec<AgentEntry>) -> Result<R>,
) -> Result<R> {
    let path = registry_path(workdir);
    let dir = path.parent().unwrap_or(workdir);
    std::fs::create_dir_all(dir)
        .with_context(|| format!("create runtime directory {}", dir.display()))?;
    let lock_path = path.with_file_name("agents.json.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("open {}", lock_path.display()))?;
    lock.lock_exclusive()
        .with_context(|| format!("lock {}", lock_path.display()))?;

    let before = match read_text(&path)? {
        None => Vec::new(),
        Some(text) => match parse(&path, &text) {
            Ok(entries) => entries,
            Err(error) => {
                let aside = path.with_file_name(format!(
                    "agents.json.corrupt-{}",
                    chrono::Utc::now().timestamp_millis()
                ));
                std::fs::rename(&path, &aside).with_context(|| {
                    format!("{error:#}; moving it aside to {} failed", aside.display())
                })?;
                bail!(
                    "{error:#}; it was moved to {} and the sidecars it listed are no longer \
                     tracked: stop any still running by PID, then run the command again",
                    aside.display()
                );
            }
        },
    };
    let mut entries = before.clone();
    let result = change(&mut entries)?;
    if entries != before {
        roko_core::io::atomic_write_json(&path, &entries)
            .with_context(|| format!("write {}", path.display()))?;
    }
    Ok(result)
}

/// The registry's text, `None` when the file does not exist.
fn read_text(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

fn parse(path: &Path, text: &str) -> Result<Vec<AgentEntry>> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(text)
        .with_context(|| format!("{} is not a valid agent registry", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, pid: u32) -> AgentEntry {
        AgentEntry {
            name: name.to_string(),
            pid,
            bind: "127.0.0.1:8081".to_string(),
            domain: "general".to_string(),
            started_at: "2026-12-11T00:00:00Z".to_string(),
            process_start_time: None,
        }
    }

    fn corrupt_copies(workdir: &Path) -> Vec<PathBuf> {
        let dir = registry_path(workdir).parent().unwrap().to_path_buf();
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("agents.json.corrupt-"))
            })
            .collect()
    }

    #[test]
    fn a_missing_or_empty_registry_lists_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read(dir.path()).unwrap().is_empty());
        std::fs::create_dir_all(registry_path(dir.path()).parent().unwrap()).unwrap();
        std::fs::write(registry_path(dir.path()), "\n").unwrap();
        assert!(read(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn concurrent_updates_keep_every_entry() {
        let dir = tempfile::tempdir().unwrap();
        let threads: Vec<_> = (0..16u32)
            .map(|i| {
                let workdir = dir.path().to_path_buf();
                std::thread::spawn(move || {
                    update(&workdir, |entries| {
                        entries.push(entry(&format!("agent-{i}"), i));
                        Ok(())
                    })
                    .unwrap();
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let mut pids: Vec<u32> = read(dir.path()).unwrap().iter().map(|e| e.pid).collect();
        pids.sort_unstable();
        assert_eq!(pids, (0..16).collect::<Vec<_>>());
    }

    #[test]
    fn a_corrupt_registry_is_moved_aside_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = registry_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "[{\"name\": \"half").unwrap();

        assert!(read(dir.path()).is_err(), "a read is strict too");
        let error = update(dir.path(), |entries| {
            entries.push(entry("new", 1));
            Ok(())
        })
        .unwrap_err();

        let aside = corrupt_copies(dir.path());
        assert_eq!(aside.len(), 1);
        assert_eq!(
            std::fs::read_to_string(&aside[0]).unwrap(),
            "[{\"name\": \"half"
        );
        let message = format!("{error:#}");
        assert!(
            message.contains("not a valid agent registry")
                && message.contains(&aside[0].display().to_string()),
            "{message}"
        );
        assert!(!path.exists(), "nothing was written over it");

        update(dir.path(), |entries| {
            entries.push(entry("new", 1));
            Ok(())
        })
        .unwrap();
        assert_eq!(read(dir.path()).unwrap(), vec![entry("new", 1)]);
    }

    #[test]
    fn a_failed_or_empty_change_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = registry_path(dir.path());
        update(dir.path(), |_| Ok(())).unwrap();
        assert!(!path.exists(), "an unchanged list is not written");

        let result: Result<()> = update(dir.path(), |entries| {
            entries.push(entry("never", 1));
            bail!("refused")
        });
        assert!(result.is_err());
        assert!(!path.exists(), "a failed change is not written");
    }

    #[test]
    fn entries_older_binaries_wrote_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = registry_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"[{"name":"old-agent","pid":1234,"bind":"http://127.0.0.1:8080","domain":"general","started_at":"2026-01-01T00:00:00Z"}]"#,
        )
        .unwrap();
        let entries = read(dir.path()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].process_start_time, None);
        assert_eq!(entries[0].url(), "http://127.0.0.1:8080");
        assert_eq!(entry("bare", 1).url(), "http://127.0.0.1:8081");
    }
}
