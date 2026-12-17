//! Integration tests for §36.b built-in tool handlers (shipped subset).
//!
//! Each handler is exercised through [`ToolHandler::execute`] with a
//! real tempdir as the worktree, so the path-sandbox checks run against
//! a genuine filesystem.

use roko_core::tool::{ToolCall, ToolContext, ToolError, ToolResult};
use roko_std::tool::handler_for;

fn call_with_args(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall::at(format!("{name}-test"), name, args, 0)
}

fn assert_ok_text(result: ToolResult, substr: &str) {
    assert!(result.is_ok(), "expected Ok, got Err: {result:?}");
    let content = result.text_content();
    assert!(
        content.contains(substr),
        "content={content} (want substring {substr})"
    );
}

#[tokio::test]
async fn read_file_returns_contents() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::write(worktree.join("hello.txt"), "Hello, roko!")
        .await
        .expect("write");

    let handler = handler_for("read_file").expect("read_file");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args("read_file", serde_json::json!({ "path": "hello.txt" }));
    let result = handler.execute(call, &ctx).await;
    assert_ok_text(result, "Hello, roko!");
}

/// `offset` (0-based) and `limit` pick the lines `read_file` returns, as its
/// definition says (find-b0ab90).
#[tokio::test]
async fn read_file_honours_offset_and_limit() {
    let tmp = tempfile::tempdir().expect("tempdir");
    tokio::fs::write(tmp.path().join("lines.txt"), "one\ntwo\nthree\nfour\n")
        .await
        .expect("write");
    let handler = handler_for("read_file").expect("read_file");
    let ctx = ToolContext::testing(tmp.path());
    let read = |args: serde_json::Value| handler.execute(call_with_args("read_file", args), &ctx);

    let window = read(serde_json::json!({ "path": "lines.txt", "offset": 1, "limit": 2 })).await;
    assert_eq!(window.text_content(), "two\nthree");
    let head = read(serde_json::json!({ "path": "lines.txt", "limit": 1 })).await;
    assert_eq!(head.text_content(), "one");
    let whole = read(serde_json::json!({ "path": "lines.txt" })).await;
    assert_eq!(whole.text_content(), "one\ntwo\nthree\nfour\n");
}

#[tokio::test]
async fn read_file_rejects_path_escape() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let handler = handler_for("read_file").expect("read_file");
    let ctx = ToolContext::testing(tmp.path());
    let call = call_with_args("read_file", serde_json::json!({ "path": "../etc/passwd" }));
    let result = handler.execute(call, &ctx).await;
    assert!(matches!(
        result,
        ToolResult::Err(ToolError::PathOutsideWorktree(_))
    ));
}

#[tokio::test]
async fn read_file_rejects_missing_path_arg() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let handler = handler_for("read_file").expect("read_file");
    let ctx = ToolContext::testing(tmp.path());
    let call = call_with_args("read_file", serde_json::json!({}));
    let result = handler.execute(call, &ctx).await;
    assert!(matches!(
        result,
        ToolResult::Err(ToolError::SchemaInvalid(_))
    ));
}

#[tokio::test]
async fn write_file_creates_and_reads_back() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    let handler = handler_for("write_file").expect("write_file");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args(
        "write_file",
        serde_json::json!({ "path": "out.txt", "content": "payload" }),
    );
    let result = handler.execute(call, &ctx).await;
    assert_ok_text(result, "wrote 7 bytes");

    let back = tokio::fs::read_to_string(worktree.join("out.txt"))
        .await
        .expect("read");
    assert_eq!(back, "payload");
}

#[tokio::test]
async fn write_file_creates_parent_dirs() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    let handler = handler_for("write_file").expect("write_file");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args(
        "write_file",
        serde_json::json!({ "path": "a/b/c/out.txt", "content": "x" }),
    );
    let result = handler.execute(call, &ctx).await;
    assert!(matches!(result, ToolResult::Ok { .. }));
    assert!(worktree.join("a/b/c/out.txt").is_file());
}

