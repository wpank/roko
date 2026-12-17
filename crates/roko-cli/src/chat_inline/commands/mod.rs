//! The chat's slash commands (`/help`, `/model`, `/status`, ...): one table,
//! [`SLASH_COMMANDS`], that `/help`, completion and the command palette read,
//! and one function per command.
//!
//! A command is found by its word, or one of its aliases, at the start of
//! the input; the longest that matches wins, so `/config providers` is its
//! own command beside `/config`, and what follows the word is the
//! command's argument. The functions are grouped by what they act on:
//! [`session`] (the chat and its agent session), [`git`] (the workspace's
//! checkout), [`files`] and [`workflow`] (roko's config, plans, agents and
//! learning).

use ratatui::text::{Line, Span};

use super::scrollback::Scrollback;
use super::types::{ChatSession, Phase};
use crate::inline::styled;
use crate::inline::symbols;
use crate::tui::Theme;

mod files;
mod git;
mod session;
mod workflow;

/// What a command does when it runs: it shows what it did, or found, in the
/// scrollback. A command that ends the chat sets [`Phase::Done`].
type RunCommand =
    fn(&str, &mut ChatSession, &mut dyn Scrollback, &Theme) -> std::io::Result<()>;

/// A `/help` section, in the order `/help` lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Session,
    Configuration,
    Workspace,
    Files,
    Workflows,
}

impl Section {
    const ALL: [Self; 5] = [
        Self::Session,
        Self::Configuration,
        Self::Workspace,
        Self::Files,
        Self::Workflows,
    ];

    const fn title(self) -> &'static str {
        match self {
            Self::Session => "session & display",
            Self::Configuration => "configuration",
            Self::Workspace => "workspace & git",
            Self::Files => "files & search",
            Self::Workflows => "agents & workflows",
        }
    }
}

/// One slash command, as `/help`, completion and the palette show it, and
/// what runs it.
pub(crate) struct SlashCommand {
    /// The command's word or words: `/model`, `/config providers`.
    pub(crate) name: &'static str,
    /// Other words that run it: `/q` for `/quit`.
    pub(crate) aliases: &'static [&'static str],
    /// How `/help` shows its use: `/model <name>`.
    pub(crate) usage: &'static str,
    /// What it does, in a few words.
    pub(crate) help: &'static str,
    /// The `/help` section that lists it.
    pub(crate) section: Section,
    /// Runs it with what follows its word, trimmed.
    run: RunCommand,
}

/// A command of the table.
const fn command(
    name: &'static str,
    aliases: &'static [&'static str],
    usage: &'static str,
    help: &'static str,
    section: Section,
    run: RunCommand,
) -> SlashCommand {
    SlashCommand {
        name,
        aliases,
        usage,
        help,
        section,
        run,
    }
}

