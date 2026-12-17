//! The standalone dashboard's `.roko/` watcher: one coalesced nudge when
//! something the dashboard shows changed on disk, on which it follows the
//! event log into its hub (`tui/app/channels.rs`) and redraws.
//!
//! It wakes only for what the dashboard consumes: the event log
//! (`.roko/events.jsonl`), the `state/`, `plans/` and `gates/` trees, and the
//! files directly in `learn/`. Every other write under `.roko/` is ignored,
//! the dashboard's own log (`.roko/logs/tui.log`) and roko's process log
//! included, so a line the dashboard logs while it refreshes cannot wake it
//! again (bug-868081). The notify watcher and its 1 s poll fallback apply the
//! same rule ([`ConsumedPaths`]).

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result};
use notify::{RecursiveMode, Watcher};
use notify_debouncer_full::{
    DebounceEventHandler, DebounceEventResult, Debouncer, FileIdMap, new_debouncer_opt,
};

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(200);
const FALLBACK_POLL_INTERVAL: Duration = Duration::from_secs(1);
const CHANNEL_BOUND: usize = 4;
/// The one root-level file the dashboard consumes: the event log it follows.
const EVENT_LOG: &str = "events.jsonl";
const RECURSIVE_WATCH_DIRS: &[&str] = &["state", "plans", "gates"];
const SHALLOW_WATCH_DIRS: &[&str] = &["learn"];
const EXCLUDED_TREE_NAMES: &[&str] =
    &["worktrees", "reflex-replays", "target", "cache", "archives"];

type NotifyDebouncer = Debouncer<notify::RecommendedWatcher, FileIdMap>;

/// Coalesced filesystem refresh signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsRefresh {
    /// One or more filesystem events landed in a debounce window.
    Coalesced,
}

/// Keeps the filesystem watcher alive for the app lifetime.
pub struct FsWatchHandle {
    /// Receiver side for refresh notifications.
    pub rx: Receiver<FsRefresh>,
    _backend: FsWatchBackend,
}

// RAII guard: variants hold resources (debouncer, poll thread) that are
// cleaned up on Drop. Stored in `_backend` and never matched on.
#[allow(dead_code)]
enum FsWatchBackend {
    Notify(NotifyDebouncer),
    Poll(PollerHandle),
}

struct PollerHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Drop for PollerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            if let Err(err) = join.join() {
                tracing::warn!(?err, "failed to join .roko poll fallback thread");
            }
        }
    }
}

/// The paths under one `.roko/` directory whose changes wake the dashboard.
struct ConsumedPaths {
    /// The `.roko/` directory as given, and its canonical form when that
    /// differs: notify reports canonical paths on macOS (`/private/var/…` for
    /// `/var/…`), the path as watched elsewhere.
    roots: Vec<PathBuf>,
}

impl ConsumedPaths {
    fn new(roko_dir: &Path) -> Self {
        let mut roots = vec![roko_dir.to_path_buf()];
        if let Ok(canonical) = fs::canonicalize(roko_dir)
            && canonical != roko_dir
        {
            roots.push(canonical);
        }
        Self { roots }
    }

    /// Whether the dashboard consumes what is at `path`: the event log, a
    /// path in the `state/`, `plans/` or `gates/` tree, or an entry directly
    /// in `learn/`, outside the excluded trees.
    fn contains(&self, path: &Path) -> bool {
        self.roots
            .iter()
            .filter_map(|root| path.strip_prefix(root).ok())
            .any(|relative| {
                let names: Vec<_> = relative.iter().collect();
                let Some(&first) = names.first() else {
                    return false;
                };
                if names
                    .iter()
                    .any(|name| EXCLUDED_TREE_NAMES.iter().any(|excluded| name == excluded))
                {
                    return false;
                }
                if names.len() == 1 && first == EVENT_LOG {
                    return true;
                }
                RECURSIVE_WATCH_DIRS.iter().any(|dir| first == *dir)
                    || (SHALLOW_WATCH_DIRS.iter().any(|dir| first == *dir) && names.len() <= 2)
            })
    }
}

struct RefreshHandler {
    tx: SyncSender<FsRefresh>,
    consumed: ConsumedPaths,
}

impl RefreshHandler {
    fn new(tx: SyncSender<FsRefresh>, roko_dir: &Path) -> Self {
        Self {
            tx,
            consumed: ConsumedPaths::new(roko_dir),
        }
    }
}

impl DebounceEventHandler for RefreshHandler {
    fn handle_event(&mut self, event: DebounceEventResult) {
        match event {
            Ok(events) => {
                let consumed = events
                    .iter()
                    .flat_map(|event| &event.paths)
                    .any(|path| self.consumed.contains(path));
                if consumed {
                    let _ = self.tx.try_send(FsRefresh::Coalesced);
                }
            }
            Err(errors) => {
                tracing::warn!(count = errors.len(), "filesystem watcher debounce error");
                let _ = self.tx.try_send(FsRefresh::Coalesced);
            }
        }
    }
}