#[tokio::test]
async fn edit_file_replaces_single_occurrence() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::write(worktree.join("file.txt"), "alpha beta gamma")
        .await
        .expect("write");
    let handler = handler_for("edit_file").expect("edit_file");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args(
        "edit_file",
        serde_json::json!({
            "path": "file.txt",
            "old_string": "beta",
            "new_string": "delta",
        }),
    );
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Ok { .. }
    ));
    let after = tokio::fs::read_to_string(worktree.join("file.txt"))
        .await
        .expect("read");
    assert_eq!(after, "alpha delta gamma");
}

#[tokio::test]
async fn edit_file_errors_on_ambiguous_match() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::write(worktree.join("file.txt"), "x x x")
        .await
        .expect("write");
    let handler = handler_for("edit_file").expect("edit_file");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args(
        "edit_file",
        serde_json::json!({
            "path": "file.txt",
            "old_string": "x",
            "new_string": "y",
        }),
    );
    let result = handler.execute(call, &ctx).await;
    assert!(matches!(result, ToolResult::Err(ToolError::Other(_))));
}

#[tokio::test]
async fn edit_file_replace_all_works() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::write(worktree.join("file.txt"), "x x x")
        .await
        .expect("write");
    let handler = handler_for("edit_file").expect("edit_file");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args(
        "edit_file",
        serde_json::json!({
            "path": "file.txt",
            "old_string": "x",
            "new_string": "y",
            "replace_all": true,
        }),
    );
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Ok { .. }
    ));
    let after = tokio::fs::read_to_string(worktree.join("file.txt"))
        .await
        .expect("read");
    assert_eq!(after, "y y y");
}

#[tokio::test]
async fn edit_file_errors_when_old_string_absent() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::write(worktree.join("file.txt"), "hello")
        .await
        .expect("write");
    let handler = handler_for("edit_file").expect("edit_file");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args(
        "edit_file",
        serde_json::json!({
            "path": "file.txt",
            "old_string": "missing",
            "new_string": "x",
        }),
    );
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Err(ToolError::Other(_))
    ));
}

#[tokio::test]
async fn ls_lists_entries() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::write(worktree.join("a.txt"), "aaa")
        .await
        .expect("write");
    tokio::fs::create_dir(worktree.join("sub"))
        .await
        .expect("mkdir");
    let handler = handler_for("ls").expect("ls");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args("ls", serde_json::json!({}));
    let result = handler.execute(call, &ctx).await;
    match result {
        ToolResult::Ok { .. } => {
            let content = result.text_content();
            assert!(content.contains("a.txt"), "listing={content}");
            assert!(content.contains("sub"), "listing={content}");
        }
        ToolResult::Err(e) => panic!("ls failed: {e}"),
    }
}

#[tokio::test]
async fn todo_write_accepts_valid_todos() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let handler = handler_for("todo_write").expect("todo_write");
    let ctx = ToolContext::testing(tmp.path());
    let call = call_with_args(
        "todo_write",
        serde_json::json!({
            "todos": [
                { "content": "write tests", "status": "pending" },
                { "content": "ship feature", "status": "in_progress" },
            ]
        }),
    );
    assert_ok_text(handler.execute(call, &ctx).await, "accepted 2 todo items");
}

#[tokio::test]
async fn todo_write_rejects_non_array() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let handler = handler_for("todo_write").expect("todo_write");
    let ctx = ToolContext::testing(tmp.path());
    let call = call_with_args("todo_write", serde_json::json!({ "todos": "not array" }));
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Err(ToolError::SchemaInvalid(_))
    ));
}

#[tokio::test]
async fn todo_write_rejects_item_missing_content() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let handler = handler_for("todo_write").expect("todo_write");
    let ctx = ToolContext::testing(tmp.path());
    let call = call_with_args(
        "todo_write",
        serde_json::json!({ "todos": [{"status": "pending"}] }),
    );
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Err(ToolError::SchemaInvalid(_))
    ));
}

