//! `roko completions <shell>` and the hidden `roko __complete` endpoint the
//! scripts call. Both walk the clap tree ([`build_completion_tree`]), so a
//! completion names exactly the commands and flags roko parses.

use crate::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum CompletionShell {
    Bash,
    Zsh,
    Fish,
}

// ---------------------------------------------------------------------------
// Recursive shell completion engine (#332)
// ---------------------------------------------------------------------------

/// A node in the recursive command tree used by completion generators.
#[derive(Debug, Clone)]
pub(crate) struct CompletionNode {
    pub name: String,
    pub children: Vec<Self>,
    /// Long flags (e.g. `--workdir`).
    pub long_flags: Vec<String>,
    /// Short flags (e.g. `-q`).
    pub short_flags: Vec<String>,
    /// Value-enum candidates keyed by flag name.
    pub value_enums: Vec<(String, Vec<String>)>,
}

/// Build the full recursive completion tree from clap metadata.
pub(crate) fn build_completion_tree() -> CompletionNode {
    let mut command = Cli::command();
    command.build();
    build_node(&command)
}

fn build_node(cmd: &clap::Command) -> CompletionNode {
    let children: Vec<CompletionNode> = cmd
        .get_subcommands()
        .filter(|s| !s.is_hide_set())
        .map(build_node)
        .collect();

    let mut long_flags = Vec::new();
    let mut short_flags = Vec::new();
    let mut value_enums = Vec::new();

    for arg in cmd.get_arguments() {
        if let Some(l) = arg.get_long() {
            long_flags.push(format!("--{l}"));
        }
        if let Some(s) = arg.get_short() {
            short_flags.push(format!("-{s}"));
        }
        let possible: Vec<String> = arg
            .get_possible_values()
            .iter()
            .filter(|v| !v.is_hide_set())
            .map(|v| v.get_name().to_string())
            .collect();
        if !possible.is_empty() {
            let flag_name = arg
                .get_long()
                .map(|l| format!("--{l}"))
                .unwrap_or_else(|| arg.get_id().to_string());
            value_enums.push((flag_name, possible));
        }
    }

    long_flags.sort();
    long_flags.dedup();
    short_flags.sort();
    short_flags.dedup();

    CompletionNode {
        name: cmd.get_name().to_string(),
        children,
        long_flags,
        short_flags,
        value_enums,
    }
}

/// Walk the tree to find the node matching a command path.
fn resolve_node<'a>(root: &'a CompletionNode, path: &[&str]) -> Option<&'a CompletionNode> {
    let mut node = root;
    for segment in path {
        node = node.children.iter().find(|c| c.name == *segment)?;
    }
    Some(node)
}

/// Scan the filesystem for dynamic completion candidates. Read-only, no network.
pub(crate) fn dynamic_completion_candidates(path: &[&str]) -> Vec<String> {
    match path {
        ["plan", "run" | "show" | "validate"] | ["plan"] => scan_dir_names("plans"),
        ["agent", ..] => scan_dir_names(".roko/agents"),
        _ => Vec::new(),
    }
}

