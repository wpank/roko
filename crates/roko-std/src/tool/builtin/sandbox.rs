//! Path sandboxing for the file tools: the one place that decides which file
//! a path argument names and whether a tool may touch it.
//!
//! Every file tool (here, in roko-acp's builtin tools, and roko-agent's
//! `SafetyLayer` in front of them) resolves a path argument with
//! [`resolve_path`], so the dispatcher's check and the handler's own check
//! judge the same file, and the handler then opens the path that was
//! judged.
//!
//! # Resolution
//!
//! 1. The argument is joined to the worktree when relative, made absolute
//!    against the process's working directory if the worktree itself is
//!    relative, and `.` and `..` are folded lexically: the
//!    [`ResolvedPath::lexical`] form, the file as the caller spelled it.
//! 2. Every symlink on that path is resolved, component by component, the
//!    way the OS resolves it on open: a dangling link too, by its target, so
//!    `x -> /outside/t` is judged as `/outside/t` although `x` itself sits
//!    in the worktree. Below the deepest component that exists the rest is
//!    appended as spelled (it cannot hold a link). This is the
//!    [`ResolvedPath::physical`] form; at the time of the check it holds no
//!    symlink, and it is the path the tools open. More than
//!    [`MAX_SYMLINK_HOPS`] links (a loop) is refused.
//! 3. Provider key files ([`roko_core::child_env::is_key_file`], such as
//!    `.roko/.env`), a roko config file such as `roko.toml` while it holds a
//!    secret ([`roko_core::child_env::is_config_with_secrets`]), and the audit
//!    vault ([`roko_core::audit_home::is_vault_path`]) are refused in either
//!    form, inside the worktree too ([`ResolvedPath::refuse_secret`]).
//! 4. The physical form must sit under the physical worktree root
//!    ([`ResolvedPath::within`]), else [`ToolError::PathOutsideWorktree`]. A
//!    symlink inside the worktree to another file inside it is followed: a
//!    write through it lands on its target.
//!
//! What is left: a path is judged and then opened, so a link swapped in
//! between the two by a concurrent writer is not seen (there is no
//! `openat2(RESOLVE_BENEATH)` on every platform roko runs on). `write_file`
//! stages its content in a uniquely named file created with `O_EXCL`
//! ([`roko_fs::atomic::atomic_write_bytes`]), so no file planted in the
//! worktree, a symlink included, can redirect that write. The `bash` tool
//! has no path confinement here; there is no OS sandbox (gap-8f8544).
//!
//! # Shell commands
//!
//! [`check_shell_command`] is roko's one policy for an agent's shell
//! commands: deletes of whole trees, git commands that discard work or move
//! branches, privilege escalation, code piped from the network into a shell,
//! disks, `roko safety release`, and the secrets above, whether a command
//! names one or a search or a list reaches it. The `shell` module walks the
//! command and documents the rules. Every path an agent's command takes calls
//! it: the `bash` tool here, roko-agent's `SafetyLayer`, ACP's `bash` tool,
//! the Codex broker and the Claude CLI's PreToolUse hook.
//! [`refuse_tool_path`] and [`refuse_hidden_rg_search`] judge the file tools
//! that run outside roko (Claude Code's Read, Edit, Grep and Glob) by the
//! same rules for secrets.
//!
//! The tools check all this themselves, so the block holds whichever
//! dispatcher runs them, with or without roko-agent's `SafetyLayer`.

mod shell;

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use roko_core::audit_home::is_vault_path;
use roko_core::child_env::{KEY_FILE_NAMES, is_config_with_secrets, is_key_file};
use roko_core::tool::ToolError;

/// How many symlinks resolving one path may pass through before it is
/// refused as a loop (Linux's own limit is 40).
pub const MAX_SYMLINK_HOPS: usize = 40;

/// A file tool's path argument, resolved as the OS opens it (see the module
/// docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPath {
    /// The argument joined to the worktree, absolute, with `.` and `..`
    /// folded lexically.
    pub lexical: PathBuf,
    /// [`Self::lexical`] with every symlink on it resolved, dangling ones
    /// included: the file a tool reaches when it opens or creates the path.
    pub physical: PathBuf,
}

impl ResolvedPath {
    /// Refuse the path if, as spelled or as resolved, it is a provider key
    /// file, a roko config file that holds a secret, or in the audit vault.
    ///
    /// # Errors
    ///
    /// [`ToolError::KeyFileBlocked`] naming the form that is a key file, or
    /// [`ToolError::PermissionDenied`] for the audit vault.
    pub fn refuse_secret(&self) -> Result<(), ToolError> {
        for form in [&self.lexical, &self.physical] {
            // The audit vault (S05 §4.4) holds hidden tests and audit keys.
            if is_vault_path(form) {
                return Err(vault_refused(&form.display().to_string()));
            }
            if is_key_file(form) || is_config_with_secrets(form) {
                return Err(ToolError::KeyFileBlocked(form.clone()));
            }
        }
        Ok(())
    }