#[tokio::test]
async fn exit_plan_mode_returns_structured_payload() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let handler = handler_for("exit_plan_mode").expect("exit_plan_mode");
    let ctx = ToolContext::testing(tmp.path());
    let call = call_with_args(
        "exit_plan_mode",
        serde_json::json!({ "plan": "1. do X\n2. do Y" }),
    );
    match handler.execute(call, &ctx).await {
        ToolResult::Ok {
            content,
            is_structured,
            ..
        } => {
            assert!(is_structured);
            let text: String = content.iter().filter_map(|c| c.as_text()).collect();
            assert!(text.contains("plan_submitted"));
            assert!(text.contains("plan_length_chars"));
        }
        ToolResult::Err(e) => panic!("exit_plan_mode failed: {e}"),
    }
}

#[tokio::test]
async fn exit_plan_mode_rejects_missing_plan() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let handler = handler_for("exit_plan_mode").expect("exit_plan_mode");
    let ctx = ToolContext::testing(tmp.path());
    let call = call_with_args("exit_plan_mode", serde_json::json!({}));
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Err(ToolError::SchemaInvalid(_))
    ));
}

#[tokio::test]
async fn unknown_handler_returns_none() {
    assert!(handler_for("no_such_tool").is_none());
}

#[tokio::test]
async fn multi_edit_applies_sequential_edits_atomically() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::write(worktree.join("file.txt"), "alpha beta gamma delta")
        .await
        .expect("write");
    let handler = handler_for("multi_edit").expect("multi_edit");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args(
        "multi_edit",
        serde_json::json!({
            "path": "file.txt",
            "edits": [
                { "old_string": "alpha", "new_string": "a" },
                { "old_string": "beta", "new_string": "b" },
                { "old_string": "gamma", "new_string": "g" },
            ]
        }),
    );
    assert_ok_text(handler.execute(call, &ctx).await, "applied 3 edits");
    let after = tokio::fs::read_to_string(worktree.join("file.txt"))
        .await
        .expect("read");
    assert_eq!(after, "a b g delta");
}

#[tokio::test]
async fn multi_edit_aborts_on_failing_edit_preserving_file() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    let original = "alpha beta gamma";
    tokio::fs::write(worktree.join("file.txt"), original)
        .await
        .expect("write");
    let handler = handler_for("multi_edit").expect("multi_edit");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args(
        "multi_edit",
        serde_json::json!({
            "path": "file.txt",
            "edits": [
                { "old_string": "alpha", "new_string": "a" },
                { "old_string": "not_here", "new_string": "x" },  // fails
            ]
        }),
    );
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Err(ToolError::Other(_))
    ));
    // File should be unchanged.
    let after = tokio::fs::read_to_string(worktree.join("file.txt"))
        .await
        .expect("read");
    assert_eq!(after, original);
}

#[tokio::test]
async fn multi_edit_requires_edits_array() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let handler = handler_for("multi_edit").expect("multi_edit");
    let ctx = ToolContext::testing(tmp.path());
    let call = call_with_args("multi_edit", serde_json::json!({ "path": "x" }));
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Err(ToolError::SchemaInvalid(_))
    ));
}

#[tokio::test]
async fn glob_finds_matching_files() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::create_dir(worktree.join("src"))
        .await
        .expect("mkdir");
    tokio::fs::write(worktree.join("src/main.rs"), "a")
        .await
        .expect("write");
    tokio::fs::write(worktree.join("src/lib.rs"), "b")
        .await
        .expect("write");
    tokio::fs::write(worktree.join("README.md"), "c")
        .await
        .expect("write");

    let handler = handler_for("glob").expect("glob");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args("glob", serde_json::json!({ "pattern": "**/*.rs" }));
    let result = handler.execute(call, &ctx).await;
    match result {
        ToolResult::Ok { .. } => {
            let content = result.text_content();
            assert!(content.contains("src/main.rs"), "got: {content}");
            assert!(content.contains("src/lib.rs"), "got: {content}");
            assert!(!content.contains("README.md"), "got: {content}");
        }
        ToolResult::Err(e) => panic!("glob failed: {e}"),
    }
}

