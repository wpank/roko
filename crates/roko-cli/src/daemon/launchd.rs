//! The login item `roko daemon install` writes on macOS: a launchd agent
//! that keeps one project's daemon running (bug-6d651d).
//!
//! The daemon serves one workspace, the one it runs in: its `.roko/`, its
//! `serve.json`, its plans. So the item is per project. Its label ends with
//! a hash of the project's path ([`super::project_service_id`]), it runs
//! `roko --workdir <project> daemon start --foreground` with the project as
//! its working directory, and it logs to the project's `.roko/logs/`. Two
//! projects get two items, and uninstalling one leaves the other. The PATH
//! of the shell that installed it is kept, since launchd starts agents with
//! a minimal one.

use std::env;
use std::path::{Path, PathBuf};

/// What each project's daemon label starts with; the project's service id
/// ([`super::project_service_id`]) ends it.
pub const LABEL_PREFIX: &str = "dev.nunchi.roko.serve";

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

fn exe_path() -> PathBuf {
    env::current_exe().unwrap_or_else(|_| PathBuf::from("roko"))
}

fn cargo_bin_path() -> PathBuf {
    home_dir().join(".cargo").join("bin")
}

fn plist_value(value: impl AsRef<str>) -> String {
    xml_escape(value.as_ref())
}

/// The launchd label of `project`'s daemon.
#[must_use]
pub fn label(project: &Path) -> String {
    format!("{LABEL_PREFIX}.{}", super::project_service_id(project))
}

/// Where `project`'s login item lives: the user's LaunchAgents directory,
/// named by its label.
#[must_use]
pub fn plist_path(project: &Path) -> PathBuf {
    home_dir()
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{}.plist", label(project)))
}

/// The launchd plist of `project`'s daemon, which listens on `port`.
///
/// - `KeepAlive` and `RunAtLoad`: it starts at login and again after it
///   stops.
/// - `ProgramArguments`: this binary, `--workdir <project> daemon start
///   --foreground --port <port>`.
/// - `WorkingDirectory`: the project.
/// - `StandardOutPath` and `StandardErrorPath`: the project's
///   `.roko/logs/daemon.log` and `daemon.err`.
/// - `EnvironmentVariables`: `RUST_LOG` (default `info`) and the installing
///   shell's `PATH` after `~/.cargo/bin`, so the daemon finds the tools its
///   runs call without sourcing a profile.
#[must_use]
pub fn generate_plist(project: &Path, port: u16) -> String {
    let exe = plist_value(exe_path().display().to_string());
    let workdir = plist_value(project.display().to_string());
    let logs = roko_fs::RokoLayout::for_project(project).logs_dir();
    let stdout_path = plist_value(logs.join("daemon.log").display().to_string());
    let stderr_path = plist_value(logs.join("daemon.err").display().to_string());
    let cargo_bin = cargo_bin_path();
    let path_value = match env::var("PATH") {
        Ok(current_path) if !current_path.is_empty() => {
            format!("{}:{}", cargo_bin.display(), current_path)
        }
        _ => cargo_bin.display().to_string(),
    };
    let rust_log = env::var("RUST_LOG").unwrap_or_else(|_| "info".to_string());

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{label}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe}</string>
    <string>--workdir</string>
    <string>{workdir}</string>
    <string>daemon</string>
    <string>start</string>
    <string>--foreground</string>
    <string>--port</string>
    <string>{port}</string>
  </array>
  <key>KeepAlive</key>
  <true/>
  <key>RunAtLoad</key>
  <true/>
  <key>WorkingDirectory</key>
  <string>{workdir}</string>
  <key>StandardOutPath</key>
  <string>{stdout_path}</string>
  <key>StandardErrorPath</key>
  <string>{stderr_path}</string>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>{path}</string>
    <key>RUST_LOG</key>
    <string>{rust_log}</string>
  </dict>
</dict>
</plist>
"#,
        label = plist_value(label(project)),
        path = plist_value(path_value),
        rust_log = plist_value(rust_log),
    )
}

/// The port the daemon of login item `plist` (its text) listens on.
#[must_use]
pub fn plist_port(plist: &str) -> Option<u16> {
    let after = &plist[plist.find("<string>--port</string>")? + "<string>--port</string>".len()..];
    let value = after.trim_start().strip_prefix("<string>")?;
    value[..value.find("</string>")?].trim().parse().ok()
}

/// `launchctl` arguments that load login item `plist` into user `uid`'s
/// session.
#[must_use]
pub fn bootstrap_args(uid: u32, plist: &Path) -> Vec<String> {
    vec![
        "bootstrap".to_string(),
        format!("gui/{uid}"),
        plist.display().to_string(),
    ]
}

