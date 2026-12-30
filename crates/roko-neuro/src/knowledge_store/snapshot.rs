//! The store's entries as queries read them, parsed once per version of its
//! files (PERF-07).
//!
//! A query ranks every entry of the store: MCP `recall` and `/api/knowledge`
//! on each call, prompt assembly's hot entries, admission's anti-knowledge
//! checks. Parsing `knowledge.jsonl` is most of that cost, each entry carrying
//! its HDC vector, and in a long-running process (`roko serve`) the file seldom
//! changes between two queries. So a query reads a snapshot: the entries as
//! [`KnowledgeStore::read_all`] gives them, kept per store path and reused
//! while neither the store's file nor its retirement ledger, which every read
//! applies, has changed.
//!
//! # When a snapshot is reused
//!
//! A [`Stamp`] names one version of a file: its device, inode, length and
//! modification time. Every write changes it: a rewrite renames a new file
//! over the old one (a new inode), an append makes it longer, and any write
//! moves its modification time. The modification time is the weak part: a
//! filesystem's clock ticks coarsely (a jiffy on Linux, a second or two on
//! older filesystems), so a file written twice within one tick can keep its
//! stamp. A snapshot is therefore kept only when its files were last written
//! at least [`SETTLED`] before the read began, so that any later write lands
//! in a later tick and changes the stamp; a file written more recently is
//! read again by each query ("racily clean", in git's words). The store's own
//! writes drop its snapshot as well ([`KnowledgeStore::forget_snapshot`]).
//!
//! What a query applies on top of the entries, such as the uncommitted
//! batches this process sees ([`KnowledgeStore::visible`]), stays per query.
//! Write paths read the file itself under the write lock: a snapshot is for
//! reading only. A process keeps the snapshots of the [`KEPT`] stores it
//! queried last.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::Result;
use parking_lot::Mutex;

use super::KnowledgeStore;
use crate::KnowledgeEntry;

/// How long before a read its files must have been last written for the
/// read's snapshot to be kept: longer than any filesystem's clock tick.
const SETTLED: Duration = Duration::from_secs(3);

/// How many stores' snapshots a process keeps.
const KEPT: usize = 8;

/// The kept snapshots, the least recently used first.
static SNAPSHOTS: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

/// One store's kept snapshot.
struct Kept {
    path: PathBuf,
    stamps: Stamps,
    entries: Arc<[KnowledgeEntry]>,
}

/// One version of a file (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    len: u64,
    modified: SystemTime,
}

/// The versions of the two files a read of the store depends on; `None`
/// where there is no file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamps {
    store: Option<Stamp>,
    retired: Option<Stamp>,
}

impl Stamps {
    /// Whether every file was last written at least [`SETTLED`] before
    /// `read_began`.
    fn settled(&self, read_began: SystemTime) -> bool {
        [self.store, self.retired]
            .into_iter()
            .flatten()
            .all(|stamp| {
                read_began
                    .duration_since(stamp.modified)
                    .is_ok_and(|age| age >= SETTLED)
            })
    }
}

impl KnowledgeStore {
    /// The store's entries as [`Self::read_all`] gives them, parsed once and
    /// shared by this process's queries while the store's files are
    /// unchanged (see the module docs).
    ///
    /// # Errors
    ///
    /// The store's file exists and cannot be read.
    pub(crate) fn snapshot(&self) -> Result<Arc<[KnowledgeEntry]>> {
        let read_began = SystemTime::now();
        let Some(stamps) = self.stamps() else {
            return Ok(self.read_all()?.into());
        };
        if let Some(entries) = kept(&self.path, stamps) {
            return Ok(entries);
        }
        let entries: Arc<[KnowledgeEntry]> = self.read_all()?.into();
        // The files did not change while they were read, and no later write
        // can leave their stamps as they are.
        if stamps.settled(read_began) && self.stamps() == Some(stamps) {
            keep(&self.path, stamps, Arc::clone(&entries));
        }
        Ok(entries)
    }