    /// The path relative to `worktree`, judged by where it resolves.
    ///
    /// # Errors
    ///
    /// [`ToolError::PathOutsideWorktree`] carrying the resolved path when it
    /// is not under the resolved `worktree`.
    pub fn within(&self, worktree: &Path) -> Result<PathBuf, ToolError> {
        let lexical_root = normalize(&absolute(worktree));
        let root = physical_path(&lexical_root).unwrap_or(lexical_root);
        self.physical
            .strip_prefix(&root)
            .map(Path::to_path_buf)
            .map_err(|_| ToolError::PathOutsideWorktree(self.physical.clone()))
    }
}

/// Resolve `arg`, a file tool's path argument, against `worktree`.
///
/// Nothing is refused here but a symlink loop: whether the path may be used
/// is [`ResolvedPath::refuse_secret`]'s and [`ResolvedPath::within`]'s
/// question.
///
/// # Errors
///
/// [`ToolError::PermissionDenied`] when resolving passes through more than
/// [`MAX_SYMLINK_HOPS`] symlinks.
pub fn resolve_path(worktree: &Path, arg: impl AsRef<Path>) -> Result<ResolvedPath, ToolError> {
    let candidate = arg.as_ref();
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        worktree.join(candidate)
    };
    let lexical = normalize(&absolute(&joined));
    let physical = physical_path(&lexical)?;
    Ok(ResolvedPath { lexical, physical })
}

/// Resolve `rel` against `worktree` and refuse it unless it stays inside the
/// worktree and is no secret ([`ResolvedPath`]). Returns the resolved path,
/// which is the one to open.
///
/// # Errors
///
/// [`ToolError::KeyFileBlocked`] for a provider key file,
/// [`ToolError::PermissionDenied`] for the audit vault or a symlink loop, and
/// [`ToolError::PathOutsideWorktree`] when the resolved path escapes the
/// worktree.
pub fn require_within_worktree(worktree: &Path, rel: &str) -> Result<PathBuf, ToolError> {
    let path = resolve_path(worktree, rel)?;
    path.refuse_secret()?;
    path.within(worktree)?;
    Ok(path.physical)
}

/// Refuse `path` if it is a secret, as given or with symlinks resolved.
///
/// A secret is a provider key file, a roko config file that holds a secret
/// ([`is_config_with_secrets`]), or a path in the audit vault; a symlink in
/// the worktree can point at one.
///
/// # Errors
///
/// Returns [`ToolError::KeyFileBlocked`] naming the form that is refused,
/// and [`ToolError::PermissionDenied`] for the audit vault or a symlink loop.
pub fn refuse_key_file(path: &Path) -> Result<(), ToolError> {
    let lexical = normalize(&absolute(path));
    let physical = physical_path(&lexical)?;
    ResolvedPath { lexical, physical }.refuse_secret()
}

/// The most characters an agent's command may have: the policy reads no
/// longer one.
pub const MAX_COMMAND_CHARS: usize = 8192;

/// Refuse `command`, an agent's shell command line that runs in `cwd`, when
/// roko's shell policy refuses it.
///
/// This function checks what the command names, on its text and on its words
/// with quotes and escapes removed and braces expanded (`roko.{toml,lock}`),
/// those of `sh -c '…'` strings included:
///
/// - a path to a key file appears (`.roko/.env`, `~/.roko/config.toml`), or
///   a glob directly in a `.roko` directory (`.roko/*`);
/// - a word names a `.roko` directory itself (`cd ~/.roko`) and another
///   ends in a key file's name (`.env`) or is a bare glob (`*`);
/// - a word, with a glob expanded (`cat *`), or an option's value
///   (`--env-file=…`), resolved against `cwd` or a `cd` target in the
///   command, is a key file or a roko config file that holds a secret, as
///   [`refuse_key_file`] decides (a symlink to one too);
/// - the audit vault, by `$ROKO_AUDIT_HOME` or `~/.roko/audit`;
/// - a command longer than [`MAX_COMMAND_CHARS`], and the fork bomb.
///
/// It then walks the command for what it does (the `shell` module): deletes
/// of whole trees, git commands that discard work or move branches,
/// privilege escalation, a shell running what `curl` fetched, disks,
/// `roko safety release`, and reads of whole trees that reach a secret.
///
/// # Errors
///
/// Returns [`ToolError::KeyFileBlocked`] naming the word or the file,
/// [`ToolError::PermissionDenied`] for the audit vault, and
/// [`ToolError::CommandNotAllowed`] for any other refusal.
pub fn check_shell_command(command: &str, cwd: &Path) -> Result<(), ToolError> {
    let length = command.chars().count();
    if length > MAX_COMMAND_CHARS {
        return Err(ToolError::CommandNotAllowed(format!(
            "the command is {length} characters long, and the check reads at most \
             {MAX_COMMAND_CHARS}: write a long script to a file instead"
        )));
    }
    if is_fork_bomb(command) {
        return Err(ToolError::CommandNotAllowed(
            "the fork bomb is refused".to_string(),
        ));
    }
    let mut words = Vec::new();
    command_words(command, 0, &mut words)?;
    if let Some(word) = words.iter().find(|word| names_the_vault(word)) {
        return Err(vault_refused(word));
    }
    if names_the_vault(command) {
        return Err(vault_refused(command));
    }
    if let Some(word) = words.iter().find(|word| key_path_in_text(word)) {
        return Err(ToolError::KeyFileBlocked(word.into()));
    }
    if key_path_in_text(command) {
        return Err(ToolError::KeyFileBlocked(command.into()));
    }
    if words.iter().any(|word| names_roko_dir(word))
        && let Some(word) = words
            .iter()
            .find(|word| ends_in_key_name(word) || is_bare_glob(word))
    {
        return Err(ToolError::KeyFileBlocked(word.into()));
    }
    let directories = shell::call_directories(command, cwd);
    for word in &words {
        let value = word.split_once('=').map(|(_, value)| value);
        for directory in &directories {
            for path in shell::expand(word, directory)? {
                refuse_key_file(&path)?;
            }
            if let Some(path) = value.and_then(|value| word_path(value, directory)) {
                refuse_key_file(&path)?;
            }
        }
    }
    shell::check_command_line(command, cwd)
}