fn scan_dir_names(dir: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let p = e.path();
            if p.is_dir() {
                p.file_name().map(|n| n.to_string_lossy().into_owned())
            } else {
                p.file_stem().map(|n| n.to_string_lossy().into_owned())
            }
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Shell-escape a candidate word for safe embedding in shell scripts.
fn shell_escape(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' || c == '/')
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

// ---------------------------------------------------------------------------
// Hidden __complete handler — emits newline-delimited candidates
// ---------------------------------------------------------------------------

/// `roko __complete`'s options, as clap parses them.
#[derive(Debug, clap::Args)]
pub(crate) struct CompleteArgs {
    /// Shell requesting completions (bash, zsh, fish).
    #[arg(long)]
    pub(crate) shell: CompletionShell,
    /// Space-separated command path typed so far (e.g. "config providers").
    #[arg(long, default_value = "")]
    pub(crate) path: String,
    /// The word currently being completed.
    #[arg(long, default_value = "")]
    pub(crate) current: String,
}

/// Run `roko __complete`: print the candidates for the word being typed.
pub(crate) fn run_complete(args: &CompleteArgs) -> Result<i32> {
    cmd_complete(&args.path, &args.current);
    Ok(EXIT_SUCCESS)
}

/// Handle `roko __complete --shell <shell> --path <path> --current <word>`.
pub(crate) fn cmd_complete(path_str: &str, current: &str) {
    let tree = build_completion_tree();
    let path_segments: Vec<&str> = if path_str.is_empty() {
        Vec::new()
    } else {
        path_str.split_whitespace().collect()
    };

    let node = resolve_node(&tree, &path_segments).unwrap_or(&tree);

    let candidates: Vec<String> = if current.starts_with('-') {
        // Offer matching flags from the resolved node.
        node.long_flags
            .iter()
            .chain(node.short_flags.iter())
            .filter(|f| f.starts_with(current))
            .cloned()
            .collect()
    } else {
        // Check if the last path segment is a flag with enum values.
        let flag_values = path_segments
            .last()
            .and_then(|last_seg| {
                if last_seg.starts_with('-') {
                    node.value_enums
                        .iter()
                        .find(|(flag, _)| flag == *last_seg)
                        .map(|(_, vals)| vals.clone())
                } else {
                    None
                }
            })
            .unwrap_or_default();

        if !flag_values.is_empty() {
            flag_values
                .into_iter()
                .filter(|v| v.starts_with(current))
                .collect()
        } else {
            let mut cands: Vec<String> = node
                .children
                .iter()
                .map(|c| c.name.clone())
                .filter(|n| n.starts_with(current))
                .collect();
            let dynamic = dynamic_completion_candidates(&path_segments);
            cands.extend(dynamic.into_iter().filter(|d| d.starts_with(current)));
            cands.sort();
            cands.dedup();
            cands
        }
    };

    for c in &candidates {
        println!("{c}");
    }
}

// ---------------------------------------------------------------------------
// Static completion script generators (bash / zsh / fish)
// ---------------------------------------------------------------------------

pub(crate) fn print_completions(shell: CompletionShell) {
    match shell {
        CompletionShell::Bash => print_bash_completions(),
        CompletionShell::Zsh => print_zsh_completions(),
        CompletionShell::Fish => print_fish_completions(),
    }
}

/// Global flag names for flag completion.
pub(crate) fn completion_flag_words() -> Vec<String> {
    let mut command = Cli::command();
    command.build();
    let mut flags: Vec<String> = command
        .get_arguments()
        .filter_map(|arg| arg.get_long().map(|l| format!("--{l}")))
        .collect();
    flags.sort();
    flags.dedup();
    flags
}

/// Collect all recursive command paths for shell case statements.
fn collect_all_subcommand_paths(
    node: &CompletionNode,
    prefix: &[String],
) -> Vec<(Vec<String>, Vec<String>)> {
    let mut result = Vec::new();
    let child_names: Vec<String> = node.children.iter().map(|c| c.name.clone()).collect();
    if !child_names.is_empty() {
        result.push((prefix.to_vec(), child_names));
    }
    for child in &node.children {
        let mut child_prefix = prefix.to_vec();
        child_prefix.push(child.name.clone());
        result.extend(collect_all_subcommand_paths(child, &child_prefix));
    }
    result
}

fn print_bash_completions() {
    let tree = build_completion_tree();
    let top_names: Vec<String> = tree.children.iter().map(|c| c.name.clone()).collect();
    let all_paths = collect_all_subcommand_paths(&tree, &[]);

    println!("# roko bash completions — recursive + dynamic (#332)");
    println!("_roko()");
    println!("{{");
    println!(r#"    local cur="${{COMP_WORDS[COMP_CWORD]}}""#);
    println!(r#"    local prev="${{COMP_WORDS[COMP_CWORD-1]}}""#);
    println!();
    // Build the command path from COMP_WORDS.
    println!("    # Build command path from COMP_WORDS, skipping roko and flags.");
    println!(r#"    local cmd_path="""#);
    println!("    local i");
    println!("    for (( i=1; i<COMP_CWORD; i++ )); do");
    println!(r#"        case "${{COMP_WORDS[i]}}" in"#);
    println!(r#"            -*) ;;"#);
    println!(r#"            *) cmd_path="$cmd_path ${{COMP_WORDS[i]}}" ;;"#);
    println!("        esac");
    println!("    done");
    println!(r#"    cmd_path="${{cmd_path## }}""#);
    println!();
    // Try dynamic completion via __complete (handles workspace names + arbitrary depth).
    println!(r#"    local candidates"#);
    println!(
        r#"    candidates="$(roko __complete --shell bash --path "$cmd_path" --current "$cur" 2>/dev/null)""#
    );
    println!(r#"    if [[ -n "$candidates" ]]; then"#);
    println!(r#"        COMPREPLY=( $(compgen -W "$candidates" -- "$cur") )"#);
    println!("        return 0");
    println!("    fi");
    println!();
    // Static fallback: case tree for offline use.
    println!(r#"    case "$prev" in"#);
    let mut seen_keys = std::collections::HashSet::new();
    for (path, children) in &all_paths {
        let key = path.last().map_or("roko", |s| s.as_str());
        if !seen_keys.insert(key.to_string()) {
            continue;
        }
        let child_str = children
            .iter()
            .map(|c| shell_escape(c))
            .collect::<Vec<_>>()
            .join(" ");
        println!(r#"        {key})"#);
        println!(r#"            COMPREPLY=( $(compgen -W "{child_str}" -- "$cur") )"#);
        println!("            return 0");
        println!("            ;;");
    }
    println!("    esac");
    println!();
    // Top-level fallback.
    let top_words = top_names
        .iter()
        .map(|c| shell_escape(c))
        .collect::<Vec<_>>()
        .join(" ");
    println!(r#"    COMPREPLY=( $(compgen -W "{top_words}" -- "$cur") )"#);
    println!("}}");
    println!("complete -F _roko roko");
}

fn print_zsh_completions() {
    let tree = build_completion_tree();
    let all_paths = collect_all_subcommand_paths(&tree, &[]);
    let flags = completion_flag_words();
    let flag_words = flags.join(" ");

    println!("#compdef roko");
    println!("# roko zsh completions — recursive + dynamic (#332)");
    println!("_roko() {{");
    println!("  local -a candidates");
    println!();
    // Build command path from words, skipping flags.
    println!("  local cmd_path=()");
    println!("  local i");
    println!("  for (( i=2; i<CURRENT; i++ )); do");
    println!(r#"    case "$words[i]" in"#);
    println!("      -*) ;;");
    println!("      *) cmd_path+=(\"$words[i]\") ;;");
    println!("    esac");
    println!("  done");
    println!();
    // Flag completion.
    println!(r#"  if [[ "$words[CURRENT]" == -* ]]; then"#);
    println!("    local -a flags");
    println!("    flags=({flag_words})");
    println!(r#"    _describe 'roko flag' flags"#);
    println!("    return");
    println!("  fi");
    println!();
    // Dynamic completion via __complete.
    println!(
        "  candidates=(${{(f)\"$(roko __complete --shell zsh --path \"${{(j: :)cmd_path}}\" --current \"$words[CURRENT]\" 2>/dev/null)\"}})"
    );
    println!("  if (( $#candidates )); then");
    println!(r#"    _describe 'roko' candidates"#);
    println!("    return");
    println!("  fi");
    println!();
    // Static fallback by joined path.
    println!(r#"  local joined="${{(j: :)cmd_path}}""#);
    println!("  case \"$joined\" in");
    for (path, children) in &all_paths {
        let key = path.join(" ");
        let child_str = children
            .iter()
            .map(|c| shell_escape(c))
            .collect::<Vec<_>>()
            .join(" ");
        println!("    \"{key}\")");
        println!("      local -a subcmds");
        println!("      subcmds=({child_str})");
        println!(r#"      _describe 'roko subcommand' subcmds"#);
        println!("      ;;");
    }
    // Empty path = top-level.
    let top_names: Vec<String> = tree
        .children
        .iter()
        .map(|c| shell_escape(&c.name))
        .collect();
    let top_words = top_names.join(" ");
    println!("    \"\")");
    println!("      local -a commands");
    println!("      commands=({top_words})");
    println!(r#"      _describe 'roko command' commands"#);
    println!("      ;;");
    println!("  esac");
    println!("}}");
    println!(r#"_roko "$@""#);
}

fn print_fish_completions() {
    let tree = build_completion_tree();

    println!("# roko fish completions — recursive + dynamic (#332)");
    println!();
    // Dynamic completion helper function.
    println!("function __roko_dynamic_complete");
    println!("    set -l tokens (commandline -opc)");
    println!("    set -e tokens[1]  # remove 'roko'");
    println!("    set -l current (commandline -ct)");
    println!("    set -l cmd_path (string join ' ' -- $tokens)");
    println!(
        "    roko __complete --shell fish --path \"$cmd_path\" --current \"$current\" 2>/dev/null"
    );
    println!("end");
    println!();
    // Top-level subcommands.
    for child in &tree.children {
        let name = shell_escape(&child.name);
        println!("complete -c roko -f -n '__fish_use_subcommand' -a '{name}'");
    }
    println!();
    // Global flags with both long and short variants.
    let mut cli_cmd = Cli::command();
    cli_cmd.build();
    for arg in cli_cmd.get_arguments() {
        if let Some(long) = arg.get_long() {
            let escaped = shell_escape(long);
            if let Some(short) = arg.get_short() {
                println!("complete -c roko -l '{escaped}' -s '{short}'");
            } else {
                println!("complete -c roko -l '{escaped}'");
            }
        }
    }
    println!();
    // Recursive static subcommands at all depths.
    emit_fish_children(&tree);
    println!();
    // Dynamic completions for workspace items (plan/agent names).
    println!("# Dynamic completions for workspace values.");
    println!(
        "complete -c roko -f -n '__fish_seen_subcommand_from plan' -a '(__roko_dynamic_complete)'"
    );
    println!(
        "complete -c roko -f -n '__fish_seen_subcommand_from agent' -a '(__roko_dynamic_complete)'"
    );
}

fn emit_fish_children(node: &CompletionNode) {
    for child in &node.children {
        let parent_name = shell_escape(&node.name);
        let child_name = shell_escape(&child.name);
        // Emit subcommand entry visible when parent is active.
        if node.name != "roko" && !node.name.is_empty() {
            println!(
                "complete -c roko -f -n '__fish_seen_subcommand_from {parent_name}' -a '{child_name}'"
            );
        }
        // Emit per-command value-enum flags.
        for (flag, values) in &child.value_enums {
            let flag_clean = flag.trim_start_matches('-');
            let vals = values
                .iter()
                .map(|v| shell_escape(v))
                .collect::<Vec<_>>()
                .join(" ");
            println!(
                "complete -c roko -f -n '__fish_seen_subcommand_from {}' -l '{}' -xa '{}'",
                shell_escape(&child.name),
                shell_escape(flag_clean),
                vals,
            );
        }
        emit_fish_children(child);
    }
}
