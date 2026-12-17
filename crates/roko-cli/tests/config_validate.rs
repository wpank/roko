//! `roko config validate` is roko's one config health check (find-026cb8):
//! it reports the settings `plan run` ignores, `--quick` leaves out its
//! network probes, and the older `config doctor` and `config providers
//! validate` still run it, saying so on stderr.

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

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A config `plan run` partly ignores (`gates.skip_tests`), with a provider
/// whose base URL nothing answers.
const CONFIG: &str = "\
[gates]
skip_tests = true

[providers.local]
kind = \"openai_compat\"
base_url = \"http://127.0.0.1:9/v1\"
";

/// A workspace holding [`CONFIG`], and a home beside it.
fn workspace() -> (tempfile::TempDir, tempfile::TempDir) {
    let home = tempfile::tempdir().expect("home");
    let workdir = tempfile::tempdir().expect("workdir");
    std::fs::write(workdir.path().join("roko.toml"), CONFIG).expect("roko.toml");
    (home, workdir)
}

#[test]
fn validate_reports_the_settings_plan_run_ignores() {
    let (home, workdir) = workspace();
    let checked = roko(home.path(), workdir.path())
        .args(["config", "validate"])
        .assert()
        .success();
    let report = text(&checked.get_output().stdout);
    assert!(report.contains("gates.skip_tests"), "{report}");
    assert!(
        report.contains("Provider 'local' base_url unreachable"),
        "{report}"
    );
}

#[test]
fn validate_quick_leaves_out_the_network_probes() {
    let (home, workdir) = workspace();
    let checked = roko(home.path(), workdir.path())
        .args(["config", "validate", "--quick"])
        .assert()
        .success();
    let report = text(&checked.get_output().stdout);
    assert!(report.contains("Phase 1: TOML syntax"), "{report}");
    assert!(report.contains("gates.skip_tests"), "{report}");
    assert!(
        !report.contains("unreachable"),
        "--quick probes nothing: {report}"
    );
}

#[test]
fn config_doctor_runs_the_quick_check_and_names_it() {
    let (home, workdir) = workspace();
    let checked = roko(home.path(), workdir.path())
        .args(["config", "doctor"])
        .assert()
        .success();
    let notice = text(&checked.get_output().stderr);
    assert!(notice.contains("roko config validate --quick"), "{notice}");
    let report = text(&checked.get_output().stdout);
    assert!(report.contains("Phase 1: TOML syntax"), "{report}");
    assert!(!report.contains("unreachable"), "{report}");
}

#[test]
fn providers_validate_runs_the_check_and_names_it() {
    let (home, workdir) = workspace();
    let checked = roko(home.path(), workdir.path())
        .args(["config", "providers", "validate"])
        .assert()
        .success();
    let notice = text(&checked.get_output().stderr);
    assert!(notice.contains("roko config validate"), "{notice}");
    let report = text(&checked.get_output().stdout);
    assert!(report.contains("Phase 1: TOML syntax"), "{report}");
}