/// Every slash command, in `/help`'s order within each section.
pub(crate) const SLASH_COMMANDS: &[SlashCommand] = &[
    // Session & display
    command(
        "/help",
        &["/h"],
        "/help",
        "show available commands",
        Section::Session,
        help_command,
    ),
    command(
        "/model",
        &[],
        "/model <name>",
        "show or change model",
        Section::Session,
        session::model,
    ),
    command(
        "/provider",
        &["/auth"],
        "/provider",
        "show current auth/provider",
        Section::Session,
        session::provider,
    ),
    command(
        "/cost",
        &[],
        "/cost",
        "session cost summary",
        Section::Session,
        session::cost,
    ),
    command(
        "/stats",
        &[],
        "/stats",
        "detailed session statistics",
        Section::Session,
        session::stats,
    ),
    command(
        "/context",
        &[],
        "/context",
        "session context (model, tools, mcp)",
        Section::Session,
        session::context,
    ),
    command(
        "/tools",
        &[],
        "/tools [names]",
        "show or set available tools",
        Section::Session,
        session::tools,
    ),
    command(
        "/mcp",
        &[],
        "/mcp [path]",
        "show or set MCP config",
        Section::Session,
        session::mcp,
    ),
    command(
        "/version",
        &["/v"],
        "/version",
        "show version info",
        Section::Session,
        session::version,
    ),
    command(
        "/history",
        &[],
        "/history",
        "show conversation turns",
        Section::Session,
        session::history,
    ),
    command(
        "/input-history",
        &[],
        "/input-history",
        "show typed input history",
        Section::Session,
        session::input_history,
    ),
    command(
        "/copy",
        &[],
        "/copy",
        "copy last response to clipboard",
        Section::Session,
        session::copy,
    ),
    command(
        "/compact",
        &[],
        "/compact",
        "toggle compact output mode",
        Section::Session,
        session::compact,
    ),
    command(
        "/quiet",
        &[],
        "/quiet",
        "toggle per-turn usage summary",
        Section::Session,
        session::quiet,
    ),
    command(
        "/system",
        &[],
        "/system <text>",
        "show or set system message",
        Section::Session,
        session::system,
    ),
    command(
        "/reset",
        &[],
        "/reset",
        "clear conversation, fresh start",
        Section::Session,
        session::reset,
    ),
    command(
        "/retry",
        &[],
        "/retry",
        "resend the last message",
        Section::Session,
        session::retry,
    ),
    command(
        "/export",
        &[],
        "/export [md|json]",
        "export conversation (markdown/json)",
        Section::Session,
        session::export,
    ),
    command(
        "/clear",
        &[],
        "/clear",
        "clear scrollback",
        Section::Session,
        session::clear,
    ),
    command(
        "/quit",
        &["/exit", "/q"],
        "/quit",
        "exit the chat",
        Section::Session,
        session::quit,
    ),
    // Configuration
    command(
        "/config",
        &[],
        "/config",
        "show config summary",
        Section::Configuration,
        workflow::config,
    ),
    command(
        "/config providers",
        &[],
        "/config providers",
        "list configured providers",
        Section::Configuration,
        workflow::config_providers,
    ),
    command(
        "/config models",
        &[],
        "/config models",
        "list available models",
        Section::Configuration,
        workflow::config_models,
    ),
    command(
        "/config gates",
        &[],
        "/config gates",
        "show gate configuration",
        Section::Configuration,
        workflow::gate,
    ),
    command(
        "/config set",
        &[],
        "/config set <k> <v>",
        "set a config value",
        Section::Configuration,
        workflow::config_set,
    ),
    command(
        "/effort",
        &[],
        "/effort <level>",
        "set effort level (low/medium/high/max)",
        Section::Configuration,
        session::effort,
    ),
    command(
        "/gate",
        &[],
        "/gate <name> on|off",
        "show or toggle gates",
        Section::Configuration,
        workflow::gate,
    ),
    // Workspace & git
    command(
        "/status",
        &[],
        "/status",
        "workspace status",
        Section::Workspace,
        git::status,
    ),
    command(
        "/doctor",
        &[],
        "/doctor",
        "health check",
        Section::Workspace,
        git::doctor,
    ),
    command(
        "/diff",
        &[],
        "/diff",
        "show git diff",
        Section::Workspace,
        git::diff,
    ),
    command(
        "/git",
        &[],
        "/git",
        "git status",
        Section::Workspace,
        git::git_status,
    ),
    command(
        "/log",
        &[],
        "/log [n]",
        "recent git commits",
        Section::Workspace,
        git::log,
    ),
    command(
        "/branch",
        &[],
        "/branch",
        "show branches",
        Section::Workspace,
        git::branch,
    ),
    command(
        "/changes",
        &[],
        "/changes",
        "changed files since last commit",
        Section::Workspace,
        git::changes,
    ),
    // Files & search
    command(
        "/file",
        &[],
        "/file <path>",
        "read and display a file",
        Section::Files,
        files::file,
    ),
    command(
        "/search",
        &[],
        "/search <pattern>",
        "grep workspace for pattern",
        Section::Files,
        files::search,
    ),
    command(
        "/find",
        &[],
        "/find <pattern>",
        "find files matching pattern",
        Section::Files,
        files::find,
    ),
    command(
        "/tree",
        &[],
        "/tree [path]",
        "show directory tree",
        Section::Files,
        files::tree,
    ),
    // Agents & workflows
    command(
        "/agent",
        &[],
        "/agent [name]",
        "show/switch agent identity",
        Section::Workflows,
        workflow::agent,
    ),
    command(
        "/agent list",
        &[],
        "/agent list",
        "list agent roles",
        Section::Workflows,
        workflow::agent_list,
    ),
    command(
        "/run",
        &[],
        "/run <prompt>",
        "run a prompt through the universal loop",
        Section::Workflows,
        workflow::run,
    ),
    command(
        "/plan",
        &[],
        "/plan",
        "plan subcommands",
        Section::Workflows,
        workflow::plan,
    ),
    command(
        "/plan list",
        &[],
        "/plan list",
        "list plans",
        Section::Workflows,
        workflow::plan_list,
    ),
    command(
        "/plan run",
        &[],
        "/plan run <dir>",
        "execute a plan",
        Section::Workflows,
        workflow::plan_run,
    ),
    command(
        "/plan generate",
        &[],
        "/plan generate <prompt>",
        "generate plan from prompt",
        Section::Workflows,
        workflow::plan_generate,
    ),
    command(
        "/research",
        &[],
        "/research <query>",
        "research a topic",
        Section::Workflows,
        workflow::research,
    ),
    command(
        "/knowledge",
        &[],
        "/knowledge [query|stats]",
        "query knowledge store",
        Section::Workflows,
        workflow::knowledge,
    ),
    command(
        "/learn",
        &[],
        "/learn",
        "show learning state",
        Section::Workflows,
        workflow::learn,
    ),
];

