//! The library half of `roko config` and `roko setup --global`: what each
//! subcommand does to the config files. The `roko` binary parses the
//! subcommands (`commands/config_cmd.rs`, `commands/setup.rs`) and calls
//! these.
//!
//! One module per subcommand: `wizard` (`roko setup --global`, the
//! global-config wizard), `show` (`config show` and `config path`),
//! `validate` (`config validate`, and the offline check every writer runs),
//! `write` (the checked writers of `roko.toml`), `migrate` (`config
//! migrate`), `edit` (`config edit`) and `set` (`config set`). This module
//! re-exports what the binary and the rest of the library call, and holds
//! what several of them share: [`EditTarget`] and the terminal prompts.
//!
//! They work on the global config (`~/.roko/config.toml`) and the project's
//! `roko.toml`. The invariant they keep: every command that writes a project
//! `roko.toml` (`roko init`, `roko setup`, `config set --project`, `config
//! preset`, the dashboard's config and effects editors) goes through
//! [`write_checked_config`], which runs every offline check of `roko config
//! validate` first, so no command leaves a config that validation or the
//! loader rejects.

mod edit;
mod migrate;
mod set;
mod show;
mod validate;
mod wizard;
mod write;

pub use edit::cmd_edit;
pub use migrate::cmd_migrate;
pub use set::{StoredSecret, cmd_set, set_config_key, set_secret_config_key};
pub use show::{cmd_path, cmd_show, cmd_show_effective, cmd_show_section};
pub use validate::{ConfigValidation, check_config_text, cmd_validate, validate_config};
pub use wizard::{WizardInputs, run_init_wizard};
pub use write::{add_detected_providers, append_checked_config, write_checked_config};

use anyhow::{Context as _, Result};
use std::io::{self, BufRead, Write};

/// Which file `config edit` / `config set` should target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditTarget {
    /// `~/.roko/config.toml`.
    Global,
    /// `./roko.toml` (creating it if absent).
    Project,
    /// Project if one exists, else global.
    Auto,
}

fn prompt_string(label: &str, default: &str) -> Result<String> {
    print!("{label} [{default}]: ");
    io::stdout().flush().ok();
    let mut line = String::new();
    io::stdin()
        .lock()
        .read_line(&mut line)
        .context("read stdin")?;
    let trimmed = line.trim();
    Ok(if trimmed.is_empty() {
        default.into()
    } else {
        trimmed.into()
    })
}

fn prompt_usize(label: &str, default: usize) -> Result<usize> {
    loop {
        let raw = prompt_string(label, &default.to_string())?;
        match raw.parse::<usize>() {
            Ok(n) => return Ok(n),
            Err(_) => println!("  (not a number — try again)"),
        }
    }
}

fn prompt_bool(label: &str, default: bool) -> Result<bool> {
    let hint = if default { "Y/n" } else { "y/N" };
    loop {
        print!("{label} [{hint}]: ");
        io::stdout().flush().ok();
        let mut line = String::new();
        io::stdin()
            .lock()
            .read_line(&mut line)
            .context("read stdin")?;
        let trimmed = line.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            return Ok(default);
        }
        match trimmed.as_str() {
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => println!("  (enter y/n)"),
        }
    }
}