/// `glob` searches the subdirectory `path` names, matching paths relative to
/// it and naming them relative to the worktree (find-b0ab90).
#[tokio::test]
async fn glob_searches_the_path_it_is_given() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::create_dir_all(worktree.join("src/nested"))
        .await
        .expect("mkdir");
    for file in ["top.rs", "src/lib.rs", "src/nested/deep.rs"] {
        tokio::fs::write(worktree.join(file), "")
            .await
            .expect("write");
    }
    let handler = handler_for("glob").expect("glob");
    let ctx = ToolContext::testing(worktree);

    let call = call_with_args(
        "glob",
        serde_json::json!({ "pattern": "*.rs", "path": "src" }),
    );
    let found = handler.execute(call, &ctx).await;
    assert_eq!(found.text_content(), "src/lib.rs");

    let call = call_with_args(
        "glob",
        serde_json::json!({ "pattern": "*.rs", "path": "../" }),
    );
    assert!(
        handler.execute(call, &ctx).await.is_err(),
        "a path out of the worktree"
    );
}

#[tokio::test]
async fn glob_requires_pattern() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let handler = handler_for("glob").expect("glob");
    let ctx = ToolContext::testing(tmp.path());
    let call = call_with_args("glob", serde_json::json!({}));
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Err(ToolError::SchemaInvalid(_))
    ));
}

#[tokio::test]
async fn bash_executes_and_captures_stdout() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let handler = handler_for("bash").expect("bash");
    let ctx = ToolContext::testing(tmp.path());
    let call = call_with_args("bash", serde_json::json!({ "command": "echo hello" }));
    assert_ok_text(handler.execute(call, &ctx).await, "hello");
}

#[tokio::test]
async fn bash_requires_exec_capability() {
    use roko_core::tool::trace::NoopTraceSink;
    use roko_core::tool::{NeverCancel, NoopAuditSink, NoopMetricsSink, ToolPermission};
    use std::sync::Arc;
    use std::time::Duration;
    let tmp = tempfile::tempdir().expect("tempdir");
    let handler = handler_for("bash").expect("bash");
    let ctx = ToolContext::new(
        tmp.path(),
        Duration::from_secs(5),
        ToolPermission::read_only(),
        Arc::new(NoopAuditSink),
        Arc::new(NoopTraceSink),
        Arc::new(NoopMetricsSink),
        Arc::new(NeverCancel),
    );
    let call = call_with_args("bash", serde_json::json!({ "command": "echo x" }));
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Err(ToolError::PermissionDenied(_))
    ));
}

#[tokio::test]
async fn bash_nonzero_exit_returns_err() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let handler = handler_for("bash").expect("bash");
    let ctx = ToolContext::testing(tmp.path());
    let call = call_with_args("bash", serde_json::json!({ "command": "false" }));
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Err(ToolError::Other(_))
    ));
}

#[tokio::test]
async fn run_tests_rejects_unknown_build_system() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let handler = handler_for("run_tests").expect("run_tests");
    let ctx = ToolContext::testing(tmp.path());
    let call = call_with_args("run_tests", serde_json::json!({ "build": "xyz" }));
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Err(ToolError::Other(_))
    ));
}

#[tokio::test]
async fn grep_finds_matching_lines() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::write(worktree.join("a.txt"), "alpha\nbeta\ngamma\n")
        .await
        .expect("write");
    tokio::fs::write(worktree.join("b.txt"), "nothing\nbeta\n")
        .await
        .expect("write");
    let handler = handler_for("grep").expect("grep");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args("grep", serde_json::json!({ "pattern": "beta" }));
    let result = handler.execute(call, &ctx).await;
    match result {
        ToolResult::Ok { .. } => {
            let content = result.text_content();
            assert!(content.contains("a.txt:2:beta"), "got: {content}");
            assert!(content.contains("b.txt:2:beta"), "got: {content}");
            assert!(!content.contains("alpha"));
        }
        ToolResult::Err(e) => panic!("grep failed: {e}"),
    }
}

