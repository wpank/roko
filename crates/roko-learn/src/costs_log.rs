//! `.roko/learn/costs.jsonl`: one [`CostRecord`] per paid model call, appended
//! by the paths that make one (plan runs, chat, ACP, research, plan writing,
//! distillation, roko serve and its provider probe, the per-agent sidecar,
//! dream cycles), and read back by `roko status`, the daily ceiling
//! ([`crate::spend_ceilings`]) and serve's views.
//!
//! # One appender
//!
//! Every writer appends through [`CostsLog`]: one record per line, under the
//! file's `<file>.lock`, rotated to a timestamped archive at
//! `roko_fs::log_rotation::ROTATE_AT_MB` (`append_jsonl_line_sync`).
//! A writer that appended without the lock could land its row in an archive a
//! concurrent rotation had just renamed away, and a reader of the live file
//! would never see it.
//!
//! # Reading a day
//!
//! A record is appended before the rotation that archives it, so the rows of
//! one UTC day are in the live file and in the archives rotated that day or
//! later. [`CostsLog::spend_on`], [`CostsLog::daily_cost`] and [`DayLog`], the
//! incremental reader behind the daily ceiling, read those, so a rotation
//! hides no spend from them. [`CostsLog::read_all`] and the totals built on
//! it read the live file only. Retention (`roko_fs::retention`) keeps the
//! archives last written in the past 35 days, the 31 `roko status` sums and
//! a margin: a reader of more days than that would miss the older ones.

use std::collections::BTreeMap;
use std::io::{self, BufRead as _, Seek as _};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{collections::HashMap, hash::Hash};

use chrono::{DateTime, Utc};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::costs_db::CostRecord;
use crate::telemetry::CostSource;

/// The models whose rates estimated calls of run `run_id`, from the cost
/// rows at `costs_path` keyed by its attempts (`attempt_key`
/// `"<run>:<plan>:<task>:<attempt>"`): calls on a model roko has no rate
/// for, counted at the fallback rate (`priced_as`, SL-02). Each model once,
/// in the order the rows name them; empty when none of the run's calls was
/// estimated, or the log cannot be read. A run view marks its SPENT by it
/// and leaves the number as it is (gap-fc9855).
#[must_use]
pub fn run_priced_as(costs_path: &Path, run_id: &str) -> Vec<String> {
    runs_priced_as(costs_path, &[run_id])
        .remove(run_id)
        .unwrap_or_default()
}

/// [`run_priced_as`] of each of `run_ids`, from one read of the log: a view
/// that lists many runs (`roko status`) reads the file once, not once per
/// run (PERF-06). A run none of whose calls was estimated has no entry.
#[must_use]
pub fn runs_priced_as(costs_path: &Path, run_ids: &[&str]) -> HashMap<String, Vec<String>> {
    #[derive(serde::Deserialize)]
    struct Row {
        #[serde(default)]
        attempt_key: Option<String>,
        #[serde(default)]
        priced_as: Option<String>,
    }

    let mut models: HashMap<String, Vec<String>> = HashMap::new();
    let Ok(file) = std::fs::File::open(costs_path) else {
        return models;
    };
    let prefixes: Vec<(&str, String)> = run_ids
        .iter()
        .map(|run_id| (*run_id, format!("{run_id}:")))
        .collect();
    for line in io::BufReader::new(file).lines().map_while(Result::ok) {
        if !line.contains("\"priced_as\"") {
            continue;
        }
        let Ok(Row {
            attempt_key: Some(key),
            priced_as: Some(model),
        }) = serde_json::from_str::<Row>(&line)
        else {
            continue;
        };
        for (run_id, prefix) in &prefixes {
            if key.starts_with(prefix.as_str()) {
                let run = models.entry((*run_id).to_string()).or_default();
                if !run.contains(&model) {
                    run.push(model.clone());
                }
            }
        }
    }
    models
}

/// What a [`CostsLog`] recorded on one UTC calendar day.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DaySpend {
    /// Sum of the day's priced calls, in USD.
    pub cost_usd: f64,
    /// Calls whose cost is unknown: recorded at $0 although they used
    /// tokens, so never priced, or at a cost that is negative or not a
    /// number. Their cost is unknown, not zero.
    pub unpriced_calls: usize,
}

impl DaySpend {
    /// Count `record` in this day's spend.
    fn add(&mut self, record: &CostRecord) {
        if is_unpriced(record) {
            self.unpriced_calls += 1;
        } else {
            self.cost_usd += record.cost_usd;
        }
    }
}

/// The append-only JSONL log of [`CostRecord`] values (see the module docs).
#[derive(Debug, Clone)]
pub struct CostsLog {
    path: PathBuf,
}

impl CostsLog {
    /// The log at `path`. Its directory is made by the first append.
    #[must_use]
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Create parent directories and return a log at `path`.
    ///
    /// # Errors
    ///
    /// Returns an error when parent directories cannot be created.
    pub async fn open_creating(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        Ok(Self { path })
    }

