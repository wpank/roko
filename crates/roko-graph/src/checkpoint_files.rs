//! Setting a checkpoint's files aside (`<file>.bak.<stamp>`) when a run starts over, and putting
//! them back, so that they always travel together.
//!
//! # Moves are journaled
//!
//! A checkpoint is several files: its manifest and the files the manifest names (an Activity log
//! and, for a plan checkpoint written before schema v5, a cost ledger). One rename moves one file,
//! so a process killed between two renames would leave them split (bug-6c84f4): the manifest set
//! aside under one stamp while its log stays live, the next set-aside moving the log under another
//! stamp, and a restore bringing back a manifest whose committed records are gone. So each move is
//! recorded first, in `<manifest>.moving` beside the manifest ([`PendingMove`], written and synced
//! before the first rename), then the files are renamed, the manifest last, and the directory is
//! synced before the record is removed. Whatever acts on the checkpoint next, a run preparing it,
//! another move or a restore, first finishes a move that a crash left part way
//! ([`CheckpointFiles::finish_pending_move`]), under the same stamp.
//!
//! Plan checkpoints (roko-cli's `graph_checkpoint`) and Hot Graph checkpoints ([`crate::hot`])
//! both move their files through this module.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Which way a [`PendingMove`] moves a checkpoint's files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveDirection {
    /// From their live names to the set-aside names.
    SetAside,
    /// From the set-aside names back to the live ones.
    PutBack,
}

/// A move of a checkpoint's files between their live names and the names they are set aside
/// under at `stamp`, as recorded before its first rename (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingMove {
    /// The `.bak.<stamp>` of the set-aside names.
    pub stamp: u128,
    /// Which way the files go.
    pub direction: MoveDirection,
}

/// The files of one checkpoint, which move together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointFiles {
    /// The files the manifest names, in the order they move.
    pub named: Vec<PathBuf>,
    /// The manifest, which moves last: a manifest under its new name means its files are there
    /// already.
    pub manifest: PathBuf,
}

/// The name checkpoint file `path` is set aside under at `stamp`: `checkpoint.json` goes to
/// `checkpoint.json.bak.<stamp>`.
#[must_use]
pub fn set_aside_name(path: &Path, stamp: u128) -> PathBuf {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("state");
    path.with_extension(format!("{extension}.bak.{stamp}"))
}

impl CheckpointFiles {
    /// Every file, in the order a move renames them: the named files, then the manifest.
    fn in_order(&self) -> impl Iterator<Item = &Path> {
        self.named
            .iter()
            .map(PathBuf::as_path)
            .chain(std::iter::once(self.manifest.as_path()))
    }

    /// Where a move of these files is recorded while it runs: `<manifest>.moving`.
    #[must_use]
    pub fn pending_move_path(&self) -> PathBuf {
        let mut name = self
            .manifest
            .file_name()
            .map_or_else(|| "checkpoint.json".into(), std::ffi::OsString::from);
        name.push(".moving");
        self.manifest.with_file_name(name)
    }

    /// Each file `pending` moves that is under its old name, as `(from, to)`, in move order.
    fn renames(&self, pending: PendingMove) -> Vec<(PathBuf, PathBuf)> {
        self.in_order()
            .map(|live| {
                let aside = set_aside_name(live, pending.stamp);
                match pending.direction {
                    MoveDirection::SetAside => (live.to_path_buf(), aside),
                    MoveDirection::PutBack => (aside, live.to_path_buf()),
                }
            })
            .filter(|(from, _)| from.exists())
            .collect()
    }

    /// Move these files as `pending` says, journaled (see the module docs). A move that a crash
    /// left part way is finished first. Returns where the files that existed went, the manifest
    /// last.
    ///
    /// # Errors
    ///
    /// When a file's new name is taken (nothing moves then), or a file cannot be renamed or the
    /// record written, synced or removed.
    pub fn move_files(&self, pending: PendingMove) -> io::Result<Vec<PathBuf>> {
        self.finish_pending_move()?;
        let renames = self.renames(pending);
        if renames.is_empty() {
            return Ok(Vec::new());
        }
        refuse_taken_names(&renames)?;
        let journal = self.pending_move_path();
        roko_core::io::atomic_write_json(&journal, &pending).map_err(|error| {
            context(
                error,
                format_args!("record the Graph checkpoint move in {}", journal.display()),
            )
        })?;
        self.rename_and_sync(&renames)?;
        remove_move_record(&journal)?;
        Ok(renames.into_iter().map(|(_, to)| to).collect())
    }

