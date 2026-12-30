//! roko's daily file log, where every command's tracing goes.
//!
//! The files are `.roko/roko.log.<date>`, or `serve-tui.log.<date>` for a
//! terminal UI (`init_tracing` in `main.rs`).
//!
//! The day's file is opened on the first line written, never at startup, so
//! a command that writes nothing to the log, a read-only view above all,
//! leaves the workspace as it found it: no day's file, and no `.roko` where
//! there was none (bug-7dc3ef). The first line creates a missing `.roko`
//! private (`roko_core::roko_dir`). The log keeps the newest
//! [`DAILY_LOG_FILES_KEPT`] days' files: opening a day's file deletes the
//! older ones (bug-77381a). A log that cannot be opened drops its lines
//! rather than stop the command.

use std::io::{self, Write};
use std::path::PathBuf;

use roko_core::layout::DAILY_LOG_FILES_KEPT;
use tracing_appender::rolling::{RollingFileAppender, Rotation};

/// A daily log in `dir`, its files named `<prefix>.<date>`, that opens the
/// day's file when the first line comes.
pub struct DailyFileLog {
    dir: PathBuf,
    prefix: String,
    state: State,
}

enum State {
    /// Nothing written yet.
    Unopened,
    /// Writing the day's file.
    Open(RollingFileAppender),
    /// It could not be opened: lines are dropped.
    Failed,
}

impl DailyFileLog {
    /// A log of `<prefix>.<date>` files in `dir`; nothing is created yet.
    pub fn new(dir: impl Into<PathBuf>, prefix: impl Into<String>) -> Self {
        Self {
            dir: dir.into(),
            prefix: prefix.into(),
            state: State::Unopened,
        }
    }

    fn appender(&mut self) -> Option<&mut RollingFileAppender> {
        if matches!(self.state, State::Unopened) {
            self.state = match self.open() {
                Ok(appender) => State::Open(appender),
                Err(error) => {
                    eprintln!(
                        "roko: cannot open the log in {}: {error}",
                        self.dir.display()
                    );
                    State::Failed
                }
            };
        }
        match &mut self.state {
            State::Open(appender) => Some(appender),
            State::Unopened | State::Failed => None,
        }
    }

    fn open(&self) -> io::Result<RollingFileAppender> {
        // A missing `.roko` is created private. One that exists is left to
        // the commands to tighten: this runs on the log's own thread, where a
        // warning that it was tightened would only come back here.
        if !self.dir.exists() {
            roko_core::roko_dir::create_dir_all(&self.dir)?;
        }
        RollingFileAppender::builder()
            .rotation(Rotation::DAILY)
            .filename_prefix(&self.prefix)
            .max_log_files(DAILY_LOG_FILES_KEPT)
            .build(&self.dir)
            .map_err(io::Error::other)
    }
}

impl Write for DailyFileLog {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.appender() {
            Some(appender) => appender.write(buf),
            None => Ok(buf.len()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.state {
            State::Open(appender) => appender.flush(),
            State::Unopened | State::Failed => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// bug-7dc3ef: a log nothing is written to creates nothing, not even its
    /// directory, so a read-only view leaves the workspace as it was.
    #[test]
    fn a_log_nothing_is_written_to_creates_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let roko = tmp.path().join(".roko");
        let mut log = DailyFileLog::new(&roko, "roko.log");
        log.flush().unwrap();
        drop(log);
        assert!(!roko.exists());
    }

    /// bug-77381a: the first line opens the day's file, creating `.roko`
    /// private, and opening it leaves only the newest
    /// [`DAILY_LOG_FILES_KEPT`] of the log's files; other files stay.
    #[test]
    fn a_day_log_keeps_only_its_newest_files() {
        let tmp = tempfile::tempdir().unwrap();
        let roko = tmp.path().join(".roko");
        std::fs::create_dir(&roko).unwrap();
        for day in 1..=20 {
            std::fs::write(roko.join(format!("roko.log.2026-11-{day:02}")), "old\n").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        std::fs::write(roko.join("roko.toml"), "").unwrap();
        std::fs::write(roko.join("serve-tui.log.2026-11-01"), "").unwrap();

        let mut log = DailyFileLog::new(&roko, "roko.log");
        log.write_all(b"the first line\n").unwrap();
        log.flush().unwrap();

        let names = files(&roko);
        let logs: Vec<&String> = names
            .iter()
            .filter(|name| name.starts_with("roko.log."))
            .collect();
        assert_eq!(logs.len(), DAILY_LOG_FILES_KEPT, "{names:?}");
        assert!(
            !names.contains(&"roko.log.2026-11-01".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"roko.log.2026-11-20".to_string()),
            "{names:?}"
        );
        assert!(names.contains(&"roko.toml".to_string()));
        assert!(names.contains(&"serve-tui.log.2026-11-01".to_string()));
        let today = logs
            .iter()
            .map(|name| std::fs::read_to_string(roko.join(name)).unwrap())
            .any(|text| text == "the first line\n");
        assert!(today, "the line went to the day's file");
    }
}