    /// Path to the underlying JSONL file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append one [`CostRecord`] as one JSON line.
    ///
    /// # Errors
    ///
    /// Returns an error for serialization or file I/O failures.
    pub async fn append(&self, record: &CostRecord) -> io::Result<()> {
        self.append_row(record).await
    }

    /// Append `records`, one line each.
    ///
    /// # Errors
    ///
    /// Returns an error for serialization or file I/O failures.
    pub async fn append_all(&self, records: &[CostRecord]) -> io::Result<()> {
        let lines = records
            .iter()
            .map(serialize_row)
            .collect::<io::Result<Vec<_>>>()?;
        if lines.is_empty() {
            return Ok(());
        }
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            lines.iter().try_for_each(|line| append_line(&path, line))
        })
        .await
        .map_err(io::Error::other)?
    }

    /// Append `row`, a [`CostRecord`] or a row that flattens one beside more
    /// fields (a plan run's attempt-keyed row), as one JSON line.
    ///
    /// # Errors
    ///
    /// Returns an error for serialization or file I/O failures.
    pub async fn append_row(&self, row: &impl serde::Serialize) -> io::Result<()> {
        self.append_line(serialize_row(row)?).await
    }

    /// Append `line`, one row already serialized.
    ///
    /// # Errors
    ///
    /// Returns an error for file I/O failures.
    pub async fn append_line(&self, line: String) -> io::Result<()> {
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || append_line(&path, &line))
            .await
            .map_err(io::Error::other)?
    }

    /// [`Self::append_line`] on the calling thread, for a caller outside the
    /// async runtime.
    ///
    /// # Errors
    ///
    /// Returns an error for file I/O failures.
    pub fn append_line_sync(&self, line: &str) -> io::Result<()> {
        append_line(&self.path, line)
    }

    /// Read all valid records of the live file; malformed lines are skipped.
    /// Rotated archives are not read (see the module docs).
    ///
    /// # Errors
    ///
    /// Returns an error only for file open/read failures.
    pub async fn read_all(&self) -> io::Result<Vec<CostRecord>> {
        let file = match tokio::fs::File::open(&self.path).await {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err),
        };
        let reader = BufReader::new(file);
        let mut lines = reader.lines();
        let mut out = Vec::new();
        while let Some(line) = lines.next_line().await? {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(record) = serde_json::from_str::<CostRecord>(trimmed) {
                out.push(record);
            }
        }
        Ok(out)
    }

    /// Return the total recorded cost in USD: the sum of the priced calls.
    /// A call whose cost is unknown is left out, and
    /// [`Self::unpriced_calls`] counts it (backlog 2109).
    ///
    /// # Errors
    ///
    /// Returns an error if the underlying log cannot be read.
    pub async fn total_cost(&self) -> io::Result<f64> {
        let total: f64 = self
            .read_all()
            .await?
            .into_iter()
            .filter(|record| !is_unpriced(record))
            .map(|record| record.cost_usd)
            .sum();
        Ok(total.max(0.0))
    }

    /// How many recorded calls have an unknown cost, which
    /// [`Self::total_cost`] leaves out (backlog 2109).
    ///
    /// # Errors
    ///
    /// Returns an error if the underlying log cannot be read.
    pub async fn unpriced_calls(&self) -> io::Result<usize> {
        Ok(self
            .read_all()
            .await?
            .iter()
            .filter(|record| is_unpriced(record))
            .count())
    }

    /// The part of [`Self::total_cost`] priced from estimated usage
    /// (`cost_source` `estimated`): usage a call streamed before it was
    /// cancelled or timed out, which no provider reported. Totals show it
    /// apart (gap-288e38).
    ///
    /// # Errors
    ///
    /// Returns an error if the underlying log cannot be read.
    pub async fn estimated_cost(&self) -> io::Result<f64> {
        let total: f64 = self
            .read_all()
            .await?
            .into_iter()
            .filter(|record| record.cost_source == CostSource::Estimated)
            .map(|record| record.cost_usd)
            .sum();
        Ok(total.max(0.0))
    }

    /// The part of [`Self::total_cost`] counted at the fallback rate: calls
    /// on a model roko has no rate for, estimated at the price snapshot's
    /// priciest model's rates, whose rows name that model (`priced_as`,
    /// SL-02). Totals show it apart, as an estimate (gap-fc9855).
    ///
    /// # Errors
    ///
    /// Returns an error if the underlying log cannot be read.
    pub async fn fallback_cost(&self) -> io::Result<f64> {
        let total: f64 = self
            .read_all()
            .await?
            .into_iter()
            .filter(|record| record.priced_as.is_some() && !is_unpriced(record))
            .map(|record| record.cost_usd)
            .sum();
        Ok(total.max(0.0))
    }

    /// Aggregate recorded cost by model slug.
    ///
    /// # Errors
    ///
    /// Returns an error if the underlying log cannot be read.
    pub async fn cost_by_model(&self) -> io::Result<HashMap<String, f64>> {
        Ok(aggregate_costs(self.read_all().await?, |record| {
            record.model.clone()
        }))
    }

    /// Aggregate recorded cost by plan id.
    ///
    /// # Errors
    ///
    /// Returns an error if the underlying log cannot be read.
    pub async fn cost_by_plan(&self) -> io::Result<HashMap<String, f64>> {
        Ok(aggregate_costs(self.read_all().await?, |record| {
            record.plan_id.clone()
        }))
    }

    /// Return a zero-filled daily cost breakdown for the most recent `days`
    /// calendar days, ordered oldest-to-newest: each day's priced spend,
    /// rotated archives included.
    ///
    /// # Errors
    ///
    /// Returns an error if the underlying log cannot be read.
    pub async fn daily_cost(&self, days: usize) -> io::Result<Vec<(String, f64)>> {
        self.daily_cost_through(Utc::now().date_naive(), days).await
    }

    /// [`Self::daily_cost`] for the `days` calendar days that end on `today`.
    async fn daily_cost_through(
        &self,
        today: chrono::NaiveDate,
        days: usize,
    ) -> io::Result<Vec<(String, f64)>> {
        if days == 0 {
            return Ok(Vec::new());
        }
        let first = u64::try_from(days - 1)
            .ok()
            .and_then(|back| today.checked_sub_days(chrono::Days::new(back)))
            .unwrap_or(chrono::NaiveDate::MIN);
        let path = self.path.clone();
        let totals = tokio::task::spawn_blocking(move || {
            let mut log = DayLog::new(path);
            log.rescan(first)?;
            Ok::<_, io::Error>(log.days)
        })
        .await
        .map_err(io::Error::other)??;

        let mut out = Vec::with_capacity(days);
        for offset in (0..days).rev() {
            let day = today - chrono::Duration::days(offset as i64);
            out.push((
                day.format("%Y-%m-%d").to_string(),
                totals
                    .get(&day)
                    .map_or(0.0, |spend| spend.cost_usd.max(0.0)),
            ));
        }
        Ok(out)
    }

    /// What the log recorded on `day` (UTC calendar day), rotated archives
    /// included: the priced spend, and how many calls have an unknown cost.
    /// Records whose timestamp does not parse belong to no day.
    ///
    /// # Errors
    ///
    /// Returns an error if the underlying log cannot be read.
    pub async fn spend_on(&self, day: chrono::NaiveDate) -> io::Result<DaySpend> {
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || DayLog::new(path).spend_on(day))
            .await
            .map_err(io::Error::other)?
    }

    /// Return the recent cost rate for the last `window` of wall-clock time.
    ///
    /// The result is expressed in USD/minute.
    ///
    /// # Errors
    ///
    /// Returns an error if the underlying log cannot be read.
    pub async fn recent_cost_rate(&self, window: Duration) -> io::Result<f64> {
        let records = self.read_all().await?;
        Ok(recent_cost_rate_from_records(&records, window))
    }

    /// Return `true` when the recent cost rate exceeds `threshold`.
    ///
    /// Uses a conservative 15-minute window by default.
    ///
    /// # Errors
    ///
    /// Returns an error if the underlying log cannot be read.
    pub async fn is_cost_spike(&self, threshold: f64) -> io::Result<bool> {
        Ok(self.recent_cost_rate(DEFAULT_COST_SPIKE_WINDOW).await? > threshold)
    }
}