impl FsWatchHandle {
    /// Try to read the next refresh signal without blocking.
    #[must_use]
    pub fn try_recv(&self) -> std::result::Result<FsRefresh, TryRecvError> {
        self.rx.try_recv()
    }

    /// A handle that watches nothing and delivers what a test sends on the
    /// returned sender, so a test can wake the dashboard as a write under
    /// `.roko/` would.
    #[cfg(test)]
    pub(crate) fn for_test() -> (SyncSender<FsRefresh>, Self) {
        let (tx, rx) = mpsc::sync_channel(CHANNEL_BOUND);
        let backend = FsWatchBackend::Poll(PollerHandle {
            stop: Arc::new(AtomicBool::new(false)),
            join: None,
        });
        (
            tx,
            Self {
                rx,
                _backend: backend,
            },
        )
    }
}

/// Watch what the dashboard consumes under `.roko/` and coalesce bursts into
/// one refresh event.
pub fn watch_roko_dir(workdir: &Path) -> Result<FsWatchHandle> {
    let roko_dir = prepare_roko_dir(workdir)?;
    let (tx, rx) = mpsc::sync_channel(CHANNEL_BOUND);
    let handler = RefreshHandler::new(tx, &roko_dir);

    let mut debouncer: NotifyDebouncer = new_debouncer_opt(
        DEBOUNCE_WINDOW,
        None,
        handler,
        FileIdMap::new(),
        notify::Config::default(),
    )
    .context("failed to create debounced filesystem watcher")?;
    // The root non-recursively, for the event log, and the consumed trees
    // below it. Attempt worktrees and build outputs, which can hold tens of
    // thousands of high-churn files, are never subscribed to.
    debouncer
        .watcher()
        .watch(&roko_dir, RecursiveMode::NonRecursive)
        .with_context(|| format!("failed to watch {}", roko_dir.display()))?;
    debouncer
        .cache()
        .add_root(&roko_dir, RecursiveMode::NonRecursive);
    for child in RECURSIVE_WATCH_DIRS {
        let path = roko_dir.join(child);
        if !path.is_dir() {
            continue;
        }
        debouncer
            .watcher()
            .watch(&path, RecursiveMode::Recursive)
            .with_context(|| format!("failed to watch {}", path.display()))?;
        debouncer.cache().add_root(&path, RecursiveMode::Recursive);
    }
    for child in SHALLOW_WATCH_DIRS {
        let path = roko_dir.join(child);
        if !path.is_dir() {
            continue;
        }
        debouncer
            .watcher()
            .watch(&path, RecursiveMode::NonRecursive)
            .with_context(|| format!("failed to watch {}", path.display()))?;
        debouncer
            .cache()
            .add_root(&path, RecursiveMode::NonRecursive);
    }

    Ok(FsWatchHandle {
        rx,
        _backend: FsWatchBackend::Notify(debouncer),
    })
}

/// Watch `.roko/` and fall back to a 1 s poll if notify cannot initialize.
pub fn watch_roko_dir_with_fallback(workdir: &Path) -> FsWatchHandle {
    match watch_roko_dir(workdir) {
        Ok(handle) => handle,
        Err(error) => {
            tracing::warn!(
                error = %error,
                cadence = ?FALLBACK_POLL_INTERVAL,
                "notify unavailable; falling back to poll watcher"
            );
            spawn_poll_fallback_with_interval(workdir.to_path_buf(), FALLBACK_POLL_INTERVAL)
        }
    }
}

fn spawn_poll_fallback_with_interval(workdir: PathBuf, interval: Duration) -> FsWatchHandle {
    let roko_dir = roko_fs::RokoLayout::for_project(&workdir)
        .root()
        .to_path_buf();
    if let Err(error) = roko_core::roko_dir::create_dir_all(&roko_dir) {
        tracing::warn!(
            error = %error,
            path = %roko_dir.display(),
            "could not create .roko before starting poll fallback"
        );
    }

    let (tx, rx) = mpsc::sync_channel(CHANNEL_BOUND);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let poll_root = roko_dir.clone();
    let mut last_fingerprint = roko_dir_fingerprint(&poll_root);

    let join = thread::Builder::new()
        .name("tui-fs-poll-fallback".into())
        .spawn(move || {
            loop {
                if stop_thread.load(Ordering::Relaxed) {
                    break;
                }

                thread::sleep(interval);

                if stop_thread.load(Ordering::Relaxed) {
                    break;
                }

                let fingerprint = roko_dir_fingerprint(&poll_root);
                if fingerprint != last_fingerprint {
                    last_fingerprint = fingerprint;
                    match tx.try_send(FsRefresh::Coalesced) {
                        Ok(()) | Err(mpsc::TrySendError::Full(_)) => {}
                        Err(mpsc::TrySendError::Disconnected(_)) => break,
                    }
                }
            }
        })
        .unwrap_or_else(|error| {
            tracing::warn!(
                error = %error,
                thread = "tui-fs-poll-fallback",
                "failed to spawn fallback filesystem poller"
            );
            thread::spawn(|| {})
        });

    FsWatchHandle {
        rx,
        _backend: FsWatchBackend::Poll(PollerHandle {
            stop,
            join: Some(join),
        }),
    }
}

