//! The commands about roko itself: its config and gates, the agent the chat
//! speaks as, and the CLI commands for runs, plans, research and knowledge,
//! which the chat names for a terminal rather than runs.

use ratatui::text::{Line, Span};

use super::{end_line, push_shell_output, read_roko_toml, shell_output, usage_line};
use crate::chat_inline::scrollback::Scrollback;
use crate::chat_inline::types::ChatSession;
use crate::inline::styled;
use crate::inline::symbols;
use crate::tui::Theme;

/// `/config`: the first lines of roko.toml's main sections.
pub(super) fn config(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let Some(toml) = read_roko_toml() else {
        return term.push_lines(&[styled::continuation(
            theme,
            "config",
            "no roko.toml found",
            Some("run: roko init"),
        )]);
    };
    let mut lines = vec![styled::section_start(theme, "config", "roko.toml", None)];
    for section in &[
        "[project]",
        "[agent]",
        "[routing]",
        "[gates]",
        "[budget]",
        "[conductor]",
    ] {
        if let Some(pos) = toml.find(section) {
            let chunk: String = toml[pos..].lines().take(6).collect::<Vec<_>>().join("\n");
            for line in chunk.lines().take(5) {
                if !line.trim().is_empty() {
                    lines.push(Line::from(vec![
                        Span::styled(format!("{} ", symbols::BAR), theme.muted()),
                        Span::styled(line.to_string(), theme.text()),
                    ]));
                }
            }
        }
    }
    lines.push(end_line(theme));
    term.push_lines(&lines)
}

/// `/config providers`: roko.toml's providers, each with its default model
/// and whether its key is set.
pub(super) fn config_providers(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let Some(toml) = read_roko_toml() else {
        return term.push_lines(&[styled::continuation(
            theme,
            "providers",
            "no roko.toml",
            None,
        )]);
    };
    let mut lines = vec![styled::section_start(theme, "providers", "", None)];
    for line in toml.lines() {
        if line.starts_with("[providers.") {
            let name = line.trim_start_matches("[providers.").trim_end_matches(']');
            let next_lines: Vec<&str> = toml[toml.find(line).unwrap_or(0)..]
                .lines()
                .skip(1)
                .take(4)
                .collect();
            let env_key = next_lines
                .iter()
                .find(|l| l.contains("api_key_env"))
                .and_then(|l| l.split('"').nth(1))
                .unwrap_or("");
            let has_key = if env_key.is_empty() {
                "no key needed"
            } else if std::env::var(env_key).is_ok() {
                "key set"
            } else {
                "key missing"
            };
            let default_model = next_lines
                .iter()
                .find(|l| l.contains("default_model"))
                .and_then(|l| l.split('"').nth(1))
                .unwrap_or("?");
            lines.push(styled::continuation(
                theme,
                name,
                default_model,
                Some(has_key),
            ));
        }
    }
    lines.push(end_line(theme));
    term.push_lines(&lines)
}

/// `/config models`: roko.toml's models, each with its slug and provider.
pub(super) fn config_models(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let Some(toml) = read_roko_toml() else {
        return term.push_lines(&[styled::continuation(theme, "models", "no roko.toml", None)]);
    };
    let mut lines = vec![styled::section_start(
        theme,
        "models",
        "all configured models",
        None,
    )];
    for line in toml.lines() {
        if line.starts_with("[models.") && !line.starts_with("[models]") {
            let alias = line.trim_start_matches("[models.").trim_end_matches(']');
            let next_lines: Vec<&str> = toml[toml.find(line).unwrap_or(0)..]
                .lines()
                .skip(1)
                .take(3)
                .collect();
            let provider = next_lines
                .iter()
                .find(|l| l.contains("provider"))
                .and_then(|l| l.split('"').nth(1))
                .unwrap_or("?");
            let slug = next_lines
                .iter()
                .find(|l| l.contains("slug"))
                .and_then(|l| l.split('"').nth(1))
                .unwrap_or("?");
            lines.push(styled::continuation(theme, alias, slug, Some(provider)));
        }
    }
    lines.push(end_line(theme));
    term.push_lines(&lines)
}

/// `/config set <key> <value>`: say what to put in roko.toml; the chat sets
/// nothing.
pub(super) fn config_set(
    arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let Some((key, value)) = arg.split_once(' ') else {
        return term.push_lines(&[styled::continuation(
            theme,
            "config",
            "usage: /config set <key> <value>",
            None,
        )]);
    };
    term.push_lines(&[styled::continuation(
        theme,
        "config",
        &format!("set {key} = {}", value.trim()),
        Some("edit roko.toml to persist"),
    )])
}

/// `/gate [name on|off]` and `/config gates`: the gates roko.toml turns on;
/// a toggle says to edit roko.toml.
pub(super) fn gate(
    arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if !arg.is_empty() {
        return term.push_lines(&[styled::continuation(
            theme,
            "gate",
            &format!("gate toggle: {arg}"),
            Some("update roko.toml"),
        )]);
    }
    let Some(toml) = read_roko_toml() else {
        return term.push_lines(&[styled::continuation(
            theme,
            "gates",
            "no roko.toml found",
            None,
        )]);
    };
    let clippy = if toml.contains("clippy_enabled = true") {
        "on"
    } else {
        "off"
    };
    let tests = if toml.contains("skip_tests = false") {
        "on"
    } else {
        "off"
    };
    term.push_lines(&[
        styled::section_start(theme, "gates", "", None),
        styled::continuation(theme, "compile", "on (always)", None),
        styled::continuation(theme, "test", tests, None),
        styled::continuation(theme, "clippy", clippy, None),
        styled::section_end(theme, "max iter", "3"),
    ])
}

