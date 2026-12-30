//! Request-path file I/O off the async workers.
//!
//! Handlers run on tokio's worker threads, which serve every request, SSE
//! stream and MCP call. A handler that reads or writes files with `std::fs`
//! (a directory walk, a JSONL scan, a checkpoint load) holds its worker until
//! the disk answers, and a few such requests at once stall the whole server
//! (ASYNC-08). Such a handler does the work in [`blocking_io`], on tokio's
//! blocking pool, and awaits it. The runs, MCP, status and plan diff routes do;
//! the CLI runtime does the same for the plan, checkpoint and effect reads
//! serve awaits from it.

use crate::error::ApiError;

/// Run `operation` on tokio's blocking pool and await its result. A panic in
/// it is an internal error, not a dead worker.
pub(crate) async fn blocking_io<T, F>(operation: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, ApiError> + Send + 'static,
{
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| ApiError::internal(format!("a blocking file worker failed: {error}")))?
}
