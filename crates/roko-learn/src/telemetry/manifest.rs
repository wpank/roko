//! Reading and writing a run's `manifest.json` (S01 §5.1), and counting the
//! attempts its `attempts.jsonl` records.
//!
//! The manifest is rewritten atomically whenever a process starts or resumes
//! the run ([`RunProvenanceManifest::begin_invocation`]), when the run
//! closes, and when a process's part of the run ends
//! ([`RunProvenanceManifest::end_invocation`]) or is found gone
//! ([`RunProvenanceManifest::record_interruption`]). Its closing counts come
//! from the run's files ([`AttemptTally::read`]), so they cover every
//! invocation, not just the last one.
//!
//! The parts' recorded run times are the run's TIME, by the rule every
//! surface shares (the design system's §4.8): each ended part's run time
//! plus the running part's time so far, never the time the run sat stopped
//! between parts ([`RunProvenanceManifest::run_time_ms`]). A resume carries
//! its earlier parts' ([`RunProvenanceManifest::run_time_before_ms`]), as it
//! carries their spend.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::records::{
    ATTEMPT_OPEN_SCHEMA, AttemptOutcome, MANIFEST_FILE, RunFile, RunInterruption, RunInvocation,
    RunProvenanceManifest, VERDICT_SCHEMA,
};
use crate::error::LearnError;

impl RunProvenanceManifest {
    /// Path of the manifest inside `run_dir` (`RokoLayout::run_dir(run_id)`).
    #[must_use]
    pub fn path_in(run_dir: &Path) -> PathBuf {
        run_dir.join(MANIFEST_FILE)
    }