/// The command `input` names and its argument: the command whose name or
/// alias is `input`, or starts it before a space, the longest such word
/// winning.
fn find_command(input: &str) -> Option<(&'static SlashCommand, &str)> {
    SLASH_COMMANDS
        .iter()
        .flat_map(|command| {
            std::iter::once(command.name)
                .chain(command.aliases.iter().copied())
                .map(move |word| (command, word))
        })
        .filter_map(|(command, word)| {
            let rest = input.strip_prefix(word)?;
            (rest.is_empty() || rest.starts_with(char::is_whitespace))
                .then(|| (command, word.len(), rest.trim()))
        })
        .max_by_key(|(_, word_len, _)| *word_len)
        .map(|(command, _, arg)| (command, arg))
}

/// Run the slash command `text`. Returns whether the chat should end.
///
/// # Errors
///
/// The scrollback could not be written.
pub(crate) fn handle_slash_command(
    text: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> anyhow::Result<bool> {
    let cmd = text.trim();
    match find_command(cmd) {
        Some((command, arg)) => (command.run)(arg, session, term, theme)?,
        None => unknown_command(term, theme, cmd)?,
    }
    Ok(session.phase == Phase::Done)
}

/// `/help`: every command of the table, by section, with its use and what
/// it does.
fn help_command(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let mut lines = Vec::with_capacity(SLASH_COMMANDS.len() + Section::ALL.len());
    for (index, section) in Section::ALL.into_iter().enumerate() {
        let label = if index == 0 { "help" } else { "" };
        lines.push(styled::section_start(theme, label, section.title(), None));
        for command in SLASH_COMMANDS
            .iter()
            .filter(|command| command.section == section)
        {
            lines.push(styled::continuation(
                theme,
                command.usage,
                command.help,
                None,
            ));
        }
    }
    lines.push(end_line(theme));
    term.push_lines(&lines)
}

// ---------------------------------------------------------------------------
// What the commands show
// ---------------------------------------------------------------------------

/// The line that closes a section.
fn end_line(theme: &Theme) -> Line<'static> {
    Line::from(vec![Span::styled(symbols::END.to_string(), theme.muted())])
}

/// A setting's new or current value, as the agent session reports it.
fn config_line(term: &mut dyn Scrollback, theme: &Theme, message: &str) -> std::io::Result<()> {
    term.push_lines(&[styled::continuation(theme, "config", message, None)])
}