fn prepare_roko_dir(workdir: &Path) -> Result<PathBuf> {
    let roko_dir = roko_fs::RokoLayout::for_project(workdir)
        .root()
        .to_path_buf();
    roko_core::roko_dir::create_dir_all(&roko_dir)
        .with_context(|| format!("failed to create {}", roko_dir.display()))?;
    Ok(roko_dir)
}

/// A fingerprint of what the dashboard consumes under `roko_dir`, as
/// [`ConsumedPaths`] says: the event log, the `state/`, `plans/` and `gates/`
/// trees, and the entries directly in `learn/`.
fn roko_dir_fingerprint(roko_dir: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    hash_path(&roko_dir.join(EVENT_LOG), &mut hasher, 0);
    for dir in RECURSIVE_WATCH_DIRS {
        hash_path(&roko_dir.join(dir), &mut hasher, usize::MAX);
    }
    for dir in SHALLOW_WATCH_DIRS {
        hash_path(&roko_dir.join(dir), &mut hasher, 1);
    }
    hasher.finish()
}

/// Hash `path`'s size and mtime and, for a directory, its entries' down to
/// `depth` levels below it, outside the excluded trees.
fn hash_path(path: &Path, hasher: &mut DefaultHasher, depth: usize) {
    path.hash(hasher);

    let Ok(metadata) = fs::metadata(path) else {
        false.hash(hasher);
        return;
    };

    metadata.is_dir().hash(hasher);
    metadata.len().hash(hasher);
    metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .hash(hasher);

    if !metadata.is_dir() || depth == 0 {
        return;
    }

    let Ok(entries) = fs::read_dir(path) else {
        false.hash(hasher);
        return;
    };

    let mut children: Vec<_> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    children.sort();
    for child in children {
        if child
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| EXCLUDED_TREE_NAMES.contains(&name))
        {
            continue;
        }
        hash_path(&child, hasher, depth - 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A debounced batch holding one modification of `path`.
    fn modified(path: PathBuf) -> DebounceEventResult {
        let event = notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Any))
            .add_path(path);
        Ok(vec![notify_debouncer_full::DebouncedEvent::new(
            event,
            std::time::Instant::now(),
        )])
    }

    /// bug-868081: a line the dashboard logs does not wake the dashboard; an
    /// event the run appends to the log it follows does, and so does a change
    /// in what else it consumes.
    #[test]
    fn refresh_handler_ignores_the_tui_log() {
        let roko_dir = PathBuf::from("/workspace/.roko");
        let (tx, rx) = mpsc::sync_channel(CHANNEL_BOUND);
        let mut handler = RefreshHandler::new(tx, &roko_dir);

        for ignored in [
            "tui.log",
            "logs/tui.log",
            "roko.log.2026-12-16",
            "signals.jsonl",
            "learn/archive/old.jsonl",
            "state/worktrees/attempt/file.rs",
        ] {
            handler.handle_event(modified(roko_dir.join(ignored)));
            assert_eq!(rx.try_recv(), Err(TryRecvError::Empty), "{ignored}");
        }
        for consumed in [
            "events.jsonl",
            "state/graph/p1/checkpoint.json",
            "plans/p1/tasks.toml",
            "gates/T1.log",
            "learn/efficiency.jsonl",
        ] {
            handler.handle_event(modified(roko_dir.join(consumed)));
            assert_eq!(rx.try_recv(), Ok(FsRefresh::Coalesced), "{consumed}");
        }
    }

    /// bug-868081: the poll fallback, too, wakes within 500 ms for the event
    /// log and not for a log line.
    #[test]
    fn poll_fallback_ignores_the_tui_log() {
        let tempdir = tempfile::tempdir().unwrap();
        let handle = spawn_poll_fallback_with_interval(
            tempdir.path().to_path_buf(),
            Duration::from_millis(50),
        );
        let roko_dir = tempdir.path().join(".roko");

        std::fs::write(roko_dir.join("tui.log"), "a log line\n").unwrap();
        let refresh = handle.rx.recv_timeout(Duration::from_millis(300));
        assert!(refresh.is_err(), "the TUI's log woke it: {refresh:?}");

        std::fs::write(roko_dir.join("events.jsonl"), "{}\n").unwrap();
        let refresh = handle.rx.recv_timeout(Duration::from_millis(500));
        assert_eq!(refresh.unwrap(), FsRefresh::Coalesced);
    }
}