#[tokio::test]
async fn grep_files_with_matches_mode() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::write(worktree.join("x.rs"), "fn main() {}")
        .await
        .expect("write");
    tokio::fs::write(worktree.join("y.rs"), "fn helper() {}")
        .await
        .expect("write");
    let handler = handler_for("grep").expect("grep");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args(
        "grep",
        serde_json::json!({ "pattern": "fn ", "mode": "files_with_matches" }),
    );
    let result = handler.execute(call, &ctx).await;
    match result {
        ToolResult::Ok { .. } => {
            let content = result.text_content();
            assert!(content.contains("x.rs"));
            assert!(content.contains("y.rs"));
            // Should not include line numbers in files_with_matches mode.
            assert!(!content.contains(":1:"));
        }
        ToolResult::Err(e) => panic!("grep failed: {e}"),
    }
}

#[tokio::test]
async fn grep_count_mode() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::write(worktree.join("x.txt"), "a\nb\na\na\n")
        .await
        .expect("write");
    let handler = handler_for("grep").expect("grep");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args(
        "grep",
        serde_json::json!({ "pattern": "a", "mode": "count" }),
    );
    let result = handler.execute(call, &ctx).await;
    match result {
        ToolResult::Ok { .. } => {
            let content = result.text_content();
            assert!(content.contains("x.txt:3"), "got: {content}");
        }
        ToolResult::Err(e) => panic!("grep failed: {e}"),
    }
}

/// gap-a400b5: grep matches `pattern` as a regular expression, and a pattern
/// that is no valid regex literally; `include` keeps the files whose name, or
/// for a glob with a `/` whose worktree-relative path, it matches.
#[tokio::test]
async fn grep_matches_a_regex_and_honours_include() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    std::fs::create_dir(worktree.join("sub")).expect("sub dir");
    std::fs::write(worktree.join("main.rs"), "fn   main() { run(1); }\n").expect("write");
    std::fs::write(worktree.join("notes.txt"), "fn main is in main.rs\n").expect("write");
    std::fs::write(
        worktree.join("sub").join("lib.rs"),
        "pub fn main_loop() {}\n",
    )
    .expect("write");
    let handler = handler_for("grep").expect("grep");
    let ctx = ToolContext::testing(worktree);
    let grep = |args: serde_json::Value| handler.execute(call_with_args("grep", args), &ctx);

    let regex = grep(serde_json::json!({ "pattern": r"fn\s+main\b", "include": "*.rs" })).await;
    assert!(regex.is_ok(), "{regex:?}");
    assert_eq!(regex.text_content(), "main.rs:1:fn   main() { run(1); }");

    let unfiltered = grep(serde_json::json!({ "pattern": r"fn\s+main\b" })).await;
    let content = unfiltered.text_content();
    assert!(content.contains("main.rs:1:"), "{content}");
    assert!(content.contains("notes.txt:1:"), "{content}");

    let nested = grep(serde_json::json!({ "pattern": "fn", "include": "sub/*.rs" })).await;
    assert_eq!(nested.text_content(), "sub/lib.rs:1:pub fn main_loop() {}");

    let literal = grep(serde_json::json!({ "pattern": "run(1" })).await;
    assert_eq!(literal.text_content(), "main.rs:1:fn   main() { run(1); }");
}

