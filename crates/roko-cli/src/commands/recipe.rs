//! `roko recipe` -- inspect, validate, and execute persisted score recipes.

use std::collections::HashMap;

use anyhow::{Result, bail};
use clap::Subcommand;
use roko_cli::cli_output::CommandFailure;
use roko_core::RecipeStore;
use serde_json::Value;

use crate::*;

/// Recipe persistence and evaluation subcommands.
#[derive(Debug, Subcommand)]
pub enum RecipeCmd {
    /// List persisted recipe ids.
    List,
    /// Show a recipe definition.
    Show { id: String },
    /// Validate a recipe DAG.
    Validate { id: String },
    /// Evaluate a recipe with literal `key=value` inputs.
    Run {
        id: String,
        #[arg(long = "input", value_name = "KEY=VALUE")]
        inputs: Vec<String>,
    },
}

pub(crate) fn cmd_recipe(cli: &Cli, command: RecipeCmd) -> Result<i32> {
    let root = roko_fs::RokoLayout::for_project(resolve_workdir(cli)).recipes_dir();
    let store = RecipeStore::new(root);
    match command {
        RecipeCmd::List => {
            let recipes = store.list()?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&recipes)?);
            } else if recipes.is_empty() {
                println!("(no recipes)");
            } else {
                for id in recipes {
                    println!("{id}");
                }
            }
        }
        RecipeCmd::Show { id } => {
            let recipe = load_recipe(&store, &id)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&recipe)?);
            } else {
                println!("{}", toml::to_string_pretty(&recipe)?);
            }
        }
        // The report every `validate` command prints: the findings, as text
        // or as `{"valid", "errors", "warnings"}`, exit 1 when there are any.
        // A recipe that does not parse is not valid; one that is not there
        // is a failure (exit 1, `not_found`); one that cannot be read is an
        // error.
        RecipeCmd::Validate { id } => {
            let errors = match store.load(&id) {
                Ok(recipe) => recipe.validate(),
                Err(roko_core::RokoError::Invalid(message)) => vec![message],
                Err(error) => return Err(recipe_load_error(&id, error)),
            };
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "id": id,
                        "valid": errors.is_empty(),
                        "errors": errors,
                        "warnings": [],
                    })
                );
            } else if errors.is_empty() {
                println!("recipe '{id}' is valid");
            } else {
                println!("recipe '{id}' has {} issue(s):", errors.len());
                for error in &errors {
                    println!("  - {error}");
                }
            }
            if !errors.is_empty() {
                return Ok(EXIT_FAILURE);
            }
        }
        RecipeCmd::Run { id, inputs } => {
            let recipe = load_recipe(&store, &id)?;
            let inputs = parse_inputs(&inputs)?;
            let output = recipe.evaluate(&inputs)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&output)?);
            } else {
                println!("{output}");
            }
        }
    }
    Ok(EXIT_SUCCESS)
}

/// The recipe `id` names in `store`.
fn load_recipe(store: &RecipeStore, id: &str) -> Result<roko_core::Recipe> {
    store.load(id).map_err(|error| recipe_load_error(id, error))
}

/// Why the recipe `id` did not load: not there is an answer (exit 1,
/// `not_found`, find-d93b6c); any other error stays an error.
fn recipe_load_error(id: &str, error: roko_core::RokoError) -> anyhow::Error {
    match error {
        roko_core::RokoError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => {
            CommandFailure::not_found(format!("recipe '{id}' not found"))
                .with_hint("run `roko recipe list` to see the recipes")
                .into()
        }
        error => anyhow::Error::from(error).context(format!("load recipe '{id}'")),
    }
}

fn parse_inputs(entries: &[String]) -> Result<HashMap<String, Value>> {
    entries
        .iter()
        .map(|entry| {
            let Some((key, raw)) = entry.split_once('=') else {
                bail!("recipe input must be KEY=VALUE: {entry}")
            };
            if key.is_empty() {
                bail!("recipe input key must not be empty");
            }
            let value =
                serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string()));
            Ok((key.to_string(), value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_literals_and_strings() {
        let values = parse_inputs(&["score=0.75".into(), "label=good".into()]).unwrap();
        assert_eq!(values["score"], serde_json::json!(0.75));
        assert_eq!(values["label"], serde_json::json!("good"));
    }
}