/// `row` as one JSON line.
fn serialize_row(row: &impl serde::Serialize) -> io::Result<String> {
    serde_json::to_string(row).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Append `line` to the log at `path`, the one way a row reaches it (see the
/// module docs).
fn append_line(path: &Path, line: &str) -> io::Result<()> {
    let max_mb = roko_fs::log_rotation::ROTATE_AT_MB;
    roko_fs::log_rotation::append_jsonl_line_sync(path, line.as_bytes(), max_mb).map(|_| ())
}

/// An incremental reader of the spend a [`CostsLog`] holds by UTC day,
/// rotated archives included, behind the daily ceiling. Each read takes the
/// rows appended to the live file since the last; after the live file is
/// rotated, replaced or truncated, it reads the day's generations again from
/// the start. A line still being written is left for the next read.
#[derive(Debug)]
pub struct DayLog {
    path: PathBuf,
    /// The live file it read last and how far.
    live: Option<LiveRead>,
    /// The earliest day its reads cover: the archives rotated that day or
    /// later were read.
    from: Option<chrono::NaiveDate>,
    /// The spend of every row read so far, by day.
    days: BTreeMap<chrono::NaiveDate, DaySpend>,
}

/// How far a [`DayLog`] read one generation of the live file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LiveRead {
    /// The file's identity, to tell a rotation from an append.
    identity: Option<(u64, u64)>,
    offset: u64,
}

impl DayLog {
    /// A reader of the log at `path` that has read nothing yet.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            live: None,
            from: None,
            days: BTreeMap::new(),
        }
    }

    /// What the log holds for `day`, after reading what was appended since
    /// the last read.
    ///
    /// # Errors
    ///
    /// Returns an error when the log or one of its archives exists and
    /// cannot be read.
    pub fn spend_on(&mut self, day: chrono::NaiveDate) -> io::Result<DaySpend> {
        let continues = self.from.is_some_and(|from| from <= day) && self.read_tail()?;
        if !continues {
            self.rescan(day)?;
        }
        // Days before the one asked for are not asked for again.
        let yesterday = day.pred_opt().unwrap_or(day);
        self.days.retain(|kept, _| *kept >= yesterday);
        Ok(self.days.get(&day).copied().unwrap_or_default())
    }

    /// Read the live file's rows appended since the last read. `false` when
    /// the file it read was rotated, replaced or truncated since: then only
    /// a rescan counts the day.
    fn read_tail(&mut self) -> io::Result<bool> {
        let Some(read) = self.live else {
            return Ok(false);
        };
        let Some(meta) = live_metadata(&self.path)? else {
            return Ok(read.offset == 0 && read.identity.is_none());
        };
        if file_identity(&meta) != read.identity || meta.len() < read.offset {
            return Ok(false);
        }
        if meta.len() > read.offset {
            let offset = self.read_file(read.offset, true)?;
            self.live = Some(LiveRead { offset, ..read });
        }
        Ok(true)
    }

    /// Forget what was read, and read the archives rotated on `from` or
    /// later and the live file from their starts.
    fn rescan(&mut self, from: chrono::NaiveDate) -> io::Result<()> {
        self.days.clear();
        self.live = None;
        self.from = Some(from);
        for archive in roko_fs::log_rotation::discover_archives_sync(&self.path)? {
            if roko_fs::log_rotation::archive_rotation_date(&archive).is_some_and(|on| on >= from) {
                let file = std::fs::File::open(&archive)?;
                fold_lines(&mut self.days, file, 0, false)?;
            }
        }
        let live = live_metadata(&self.path)?;
        let offset = match live {
            Some(_) => self.read_file(0, true)?,
            None => 0,
        };
        self.live = Some(LiveRead {
            identity: live.as_ref().and_then(file_identity),
            offset,
        });
        Ok(())
    }

    /// Fold the live file's rows from `offset` into the days; returns how far
    /// it read: to the end of its last complete line when `whole_lines`.
    fn read_file(&mut self, offset: u64, whole_lines: bool) -> io::Result<u64> {
        let file = match std::fs::File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(offset),
            Err(error) => return Err(error),
        };
        fold_lines(&mut self.days, file, offset, whole_lines)
    }
}

