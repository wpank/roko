//! `roko config edit`: open `$EDITOR` on the global or project config
//! file, creating it first when there is none.

use super::EditTarget;
use crate::config::load_resolved_config;
use anyhow::{Context as _, Result, anyhow};
use std::path::Path;

/// Open `$EDITOR` on the global or project config file (creating it if needed).
pub fn cmd_edit(workdir: &Path, which: EditTarget) -> Result<()> {
    let resolved = load_resolved_config(workdir)?;
    let path = match which {
        EditTarget::Global => resolved
            .paths
            .global
            .ok_or_else(|| anyhow!("cannot determine global config path: HOME is not set"))?,
        EditTarget::Project => resolved
            .paths
            .project
            .unwrap_or_else(|| workdir.join("roko.toml")),
        EditTarget::Auto => resolved
            .paths
            .project
            .or(resolved.paths.global)
            .unwrap_or_else(|| workdir.join("roko.toml")),
    };

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    if !path.exists() {
        std::fs::write(&path, "# roko config\n")
            .with_context(|| format!("create {}", path.display()))?;
    }

    let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".into());
    let status = std::process::Command::new(&editor)
        .arg(&path)
        .status()
        .with_context(|| format!("spawn {editor}"))?;
    if !status.success() {
        return Err(anyhow!("{editor} exited non-zero"));
    }
    println!("edited {}", path.display());
    Ok(())
}