    /// The manifest in `run_dir`, or `None` when the run has none yet.
    ///
    /// # Errors
    ///
    /// Returns an error when the file exists but cannot be read or parsed.
    pub fn load(run_dir: &Path) -> Result<Option<Self>, LearnError> {
        let path = Self::path_in(run_dir);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(LearnError::Io {
                    path: path.display().to_string(),
                    source,
                });
            }
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| LearnError::Corrupt {
                path: path.display().to_string(),
                reason: error.to_string(),
            })
    }

    /// Write the manifest into `run_dir` atomically, creating the directory.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be written.
    pub fn store(&self, run_dir: &Path) -> Result<(), LearnError> {
        let path = Self::path_in(run_dir);
        roko_fs::atomic::atomic_write_json(&path, self).map_err(|source| LearnError::Io {
            path: path.display().to_string(),
            source,
        })
    }

    /// Record the invocation starting now and return its 1-based ordinal.
    ///
    /// The ordinal follows the recorded ones, and the invocation counts as a
    /// resume when the run has earlier invocations. The invocation keeps its
    /// own harness build and config. The first invocation's become the
    /// run's; a resume under another build or config marks the run
    /// [`mixed_provenance`](Self::mixed_provenance). A closed run is open
    /// again, so its `closed` section is cleared until the run closes anew.
    pub fn begin_invocation(&mut self, mut invocation: RunInvocation) -> u32 {
        invocation.inv = self.next_inv();
        invocation.resumed = !self.invocations.is_empty();
        if invocation.resumed {
            let other_build = invocation
                .harness
                .as_ref()
                .is_some_and(|harness| *harness != self.harness);
            let other_config = invocation
                .config
                .as_ref()
                .is_some_and(|config| *config != self.config);
            self.mixed_provenance |= other_build || other_config;
        } else {
            if let Some(harness) = &invocation.harness {
                self.harness = harness.clone();
            }
            if let Some(config) = &invocation.config {
                self.config = config.clone();
            }
        }
        let inv = invocation.inv;
        self.invocations.push(invocation);
        self.closed = None;
        inv
    }

    /// The latest invocation: the part the run is on, or the one it ended
    /// with.
    #[must_use]
    pub fn latest_invocation(&self) -> Option<&RunInvocation> {
        self.invocations
            .iter()
            .max_by_key(|invocation| invocation.inv)
    }

    /// The invocation whose events are indexed under `index_run_id`
    /// ([`RunInvocation::index_run_id`]).
    #[must_use]
    pub fn invocation_indexed_as(&self, index_run_id: &str) -> Option<&RunInvocation> {
        self.invocations
            .iter()
            .find(|invocation| invocation.index_run_id.as_deref() == Some(index_run_id))
    }

    /// Record that invocation `inv`'s part of the run ended at `ended_at`
    /// (ISO-8601 UTC) with `outcome`, after running `duration_ms`. Returns
    /// whether the manifest has that invocation.
    pub fn end_invocation(
        &mut self,
        inv: u32,
        ended_at: impl Into<String>,
        outcome: impl Into<String>,
        duration_ms: u64,
    ) -> bool {
        let Some(invocation) = self
            .invocations
            .iter_mut()
            .find(|invocation| invocation.inv == inv)
        else {
            return false;
        };
        invocation.ended_at = Some(ended_at.into());
        invocation.outcome = Some(outcome.into());
        invocation.duration_ms = Some(duration_ms);
        true
    }

    /// Record `interruption`: the process of invocation `interruption.inv`
    /// was found gone. Unless that part recorded its end already, it ended
    /// `outcome` at the run's last sign of life (`interruption.at`), having
    /// run from its start to then.
    pub fn record_interruption(&mut self, interruption: RunInterruption, outcome: &str) {
        let part = self
            .invocations
            .iter()
            .find(|invocation| invocation.inv == interruption.inv)
            .filter(|invocation| invocation.ended_at.is_none())
            .map(|invocation| {
                let ran = rfc3339_ms(&interruption.at)
                    .zip(rfc3339_ms(&invocation.started_at))
                    .map_or(0, |(at, started)| {
                        u64::try_from(at.saturating_sub(started)).unwrap_or(0)
                    });
                (invocation.inv, ran)
            });
        if let Some((inv, ran)) = part {
            self.end_invocation(inv, interruption.at.clone(), outcome, ran);
        }
        self.interruptions.push(interruption);
    }

    /// The run time of the parts before invocation `inv`, added up: what
    /// the part that is invocation `inv` carries when it resumes the run
    /// (gap-2cd0ec). 0 for the run's first part; `None` when an earlier part
    /// recorded no run time.
    #[must_use]
    pub fn run_time_before_ms(&self, inv: u32) -> Option<u64> {
        self.invocations
            .iter()
            .filter(|invocation| invocation.inv < inv)
            .try_fold(0_u64, |total, invocation| {
                Some(total.saturating_add(invocation.duration_ms?))
            })
    }

    /// The run's TIME (the design system's §4.8, bug-29f52f): its parts'
    /// run times added up. The latest part, while it records no end, counts
    /// from its start to `now_ms` when that is given (the run is going). The
    /// time the run sat stopped between parts doesn't count.
    ///
    /// `None` when the run has no part, when an ended part recorded no run
    /// time (a manifest written before parts recorded it), or when the
    /// latest part records no end and no `now_ms` is given. A part that
    /// names no event index was recorded before parts recorded their run
    /// time: its `started_at` is when its process opened the manifest, not
    /// when roko accepted the run, so it is not counted from either.
    #[must_use]
    pub fn run_time_ms(&self, now_ms: Option<i64>) -> Option<u64> {
        let latest = self.latest_invocation()?;
        let running = match latest.duration_ms {
            Some(ms) => ms,
            // Recorded before parts recorded their run time.
            None if latest.index_run_id.is_none() => return None,
            None => {
                let started = rfc3339_ms(&latest.started_at)?;
                u64::try_from(now_ms?.saturating_sub(started)).unwrap_or(0)
            }
        };
        self.run_time_before_ms(latest.inv)
            .map(|before| before.saturating_add(running))
    }
}

/// Milliseconds since the Unix epoch of RFC 3339 time `text`.
fn rfc3339_ms(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|at| at.timestamp_millis())
}

/// The attempts a run's `attempts.jsonl` records (S01 SC1:
/// `opened == settled + abandoned`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AttemptTally {
    /// Distinct attempts with an attempt-open line.
    pub opened: u64,
    /// Distinct attempts with a verdict other than `abandoned`.
    pub settled: u64,
    /// Opened attempts with no verdict, or with the `abandoned` verdict a
    /// resume writes for them (bug-b7f6a8): the process died, or the attempt
    /// ended without settling.
    pub abandoned: u64,
}