/// The live file's metadata, `None` when it does not exist. Anything but a
/// file there cannot be read as the log.
fn live_metadata(path: &Path) -> io::Result<Option<std::fs::Metadata>> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(meta)),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "it is not a regular file",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The device and inode of a file, which a rotation's rename gives to the
/// archive and a fresh live file does not share.
#[cfg(unix)]
fn file_identity(meta: &std::fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    Some((meta.dev(), meta.ino()))
}

/// Without inodes, a rotation shows only as a live file shorter than what
/// was read of the last.
#[cfg(not(unix))]
fn file_identity(_meta: &std::fs::Metadata) -> Option<(u64, u64)> {
    None
}

/// Fold the rows of `file` from `offset` into `days`, by the UTC day of each
/// row's timestamp; malformed lines are skipped. Returns the offset after the
/// last line folded: with `whole_lines`, a last line without its newline is
/// left unread, for a writer may still be writing it.
fn fold_lines(
    days: &mut BTreeMap<chrono::NaiveDate, DaySpend>,
    mut file: std::fs::File,
    offset: u64,
    whole_lines: bool,
) -> io::Result<u64> {
    file.seek(io::SeekFrom::Start(offset))?;
    let mut reader = io::BufReader::new(file);
    let mut line = Vec::new();
    let mut read_to = offset;
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 || (whole_lines && line.last() != Some(&b'\n')) {
            return Ok(read_to);
        }
        read_to += read as u64;
        let text = String::from_utf8_lossy(&line);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(record) = serde_json::from_str::<CostRecord>(trimmed)
            && let Some(day) = record_timestamp(&record).map(|at| at.date_naive())
        {
            days.entry(day).or_default().add(&record);
        }
    }
}

/// Default lookback window for cost-spike detection.
pub const DEFAULT_COST_SPIKE_WINDOW: Duration = Duration::from_mins(15);

fn recent_cost_rate_from_records(records: &[CostRecord], window: Duration) -> f64 {
    if window.is_zero() {
        return 0.0;
    }

    let Ok(window_chrono) = chrono::Duration::from_std(window) else {
        return 0.0;
    };
    let cutoff = Utc::now() - window_chrono;
    let recent_cost: f64 = records
        .iter()
        .filter_map(|record| record_timestamp(record).map(|ts| (ts, record.cost_usd)))
        .filter(|(ts, _)| *ts >= cutoff)
        .map(|(_, cost)| cost)
        .sum();

    recent_cost / (window.as_secs_f64() / 60.0)
}

/// Whether `record`'s cost is unknown. A row that says whether its call was
/// priced (backlog 2109) is taken at its word, unless its cost is negative or
/// not a finite number. A row that does not say is unpriced when it recorded
/// $0 although the call used tokens, which a free model's row does too.
#[must_use]
pub fn is_unpriced(record: &CostRecord) -> bool {
    let valid = record.cost_usd.is_finite() && record.cost_usd >= 0.0;
    if let Some(priced) = record.priced {
        return !priced || !valid;
    }
    let tokens = record
        .input_tokens
        .saturating_add(record.output_tokens)
        .saturating_add(record.cached_tokens);
    !valid || (record.cost_usd <= f64::EPSILON && tokens > 0)
}