/// bug-83f399: grep reads a symlinked file only when the link resolves
/// inside the worktree; a link to a file outside contributes no lines.
#[cfg(unix)]
#[tokio::test]
async fn grep_skips_a_symlink_out_of_the_worktree() {
    let outside = tempfile::tempdir().expect("tempdir");
    let secret = outside.path().join("notes.txt");
    std::fs::write(&secret, "needle outside\n").expect("write outside");
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    std::fs::write(worktree.join("inside.txt"), "needle inside\n").expect("write inside");
    std::os::unix::fs::symlink(&secret, worktree.join("escape.txt")).expect("symlink out");
    std::os::unix::fs::symlink(worktree.join("inside.txt"), worktree.join("alias.txt"))
        .expect("symlink in");

    let handler = handler_for("grep").expect("grep");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args("grep", serde_json::json!({ "pattern": "needle" }));
    let result = handler.execute(call, &ctx).await;
    assert!(result.is_ok(), "{result:?}");
    let content = result.text_content();
    assert!(
        !content.contains("outside"),
        "read through the link: {content}"
    );
    assert!(content.contains("inside.txt:1:needle inside"), "{content}");
    assert!(
        content.contains("alias.txt:1:needle inside"),
        "a link inside the worktree is read: {content}"
    );
}

#[tokio::test]
async fn apply_patch_applies_simple_diff() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::write(worktree.join("note.txt"), "alpha\nbeta\ngamma\n")
        .await
        .expect("write");
    let handler = handler_for("apply_patch").expect("apply_patch");
    let ctx = ToolContext::testing(worktree);
    let patch = "--- a/note.txt\n+++ b/note.txt\n@@ -1,3 +1,3 @@\n alpha\n-beta\n+BETA\n gamma\n";
    let call = call_with_args("apply_patch", serde_json::json!({ "patch": patch }));
    assert_ok_text(handler.execute(call, &ctx).await, "patched");
    let after = tokio::fs::read_to_string(worktree.join("note.txt"))
        .await
        .expect("read");
    assert_eq!(after, "alpha\nBETA\ngamma\n");
}

#[tokio::test]
async fn notebook_edit_edits_existing_cell() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    let nb = serde_json::json!({
        "cells": [
            { "cell_type": "code", "source": "print(1)", "metadata": {}, "outputs": [], "execution_count": serde_json::Value::Null },
            { "cell_type": "code", "source": "print(2)", "metadata": {}, "outputs": [], "execution_count": serde_json::Value::Null },
        ],
        "metadata": {},
        "nbformat": 4,
        "nbformat_minor": 5,
    });
    tokio::fs::write(
        worktree.join("nb.ipynb"),
        serde_json::to_string(&nb).expect("ser"),
    )
    .await
    .expect("write");
    let handler = handler_for("notebook_edit").expect("notebook_edit");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args(
        "notebook_edit",
        serde_json::json!({
            "path": "nb.ipynb",
            "cell_index": 0,
            "mode": "edit",
            "source": "print('hi')",
        }),
    );
    assert_ok_text(handler.execute(call, &ctx).await, "edit cell 0");
    let after: serde_json::Value = serde_json::from_str(
        &tokio::fs::read_to_string(worktree.join("nb.ipynb"))
            .await
            .expect("read"),
    )
    .expect("json");
    assert_eq!(after["cells"][0]["source"], "print('hi')");
}

#[tokio::test]
async fn notebook_edit_inserts_and_deletes_cells() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    let nb = serde_json::json!({"cells": [], "metadata": {}, "nbformat": 4, "nbformat_minor": 5});
    tokio::fs::write(
        worktree.join("nb.ipynb"),
        serde_json::to_string(&nb).expect("ser"),
    )
    .await
    .expect("write");
    let handler = handler_for("notebook_edit").expect("notebook_edit");
    let ctx = ToolContext::testing(worktree);
    // Insert.
    let call = call_with_args(
        "notebook_edit",
        serde_json::json!({
            "path": "nb.ipynb", "cell_index": 0, "mode": "insert", "source": "x = 1", "cell_type": "code"
        }),
    );
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Ok { .. }
    ));
    // Delete.
    let call = call_with_args(
        "notebook_edit",
        serde_json::json!({"path": "nb.ipynb", "cell_index": 0, "mode": "delete"}),
    );
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Ok { .. }
    ));
    let after: serde_json::Value = serde_json::from_str(
        &tokio::fs::read_to_string(worktree.join("nb.ipynb"))
            .await
            .expect("read"),
    )
    .expect("json");
    assert_eq!(after["cells"].as_array().expect("arr").len(), 0);
}

