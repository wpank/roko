//! Where a supervised child's stdout and stderr go (ASYNC-05).
//!
//! A child's output never waits in a pipe nobody reads. Once a pipe's buffer
//! (16–64 KiB) is full, the child's next write blocks: a sidecar that logs on
//! every request then stops answering, while its supervisor still counts it
//! as running and nothing says why. [`ProcessSupervisor::spawn`] therefore
//! either discards a child's output or, when [`SpawnConfig::output_dir`] names
//! a directory, reads both pipes as the child writes them and keeps what they
//! carry in [`STDOUT_LOG`] and [`STDERR_LOG`] there. A file suits an agent
//! sidecar better than serve's own log: the sidecar already writes its
//! tracing to the workspace log, so forwarding its stderr there would repeat
//! each line, and `roko agent start` keeps the output of the sidecars it
//! starts in the same two files, where `roko agent status` points.
//!
//! What is kept is bounded. A log holds at most [`OUTPUT_LOG_MAX_BYTES`]:
//! when the next chunk would pass that, the log becomes `<name>.1`, replacing
//! the one before, and a new log starts, so a stream keeps its newest output,
//! at most twice the bound. A new start in the same directory moves the last
//! start's logs to `<name>.1` first, so a restarted child's previous output
//! is still there to say why it stopped. A log that cannot be written is given
//! up on, and its pipe is still read to the end, so the child never blocks.
//!
//! Each stream is drained by a task of its own, which ends when its pipe
//! closes: when the child, and every process that inherited the pipe, has
//! exited.
//!
//! [`ProcessSupervisor::spawn`]: super::ProcessSupervisor::spawn
//! [`SpawnConfig::output_dir`]: super::SpawnConfig::output_dir

use std::path::{Path, PathBuf};

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tracing::{debug, warn};

/// The file a supervised child's stdout goes to, in its output directory.
pub const STDOUT_LOG: &str = "stdout.log";

/// The file a supervised child's stderr goes to, in its output directory.
pub const STDERR_LOG: &str = "stderr.log";

/// The most one output log holds before it rolls over to `<name>.1`.
pub const OUTPUT_LOG_MAX_BYTES: u64 = 1 << 20;

/// How much of a pipe a drain reads at once; never more than
/// [`OUTPUT_LOG_MAX_BYTES`], so a log never passes the bound.
const CHUNK_BYTES: usize = 8 * 1024;

/// One stream's log: its file and how much it holds.
pub(super) struct OutputLog {
    path: PathBuf,
    file: tokio::fs::File,
    written: u64,
}

impl OutputLog {
    /// Start the log `<dir>/<name>`, creating `dir`. The log an earlier start
    /// left there becomes `<name>.1`.
    pub(super) async fn create(dir: &Path, name: &str) -> std::io::Result<Self> {
        tokio::fs::create_dir_all(dir).await?;
        let path = dir.join(name);
        roll_over(&path).await?;
        let file = tokio::fs::File::create(&path).await?;
        Ok(Self {
            path,
            file,
            written: 0,
        })
    }

    /// Append `bytes`, rolling the log over first when they would take it
    /// past [`OUTPUT_LOG_MAX_BYTES`].
    async fn append(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if self.written > 0 && self.written.saturating_add(len) > OUTPUT_LOG_MAX_BYTES {
            roll_over(&self.path).await?;
            self.file = tokio::fs::File::create(&self.path).await?;
            self.written = 0;
        }
        self.file.write_all(bytes).await?;
        // A `tokio::fs::File` writes in the background: flushed, the bytes are
        // in the file before the next read of the pipe.
        self.file.flush().await?;
        self.written = self.written.saturating_add(len);
        Ok(())
    }
}

/// Move the log at `path`, when there is one, to `<path>.1`, replacing the
/// log there.
async fn roll_over(path: &Path) -> std::io::Result<()> {
    let mut rolled = path.as_os_str().to_owned();
    rolled.push(".1");
    match tokio::fs::rename(path, PathBuf::from(rolled)).await {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Read `pipe` to its end, keeping what it carries in `log`. The child
/// `label` names never waits on the pipe: a log that fails is given up on,
/// and the rest of the output is read and discarded.
pub(super) async fn drain(mut pipe: impl AsyncRead + Unpin, mut log: OutputLog, label: String) {
    let mut chunk = vec![0; CHUNK_BYTES];
    let mut keeping = true;
    loop {
        let read = match pipe.read(&mut chunk).await {
            Ok(0) => return,
            Ok(read) => read,
            Err(error) => {
                debug!(label, %error, "a supervised process's output pipe failed");
                return;
            }
        };
        if keeping && let Err(error) = log.append(&chunk[..read]).await {
            warn!(
                label,
                path = %log.path.display(),
                %error,
                "a supervised process's output log cannot be written; the rest of its output \
                 is discarded"
            );
            keeping = false;
        }
    }
}