fn record_timestamp(record: &CostRecord) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&record.timestamp)
        .ok()
        .map(|timestamp| timestamp.with_timezone(&Utc))
}

fn aggregate_costs<K, F>(records: Vec<CostRecord>, mut key_fn: F) -> HashMap<K, f64>
where
    K: Eq + Hash,
    F: FnMut(&CostRecord) -> K,
{
    let mut out = HashMap::new();
    for record in records {
        *out.entry(key_fn(&record)).or_default() += record.cost_usd;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as ChronoDuration;
    use tempfile::TempDir;

    /// The UTC day these tests' records are stamped on, and the day they
    /// read, whatever the clock says: a test that stamped records with the
    /// clock and then asked the clock for "today" would read the day after
    /// them when it ran across midnight UTC.
    fn day() -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 6, 15).expect("a date")
    }

    /// Noon (UTC) of [`day`].
    fn noon() -> DateTime<Utc> {
        day().and_hms_opt(12, 0, 0).expect("noon").and_utc()
    }

    fn record(task: &str, cost: f64) -> CostRecord {
        CostRecord {
            timestamp: noon().to_rfc3339(),
            model: "claude-opus-4-6".to_string(),
            provider: "anthropic".to_string(),
            role: "Implementer".to_string(),
            plan_id: "plan-1".to_string(),
            task_id: task.to_string(),
            complexity_band: "standard".to_string(),
            input_tokens: 100,
            output_tokens: 50,
            cached_tokens: 0,
            cost_usd: cost,
            duration_ms: 1234,
            success: true,
            session_id: "sess-1".to_string(),
            cost_source: CostSource::Unknown,
            priced: None,
            api_equiv_usd: None,
            price_snapshot_id: None,
            priced_as: None,
        }
    }

    /// backlog 2109: a row that says whether its call was priced is taken at
    /// its word. A flagged free call cost $0 and is priced; a flagged
    /// unpriced call is unpriced. A row that does not say is still inferred.
    #[tokio::test]
    async fn spend_counts_flagged_unpriced_rows() {
        let tmp = TempDir::new().unwrap();
        let log = CostsLog::at(tmp.path().join("costs.jsonl"));
        let free = CostRecord {
            priced: Some(true),
            ..record("free", 0.0)
        };
        let unpriced = CostRecord {
            priced: Some(false),
            ..record("unpriced", 0.0)
        };
        assert!(!is_unpriced(&free));
        assert!(is_unpriced(&unpriced));
        assert!(is_unpriced(&record("legacy", 0.0)), "$0 with tokens");
        log.append_all(&[record("priced", 0.5), free, unpriced])
            .await
            .unwrap();

        let spend = log.spend_on(day()).await.unwrap();
        assert!((spend.cost_usd - 0.5).abs() < 1e-9, "{spend:?}");
        assert_eq!(spend.unpriced_calls, 1);
        assert_eq!(log.unpriced_calls().await.unwrap(), 1);
        assert!((log.total_cost().await.unwrap() - 0.5).abs() < 1e-9);
    }

    /// A day's spend sums its priced calls, counts the calls whose cost is
    /// unknown, and leaves other days and undated records out.
    #[tokio::test]
    async fn spend_on_counts_one_day_and_tells_unpriced_calls_apart() {
        let tmp = TempDir::new().unwrap();
        let log = CostsLog::at(tmp.path().join("costs.jsonl"));
        let free = CostRecord {
            input_tokens: 0,
            output_tokens: 0,
            ..record("free", 0.0)
        };
        let yesterday = CostRecord {
            timestamp: (noon() - ChronoDuration::days(1)).to_rfc3339(),
            ..record("yesterday", 5.0)
        };
        let undated = CostRecord {
            timestamp: "not a timestamp".to_string(),
            ..record("undated", 5.0)
        };
        log.append_all(&[
            record("priced", 0.25),
            record("priced", 0.5),
            record("unpriced", 0.0),
            record("negative", -1.0),
            free,
            yesterday,
            undated,
        ])
        .await
        .unwrap();

        let spend = log.spend_on(day()).await.unwrap();
        assert!((spend.cost_usd - 0.75).abs() < 1e-9, "{spend:?}");
        assert_eq!(spend.unpriced_calls, 2);

        let missing = CostsLog::at(tmp.path().join("missing.jsonl"));
        assert_eq!(missing.spend_on(day()).await.unwrap(), DaySpend::default());
    }

    /// bug-cc81ce: a day's rows still count once the log rotates them into an
    /// archive, and a row appended after the rotation counts beside them.
    #[tokio::test]
    async fn a_days_rows_count_after_the_log_rotates() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("costs.jsonl");
        let log = CostsLog::at(&path);
        log.append_all(&[record("before-1", 0.25), record("before-2", 0.5)])
            .await
            .unwrap();
        let rotated = roko_fs::log_rotation::rotate_if_needed(&path, 0)
            .await
            .unwrap()
            .expect("a zero-megabyte threshold rotates the log");
        assert!(rotated.archive_path.exists());
        log.append(&record("after", 1.0)).await.unwrap();

        let spend = log.spend_on(day()).await.unwrap();
        assert!((spend.cost_usd - 1.75).abs() < 1e-9, "{spend:?}");
        let daily = log.daily_cost_through(day(), 1).await.unwrap();
        assert!((daily[0].1 - 1.75).abs() < 1e-9, "{daily:?}");
    }

    /// gap-e35f2b: retention, which roko serve and `roko cache prune` apply
    /// (`roko_fs::retention`), keeps every archive the 31 days `roko status`
    /// sums read, so the month's spend reads the same after it, and lets an
    /// older archive go.
    #[tokio::test]
    async fn retention_keeps_the_archives_of_the_month_roko_status_sums() {
        let tmp = TempDir::new().unwrap();
        let roko_dir = tmp.path().join(".roko");
        let path = roko_dir.join("learn/costs.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let now = Utc::now();
        let today = now.date_naive();
        let row = |days_ago: i64, cost: f64| {
            let record = CostRecord {
                timestamp: (now - ChronoDuration::days(days_ago)).to_rfc3339(),
                ..record("task", cost)
            };
            serde_json::to_string(&record).unwrap() + "\n"
        };
        // An archive rotated `days_ago` days ago, holding a row of the day
        // before, last written when it was rotated.
        let archive = |days_ago: i64, cost: f64| {
            let rotated = today - ChronoDuration::days(days_ago);
            let file =
                path.with_file_name(format!("costs.{}T000000Z.jsonl", rotated.format("%Y%m%d")));
            std::fs::write(&file, row(days_ago + 1, cost)).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&file)
                .unwrap()
                .set_modified(
                    std::time::SystemTime::now()
                        - Duration::from_secs(u64::try_from(days_ago).unwrap() * 86_400),
                )
                .unwrap();
            file
        };
        std::fs::write(&path, row(0, 1.0)).unwrap();
        let last_quarter = archive(40, 4.0);
        let this_month = archive(20, 2.0);
        let newest = archive(2, 8.0);
        let log = CostsLog::at(&path);
        let month = |days: Vec<(String, f64)>| days.iter().map(|(_, usd)| usd).sum::<f64>();
        let before = month(log.daily_cost_through(today, 31).await.unwrap());
        assert!((before - 11.0).abs() < 1e-9, "{before}");

        let policy = roko_fs::retention::default_retention_policies()
            .into_iter()
            .find(|policy| policy.artifact == "learn/costs.jsonl")
            .unwrap();
        roko_fs::retention::apply_policies(&roko_dir, &[policy], false);

        assert!(!last_quarter.exists(), "older than the month");
        assert!(this_month.exists() && newest.exists());
        let after = month(log.daily_cost_through(today, 31).await.unwrap());
        assert!((after - before).abs() < 1e-9, "{before} then {after}");
    }

    /// A [`DayLog`] reads the rows appended since its last read; a line still
    /// being written waits for its newline, and other days' rows count for
    /// their own day.
    #[tokio::test]
    async fn a_day_log_reads_the_new_rows_and_waits_for_a_whole_line() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("costs.jsonl");
        let log = CostsLog::at(&path);
        let mut reader = DayLog::new(&path);
        assert_eq!(reader.spend_on(day()).unwrap(), DaySpend::default());

        log.append(&record("one", 0.25)).await.unwrap();
        let yesterday = CostRecord {
            timestamp: (noon() - ChronoDuration::days(1)).to_rfc3339(),
            ..record("yesterday", 9.0)
        };
        log.append(&yesterday).await.unwrap();
        assert!((reader.spend_on(day()).unwrap().cost_usd - 0.25).abs() < 1e-9);

        // Half a line: it counts once its newline lands.
        let line = serde_json::to_string(&record("two", 0.5)).unwrap();
        let (start, rest) = line.split_at(line.len() / 2);
        {
            use std::io::Write as _;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            file.write_all(start.as_bytes()).unwrap();
            assert!((reader.spend_on(day()).unwrap().cost_usd - 0.25).abs() < 1e-9);
            file.write_all(rest.as_bytes()).unwrap();
            file.write_all(b"\n").unwrap();
        }
        let spend = reader.spend_on(day()).unwrap();
        assert!((spend.cost_usd - 0.75).abs() < 1e-9, "{spend:?}");
    }

    /// bug-cc81ce: a [`DayLog`] that read the live file before it rotated reads
    /// the day's generations again, so the rows the rotation archived, and
    /// those appended since, all count once.
    #[tokio::test]
    async fn a_day_log_counts_each_row_once_across_a_rotation() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("costs.jsonl");
        let log = CostsLog::at(&path);
        let mut reader = DayLog::new(&path);
        log.append(&record("before", 0.25)).await.unwrap();
        assert!((reader.spend_on(day()).unwrap().cost_usd - 0.25).abs() < 1e-9);

        roko_fs::log_rotation::rotate_if_needed(&path, 0)
            .await
            .unwrap()
            .expect("rotated");
        log.append(&record("after", 0.5)).await.unwrap();
        let spend = reader.spend_on(day()).unwrap();
        assert!((spend.cost_usd - 0.75).abs() < 1e-9, "{spend:?}");
        log.append(&record("later", 1.0)).await.unwrap();
        let spend = reader.spend_on(day()).unwrap();
        assert!((spend.cost_usd - 1.75).abs() < 1e-9, "{spend:?}");
    }

    /// Every writer appends through the one locked appender: a plan run's
    /// attempt-keyed row reads back as the record it flattens.
    #[tokio::test]
    async fn an_attempt_keyed_row_reads_back_as_its_record() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("learn").join("costs.jsonl");
        let log = CostsLog::at(&path);
        let mut row = serde_json::to_value(record("keyed", 0.5)).unwrap();
        row.as_object_mut()
            .unwrap()
            .insert("attempt_key".into(), "run:plan-1:keyed:1".into());
        log.append_row(&row).await.unwrap();
        log.append_line_sync(&serde_json::to_string(&record("sync", 0.25)).unwrap())
            .unwrap();
        assert!(
            path.with_extension("jsonl.lock").exists(),
            "appended under the lock"
        );

        let all = log.read_all().await.unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].task_id, "keyed");
        assert!((log.spend_on(day()).await.unwrap().cost_usd - 0.75).abs() < 1e-9);
    }

    #[tokio::test]
    async fn append_and_read_roundtrip() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("costs.jsonl");
        let log = CostsLog::at(&path);
        let r1 = record("t1", 0.1);
        let r2 = record("t2", 0.2);

        log.append(&r1).await.unwrap();
        log.append(&r2).await.unwrap();

        let all = log.read_all().await.unwrap();
        assert_eq!(all, vec![r1, r2]);
    }

    #[tokio::test]
    async fn append_all_writes_batch() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("costs.jsonl");
        let log = CostsLog::at(&path);
        let batch = vec![record("t1", 0.1), record("t2", 0.2), record("t3", 0.3)];
        log.append_all(&batch).await.unwrap();
        let all = log.read_all().await.unwrap();
        assert_eq!(all.len(), 3);
    }

    #[tokio::test]
    async fn read_all_skips_malformed_lines() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("costs.jsonl");
        tokio::fs::write(
            &path,
            format!(
                "{}\n{}\n{}\n",
                serde_json::to_string(&record("ok-1", 0.1)).unwrap(),
                "{ malformed json",
                serde_json::to_string(&record("ok-2", 0.2)).unwrap()
            ),
        )
        .await
        .unwrap();
        let log = CostsLog::at(&path);
        let all = log.read_all().await.unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].task_id, "ok-1");
        assert_eq!(all[1].task_id, "ok-2");
    }

    #[tokio::test]
    async fn recent_cost_rate_and_spike_detection_use_recent_records_only() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("costs.jsonl");
        let log = CostsLog::at(&path);
        let now = Utc::now();
        let recent = CostRecord {
            timestamp: now.to_rfc3339(),
            ..record("recent", 0.75)
        };
        let stale = CostRecord {
            timestamp: (now - ChronoDuration::minutes(30)).to_rfc3339(),
            ..record("stale", 4.0)
        };
        log.append_all(&[recent.clone(), stale]).await.unwrap();

        let rate = log
            .recent_cost_rate(Duration::from_secs(10 * 60))
            .await
            .unwrap();
        assert!(rate > 0.0);
        assert!(rate < 1.0);
        assert!(log.is_cost_spike(0.01).await.unwrap());
        assert!(!log.is_cost_spike(100.0).await.unwrap());
    }

    #[tokio::test]
    async fn cost_aggregations_cover_model_plan_and_daily_trends() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("costs.jsonl");
        let log = CostsLog::at(&path);
        let today = day();
        let make_record =
            |date: chrono::NaiveDate, hour: u32, model: &str, plan: &str, cost: f64| CostRecord {
                timestamp: date.and_hms_opt(hour, 0, 0).unwrap().and_utc().to_rfc3339(),
                model: model.to_string(),
                provider: "anthropic".to_string(),
                role: "Implementer".to_string(),
                plan_id: plan.to_string(),
                task_id: format!("{plan}-{hour}"),
                complexity_band: "standard".to_string(),
                input_tokens: 100,
                output_tokens: 50,
                cached_tokens: 0,
                cost_usd: cost,
                duration_ms: 1234,
                success: true,
                session_id: "sess-1".to_string(),
                cost_source: CostSource::Unknown,
                priced: None,
                api_equiv_usd: None,
                price_snapshot_id: None,
                priced_as: None,
            };

        let two_days_ago = today - ChronoDuration::days(2);
        let yesterday = today - ChronoDuration::days(1);
        log.append_all(&[
            make_record(two_days_ago, 9, "glm-5.1", "plan-a", 1.25),
            make_record(yesterday, 10, "glm-5.1", "plan-b", 2.50),
            make_record(today, 11, "claude-opus-4-6", "plan-a", 3.75),
        ])
        .await
        .unwrap();

        assert!((log.total_cost().await.unwrap() - 7.50).abs() < f64::EPSILON);

        let by_model = log.cost_by_model().await.unwrap();
        assert!((by_model["glm-5.1"] - 3.75).abs() < f64::EPSILON);
        assert!((by_model["claude-opus-4-6"] - 3.75).abs() < f64::EPSILON);

        let by_plan = log.cost_by_plan().await.unwrap();
        assert!((by_plan["plan-a"] - 5.00).abs() < f64::EPSILON);
        assert!((by_plan["plan-b"] - 2.50).abs() < f64::EPSILON);

        let daily = log.daily_cost_through(today, 3).await.unwrap();
        assert_eq!(daily.len(), 3);
        assert_eq!(daily[0].0, two_days_ago.format("%Y-%m-%d").to_string());
        assert_eq!(daily[1].0, yesterday.format("%Y-%m-%d").to_string());
        assert_eq!(daily[2].0, today.format("%Y-%m-%d").to_string());
        assert!((daily[0].1 - 1.25).abs() < f64::EPSILON);
        assert!((daily[1].1 - 2.50).abs() < f64::EPSILON);
        assert!((daily[2].1 - 3.75).abs() < f64::EPSILON);
    }

    /// gap-288e38: a row says where its usage came from. A row from before the
    /// field reads `unknown`, a Graph row's flattened `cost_source` is read
    /// back, and estimated spend is summed apart from the total.
    #[tokio::test]
    async fn rows_carry_their_cost_source_and_estimates_are_summed_apart() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("costs.jsonl");
        let mut old = serde_json::to_value(record("old", 0.5)).unwrap();
        old.as_object_mut().unwrap().remove("cost_source");
        let estimated = CostRecord {
            cost_source: CostSource::Estimated,
            ..record("timed-out", 0.25)
        };
        let mut graph = serde_json::to_value(&estimated).unwrap();
        let fields = graph.as_object_mut().unwrap();
        fields.insert("attempt_key".into(), "run:plan-1:timed-out:1".into());
        fields.insert("outcome".into(), "timeout".into());
        let reported = CostRecord {
            cost_source: CostSource::CliUsage,
            ..record("passed", 1.0)
        };
        let reported = serde_json::to_string(&reported).unwrap();
        tokio::fs::write(&path, format!("{old}\n{graph}\n{reported}\n"))
            .await
            .unwrap();

        let log = CostsLog::at(&path);
        let sources: Vec<CostSource> = log
            .read_all()
            .await
            .unwrap()
            .into_iter()
            .map(|record| record.cost_source)
            .collect();
        assert_eq!(
            sources,
            [
                CostSource::Unknown,
                CostSource::Estimated,
                CostSource::CliUsage
            ]
        );
        assert!((log.total_cost().await.unwrap() - 1.75).abs() < 1e-9);
        assert!((log.estimated_cost().await.unwrap() - 0.25).abs() < 1e-9);
    }

    /// gap-fc9855: the part of the total counted at the fallback rate, for
    /// calls on a model with no price, is summed apart from the rest; and a
    /// run's estimated calls name the rates that priced them, once each,
    /// whatever another run's rows say.
    #[tokio::test]
    async fn the_log_tells_estimates_at_the_fallback_rate_apart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("costs.jsonl");
        let row = |key: &str, cost_usd: f64, priced_as: Option<&str>| {
            let mut row = serde_json::to_value(CostRecord {
                priced: Some(true),
                priced_as: priced_as.map(str::to_string),
                ..record("task", cost_usd)
            })
            .unwrap();
            row.as_object_mut()
                .unwrap()
                .insert("attempt_key".into(), key.into());
            row.to_string()
        };
        let rows = [
            row("run-1:plan:T1:1", 0.035, Some("claude-fable-5-1")),
            row("run-1:plan:T2:1", 0.5, None),
            row("run-1:plan:T3:1", 0.015, Some("claude-fable-5-1")),
            row("run-10:plan:T1:1", 0.2, Some("gpt-5.5")),
        ];
        tokio::fs::write(&path, rows.join("\n") + "\n")
            .await
            .unwrap();

        let log = CostsLog::at(&path);
        assert!((log.total_cost().await.unwrap() - 0.75).abs() < 1e-9);
        assert!((log.fallback_cost().await.unwrap() - 0.25).abs() < 1e-9);
        assert_eq!(run_priced_as(&path, "run-1"), ["claude-fable-5-1"]);
        assert_eq!(run_priced_as(&path, "run-10"), ["gpt-5.5"]);
        assert!(run_priced_as(&path, "run-2").is_empty());
        assert!(run_priced_as(&dir.path().join("missing.jsonl"), "run-1").is_empty());

        // PERF-06: one read answers for every run, as a read per run would.
        let runs = runs_priced_as(&path, &["run-1", "run-10", "run-2"]);
        assert_eq!(runs["run-1"], ["claude-fable-5-1"]);
        assert_eq!(runs["run-10"], ["gpt-5.5"]);
        assert!(!runs.contains_key("run-2"), "{runs:?}");
    }
}