impl AttemptTally {
    /// Count `(schema_version, attempt_key)` pairs of attempt lines; lines of
    /// other schemas are ignored.
    pub fn from_lines<'a>(lines: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut opened = BTreeSet::new();
        let mut settled = BTreeSet::new();
        for (schema, attempt_key) in lines {
            match schema {
                ATTEMPT_OPEN_SCHEMA => {
                    opened.insert(attempt_key);
                }
                VERDICT_SCHEMA => {
                    settled.insert(attempt_key);
                }
                _ => {}
            }
        }
        let abandoned = opened.difference(&settled).count();
        Self {
            opened: opened.len() as u64,
            settled: settled.len() as u64,
            abandoned: abandoned as u64,
        }
    }

    /// Count the attempts in `run_dir`'s `attempts.jsonl`. A missing file
    /// holds none, and lines that do not parse are skipped.
    ///
    /// # Errors
    ///
    /// Returns an error when the file exists but cannot be read.
    pub fn read(run_dir: &Path) -> Result<Self, LearnError> {
        #[derive(Deserialize)]
        struct Line {
            schema_version: String,
            attempt_key: String,
            #[serde(default)]
            outcome: Option<AttemptOutcome>,
        }

        let path = RunFile::Attempts.path_in(run_dir);
        let io_error = |source: io::Error| LearnError::Io {
            path: path.display().to_string(),
            source,
        };
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(io_error(error)),
        };
        let mut lines = Vec::new();
        for line in BufReader::new(file).lines() {
            let line = line.map_err(io_error)?;
            if let Ok(line) = serde_json::from_str::<Line>(line.trim()) {
                lines.push(line);
            }
        }
        // A resume's `abandoned` verdict leaves its attempt abandoned.
        Ok(Self::from_lines(
            lines
                .iter()
                .filter(|line| line.outcome != Some(AttemptOutcome::Abandoned))
                .map(|line| (line.schema_version.as_str(), line.attempt_key.as_str())),
        ))
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::telemetry::records::{
        AttemptIdentity, AttemptKey, AttemptOpenRecord, AttemptOutcome, AttemptVerdictRecord,
        ConfigHashProvenance, HarnessProvenance, RUN_MANIFEST_SCHEMA, RunClosed, RunInterruption,
    };
    use crate::telemetry::writer::{TelemetryWriter, TelemetryWriterConfig};

    const RUN: &str = "gr-7f3c2a91";

    fn identity(task: &str, attempt: u32) -> AttemptIdentity {
        AttemptIdentity::new(&AttemptKey::new(RUN, "loop-census", task, attempt))
    }

    #[test]
    fn manifest_invocations_number_resumes_and_reopen_a_closed_run() {
        let dir = TempDir::new().expect("tempdir");
        assert_eq!(RunProvenanceManifest::load(dir.path()).expect("load"), None);

        let mut manifest = RunProvenanceManifest::new(RUN, "plan_run");
        let first = manifest.begin_invocation(RunInvocation {
            pid: 41,
            ..RunInvocation::default()
        });
        manifest.closed = Some(RunClosed {
            status: "interrupted".to_string(),
            ..RunClosed::default()
        });
        manifest.store(dir.path()).expect("store");

        let mut resumed = RunProvenanceManifest::load(dir.path())
            .expect("load")
            .expect("the stored manifest");
        assert_eq!(resumed, manifest);
        let second = resumed.begin_invocation(RunInvocation::default());
        assert_eq!((first, second), (1, 2));
        let resumes: Vec<bool> = resumed.invocations.iter().map(|i| i.resumed).collect();
        assert_eq!(resumes, [false, true]);
        assert_eq!(resumed.closed, None, "a resumed run is open again");
        assert_eq!(resumed.schema_version, RUN_MANIFEST_SCHEMA);
    }

    /// An invocation that ran `sha` with config `hash`.
    fn build(sha: &str, hash: &str) -> RunInvocation {
        RunInvocation {
            harness: Some(HarnessProvenance {
                sha: sha.to_string(),
                ..HarnessProvenance::default()
            }),
            config: Some(ConfigHashProvenance {
                hash: hash.to_string(),
                ..ConfigHashProvenance::default()
            }),
            ..RunInvocation::default()
        }
    }

    #[test]
    fn a_resume_under_another_build_records_its_own_harness_and_config() {
        let dir = TempDir::new().expect("tempdir");
        let mut manifest = RunProvenanceManifest::new(RUN, "plan_run");
        manifest.begin_invocation(build("aaa1111", "b3:one"));
        assert_eq!(
            manifest.harness.sha, "aaa1111",
            "the first build is the run's"
        );
        assert_eq!(manifest.config.hash, "b3:one");
        manifest.begin_invocation(build("aaa1111", "b3:one"));
        assert!(
            !manifest.mixed_provenance,
            "the same build and config resumed"
        );
        manifest.store(dir.path()).expect("store");

        let mut resumed = RunProvenanceManifest::load(dir.path())
            .expect("load")
            .expect("the stored manifest");
        assert_eq!(resumed.begin_invocation(build("bbb2222", "b3:one")), 3);
        assert!(resumed.mixed_provenance, "another build resumed the run");
        assert_eq!(
            resumed.harness.sha, "aaa1111",
            "the run keeps its first build"
        );
        resumed.store(dir.path()).expect("store");

        // The file says which build and config each invocation ran under.
        let stored = std::fs::read_to_string(RunProvenanceManifest::path_in(dir.path()))
            .expect("read manifest.json");
        let json: serde_json::Value = serde_json::from_str(&stored).expect("manifest JSON");
        assert_eq!(json["mixed_provenance"], true);
        let invocations: Vec<(u64, &str, &str)> = json["invocations"]
            .as_array()
            .expect("invocations")
            .iter()
            .map(|invocation| {
                (
                    invocation["inv"].as_u64().unwrap_or(0),
                    invocation["harness"]["sha"].as_str().unwrap_or_default(),
                    invocation["config"]["hash"].as_str().unwrap_or_default(),
                )
            })
            .collect();
        assert_eq!(
            invocations,
            [
                (1, "aaa1111", "b3:one"),
                (2, "aaa1111", "b3:one"),
                (3, "bbb2222", "b3:one"),
            ]
        );

        // A config change alone mixes a run too, including one whose earlier
        // invocations predate per-invocation provenance.
        let mut legacy = RunProvenanceManifest::new(RUN, "plan_run");
        legacy.harness.sha = "aaa1111".to_string();
        legacy.config.hash = "b3:one".to_string();
        legacy.invocations.push(RunInvocation {
            inv: 1,
            ..RunInvocation::default()
        });
        legacy.begin_invocation(build("aaa1111", "b3:one"));
        assert!(!legacy.mixed_provenance);
        legacy.begin_invocation(build("aaa1111", "b3:two"));
        assert!(legacy.mixed_provenance, "another config resumed the run");
    }

    /// bug-dceafd: a run closed `interrupted` because its process was gone
    /// keeps the record of that when a resume opens it again, and a manifest
    /// written before interruptions were recorded still loads.
    #[test]
    fn a_resumed_run_keeps_the_interruptions_that_closed_it() {
        let dir = TempDir::new().expect("tempdir");
        let mut manifest = RunProvenanceManifest::new(RUN, "plan_run");
        manifest.begin_invocation(RunInvocation {
            pid: 41,
            ..RunInvocation::default()
        });
        manifest.store(dir.path()).expect("store");
        let stored = std::fs::read_to_string(RunProvenanceManifest::path_in(dir.path()))
            .expect("read the manifest");
        assert!(
            !stored.contains("interruptions"),
            "a run never interrupted writes none: {stored}"
        );

        manifest.interruptions.push(RunInterruption {
            at: "2026-10-15T15:02:00.000Z".to_string(),
            detected_at: "2026-10-15T15:20:00.000Z".to_string(),
            inv: 1,
            pid: 41,
            reason: "roko stopped while this run was going".to_string(),
        });
        manifest.closed = Some(RunClosed {
            status: "interrupted".to_string(),
            ..RunClosed::default()
        });
        manifest.store(dir.path()).expect("store");

        let mut resumed = RunProvenanceManifest::load(dir.path())
            .expect("load")
            .expect("the stored manifest");
        assert_eq!(resumed, manifest);
        resumed.begin_invocation(RunInvocation::default());
        assert_eq!(resumed.closed, None, "a resumed run is open again");
        assert_eq!(resumed.interruptions, manifest.interruptions);
    }

    /// A part of `RUN` that roko accepted at `started_at`, its events under
    /// `index_run_id`.
    fn part(started_at: &str, index_run_id: &str) -> RunInvocation {
        RunInvocation {
            started_at: started_at.to_string(),
            index_run_id: Some(index_run_id.to_string()),
            ..RunInvocation::default()
        }
    }

    /// bug-29f52f, gap-1ac9eb: each part records when and how it ended and
    /// how long it ran; the run's TIME is their run times added up, the
    /// running part's counted to now, and never the days the run sat stopped
    /// between parts. A resume carries its earlier parts' run time.
    #[test]
    fn a_runs_time_is_the_sum_of_its_parts() {
        let ms = |at: &str| rfc3339_ms(at).expect("an RFC 3339 time");
        let mut manifest = RunProvenanceManifest::new(RUN, "plan_run");
        assert_eq!(manifest.run_time_ms(Some(0)), None, "no part yet");
        manifest.begin_invocation(part("2026-11-12T10:00:00.000Z", RUN));
        let running = ms("2026-11-12T10:01:30.000Z");
        assert_eq!(manifest.run_time_ms(Some(running)), Some(90_000));
        assert_eq!(manifest.run_time_ms(None), None, "it runs");
        assert!(manifest.end_invocation(1, "2026-11-12T10:11:51.416Z", "failed", 711_416));
        assert!(!manifest.end_invocation(9, "2026-11-12T10:11:51.416Z", "failed", 1));

        // Resumed two days later, under serve's id.
        manifest.begin_invocation(part("2026-11-14T09:00:00.000Z", "serve-2"));
        assert_eq!(manifest.run_time_before_ms(2), Some(711_416));
        assert_eq!(manifest.run_time_before_ms(1), Some(0));
        let now = ms("2026-11-14T09:00:05.000Z");
        assert_eq!(manifest.run_time_ms(Some(now)), Some(716_416));
        assert!(manifest.end_invocation(2, "2026-11-14T09:25:43.382Z", "succeeded", 1_543_382));
        assert_eq!(manifest.run_time_ms(None), Some(2_254_798));
        assert_eq!(manifest.run_time_ms(Some(now)), Some(2_254_798));
        assert_eq!(
            manifest
                .invocation_indexed_as("serve-2")
                .map(|part| part.inv),
            Some(2)
        );
        assert!(manifest.invocation_indexed_as("serve-9").is_none());

        // The file says how each part ended.
        let dir = TempDir::new().expect("tempdir");
        manifest.store(dir.path()).expect("store");
        let loaded = RunProvenanceManifest::load(dir.path())
            .expect("load")
            .expect("the stored manifest");
        let parts: Vec<_> = loaded
            .invocations
            .iter()
            .map(|part| {
                (
                    part.index_run_id.as_deref(),
                    part.outcome.as_deref(),
                    part.duration_ms,
                )
            })
            .collect();
        assert_eq!(
            parts,
            [
                (Some(RUN), Some("failed"), Some(711_416)),
                (Some("serve-2"), Some("succeeded"), Some(1_543_382)),
            ]
        );
    }

    /// A manifest written before parts recorded their run time still loads,
    /// and says it doesn't know the run's TIME rather than count one part.
    #[test]
    fn a_manifest_without_run_times_reads_and_knows_no_time() {
        let old = serde_json::json!({
            "schema_version": RUN_MANIFEST_SCHEMA,
            "run_id": RUN,
            "kind": "plan_run",
            "invocations": [
                {"inv": 1, "started_at": "2026-11-12T10:00:00.000Z", "pid": 41, "host": "local"},
                {"inv": 2, "started_at": "2026-11-14T09:00:00.000Z", "resumed": true, "pid": 42,
                 "host": "local"},
            ],
            "closed": {"ended_at": "2026-11-14T09:25:43.382Z", "status": "succeeded"},
        });
        let mut manifest: RunProvenanceManifest =
            serde_json::from_value(old).expect("an old manifest reads");
        assert!(
            manifest
                .invocations
                .iter()
                .all(|part| part.duration_ms.is_none()
                    && part.ended_at.is_none()
                    && part.index_run_id.is_none())
        );
        assert_eq!(manifest.run_time_ms(None), None);
        assert_eq!(manifest.run_time_before_ms(2), None);
        // Nor while its old part runs: its start is when it opened the
        // manifest, not when roko accepted the run.
        let mut running = RunProvenanceManifest::new(RUN, "plan_run");
        running.begin_invocation(RunInvocation {
            started_at: "2026-11-12T10:00:00.000Z".to_string(),
            ..RunInvocation::default()
        });
        let later = rfc3339_ms("2026-11-12T10:01:00.000Z").expect("a time");
        assert_eq!(running.run_time_ms(Some(later)), None);
        // A resume by a newer roko records its own part; the earlier ones
        // still say nothing.
        manifest.begin_invocation(part("2026-11-15T09:00:00.000Z", "serve-3"));
        manifest.end_invocation(3, "2026-11-15T09:01:00.000Z", "succeeded", 60_000);
        assert_eq!(manifest.run_time_ms(None), None);
    }

    /// A part whose process was found gone ended interrupted at the run's
    /// last sign of life, having run from its start to then; a part that
    /// recorded its end keeps it.
    #[test]
    fn an_interrupted_part_ends_at_the_runs_last_sign_of_life() {
        let mut manifest = RunProvenanceManifest::new(RUN, "plan_run");
        manifest.begin_invocation(part("2026-11-12T10:00:00.000Z", RUN));
        let gone = |inv: u32| RunInterruption {
            at: "2026-11-12T10:04:10.500Z".to_string(),
            detected_at: "2026-11-12T11:00:00.000Z".to_string(),
            inv,
            pid: 41,
            reason: "roko stopped while this run was going".to_string(),
        };
        manifest.record_interruption(gone(1), "interrupted");
        let first = &manifest.invocations[0];
        assert_eq!(
            (
                first.ended_at.as_deref(),
                first.outcome.as_deref(),
                first.duration_ms
            ),
            (
                Some("2026-11-12T10:04:10.500Z"),
                Some("interrupted"),
                Some(250_500)
            )
        );
        assert_eq!(manifest.interruptions.len(), 1);
        manifest.record_interruption(gone(1), "interrupted");
        assert_eq!(manifest.invocations[0].duration_ms, Some(250_500));
        assert_eq!(manifest.interruptions.len(), 2, "each finding is kept");
    }

    #[test]
    fn attempt_tally_counts_abandoned_attempts_from_the_attempts_log() {
        let dir = TempDir::new().expect("tempdir");
        assert_eq!(
            AttemptTally::read(dir.path()).expect("tally"),
            AttemptTally::default()
        );
        let writer = TelemetryWriter::spawn(dir.path(), TelemetryWriterConfig::default())
            .expect("spawn writer");
        for (task, attempt) in [("T1", 1), ("T2", 1), ("T2", 2)] {
            assert!(writer.submit(AttemptOpenRecord::new(identity(task, attempt), 0)));
        }
        for (task, attempt) in [("T1", 1), ("T2", 1)] {
            let verdict =
                AttemptVerdictRecord::settle(identity(task, attempt), AttemptOutcome::Passed, true);
            assert!(writer.submit(verdict));
        }
        assert_eq!(writer.close().written, 5);

        let tally = AttemptTally::read(dir.path()).expect("tally");
        let expected = AttemptTally {
            opened: 3,
            settled: 2,
            abandoned: 1,
        };
        assert_eq!(tally, expected);
    }
}