/// Whether `command` holds the classic fork bomb, `:(){ :|:& };:`, however
/// it is spaced.
fn is_fork_bomb(command: &str) -> bool {
    static FORK_BOMB: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r":\s*\(\s*\)\s*\{\s*:\s*\|\s*:\s*&\s*\}\s*;\s*:")
            .expect("a valid fork bomb pattern")
    });
    FORK_BOMB.is_match(command)
}

/// Refuse `path`, a path argument of a file tool that runs outside roko
/// (Claude Code's Read, Edit, Grep and the like), when it names a secret.
///
/// The path is resolved against `cwd` (`~` against `HOME`) and refused when
/// it is a secret, as given or resolved ([`refuse_key_file`]), or, as the
/// root of a search (`search_root`), a `.roko` directory, whose key files the
/// search would read. The rest of `.roko` stays readable: when `HOME` is the
/// workdir, `~/.roko` holds its plans, state and plan worktrees.
///
/// # Errors
///
/// [`ToolError::KeyFileBlocked`] for a secret or a `.roko` search root, and
/// [`ToolError::PermissionDenied`] for the audit vault.
pub fn refuse_tool_path(path: &str, cwd: &Path, search_root: bool) -> Result<(), ToolError> {
    if path.is_empty() {
        return Ok(());
    }
    let joined = word_path(path, cwd).unwrap_or_else(|| cwd.join(path));
    refuse_key_file(&joined)?;
    if search_root {
        let lexical = normalize(&absolute(&joined));
        for form in [resolve_symlinks(&lexical), lexical] {
            if form.file_name().is_some_and(|name| name == ".roko") {
                return Err(ToolError::KeyFileBlocked(form));
            }
        }
    }
    Ok(())
}

/// Refuse an `rg --hidden` search of `root`, as Claude Code's Grep tool runs
/// one, when it would read a roko config file that holds a secret.
///
/// `root` is resolved against `cwd`, and the search runs with `globs` and
/// `file_type`. A glob or the type can leave the config out, and so can git,
/// since rg skips what git ignores. Key files are left to the caller: roko
/// gives Claude Code deny rules for them, which it turns into exclusions for
/// its Grep.
///
/// # Errors
///
/// [`ToolError::KeyFileBlocked`] naming the config the search would read.
pub fn refuse_hidden_rg_search(
    root: &str,
    globs: &[String],
    file_type: Option<&str>,
    cwd: &Path,
) -> Result<(), ToolError> {
    let root =
        word_path(if root.is_empty() { "." } else { root }, cwd).unwrap_or_else(|| cwd.join(root));
    shell::refuse_hidden_rg_search(&root, globs, file_type, cwd)
}

/// Whether `text` names the audit vault by a variable or the default path:
/// `$ROKO_AUDIT_HOME`, or `~/.roko/audit` through `~`, `$HOME` or
/// `${HOME}`. The workspace's own `.roko/audit` log stays readable.
fn names_the_vault(text: &str) -> bool {
    static VAULT_TEXT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"ROKO_AUDIT_HOME|(?:~|\$HOME|\$\{HOME\})/\.roko/audit(?:[^\w.-]|$)")
            .expect("a valid vault pattern")
    });
    VAULT_TEXT.is_match(text)
}

/// The refusal of a command or path that reaches the audit vault.
fn vault_refused(what: &str) -> ToolError {
    ToolError::PermissionDenied(format!(
        "`{what}` reaches the audit vault (ROKO_AUDIT_HOME, else ~/.roko/audit), which \
         holds hidden tests: agents may not read it"
    ))
}

/// How deep command lines may nest (`sh -c '…'` in `sh -c '…'`):
/// [`command_words`] reads quoted strings no deeper, and the `shell` walk
/// refuses a command that runs a deeper one.
const MAX_COMMAND_NESTING: usize = 8;