    /// Drop the store's snapshot: this process has just written one of its
    /// files.
    pub(crate) fn forget_snapshot(&self) {
        SNAPSHOTS.lock().retain(|kept| kept.path != self.path);
    }

    /// The versions of the store's file and its retirement ledger; `None`
    /// when either cannot be looked at, and the store is read every time.
    fn stamps(&self) -> Option<Stamps> {
        Some(Stamps {
            store: stamp(&self.path).ok()?,
            retired: stamp(&self.retired_path()).ok()?,
        })
    }
}

/// The version of the file at `path`; `None` when there is no file.
fn stamp(path: &Path) -> io::Result<Option<Stamp>> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    #[cfg(unix)]
    let (device, inode) = {
        use std::os::unix::fs::MetadataExt as _;
        (metadata.dev(), metadata.ino())
    };
    #[cfg(not(unix))]
    let (device, inode) = (0, 0);
    Ok(Some(Stamp {
        device,
        inode,
        len: metadata.len(),
        modified: metadata.modified()?,
    }))
}

/// The snapshot kept for the store at `path`, when its files are still at
/// `stamps`. A snapshot of an older version is dropped.
fn kept(path: &Path, stamps: Stamps) -> Option<Arc<[KnowledgeEntry]>> {
    let mut snapshots = SNAPSHOTS.lock();
    let index = snapshots.iter().position(|kept| kept.path == path)?;
    let kept = snapshots.remove(index);
    if kept.stamps != stamps {
        return None;
    }
    let entries = Arc::clone(&kept.entries);
    snapshots.push(kept);
    Some(entries)
}

