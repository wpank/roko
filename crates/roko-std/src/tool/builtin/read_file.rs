//! `read_file` — read a UTF-8 file from the worktree.
//!
//! Category: [`ToolCategory::Read`]. Permission: read-only.
//! Concurrency: [`ToolConcurrency::Parallel`]. Idempotent: yes.

use async_trait::async_trait;
use roko_core::defaults::DEFAULT_MAX_FILE_READ_BYTES;
use roko_core::tool::{
    Artifact, ToolCall, ToolCategory, ToolConcurrency, ToolContext, ToolDef, ToolError,
    ToolHandler, ToolPermission, ToolResult, ToolSchema,
};

use super::sandbox::{require_string, require_within_worktree};

/// Canonical `snake_case` name.
pub const NAME: &str = "read_file";

/// Human-readable description sent to the LLM.
pub const DESCRIPTION: &str = "Read the contents of a UTF-8 file from the worktree.";

/// Build the [`ToolDef`] for `read_file`.
#[must_use]
pub fn tool_def() -> ToolDef {
    super::std_tool_def(
        NAME,
        DESCRIPTION,
        ToolCategory::Read,
        ToolPermission::read_only(),
    )
    .with_parameters(ToolSchema::from_value(serde_json::json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "Relative path within the worktree to read."
            },
            "offset": {
                "type": "integer",
                "description": "Line offset to start reading from (0-based)."
            },
            "limit": {
                "type": "integer",
                "description": "Maximum number of lines to return."
            }
        },
        "required": ["path"],
        "additionalProperties": false
    })))
    .with_concurrency(ToolConcurrency::Parallel)
    .with_idempotent(true)
    .with_timeout_ms(30_000)
}

/// Handler for `read_file` (§36.14).
///
/// Returns the file's text, or the lines that `offset` (0-based) and `limit`
/// ask for when the call gives either.
#[derive(Debug, Clone, Copy, Default)]
pub struct Handler;

#[async_trait]
impl ToolHandler for Handler {
    fn name(&self) -> &str {
        NAME
    }

    async fn execute(&self, call: ToolCall, ctx: &ToolContext) -> ToolResult {
        let rel_path = match require_string(&call.arguments, "path") {
            Ok(p) => p,
            Err(e) => return ToolResult::Err(e),
        };
        let absolute = match require_within_worktree(ctx.worktree(), &rel_path) {
            Ok(p) => p,
            Err(e) => return ToolResult::Err(e),
        };

        // §12.7: Check file size before reading to prevent OOM on huge files.
        match tokio::fs::metadata(&absolute).await {
            Ok(meta) if meta.len() > DEFAULT_MAX_FILE_READ_BYTES as u64 => {
                return ToolResult::Err(ToolError::Other(format!(
                    "read_file: file too large ({} bytes, max {})",
                    meta.len(),
                    DEFAULT_MAX_FILE_READ_BYTES,
                )));
            }
            Err(e) => {
                return ToolResult::Err(ToolError::Other(format!(
                    "read_file: cannot stat {}: {e}",
                    absolute.display()
                )));
            }
            _ => {}
        }

        match tokio::fs::read_to_string(&absolute).await {
            Ok(content) => ToolResult::with_artifacts(
                requested_lines(content, &call.arguments),
                vec![Artifact::new(
                    absolute.display().to_string(),
                    "text/plain",
                    roko_core::Body::text(String::new()),
                )],
            ),
            Err(e) => ToolResult::Err(ToolError::Other(format!(
                "read_file failed ({}): {e}",
                absolute.display()
            ))),
        }
    }
}

/// The lines of `content` that `offset` (0-based, default 0) and `limit`
/// (default: the rest) in `args` ask for, joined; all of `content` as it is
/// when `args` gives neither.
fn requested_lines(content: String, args: &serde_json::Value) -> String {
    let number = |key| {
        args.get(key)
            .and_then(serde_json::Value::as_u64)
            .map(|n| usize::try_from(n).unwrap_or(usize::MAX))
    };
    let (offset, limit) = (number("offset"), number("limit"));
    if offset.is_none() && limit.is_none() {
        return content;
    }
    content
        .lines()
        .skip(offset.unwrap_or(0))
        .take(limit.unwrap_or(usize::MAX))
        .collect::<Vec<_>>()
        .join("\n")
}