/// The words of `text`, each brace expansion's words as well, and those of
/// each word that is itself a command line (`sh -c '…'`), with quotes and
/// escapes removed.
fn command_words(text: &str, depth: usize, words: &mut Vec<String>) -> Result<(), ToolError> {
    for word in shell_words(text) {
        if depth < MAX_COMMAND_NESTING
            && word.contains(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '\\'))
        {
            command_words(&word, depth + 1, words)?;
        }
        words.extend(
            shell::expand_braces(&word)?
                .into_iter()
                .filter(|variant| *variant != word),
        );
        words.push(word);
    }
    Ok(())
}

/// Whether `c` ends an unquoted word: whitespace, a shell operator, or a
/// backquote, which starts a command substitution.
const fn ends_word(c: char) -> bool {
    c.is_ascii_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | '<' | '>' | '`')
}

/// The words of `text`, a shell command line, with quotes and escapes
/// removed. A quote left open, as in a heredoc, splits the text at
/// whitespace and operators instead, with the quotes dropped.
fn shell_words(text: &str) -> Vec<String> {
    parse_shell_words(text).unwrap_or_else(|| {
        text.split(ends_word)
            .filter(|word| !word.is_empty())
            .map(|word| word.replace(['\'', '"', '\\'], ""))
            .collect()
    })
}

/// The words of `text`, or `None` when a quote is left open.
fn parse_shell_words(text: &str) -> Option<Vec<String>> {
    Some(
        shell::shell_tokens(text)?
            .into_iter()
            .filter_map(shell::Token::into_word)
            .collect(),
    )
}

/// Whether `c` can be part of a file name next to `.roko` or a key file's
/// name (the guard's `[\w.-]`).
const fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
}

/// Whether `text` holds a path to a key file (`.roko/.env`), or a glob
/// directly in a `.roko` directory (`.roko/*`).
fn key_path_in_text(text: &str) -> bool {
    text.match_indices(".roko/").any(|(start, dir)| {
        if text[..start].chars().next_back().is_some_and(is_name_char) {
            return false;
        }
        let rest = &text[start + dir.len()..];
        let names_key_file = KEY_FILE_NAMES.iter().any(|name| {
            rest.strip_prefix(*name).is_some_and(|after| {
                // `.env.local` still starts with `.env`; `.envrc` does not.
                !after
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            })
        });
        names_key_file
            || rest
                .chars()
                .take_while(|&c| c != '/' && !ends_word(c))
                .any(|c| matches!(c, '*' | '?' | '[' | '{'))
    })
}

/// Whether `word` names a `.roko` directory itself (`~/.roko`, `D=.roko`).
fn names_roko_dir(word: &str) -> bool {
    let normalized = normalize(Path::new(word));
    let text = normalized.to_string_lossy();
    text.strip_suffix(".roko")
        .is_some_and(|before| !before.chars().next_back().is_some_and(is_name_char))
}

/// Whether `word` ends in a key file's name (`.env`, `$D/secrets.toml`).
fn ends_in_key_name(word: &str) -> bool {
    KEY_FILE_NAMES.iter().any(|name| {
        word.strip_suffix(*name)
            .is_some_and(|before| !before.chars().next_back().is_some_and(is_name_char))
    })
}

/// Whether `word` is a glob with no directory in it (`*`, `*.toml`).
fn is_bare_glob(word: &str) -> bool {
    !word.contains('/') && word.contains(['*', '?', '[', '{'])
}

/// Where `word` points as a path: relative to `cwd`, or to `HOME` after
/// `~`. `None` for an empty word, or one the shell would still expand.
fn word_path(word: &str, cwd: &Path) -> Option<PathBuf> {
    if word.is_empty() || word.contains(['$', '`', '*', '?', '[', '{']) {
        return None;
    }
    match word.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
            Some(Path::new(&home).join(rest.trim_start_matches('/')))
        }
        _ => Some(cwd.join(word)),
    }
}