/// Keep `entries`, the store at `path` with its files at `stamps`, in place
/// of the least recently used snapshot once [`KEPT`] are kept.
fn keep(path: &Path, stamps: Stamps, entries: Arc<[KnowledgeEntry]>) {
    let mut snapshots = SNAPSHOTS.lock();
    snapshots.retain(|kept| kept.path != path);
    if snapshots.len() >= KEPT {
        snapshots.remove(0);
    }
    snapshots.push(Kept {
        path: path.to_path_buf(),
        stamps,
        entries,
    });
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::Write as _;

    use chrono::Utc;

    use super::*;
    use crate::knowledge_store::retire::{RETIREMENT_SCHEMA, RetirementAction, RetirementRow};

    /// The snapshot cache is the process's: these tests run one at a time, so
    /// one test's stores cannot push another's out.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn entry(id: &str, content: &str) -> KnowledgeEntry {
        KnowledgeEntry {
            id: id.to_string(),
            content: content.to_string(),
            tags: vec!["lesson".to_string()],
            confidence: 0.8,
            ..KnowledgeEntry::default()
        }
    }

    /// Append `line` to the file at `path` as another process would: not
    /// through the store.
    fn append(path: &Path, line: &str) {
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("the directory");
        let mut file = File::options()
            .create(true)
            .append(true)
            .open(path)
            .expect("open");
        writeln!(file, "{line}").expect("append");
    }

    fn append_entry(store: &KnowledgeStore, entry: &KnowledgeEntry) {
        append(
            store.path(),
            &serde_json::to_string(entry).expect("an entry"),
        );
    }

    /// Date the file at `path` an hour back, as a file nothing wrote lately.
    fn settle(path: &Path) {
        let file = File::options().write(true).open(path).expect("open");
        file.set_modified(SystemTime::now() - Duration::from_hours(1))
            .expect("date the file");
    }

    fn ids(entries: &[KnowledgeEntry]) -> Vec<&str> {
        entries.iter().map(|entry| entry.id.as_str()).collect()
    }

    /// PERF-07: a settled store is parsed once for any number of queries,
    /// and parsed again when another process writes its file or its
    /// retirement ledger. A file written moments ago is read by every query.
    #[test]
    fn a_settled_store_is_parsed_once_until_one_of_its_files_changes() {
        let _serial = SERIAL.lock();
        let temp = tempfile::tempdir().expect("tempdir");
        let store = KnowledgeStore::for_roko_dir(temp.path().join(".roko"));
        append_entry(&store, &entry("kn-parser", "the parser needs utf-8 input"));
        append_entry(&store, &entry("kn-flaky", "flaky tests pass on a retry"));
        settle(store.path());

        let first = store.snapshot().expect("read");
        let again = store.snapshot().expect("read");
        assert!(Arc::ptr_eq(&first, &again), "parsed twice");
        assert_eq!(ids(&again), ["kn-parser", "kn-flaky"]);

        // Another process appends an entry: the next query reads it, and so
        // does every query while the file is fresh.
        append_entry(&store, &entry("kn-gain", "presets trim their master gain"));
        let grown = store.snapshot().expect("read");
        assert_eq!(ids(&grown), ["kn-parser", "kn-flaky", "kn-gain"]);
        assert!(!Arc::ptr_eq(&grown, &store.snapshot().expect("read")));

        settle(store.path());
        let settled = store.snapshot().expect("read");
        assert!(Arc::ptr_eq(&settled, &store.snapshot().expect("read")));

        // Another process retires an entry: the ledger is part of the
        // version a snapshot is of, settled or not.
        let retirement = RetirementRow {
            schema: RETIREMENT_SCHEMA.to_string(),
            id: "kn-flaky".to_string(),
            action: RetirementAction::Retired,
            at: Utc::now(),
            actor: "human".to_string(),
            reason: "a flaky pass taught it".to_string(),
            found_in: Some("store".to_string()),
            content: None,
        };
        append(
            &store.retired_path(),
            &serde_json::to_string(&retirement).expect("a row"),
        );
        settle(&store.retired_path());
        let retired = store.snapshot().expect("read");
        assert!(!Arc::ptr_eq(&settled, &retired));
        let flaky = retired.iter().find(|entry| entry.id == "kn-flaky");
        assert!(flaky.expect("kept").deprecated);
        assert!(Arc::ptr_eq(&retired, &store.snapshot().expect("read")));
    }

    /// PERF-07: queries read through the snapshot, and the store's own
    /// writes, which rewrite the file or append to the ledger, are seen by
    /// the next query.
    #[test]
    fn queries_see_the_store_s_own_writes() {
        let _serial = SERIAL.lock();
        let temp = tempfile::tempdir().expect("tempdir");
        let roko_dir = temp.path().join(".roko");
        let store = KnowledgeStore::for_roko_dir(&roko_dir);
        append_entry(&store, &entry("kn-parser", "the parser needs utf-8 input"));
        settle(store.path());

        let found = store.query("parser utf-8", 5).expect("query");
        assert_eq!(ids(&found), ["kn-parser"]);
        let stamps = store.stamps().expect("stamps");
        assert!(
            kept(store.path(), stamps).is_some(),
            "the query kept its parse"
        );

        store
            .retire("kn-parser", "wrong", "human", &roko_dir.join("learn"))
            .expect("retire");
        assert!(store.query("parser utf-8", 5).expect("query").is_empty());
        assert!(store.hot_entries().expect("hot entries").is_empty());
    }

    /// A process keeps the snapshots of the stores it queried last, not one
    /// per store it ever queried.
    #[test]
    fn a_process_keeps_the_snapshots_of_the_stores_it_queried_last() {
        let _serial = SERIAL.lock();
        let temp = tempfile::tempdir().expect("tempdir");
        let stores: Vec<KnowledgeStore> = (0..=KEPT)
            .map(|n| {
                let store = KnowledgeStore::for_roko_dir(temp.path().join(format!("{n}/.roko")));
                append_entry(&store, &entry(&format!("kn-{n}"), "a lesson"));
                settle(store.path());
                store.snapshot().expect("read");
                store
            })
            .collect();
        let is_kept =
            |store: &KnowledgeStore| kept(store.path(), store.stamps().expect("stamps")).is_some();
        assert!(!is_kept(&stores[0]), "the least recently used is dropped");
        assert!(stores[1..].iter().all(is_kept));
    }
}
