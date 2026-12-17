//! `roko config secrets` keeps a provider key in the user's `~/.roko/.env`,
//! the file every roko command loads before it reads any config, and with
//! `--project` a workspace's namespaced secret in `.roko/secrets.toml`. The
//! older `config set-secret` and `config check-secrets` still run, and name
//! the command that replaces them (find-026cb8).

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

/// The variables a `.env` file sets, as roko's startup loader reads them.
fn env_vars(path: &Path) -> Vec<(String, String)> {
    dotenvy::from_path_iter(path)
        .expect("open the env file")
        .collect::<Result<_, _>>()
        .expect("parse the env file")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn secrets_set_keeps_a_provider_key_in_the_user_env_file() {
    let home = tempfile::tempdir().expect("home");
    let workdir = tempfile::tempdir().expect("workdir");
    let key = "sk-ant-roko-secrets-test-0123456789";

    let set = roko(home.path(), workdir.path())
        .args(["config", "secrets", "set", "ANTHROPIC_API_KEY"])
        .write_stdin(format!("{key}\n"))
        .assert()
        .success();
    let said = text(&set.get_output().stdout) + &text(&set.get_output().stderr);
    assert!(!said.contains(key), "the key is never printed back: {said}");

    let env_file = home.path().join(".roko").join(".env");
    let vars = env_vars(&env_file);
    assert!(
        vars.contains(&("ANTHROPIC_API_KEY".to_string(), key.to_string())),
        "{vars:?}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&env_file)
            .expect("stat")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "only its owner reads the key file");
    }
    assert!(
        !workdir.path().join(".roko").join("secrets.toml").exists(),
        "a provider key is no project secret"
    );

    // `get` says the key is set by its last four characters, never in full,
    // and `list` names it without its value.
    let got = roko(home.path(), workdir.path())
        .args(["config", "secrets", "get", "ANTHROPIC_API_KEY"])
        .assert()
        .success();
    let got = text(&got.get_output().stdout);
    assert!(got.contains("…6789"), "{got}");
    assert!(!got.contains(key), "{got}");
    let listed = roko(home.path(), workdir.path())
        .args(["config", "secrets", "list"])
        .assert()
        .success();
    let listed = text(&listed.get_output().stdout);
    assert!(listed.contains("ANTHROPIC_API_KEY"), "{listed}");
    assert!(!listed.contains(key), "{listed}");
}

#[test]
fn secrets_set_with_project_keeps_a_namespaced_secret_in_the_workspace() {
    let home = tempfile::tempdir().expect("home");
    let workdir = tempfile::tempdir().expect("workdir");

    roko(home.path(), workdir.path())
        .args(["config", "secrets", "set", "--project", "webhook.github"])
        .write_stdin("hook-secret-value\n")
        .assert()
        .success();

    let store = workdir.path().join(".roko").join("secrets.toml");
    let stored: toml::Value = std::fs::read_to_string(&store)
        .expect("the project store")
        .parse()
        .expect("TOML");
    assert_eq!(
        stored["webhook"]["github"].as_str(),
        Some("hook-secret-value")
    );
    assert!(
        !home.path().join(".roko").join(".env").exists(),
        "a project secret stays in the workspace"
    );

    let got = roko(home.path(), workdir.path())
        .args(["config", "secrets", "get", "--project", "webhook.github"])
        .assert()
        .success();
    assert_eq!(text(&got.get_output().stdout).trim(), "hook-secret-value");
}

#[test]
fn a_dotted_name_without_project_is_refused_and_writes_nothing() {
    let home = tempfile::tempdir().expect("home");
    let workdir = tempfile::tempdir().expect("workdir");

    let refused = roko(home.path(), workdir.path())
        .args(["config", "secrets", "set", "llm.anthropic"])
        .write_stdin("value\n")
        .assert()
        .failure();
    let said = text(&refused.get_output().stderr);
    assert!(said.contains("--project"), "{said}");
    assert!(!home.path().join(".roko").join(".env").exists());
    assert!(!workdir.path().join(".roko").join("secrets.toml").exists());
}

#[test]
fn set_secret_still_sets_a_provider_key_and_names_the_command_that_replaces_it() {
    let home = tempfile::tempdir().expect("home");
    let workdir = tempfile::tempdir().expect("workdir");

    let set = roko(home.path(), workdir.path())
        .args([
            "config",
            "set-secret",
            "OPENAI_API_KEY",
            "sk-proj-roko-alias-test",
        ])
        .assert()
        .success();
    let notice = text(&set.get_output().stderr);
    assert!(
        notice.contains("roko config secrets set"),
        "the alias names its replacement: {notice}"
    );

    let vars = env_vars(&home.path().join(".roko").join(".env"));
    assert!(
        vars.contains(&(
            "OPENAI_API_KEY".to_string(),
            "sk-proj-roko-alias-test".to_string()
        )),
        "{vars:?}"
    );
}

#[test]
fn check_secrets_still_checks_and_names_the_command_that_replaces_it() {
    let home = tempfile::tempdir().expect("home");
    let workdir = tempfile::tempdir().expect("workdir");
    std::fs::write(
        workdir.path().join("roko.toml"),
        "[agent]\ncommand = \"runner-${ROKO_SECRETS_TEST_TOKEN}\"\n",
    )
    .expect("roko.toml");

    let checked = roko(home.path(), workdir.path())
        .args(["config", "check-secrets"])
        .env("ROKO_SECRETS_TEST_TOKEN", "present")
        .assert()
        .success();
    let notice = text(&checked.get_output().stderr);
    assert!(
        notice.contains("roko config secrets check"),
        "the alias names its replacement: {notice}"
    );
    let report = text(&checked.get_output().stdout);
    assert!(
        report.contains("ROKO_SECRETS_TEST_TOKEN: present"),
        "{report}"
    );

    roko(home.path(), workdir.path())
        .args(["config", "secrets", "check"])
        .env("ROKO_SECRETS_TEST_TOKEN", "present")
        .assert()
        .success();
}