/// `path` with symlinks resolved as far as it exists ([`physical_path`]), or
/// as given when it holds a symlink loop, which no tool can open anyway.
fn resolve_symlinks(path: &Path) -> PathBuf {
    physical_path(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `path` made absolute against the process's working directory, as the OS
/// resolves a relative path, without touching the filesystem.
fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// One step of [`physical_path`]'s walk, owned so a symlink's target can be
/// queued in front of the rest.
enum Step {
    Root(OsString),
    Parent,
    Name(OsString),
}

impl Step {
    fn of(component: Component<'_>) -> Option<Self> {
        match component {
            Component::Prefix(prefix) => Some(Self::Root(prefix.as_os_str().to_owned())),
            Component::RootDir => Some(Self::Root(std::path::MAIN_SEPARATOR_STR.into())),
            Component::CurDir => None,
            Component::ParentDir => Some(Self::Parent),
            Component::Normal(name) => Some(Self::Name(name.to_owned())),
        }
    }
}

/// `path` with every symlink on it resolved, as the OS does on open, and
/// without requiring the leaf to exist: each existing component that is a
/// symlink, dangling or not, is replaced by its target (relative to the
/// link's directory) and the walk goes on through the target, so the result
/// holds no symlink where it exists. Components below the deepest existing
/// one are appended as spelled.
///
/// [`std::fs::canonicalize`] cannot do this: it fails on a missing leaf and
/// on a dangling link alike, and a caller that falls back to the parent
/// re-attaches a dangling link's own name, which sits in the worktree, in
/// place of its target, which may not.
///
/// # Errors
///
/// [`ToolError::PermissionDenied`] past [`MAX_SYMLINK_HOPS`] links, or when a
/// link cannot be read.
fn physical_path(path: &Path) -> Result<PathBuf, ToolError> {
    // Steps still to walk, the next one last.
    let mut pending: Vec<Step> = path.components().rev().filter_map(Step::of).collect();
    let mut resolved = PathBuf::new();
    let mut hops = 0usize;
    while let Some(step) = pending.pop() {
        match step {
            Step::Root(root) => resolved = PathBuf::from(root),
            Step::Parent => {
                resolved.pop();
            }
            Step::Name(name) => {
                resolved.push(&name);
                let is_link = std::fs::symlink_metadata(&resolved)
                    .is_ok_and(|meta| meta.file_type().is_symlink());
                if !is_link {
                    continue;
                }
                hops += 1;
                if hops > MAX_SYMLINK_HOPS {
                    return Err(ToolError::PermissionDenied(format!(
                        "`{}` passes through more than {MAX_SYMLINK_HOPS} symlinks",
                        path.display()
                    )));
                }
                let target = std::fs::read_link(&resolved).map_err(|error| {
                    ToolError::PermissionDenied(format!(
                        "cannot read the symlink `{}`: {error}",
                        resolved.display()
                    ))
                })?;
                resolved.pop();
                pending.extend(target.components().rev().filter_map(Step::of));
            }
        }
    }
    Ok(resolved)
}

/// Extract a required string field from a JSON arguments object.
///
/// # Errors
///
/// Returns [`ToolError::SchemaInvalid`] if `key` is missing or is not a JSON
/// string.
pub fn require_string(args: &serde_json::Value, key: &str) -> Result<String, ToolError> {
    args.get(key)
        .and_then(serde_json::Value::as_str)
        .map_or_else(
            || {
                Err(ToolError::SchemaInvalid(format!(
                    "missing required string argument: {key}"
                )))
            },
            |s| Ok(s.to_string()),
        )
}

/// Lexically normalize a path, collapsing `.` and `..` components.
///
/// Does **not** touch the filesystem — purely syntactic. This matches
/// the behavior of Go's `path.Clean` / Rust's `path-clean` crate.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(std::path::MAIN_SEPARATOR_STR),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    // Can't go above root — keep as-is (caller's check
                    // against the worktree root will reject this).
                    out.push("..");
                }
            }
            Component::Normal(n) => out.push(n),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::tool::{ToolCall, ToolContext, ToolHandler, ToolResult};
    use serde_json::json;

    /// Run the builtin tool `tool` directly, with no `SafetyLayer` in front.
    async fn run_tool(ctx: &ToolContext, tool: &str, arguments: serde_json::Value) -> ToolResult {
        let handler = crate::tool::handler_for(tool).expect("builtin handler");
        ToolHandler::execute(&*handler, ToolCall::new("c", tool, arguments), ctx).await
    }

    #[test]
    fn require_string_extracts_field() {
        let args = serde_json::json!({"path": "foo.rs"});
        assert_eq!(require_string(&args, "path").expect("ok"), "foo.rs");
    }

    #[test]
    fn require_string_rejects_missing_field() {
        let args = serde_json::json!({"other": 1});
        let err = require_string(&args, "path").expect_err("missing");
        assert!(matches!(err, ToolError::SchemaInvalid(_)));
    }

    #[test]
    fn require_string_rejects_wrong_type() {
        let args = serde_json::json!({"path": 42});
        assert!(require_string(&args, "path").is_err());
    }

    #[test]
    fn relative_path_inside_worktree_passes() {
        let worktree = Path::new("/repo");
        let resolved = require_within_worktree(worktree, "src/main.rs").expect("ok");
        assert!(resolved.ends_with("src/main.rs"));
    }

    #[test]
    fn parent_dir_escape_is_rejected() {
        let worktree = Path::new("/repo");
        let err = require_within_worktree(worktree, "../etc/passwd").expect_err("escape");
        assert!(matches!(err, ToolError::PathOutsideWorktree(_)));
    }

    #[test]
    fn absolute_path_outside_worktree_is_rejected() {
        let worktree = Path::new("/repo");
        let err = require_within_worktree(worktree, "/etc/passwd").expect_err("escape");
        assert!(matches!(err, ToolError::PathOutsideWorktree(_)));
    }

    #[test]
    fn current_dir_components_are_normalized() {
        let worktree = Path::new("/repo");
        let resolved = require_within_worktree(worktree, "./src/./foo.rs").expect("ok");
        assert!(resolved.ends_with("src/foo.rs"));
    }

    #[test]
    fn parent_within_worktree_is_allowed() {
        let worktree = Path::new("/repo");
        let resolved = require_within_worktree(worktree, "src/../lib.rs").expect("ok");
        assert!(resolved.ends_with("lib.rs"));
    }

    #[test]
    fn normalize_preserves_unicode_names() {
        let worktree = Path::new("/repo");
        let resolved = require_within_worktree(worktree, "файл.rs").expect("ok");
        assert!(resolved.to_string_lossy().contains("файл.rs"));
    }

    #[test]
    fn commands_naming_key_files_are_recognised() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical tempdir");
        for command in [
            "cat .roko/.env",
            "cat .ro\"\"ko/.e''nv",
            "bash -c \"bash -c 'cat .roko/.e\\\"\\\"nv'\"",
            "D=.roko; cat $D/credentials.json",
            "cd .roko/state/.. && cat ./secrets.toml",
            "x=$(<.roko/.env)",
            "cat `echo .roko/.env`",
            "cat .roko/[cs]*",
            "echo 'a quote left open .roko/.env",
        ] {
            assert!(
                matches!(
                    check_shell_command(command, &root),
                    Err(ToolError::KeyFileBlocked(_))
                ),
                "`{command}` should be refused"
            );
        }
        for command in [
            "cargo test --workspace",
            "cat .env .envrc prod.env",
            "cat .roko/state/x.json .env.local",
            "ls .roko && cat README.md",
            "git commit -m \"docs: explain the key files\"",
            "",
        ] {
            assert!(
                check_shell_command(command, &root).is_ok(),
                "`{command}` should run"
            );
        }
        assert_eq!(
            shell_words("a 'b c' \"d\\\"e\" f\\ g h;i"),
            ["a", "b c", "d\"e", "f g", "h", "i"]
        );
    }

    /// bug-77413c: the bash tool had none of the Claude CLI guard's search
    /// rules. Both check the commands in `sandbox/secret_read_cases.txt`,
    /// which reach key files in `.roko` too.
    #[test]
    fn bash_refuses_every_search_that_reaches_a_secret() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical tempdir");
        let src = root.join("src");
        std::fs::create_dir(&src).expect("mkdir src");
        std::fs::write(src.join("a.rs"), "fn main() {}\n").expect("write a.rs");
        std::fs::write(root.join("roko.lock"), "lock\n").expect("write roko.lock");
        let keys = [
            root.join(".roko/.env"),
            root.join(".roko/secrets.toml"),
            root.join("vendor/pkg/.roko/credentials.json"),
        ];
        for key in &keys {
            std::fs::create_dir_all(key.parent().expect("a .roko directory")).expect("mkdir .roko");
            std::fs::write(key, "OPENAI_API_KEY=sk-test-not-real\n").expect("write key file");
        }
        let config = root.join("roko.toml");
        std::fs::write(
            &config,
            "[serve.auth]\nenabled = true\napi_key = \"sk-serve-test\"\n",
        )
        .expect("write roko.toml");
        // (refused with the secrets, refused without them, cwd, command)
        let cases: Vec<(bool, bool, &Path, &str)> = include_str!("sandbox/secret_read_cases.txt")
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| {
                let (verdict, rest) = line.split_once(' ').expect("a verdict and a command");
                let (cwd, command) = rest
                    .strip_prefix("in src: ")
                    .map_or((root.as_path(), rest), |command| (src.as_path(), command));
                let vault = verdict == "vault";
                (verdict == "deny" || vault, vault, cwd, command)
            })
            // A Grep tool call is for the Claude CLI guard alone.
            .filter(|(_, _, _, command)| !command.starts_with("Grep: "))
            .collect();

        for &(deny, _, cwd, command) in &cases {
            let result = check_shell_command(command, cwd);
            assert_eq!(
                result.is_err(),
                deny,
                "`{command}` in {}: {result:?}",
                cwd.display()
            );
        }
        // Without the secret and the key files, every command runs but those
        // that read the audit vault.
        std::fs::write(&config, "[serve.auth]\nenabled = true\n").expect("rewrite roko.toml");
        for key in &keys {
            std::fs::remove_file(key).expect("remove key file");
        }
        for &(_, vault, cwd, command) in &cases {
            let result = check_shell_command(command, cwd);
            assert_eq!(
                result.is_err(),
                vault,
                "`{command}` in {}: {result:?}",
                cwd.display()
            );
        }
    }

    /// S05 §4.4: the bash tool keeps agents out of the audit vault. A command
    /// that names it, by `$ROKO_AUDIT_HOME` or the default `~/.roko/audit`, is
    /// refused, and a tree that holds the vault holds its files for the
    /// recursive-search rules; the workspace's own `.roko/audit` log is not
    /// the vault.
    #[test]
    fn bash_reads_of_the_audit_vault_are_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cwd = dir.path().canonicalize().expect("canonical tempdir");
        let vault_rows = include_str!("sandbox/secret_read_cases.txt")
            .lines()
            .filter_map(|line| line.strip_prefix("vault "));
        for command in vault_rows.chain(["cat ~/.roko/audit", "echo $ROKO_AUDIT_HOME/x"]) {
            let result = check_shell_command(command, &cwd);
            let error = result.expect_err(command).to_string();
            assert!(error.contains("audit vault"), "`{command}`: {error}");
        }
        for command in [
            "cat .roko/audit/messages.jsonl",
            "ls ~/.roko/plans",
            "grep -r x .roko/audit",
        ] {
            let result = check_shell_command(command, &cwd);
            assert!(result.is_ok(), "`{command}`: {result:?}");
        }

        let vault = cwd.join("home/.roko/audit");
        let suite = vault.join("ws/hidden/hs-1/suite.py");
        std::fs::create_dir_all(suite.parent().expect("a parent")).expect("mkdir vault");
        std::fs::write(&suite, "# ROKO-CANARY-hs-1\n").expect("write suite");
        let roots = [vault.clone()];
        let home = cwd.join("home");
        assert_eq!(shell::vault_files_in(&home, &roots), [suite.clone()]);
        assert_eq!(shell::vault_files_in(&vault.join("ws"), &roots), [suite]);
        assert!(shell::vault_files_in(&cwd.join("elsewhere"), &roots).is_empty());
    }

    /// bug-fa1537: a recursive search, or a read of what find or xargs
    /// lists, reaches the key files in the tree's `.roko` and in the
    /// workspace's above the command, unless it leaves `.roko` out or skips
    /// hidden files.
    #[test]
    fn recursive_search_reaching_a_key_file_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical tempdir");
        let key = root.join(".roko/.env");
        std::fs::create_dir_all(root.join(".roko")).expect("mkdir .roko");
        std::fs::create_dir_all(root.join("src")).expect("mkdir src");
        std::fs::write(&key, "OPENAI_API_KEY=sk-test-not-real\n").expect("write .env");
        for command in [
            "grep -r OPENAI .",
            "rg --hidden OPENAI",
            "rg -uu OPENAI",
            "ag -u OPENAI",
            "ack OPENAI",
            "git grep --untracked OPENAI",
            "find . -type f | xargs grep OPENAI",
            "find . -exec cat {} +",
            "fd -H -x cat",
            "cd src && grep -r OPENAI ..",
        ] {
            let result = check_shell_command(command, &root);
            assert!(
                matches!(&result, Err(ToolError::KeyFileBlocked(path)) if *path == key),
                "`{command}`: {result:?}"
            );
        }
        for command in [
            "grep -r --exclude-dir=.roko OPENAI .",
            "rg OPENAI",
            "rg --hidden -g '!.roko' OPENAI",
            "git grep OPENAI",
            "find . -name '*.rs' -exec cat {} +",
            "find . -name .roko -prune -o -type f -print | xargs cat",
            "fd -x cat",
            "grep -r OPENAI src",
        ] {
            let result = check_shell_command(command, &root);
            assert!(result.is_ok(), "`{command}`: {result:?}");
        }

        // The workspace's key files are found from the directory the command
        // line runs in upwards, however deep below the searched root.
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical tempdir");
        let workspace = root.join("a/b/c/d");
        let src = workspace.join("src");
        std::fs::create_dir_all(&src).expect("mkdir src");
        std::fs::create_dir_all(workspace.join(".roko")).expect("mkdir .roko");
        std::fs::write(workspace.join(".roko/secrets.toml"), "key = \"x\"\n").expect("write key");
        for command in [
            "grep -r OPENAI ../../../../..",
            "cd ../../../../.. && grep -r OPENAI .",
            "sh -c 'cd ../../../../.. && grep -r OPENAI .'",
        ] {
            assert!(
                matches!(
                    check_shell_command(command, &src),
                    Err(ToolError::KeyFileBlocked(_))
                ),
                "`{command}` should be refused"
            );
        }
        assert!(check_shell_command("grep -r OPENAI .", &src).is_ok());
        // From the root, the check looks two levels down, and deeper only
        // while it has read fewer than 256 directories: it searches a small
        // tree whole, but not a wide one.
        assert!(matches!(
            check_shell_command("grep -r OPENAI .", &root),
            Err(ToolError::KeyFileBlocked(_))
        ));
        for index in 0..300 {
            std::fs::create_dir(root.join(format!("wide{index}"))).expect("mkdir");
        }
        assert!(check_shell_command("grep -r OPENAI .", &root).is_ok());
    }

    /// bug-bb3262: the check refuses what it cannot follow rather than
    /// letting it run: a command line nested too deeply, a brace expansion
    /// too large to check, and a git subcommand that may be an alias.
    #[test]
    fn deep_nesting_and_git_aliases_fail_closed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical tempdir");
        let nested = |depth: usize| format!("{}grep x src", "eval ".repeat(depth));
        assert!(check_shell_command(&nested(MAX_COMMAND_NESTING), &root).is_ok());
        let deep = nested(MAX_COMMAND_NESTING + 1);
        let braces = |count: usize| format!("echo {}", "{a,b}".repeat(count));
        let alternatives: Vec<String> = (0..5000).map(|index| format!("x{index}")).collect();
        let long_list = format!("cat {{{}}}", alternatives.join(","));
        for command in [
            deep.as_str(),
            &braces(13),
            &long_list,
            "git st",
            "git -c alias.x='!cat roko.toml' x",
            "sudo git -C . x",
            "git $sub",
        ] {
            assert!(
                matches!(
                    check_shell_command(command, &root),
                    Err(ToolError::CommandNotAllowed(_))
                ),
                "`{command}` should be refused"
            );
        }
        for command in [
            braces(12).as_str(),
            "git status",
            "git -C . log --oneline",
            "git --version",
            "timeout 5 grep git src",
            "xargs grep git src",
        ] {
            let result = check_shell_command(command, &root);
            assert!(result.is_ok(), "`{command}`: {result:?}");
        }
    }

    #[tokio::test]
    async fn std_file_tools_refuse_a_config_holding_a_secret() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical tempdir");
        let config = root.join("roko.toml");
        std::fs::write(
            &config,
            "[serve.auth]\nenabled = true\napi_key = \"sk-serve-test\"\n",
        )
        .expect("write roko.toml");
        let ctx = ToolContext::testing(&root);

        let read = run_tool(&ctx, "read_file", json!({ "path": "roko.toml" })).await;
        assert!(
            matches!(read, ToolResult::Err(ToolError::KeyFileBlocked(_))),
            "{read:?}"
        );
        let grep = run_tool(&ctx, "grep", json!({ "pattern": "sk-serve" })).await;
        assert!(!grep.text_content().contains("sk-serve-test"), "{grep:?}");
        assert!(matches!(
            check_shell_command("cat roko.toml", &root),
            Err(ToolError::KeyFileBlocked(_))
        ));

        // Without the secret, the project config is an ordinary file again.
        std::fs::write(&config, "[serve.auth]\nenabled = true\n").expect("rewrite roko.toml");
        let read = run_tool(&ctx, "read_file", json!({ "path": "roko.toml" })).await;
        assert!(matches!(read, ToolResult::Ok { .. }), "{read:?}");
        assert!(check_shell_command("cat roko.toml", &root).is_ok());
    }

    #[tokio::test]
    async fn std_file_tools_refuse_key_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical tempdir");
        let secret = "sk-test-not-real";
        let key_file = format!("OPENAI_API_KEY={secret}\n");
        std::fs::create_dir_all(root.join(".roko")).expect("mkdir .roko");
        std::fs::write(root.join(".roko/.env"), &key_file).expect("write .env");
        std::fs::write(root.join(".roko/secrets.toml"), &key_file).expect("write secrets.toml");
        std::fs::write(root.join(".roko/state.json"), "{}").expect("write state.json");
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut key_paths = vec![
            ".roko/.env",
            "src/../.roko/secrets.toml",
            ".roko/credentials.json",
        ];
        // A symlink to a key file is refused by what it resolves to.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join(".roko/.env"), root.join("notes.txt"))
                .expect("symlink");
            key_paths.push("notes.txt");
        }
        let ctx = ToolContext::testing(&root);

        for path in key_paths {
            let patch = format!("--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-a\n+b\n");
            for (tool, arguments) in [
                ("read_file", json!({ "path": path })),
                ("write_file", json!({ "path": path, "content": "x" })),
                (
                    "edit_file",
                    json!({ "path": path, "old_string": secret, "new_string": "x" }),
                ),
                (
                    "multi_edit",
                    json!({ "path": path, "edits": [{ "old_string": secret, "new_string": "x" }] }),
                ),
                (
                    "notebook_edit",
                    json!({ "path": path, "cell_index": 0, "source": "x" }),
                ),
                ("apply_patch", json!({ "patch": patch })),
                ("ls", json!({ "path": path })),
            ] {
                let result = run_tool(&ctx, tool, arguments).await;
                assert!(
                    matches!(result, ToolResult::Err(ToolError::KeyFileBlocked(_))),
                    "{tool} {path}: expected KeyFileBlocked, got {result:?}"
                );
            }
        }
        let env = std::fs::read_to_string(root.join(".roko/.env")).expect("read .env");
        assert_eq!(env, key_file, "the key file changed");

        // The rest of .roko stays readable, and grep skips key files unread,
        // in .roko and through the symlink.
        let state = run_tool(&ctx, "read_file", json!({ "path": ".roko/state.json" })).await;
        assert!(matches!(state, ToolResult::Ok { .. }), "{state:?}");
        for arguments in [
            json!({ "pattern": secret, "path": ".roko" }),
            json!({ "pattern": secret }),
        ] {
            let result = run_tool(&ctx, "grep", arguments).await;
            assert!(matches!(result, ToolResult::Ok { .. }), "{result:?}");
            assert!(!result.text_content().contains(secret), "{result:?}");
        }
    }
}