#[tokio::test]
async fn notebook_edit_rejects_oob_index() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    let nb = serde_json::json!({"cells": [], "metadata": {}, "nbformat": 4, "nbformat_minor": 5});
    tokio::fs::write(
        worktree.join("nb.ipynb"),
        serde_json::to_string(&nb).expect("ser"),
    )
    .await
    .expect("write");
    let handler = handler_for("notebook_edit").expect("notebook_edit");
    let ctx = ToolContext::testing(worktree);
    let call = call_with_args(
        "notebook_edit",
        serde_json::json!({"path": "nb.ipynb", "cell_index": 5, "mode": "edit", "source": "x"}),
    );
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Err(ToolError::Other(_))
    ));
}

#[tokio::test]
async fn apply_patch_rejects_mismatched_context() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let worktree = tmp.path();
    tokio::fs::write(worktree.join("note.txt"), "alpha\nbeta\n")
        .await
        .expect("write");
    let handler = handler_for("apply_patch").expect("apply_patch");
    let ctx = ToolContext::testing(worktree);
    let patch = "--- a/note.txt\n+++ b/note.txt\n@@ -1,2 +1,2 @@\n WRONG\n-beta\n+B\n";
    let call = call_with_args("apply_patch", serde_json::json!({ "patch": patch }));
    assert!(matches!(
        handler.execute(call, &ctx).await,
        ToolResult::Err(ToolError::Other(_))
    ));
    // Verify file unchanged.
    let after = tokio::fs::read_to_string(worktree.join("note.txt"))
        .await
        .expect("read");
    assert_eq!(after, "alpha\nbeta\n");
}

/// Run builtin `tool` with `args` in `worktree`, with no `SafetyLayer` in front.
async fn run_in(worktree: &std::path::Path, tool: &str, args: serde_json::Value) -> ToolResult {
    let handler = handler_for(tool).expect("builtin handler");
    handler
        .execute(call_with_args(tool, args), &ToolContext::testing(worktree))
        .await
}

/// A link planted where `write_file` might stage its content, by `bash ln -s`
/// or by the repository being worked on, never carries the write out of the
/// worktree: `a.roko-tmp` was the fixed staging name of both `a.rs` and
/// `a.toml`.
#[cfg(unix)]
#[tokio::test]
async fn write_file_staging_ignores_a_planted_link() {
    use std::os::unix::fs::symlink;
    let worktree = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("tempdir");
    let victim = outside.path().join("victim");
    std::fs::write(&victim, "original").expect("write victim");
    let fresh = outside.path().join("fresh");
    symlink(&victim, worktree.path().join("a.roko-tmp")).expect("live link");
    symlink(&fresh, worktree.path().join("b.roko-tmp")).expect("dangling link");

    for name in ["a.rs", "a.toml", "b.rs"] {
        let result = run_in(
            worktree.path(),
            "write_file",
            serde_json::json!({ "path": name, "content": "payload" }),
        )
        .await;
        assert!(result.is_ok(), "{name}: {result:?}");
        let written = worktree.path().join(name);
        let meta = std::fs::symlink_metadata(&written).expect("written file");
        assert!(meta.file_type().is_file(), "{name} must be a regular file");
        assert_eq!(std::fs::read_to_string(&written).expect("read"), "payload");
    }
    assert_eq!(
        std::fs::read_to_string(&victim).expect("read victim"),
        "original"
    );
    assert!(
        !fresh.exists(),
        "the write created a file outside the worktree"
    );

    // Nothing but the written files and the planted links is left behind.
    let mut names: Vec<String> = std::fs::read_dir(worktree.path())
        .expect("read_dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["a.roko-tmp", "a.rs", "a.toml", "b.roko-tmp", "b.rs"]
    );
}