/// A setting the agent session refused.
fn error_line(term: &mut dyn Scrollback, theme: &Theme, message: &str) -> std::io::Result<()> {
    term.push_lines(&[styled::continuation(theme, "error", message, None)])
}

/// How to use a command that needs an argument it was not given.
fn usage_line(term: &mut dyn Scrollback, theme: &Theme, usage: &str) -> std::io::Result<()> {
    term.push_lines(&[styled::continuation(
        theme,
        "usage",
        usage,
        None,
    )])
}

/// A command the chat does not know.
fn unknown_command(term: &mut dyn Scrollback, theme: &Theme, cmd: &str) -> std::io::Result<()> {
    term.push_lines(&[styled::continuation(
        theme,
        "command",
        &format!("command: {cmd}"),
        Some("try /help"),
    )])
}

/// Run a shell command in the current directory: its stdout, or its stderr
/// when stdout is empty.
fn shell_output(cmd: &str, args: &[&str]) -> String {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    shell_output_in(&cwd, cmd, args)
}

/// [`shell_output`] in `dir`.
fn shell_output_in(dir: &std::path::Path, cmd: &str, args: &[&str]) -> String {
    std::process::Command::new(cmd)
        .args(args)
        .current_dir(dir)
        .output()
        .map(|o| {
            let stdout = String::from_utf8_lossy(&o.stdout).to_string();
            let stderr = String::from_utf8_lossy(&o.stderr).to_string();
            if stdout.trim().is_empty() {
                stderr
            } else {
                stdout
            }
        })
        .unwrap_or_else(|e| format!("error: {e}"))
}

/// Push shell output as scrollback lines (truncated to max_lines).
fn push_shell_output(
    term: &mut dyn Scrollback,
    theme: &Theme,
    label: &str,
    output: &str,
    max_lines: usize,
) -> std::io::Result<()> {
    let lines: Vec<&str> = output.lines().collect();
    let truncated = lines.len() > max_lines;
    let mut styled_lines = vec![styled::section_start(theme, label, "", None)];
    for line in lines.iter().take(max_lines) {
        styled_lines.push(Line::from(vec![
            Span::styled(format!("{} ", symbols::BAR), theme.muted()),
            Span::styled(line.to_string(), theme.text()),
        ]));
    }
    if truncated {
        styled_lines.push(styled::continuation(
            theme,
            "",
            &format!("... ({} more lines)", lines.len() - max_lines),
            None,
        ));
    }
    styled_lines.push(end_line(theme));
    term.push_lines(&styled_lines)
}

/// The current directory's roko.toml, when it has one.
fn read_roko_toml() -> Option<String> {
    let path = std::env::current_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
        .join("roko.toml");
    std::fs::read_to_string(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command is its longest word that starts the input: a subcommand
    /// beside its command, an alias, and the argument after the word; a
    /// word that only starts another (`/logout`) is no command.
    #[test]
    fn a_command_is_found_by_its_longest_word() {
        fn found(input: &str) -> Option<(&'static str, &str)> {
            find_command(input).map(|(command, arg)| (command.name, arg))
        }
        assert_eq!(found("/config"), Some(("/config", "")));
        assert_eq!(
            found("/config providers"),
            Some(("/config providers", ""))
        );
        assert_eq!(
            found("/config set agent.effort high"),
            Some(("/config set", "agent.effort high"))
        );
        assert_eq!(found("/q"), Some(("/quit", "")));
        assert_eq!(found("/exit"), Some(("/quit", "")));
        assert_eq!(found("/log 3"), Some(("/log", "3")));
        assert_eq!(found("/agent scribe"), Some(("/agent", "scribe")));
        assert_eq!(found("/agent list"), Some(("/agent list", "")));
        assert_eq!(found("/logout"), None);
        assert_eq!(found("/gateway"), None);
        // Every name and alias is one command's alone.
        let mut words: Vec<&str> = SLASH_COMMANDS
            .iter()
            .flat_map(|command| std::iter::once(command.name).chain(command.aliases.iter().copied()))
            .collect();
        let all = words.len();
        words.sort_unstable();
        words.dedup();
        assert_eq!(words.len(), all, "a word names two commands");
    }
}