    /// Finish the move of these files that a crash left part way: rename the files its record
    /// names that are still under their old names, then remove the record. Nothing happens when
    /// no move is recorded.
    ///
    /// # Errors
    ///
    /// When the record cannot be read, or a file is under both its old name and its new one,
    /// which only something other than roko does: the operator decides which to keep.
    pub fn finish_pending_move(&self) -> io::Result<()> {
        let journal = self.pending_move_path();
        let bytes = match std::fs::read(&journal) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(context(
                    error,
                    format_args!("read the Graph checkpoint move {}", journal.display()),
                ));
            }
        };
        let pending: PendingMove = serde_json::from_slice(&bytes).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "parse the Graph checkpoint move {}: {error}",
                    journal.display()
                ),
            )
        })?;
        let renames = self.renames(pending);
        refuse_taken_names(&renames).map_err(|error| {
            context(
                error,
                format_args!(
                    "finish the Graph checkpoint move recorded in {}",
                    journal.display()
                ),
            )
        })?;
        // The renames done before the crash may not be durable yet: sync even when none is left
        // to do.
        self.rename_and_sync(&renames)?;
        remove_move_record(&journal)?;
        tracing::warn!(
            manifest = %self.manifest.display(),
            stamp = %pending.stamp,
            direction = ?pending.direction,
            files = renames.len(),
            "finished moving a Graph checkpoint's files that an interrupted process left part way"
        );
        Ok(())
    }

    /// Set these files aside under a `.bak.<unix ms>` suffix, journaled ([`Self::move_files`]),
    /// never over an earlier set-aside checkpoint. Returns the name the manifest went to, or the
    /// first file's when there was no manifest, and `None` when there was nothing to set aside.
    ///
    /// # Errors
    ///
    /// As [`Self::move_files`].
    pub fn set_aside(&self) -> io::Result<Option<PathBuf>> {
        self.finish_pending_move()?;
        let mut stamp = unix_ms();
        while self
            .in_order()
            .any(|path| set_aside_name(path, stamp).exists())
        {
            stamp += 1;
        }
        let moved = self.move_files(PendingMove {
            stamp,
            direction: MoveDirection::SetAside,
        })?;
        let manifest = set_aside_name(&self.manifest, stamp);
        Ok(if moved.contains(&manifest) {
            Some(manifest)
        } else {
            moved.into_iter().next()
        })
    }

    /// Rename each of `renames`, in order, then sync the manifest's directory, which holds them
    /// all, so the renames survive a power loss.
    fn rename_and_sync(&self, renames: &[(PathBuf, PathBuf)]) -> io::Result<()> {
        for (from, to) in renames {
            std::fs::rename(from, to).map_err(|error| {
                context(
                    error,
                    format_args!(
                        "move Graph checkpoint file {} to {}",
                        from.display(),
                        to.display()
                    ),
                )
            })?;
        }
        let directory = self.manifest.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Graph checkpoint manifest has no parent directory",
            )
        })?;
        roko_core::io::sync_dir(directory).map_err(|error| {
            context(
                error,
                format_args!("sync Graph checkpoint directory {}", directory.display()),
            )
        })
    }
}

/// Fail when any of `renames`' new names is taken.
fn refuse_taken_names(renames: &[(PathBuf, PathBuf)]) -> io::Result<()> {
    match renames.iter().find(|(_, to)| to.exists()) {
        Some((from, to)) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "cannot move Graph checkpoint file {}: {} is in the way",
                from.display(),
                to.display()
            ),
        )),
        None => Ok(()),
    }
}

/// Remove the record of a move whose renames are durable. A power loss can bring the record back;
/// the next [`CheckpointFiles::finish_pending_move`] then finds every file moved already and
/// removes it again.
fn remove_move_record(journal: &Path) -> io::Result<()> {
    std::fs::remove_file(journal).map_err(|error| {
        context(
            error,
            format_args!("remove the Graph checkpoint move {}", journal.display()),
        )
    })
}

/// `error` with what was being done when it happened in front of its message, of the same kind.
fn context(error: io::Error, doing: std::fmt::Arguments<'_>) -> io::Error {
    io::Error::new(error.kind(), format!("{doing}: {error}"))
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(dir: &Path) -> CheckpointFiles {
        CheckpointFiles {
            named: vec![dir.join("activities.jsonl"), dir.join("costs.json")],
            manifest: dir.join("checkpoint.json"),
        }
    }

    /// The journal's format is what a plan checkpoint's set-aside has recorded since bug-6c84f4:
    /// a move an older binary left part way is finished by this one.
    #[test]
    fn the_move_record_keeps_its_format() {
        let pending = PendingMove {
            stamp: 1_700_000_000_000,
            direction: MoveDirection::PutBack,
        };
        assert_eq!(
            serde_json::to_string(&pending).expect("serialize"),
            r#"{"stamp":1700000000000,"direction":"put_back"}"#
        );
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            files(dir.path()).pending_move_path(),
            dir.path().join("checkpoint.json.moving")
        );
    }

    /// A set-aside moves every file that exists under one stamp, the manifest last, and a put-back
    /// brings them back; a file in the way of a move stops it before anything moves.
    #[test]
    fn files_move_together_and_never_over_another_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let files = files(dir.path());
        std::fs::write(&files.manifest, b"manifest").expect("manifest");
        std::fs::write(&files.named[0], b"log").expect("log");

        let manifest = files.set_aside().expect("set aside").expect("moved");
        let stamp: u128 = manifest
            .to_str()
            .and_then(|name| name.rsplit_once(".bak."))
            .and_then(|(_, stamp)| stamp.parse().ok())
            .expect("stamped");
        assert_eq!(manifest, set_aside_name(&files.manifest, stamp));
        assert_eq!(
            std::fs::read(set_aside_name(&files.named[0], stamp)).expect("log aside"),
            b"log"
        );
        assert!(!files.manifest.exists() && !files.named[0].exists());
        assert!(!files.pending_move_path().exists());

        std::fs::write(&files.manifest, b"in the way").expect("a new manifest");
        let put_back = PendingMove {
            stamp,
            direction: MoveDirection::PutBack,
        };
        let error = files
            .move_files(put_back)
            .expect_err("a file is in the way");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(
            set_aside_name(&files.named[0], stamp).exists(),
            "nothing moved"
        );

        std::fs::remove_file(&files.manifest).expect("clear the way");
        files.move_files(put_back).expect("put back");
        assert_eq!(
            std::fs::read(&files.manifest).expect("manifest"),
            b"manifest"
        );
        assert_eq!(std::fs::read(&files.named[0]).expect("log"), b"log");
    }
}