/// `launchctl` arguments that unload the login item labelled `label` from
/// user `uid`'s session.
#[must_use]
pub fn bootout_args(uid: u32, label: &str) -> Vec<String> {
    vec!["bootout".to_string(), format!("gui/{uid}/{label}")]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// bug-6d651d: the login item serves the project it was installed for,
    /// not the home folder: its label is the project's own, it runs the
    /// daemon with `--workdir <project>` in the project, and it logs to the
    /// project's `.roko/logs/`. Another project gets another label.
    #[test]
    fn generated_plist_serves_the_project_workdir() {
        let project = Path::new("/work/undertow & co");
        let plist = generate_plist(project, 6680);
        let label = label(project);
        assert!(
            label.starts_with("dev.nunchi.roko.serve.") && label.len() == LABEL_PREFIX.len() + 13,
            "{label}"
        );
        assert_ne!(label, super::label(Path::new("/work/other")));
        assert!(
            plist.contains(&format!("<key>Label</key>\n  <string>{label}</string>")),
            "{plist}"
        );
        let args = "    <string>--workdir</string>\n    <string>/work/undertow &amp; co</string>\n    \
                    <string>daemon</string>\n    <string>start</string>\n    \
                    <string>--foreground</string>\n    <string>--port</string>\n    \
                    <string>6680</string>\n  </array>";
        assert!(plist.contains(args), "{plist}");
        assert!(
            plist.contains(
                "<key>WorkingDirectory</key>\n  <string>/work/undertow &amp; co</string>"
            ),
            "{plist}"
        );
        assert!(
            plist.contains("<string>/work/undertow &amp; co/.roko/logs/daemon.log</string>"),
            "{plist}"
        );
        assert!(
            plist.contains("<string>/work/undertow &amp; co/.roko/logs/daemon.err</string>"),
            "{plist}"
        );
        assert!(
            !plist.contains(&format!(
                "<string>{}</string>",
                plist_value(home_dir().display().to_string())
            )),
            "the home folder is not its workspace: {plist}"
        );
        assert_eq!(plist_port(&plist), Some(6680));
        let path = plist_path(project);
        assert!(path.ends_with(format!("Library/LaunchAgents/{label}.plist")));
    }

    #[test]
    fn plist_contains_required_keys() {
        let plist = generate_plist(Path::new("/work/p"), 6677);
        for key in [
            "Label",
            "ProgramArguments",
            "KeepAlive",
            "RunAtLoad",
            "WorkingDirectory",
            "StandardOutPath",
            "StandardErrorPath",
            "EnvironmentVariables",
            "PATH",
            "RUST_LOG",
        ] {
            assert!(
                plist.contains(&format!("<key>{key}</key>")),
                "{key} missing: {plist}"
            );
        }
    }

    #[test]
    fn plist_is_valid_xml_plist_structure() {
        let plist = generate_plist(Path::new("/work/p"), 9090);
        assert!(
            plist.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"),
            "XML declaration missing"
        );
        assert!(plist.contains("<!DOCTYPE plist"), "plist DOCTYPE missing");
        assert!(
            plist.contains("<plist version=\"1.0\">"),
            "plist tag missing"
        );
        assert!(plist.contains("</plist>"), "closing plist tag missing");
        assert!(plist.contains("<dict>"), "root dict missing");
        assert!(plist.contains("</dict>"), "closing root dict missing");
    }

    /// The item loads into the user's GUI session and unloads by its label.
    #[test]
    fn launchctl_loads_and_unloads_the_item_by_session_and_label() {
        let plist = Path::new("/Users/me/Library/LaunchAgents/dev.nunchi.roko.serve.x.plist");
        assert_eq!(
            bootstrap_args(501, plist),
            [
                "bootstrap",
                "gui/501",
                "/Users/me/Library/LaunchAgents/dev.nunchi.roko.serve.x.plist"
            ]
        );
        assert_eq!(
            bootout_args(501, "dev.nunchi.roko.serve.x"),
            ["bootout", "gui/501/dev.nunchi.roko.serve.x"]
        );
    }

    #[test]
    fn xml_escape_handles_special_chars() {
        assert_eq!(xml_escape("a&b"), "a&amp;b");
        assert_eq!(xml_escape("<tag>"), "&lt;tag&gt;");
        assert_eq!(xml_escape("say \"hi\""), "say &quot;hi&quot;");
        assert_eq!(xml_escape("it's"), "it&apos;s");
    }
}