/// `/agent [name]`: show the agent the chat speaks as, or switch to `name`.
pub(super) fn agent(
    arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if arg.is_empty() {
        return agent_list(arg, session, term, theme);
    }
    session.agent_id = arg.to_string();
    let color = Theme::role_accent(arg);
    let color_name = if color == Theme::ROSE {
        "rose"
    } else if color == Theme::DREAM {
        "dream"
    } else if color == Theme::BONE {
        "bone"
    } else if color == Theme::SAGE {
        "sage"
    } else if color == Theme::EMBER {
        "ember"
    } else {
        "default"
    };
    term.push_lines(&[styled::continuation(
        theme,
        "agent",
        &format!("switched to {arg}"),
        Some(color_name),
    )])
}

/// `/agent list`: the current agent and the roles to switch to.
pub(super) fn agent_list(
    _arg: &str,
    session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    term.push_lines(&[
        styled::section_start(theme, "agent", "", None),
        styled::continuation(theme, "current", &session.agent_id, None),
        styled::continuation(
            theme,
            "roles",
            "implementer, strategist, architect, auditor, researcher, scribe, critic",
            None,
        ),
        styled::section_end(theme, "switch", "/agent <name>"),
    ])
}

/// `/run <prompt>`: the `roko run` command for the prompt.
pub(super) fn run(
    arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if arg.is_empty() {
        return usage_line(term, theme, "/run <prompt>");
    }
    term.push_lines(&[
        styled::section_start(theme, "run", "universal loop", None),
        styled::continuation(theme, "prompt", arg, None),
        styled::continuation(theme, "command", &format!("roko run \"{arg}\""), None),
        styled::section_end(theme, "tip", "run this in a terminal for full output"),
    ])
}

/// `/plan`: the plan subcommands.
pub(super) fn plan(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    term.push_lines(&[
        styled::section_start(theme, "plan", "subcommands", None),
        styled::continuation(theme, "/plan list", "list plans", None),
        styled::continuation(theme, "/plan run <dir>", "execute a plan", None),
        styled::section_end(theme, "/plan generate <prompt>", "generate plan"),
    ])
}

/// `/plan list`: the plan files under `.roko/plans`, else `plans`.
pub(super) fn plan_list(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let output = shell_output(
        "find",
        &[
            ".roko/plans",
            "-name",
            "*.toml",
            "-not",
            "-path",
            "*/target/*",
        ],
    );
    if !output.trim().is_empty() {
        return push_shell_output(term, theme, "plans", &output, 20);
    }
    let output = shell_output("find", &["plans", "-name", "*.toml"]);
    if output.trim().is_empty() {
        return term.push_lines(&[styled::continuation(
            theme,
            "plans",
            "no plans found",
            None,
        )]);
    }
    push_shell_output(term, theme, "plans", &output, 20)
}

/// `/plan run <dir>`: the `roko plan run` command for the plan.
pub(super) fn plan_run(
    arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if arg.is_empty() {
        return usage_line(term, theme, "/plan run <dir>");
    }
    term.push_lines(&[styled::continuation(
        theme,
        "plan",
        &format!("roko plan run {arg}"),
        Some("run in terminal"),
    )])
}

/// `/plan generate <prompt>`: the `roko plan generate` command for the
/// prompt.
pub(super) fn plan_generate(
    arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if arg.is_empty() {
        return usage_line(term, theme, "/plan generate <prompt>");
    }
    term.push_lines(&[styled::continuation(
        theme,
        "plan",
        &format!("roko plan generate \"{arg}\""),
        Some("run in terminal"),
    )])
}

/// `/research <query>`: the `roko research topic` command for the query.
pub(super) fn research(
    arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    if arg.is_empty() {
        return usage_line(term, theme, "/research <query>");
    }
    term.push_lines(&[styled::continuation(
        theme,
        "research",
        &format!("roko research topic \"{arg}\""),
        Some("run in terminal"),
    )])
}

/// `/knowledge [query|stats]`: its subcommands, the knowledge store's files,
/// or the `roko knowledge query` command for a query.
pub(super) fn knowledge(
    arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    match arg {
        "" => term.push_lines(&[
            styled::section_start(theme, "knowledge", "subcommands", None),
            styled::continuation(theme, "/knowledge <query>", "query store", None),
            styled::continuation(theme, "/knowledge stats", "store stats", None),
            styled::section_end(theme, "cli", "roko knowledge query|stats|gc"),
        ]),
        "stats" => {
            if std::path::Path::new(".roko/neuro").exists() {
                let output = shell_output("ls", &["-la", ".roko/neuro/"]);
                push_shell_output(term, theme, "knowledge", &output, 15)
            } else {
                term.push_lines(&[styled::continuation(
                    theme,
                    "knowledge",
                    "store not initialized",
                    None,
                )])
            }
        }
        query => term.push_lines(&[styled::continuation(
            theme,
            "knowledge",
            &format!("roko knowledge query \"{query}\""),
            Some("run in terminal"),
        )]),
    }
}

/// `/learn`: the files of `.roko/learn`.
pub(super) fn learn(
    _arg: &str,
    _session: &mut ChatSession,
    term: &mut dyn Scrollback,
    theme: &Theme,
) -> std::io::Result<()> {
    let learn_dir = std::path::Path::new(".roko/learn");
    if !learn_dir.exists() {
        return term.push_lines(&[styled::continuation(
            theme,
            "learn",
            "no learning data",
            Some(".roko/learn/ not found"),
        )]);
    }
    let files: Vec<String> = std::fs::read_dir(learn_dir)
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    let mut lines = vec![styled::section_start(
        theme,
        "learn",
        "learning state",
        None,
    )];
    for f in &files {
        lines.push(styled::continuation(theme, "", f, None));
    }
    lines.push(end_line(theme));
    term.push_lines(&lines)
}