/// The file tools judge a path by the file it reaches, so a symlink in the
/// worktree, live or dangling, cannot take a read or a write out of it, even
/// with no `SafetyLayer` in front, and a dangling link to a key file is
/// refused as one.
#[cfg(unix)]
#[tokio::test]
async fn file_tools_refuse_a_symlink_out_of_the_worktree() {
    use std::os::unix::fs::symlink;
    let worktree = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("tempdir");
    let secret = outside.path().join("secret.txt");
    std::fs::write(&secret, "outside").expect("write secret");
    symlink(outside.path(), worktree.path().join("out")).expect("dir link");
    symlink(outside.path().join("missing"), worktree.path().join("gone")).expect("dangling");
    symlink(
        outside.path().join("missing-dir"),
        worktree.path().join("gone-dir"),
    )
    .expect("dangling dir");
    symlink("gone", worktree.path().join("chain")).expect("relative chain");

    let calls = [
        ("read_file", serde_json::json!({ "path": "out/secret.txt" })),
        ("ls", serde_json::json!({ "path": "out" })),
        (
            "write_file",
            serde_json::json!({ "path": "out/new.txt", "content": "x" }),
        ),
        (
            "write_file",
            serde_json::json!({ "path": "gone", "content": "x" }),
        ),
        (
            "write_file",
            serde_json::json!({ "path": "gone-dir/x.txt", "content": "x" }),
        ),
        (
            "write_file",
            serde_json::json!({ "path": "chain", "content": "x" }),
        ),
        (
            "edit_file",
            serde_json::json!({
                "path": "out/secret.txt",
                "old_string": "outside",
                "new_string": "changed"
            }),
        ),
    ];
    for (tool, args) in calls {
        let result = run_in(worktree.path(), tool, args.clone()).await;
        assert!(
            matches!(result, ToolResult::Err(ToolError::PathOutsideWorktree(_))),
            "{tool} {args}: expected PathOutsideWorktree, got {result:?}"
        );
    }
    assert_eq!(std::fs::read_to_string(&secret).expect("read"), "outside");
    let left: Vec<_> = std::fs::read_dir(outside.path())
        .expect("read_dir")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left, ["secret.txt"], "nothing may be created outside");

    // A dangling link to a key file is refused as a key file.
    std::fs::create_dir(worktree.path().join(".roko")).expect("mkdir .roko");
    symlink(".roko/.env", worktree.path().join("notes.txt")).expect("key link");
    let result = run_in(
        worktree.path(),
        "write_file",
        serde_json::json!({ "path": "notes.txt", "content": "OPENAI_API_KEY=x" }),
    )
    .await;
    assert!(
        matches!(result, ToolResult::Err(ToolError::KeyFileBlocked(_))),
        "{result:?}"
    );
    assert!(!worktree.path().join(".roko/.env").exists());
}

/// A link inside the worktree to another file inside it is followed: the
/// write lands on the file the link names, and the link stays a link.
#[cfg(unix)]
#[tokio::test]
async fn write_file_through_a_link_inside_the_worktree_writes_its_target() {
    use std::os::unix::fs::symlink;
    let worktree = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir(worktree.path().join("docs")).expect("mkdir");
    std::fs::write(worktree.path().join("docs/README.md"), "old").expect("write");
    symlink("docs/README.md", worktree.path().join("README.md")).expect("link");

    let result = run_in(
        worktree.path(),
        "write_file",
        serde_json::json!({ "path": "README.md", "content": "new" }),
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
    let link = std::fs::symlink_metadata(worktree.path().join("README.md")).expect("meta");
    assert!(link.file_type().is_symlink());
    assert_eq!(
        std::fs::read_to_string(worktree.path().join("docs/README.md")).expect("read"),
        "new"
    );
}
