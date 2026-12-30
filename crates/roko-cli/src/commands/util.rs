//! The small commands with no module of their own (`roko explain`, `roko new`),
//! the piped-prompt path, and the next-step hint other commands print.

use crate::*;
use std::io::IsTerminal;

/// Print a dim next-step hint to stderr, only when stdout is a TTY.
pub(crate) fn print_next_step_hint(msg: &str) {
    if std::io::stdout().is_terminal() {
        let style = roko_cli::term_style::Style::stderr();
        eprintln!("{}", style.paint(roko_cli::term_style::Role::Dim, msg));
    }
}

/// Returns `true` on success, `false` when the topic is not recognised.
pub(crate) fn cmd_explain(topic: &str, depth: u8) -> bool {
    use roko_cli::explain;
    let depth = depth.clamp(1, 3);
    if topic == "topics" || topic == "list" {
        println!("available topics:");
        for name in explain::topic_names() {
            let Some(entry) = explain::find_topic(name) else {
                continue;
            };
            println!("  {:<12} {}", name, entry.title);
        }
        return true;
    }
    match explain::find_topic(topic) {
        Some(entry) => {
            print!("{}", explain::render_topic(entry, depth));
            true
        }
        None => {
            tracing::warn!(topic, "unknown explain topic");
            // User-facing progress output
            eprintln!("unknown topic: {topic}");
            eprintln!("available topics: {}", explain::topic_names().join(", "));
            eprintln!("run `roko explain topics` to see all topics with descriptions");
            false
        }
    }
}

/// Scaffold a new boilerplate artifact.
pub(crate) fn cmd_new(type_name: &str, name: &str, output: Option<PathBuf>) -> Result<i32> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let (output_dir, used_default) = match output {
        Some(dir) => (dir, false),
        None => (cwd.clone(), true),
    };
    match roko_cli::scaffold::scaffold(type_name, name, &output_dir) {
        Ok(files) => {
            println!(
                "scaffolded `{type_name}` as `{name}` ({} file{})",
                files.len(),
                if files.len() == 1 { "" } else { "s" }
            );
            for f in &files {
                println!("  {}", f.display());
            }
            // When the user did not provide --output, print placement guidance
            // so the file does not get lost in the CWD.
            if used_default {
                scaffold_placement_hint(type_name, name, &cwd);
            }
            Ok(EXIT_SUCCESS)
        }
        Err(e) => {
            eprintln!("error: {e}");
            Ok(EXIT_SYSTEM_ERROR)
        }
    }
}

/// Print a placement hint after scaffolding when no `--output` was given.
///
/// For Rust workspaces (a `Cargo.toml` containing `[workspace]` exists in an
/// ancestor directory or the CWD) the hint suggests moving the file into the
/// appropriate `crates/` subdirectory.  For other projects a generic hint is
/// printed.
fn scaffold_placement_hint(type_name: &str, _name: &str, cwd: &Path) {
    // Walk up to find a workspace root (Cargo.toml with [workspace]).
    let workspace_root = find_workspace_root(cwd);

    if let Some(root) = workspace_root {
        let crates_dir = root.join("crates");
        let rel = if crates_dir.is_dir() {
            crates_dir.display().to_string()
        } else {
            root.display().to_string()
        };
        eprintln!(
            "\nhint: file written to current directory. For Rust workspace projects,\n\
             move it into a crate under {rel}/\n\
             or pass --output to write directly to the right location:\n\
             \n  roko new {type_name} <name> --output {rel}/<crate>/src/"
        );
    } else {
        eprintln!(
            "\nhint: file written to current directory ({}).\n\
             Pass --output <dir> to write directly to the right location.",
            cwd.display()
        );
    }
}

/// Walk from `start` toward the filesystem root looking for a `Cargo.toml`
/// that contains `[workspace]`.  Returns the directory containing that file,
/// or `None` if none is found.
fn find_workspace_root(start: &Path) -> Option<PathBuf> {
    let mut current = start;
    loop {
        let manifest = current.join("Cargo.toml");
        if manifest.is_file() {
            if let Ok(contents) = std::fs::read_to_string(&manifest) {
                if contents.contains("[workspace]") {
                    return Some(current.to_path_buf());
                }
            }
        }
        match current.parent() {
            Some(parent) => current = parent,
            None => return None,
        }
    }
}

/// Read piped stdin and dispatch as a one-shot prompt.
///
/// Routes through the v2 inline path, not the legacy `run_once()` stub.
pub(crate) async fn cmd_pipe(cli: &Cli) -> Result<i32> {
    let pipe = PipeMode::new().with_json(cli.json).with_quiet(cli.quiet);

    let input = pipe
        .read_input(&mut std::io::stdin().lock())
        .map_err(|e| anyhow!("read stdin: {e}"))?;

    if input.text.is_empty() {
        return Err(
            roko_cli::cli_output::CommandFailure::new("no input on stdin")
                .with_hint("pipe a prompt in: echo \"<prompt>\" | roko")
                .with_code("no_input")
                .into(),
        );
    }

    if input.truncated && !cli.quiet {
        tracing::warn!(bytes_read = input.bytes_read, "stdin input truncated");
    }

    // Dispatch the piped text via the v2 inline chat path.
    roko_cli::unified::cmd_oneshot_inline(&input.text, cli.quiet).await
}
