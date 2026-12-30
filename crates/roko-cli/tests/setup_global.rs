//! `roko setup --global` writes the user's global config: the agent CLI, the
//! token budget and the gates, its flags answering the wizard's questions
//! (find-026cb8); `--path` writes it elsewhere.

mod common;

use assert_cmd::Command;
use common::Isolated;
use std::path::Path;

/// `roko` with `home` as `HOME` and `workdir` as its working directory.
fn roko(home: &Path, workdir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("roko").expect("roko binary");
    cmd.isolated().env("HOME", home).current_dir(workdir);
    cmd
}

/// The global config `roko setup --global` wrote, parsed.
fn config_at(path: &Path) -> toml::Table {
    let written = std::fs::read_to_string(path).expect("the wizard writes the global config");
    written.parse().expect("the global config is TOML")
}

#[test]
fn setup_global_writes_the_global_config_without_questions() {
    let home = tempfile::tempdir().expect("home");
    let workdir = tempfile::tempdir().expect("workdir");

    roko(home.path(), workdir.path())
        .args([
            "setup",
            "--global",
            "--agent",
            "ollama",
            "--model",
            "llama3",
            "--budget",
            "4000",
            "--non-interactive",
        ])
        .assert()
        .success();

    let config = config_at(&home.path().join(".roko").join("config.toml"));
    let agent = config["agent"].as_table().expect("[agent]");
    assert_eq!(agent["command"].as_str(), Some("ollama"));
    assert_eq!(agent["default_model"].as_str(), Some("llama3"));
    assert_eq!(
        config["budget"]["prompt_token_budget"].as_integer(),
        Some(4000)
    );
    assert!(
        !workdir.path().join("roko.toml").exists(),
        "--global leaves the workspace alone"
    );
}

#[test]
fn setup_global_writes_where_path_says() {
    let home = tempfile::tempdir().expect("home");
    let workdir = tempfile::tempdir().expect("workdir");
    let target = home.path().join("elsewhere").join("config.toml");

    roko(home.path(), workdir.path())
        .args([
            "setup",
            "--global",
            "--agent",
            "cat",
            "--non-interactive",
            "--path",
        ])
        .arg(&target)
        .assert()
        .success();
    let config = config_at(&target);
    assert_eq!(config["agent"]["command"].as_str(), Some("cat"));
    assert!(
        !home.path().join(".roko").join("config.toml").exists(),
        "--path writes only where it says"
    );
}
