//! The user service `roko daemon install` writes on Linux: a systemd unit
//! that keeps one project's daemon running (bug-6d651d).
//!
//! As on macOS ([`super::launchd`]), the unit is per project: its name ends
//! with the project's service id ([`super::project_service_id`]), it runs
//! `roko --workdir <project> daemon start --foreground` in the project, and
//! the project is among the paths it may write. It sets no `WatchdogSec`:
//! the daemon sends systemd no watchdog pings, and a watchdog nobody feeds
//! kills the service every interval. `Restart=on-failure` brings back a
//! daemon that exits with an error.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow};

/// What each project's unit name starts with; the project's service id
/// ([`super::project_service_id`]) and `.service` end it.
pub const SERVICE_PREFIX: &str = "roko-serve";

fn home_dir() -> Result<PathBuf> {
    dirs::home_dir().ok_or_else(|| anyhow!("resolve home directory"))
}

fn exe_path() -> PathBuf {
    env::current_exe().unwrap_or_else(|_| PathBuf::from("roko"))
}

/// The systemd unit name of `project`'s daemon.
#[must_use]
pub fn service_name(project: &Path) -> String {
    format!(
        "{SERVICE_PREFIX}-{}.service",
        super::project_service_id(project)
    )
}

/// Where `project`'s unit lives: the user's systemd directory.
///
/// # Errors
///
/// The home directory cannot be resolved.
pub fn unit_path(project: &Path) -> Result<PathBuf> {
    let config_dir = match dirs::config_dir() {
        Some(dir) => dir,
        None => home_dir()?.join(".config"),
    };
    Ok(config_dir
        .join("systemd")
        .join("user")
        .join(service_name(project)))
}

/// A systemd unit for `project`'s daemon, which listens on `port`: a user
/// service, logging to the journal, restarting on failure with a bounded
/// backoff, and writing only the project, `~/.roko` and roko's state
/// directory.
///
/// # Errors
///
/// The home directory cannot be resolved.
pub fn generate_unit(project: &Path, port: u16) -> Result<String> {
    let binary = exe_path();
    let home = home_dir()?;
    let log_level = env::var("RUST_LOG").unwrap_or_else(|_| "info".to_string());
    // A setting's whole value is one path; a command line or a path list
    // takes the project as one quoted word.
    let workdir = project.display().to_string();
    let project = quote(&workdir);

    Ok(format!(
        r#"[Unit]
Description=roko daemon for {workdir}
Documentation=https://github.com/nunchi/roko
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart={binary} --workdir {project} daemon start --foreground --port {port}
WorkingDirectory={workdir}

Restart=on-failure
RestartSec=10
RestartMaxDelaySec=300
RestartSteps=5

Environment=RUST_LOG={log_level}
Environment=HOME={home}
EnvironmentFile=-{home}/.roko/daemon.env

LimitNOFILE=4096

NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=read-only
ReadWritePaths={project} {home}/.roko {home}/.local/state/roko
PrivateTmp=true

[Install]
WantedBy=default.target
"#,
        binary = quote(&binary.display().to_string()),
        home = home.display(),
        log_level = escape_systemd_env_value(&log_level),
    ))
}

/// Install and start `project`'s daemon as a systemd user service listening
/// on `port`.
///
/// # Errors
///
/// The unit cannot be written, or `systemctl --user` fails.
pub fn install_systemd(project: &Path, port: u16) -> Result<()> {
    let unit_path = unit_path(project)?;
    let unit_dir = unit_path.parent().context("resolve systemd user dir")?;
    std::fs::create_dir_all(unit_dir).with_context(|| format!("create {}", unit_dir.display()))?;

    let unit = generate_unit(project, port)?;
    std::fs::write(&unit_path, unit).with_context(|| format!("write {}", unit_path.display()))?;

    let service = service_name(project);
    run_systemctl(&["daemon-reload"])?;
    run_systemctl(&["enable", &service])?;
    run_systemctl(&["restart", &service])?;

    Ok(())
}

/// Stop, disable, and remove `project`'s systemd user service.
///
/// # Errors
///
/// The unit cannot be removed, or `systemctl --user daemon-reload` fails.
pub fn uninstall_systemd(project: &Path) -> Result<()> {
    let unit_path = unit_path(project)?;
    let service = service_name(project);

    let _ = run_systemctl(&["stop", &service]);
    let _ = run_systemctl(&["disable", &service]);

    if unit_path.exists() {
        std::fs::remove_file(&unit_path)
            .with_context(|| format!("remove {}", unit_path.display()))?;
    }

    run_systemctl(&["daemon-reload"])?;
    Ok(())
}

fn run_systemctl(args: &[&str]) -> Result<()> {
    let status = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .status()
        .with_context(|| format!("run systemctl --user {}", args.join(" ")))?;

    if status.success() {
        Ok(())
    } else {
        Err(anyhow!(
            "systemctl --user {} failed with {status}",
            args.join(" ")
        ))
    }
}

/// `value` as one word of a unit's command line or path list: in double
/// quotes when it holds a space, a quote or a backslash.
fn quote(value: &str) -> String {
    if value.contains([' ', '"', '\\']) {
        format!("\"{}\"", escape_systemd_env_value(value))
    } else {
        value.to_string()
    }
}

fn escape_systemd_env_value(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// bug-6d651d: the unit serves the project it was installed for, in the
    /// project, and sets no watchdog the daemon would have to feed.
    #[test]
    fn generated_unit_serves_the_project_without_a_watchdog() {
        let project = Path::new("/work/undertow");
        let unit = generate_unit(project, 9090).unwrap();
        assert!(unit.contains("[Unit]"));
        assert!(unit.contains("Description=roko daemon for /work/undertow"));
        assert!(unit.contains(" --workdir /work/undertow daemon start --foreground --port 9090\n"));
        assert!(unit.contains("\nWorkingDirectory=/work/undertow\n"));
        assert!(unit.contains("\nReadWritePaths=/work/undertow "));
        assert!(unit.contains("Restart=on-failure"));
        assert!(unit.contains("EnvironmentFile=-"));
        assert!(unit.contains("NoNewPrivileges=true"));
        assert!(unit.contains("WantedBy=default.target"));
        assert!(!unit.contains("Watchdog"), "{unit}");
        assert!(
            unit_path(project)
                .unwrap()
                .ends_with(format!("systemd/user/{}", service_name(project)))
        );
    }

    /// Each project gets its own unit, and a path with a space stays one word.
    #[test]
    fn each_project_has_its_own_unit() {
        let one = service_name(Path::new("/work/one"));
        assert!(
            one.starts_with("roko-serve-") && one.ends_with(".service"),
            "{one}"
        );
        assert_ne!(one, service_name(Path::new("/work/two")));
        let unit = generate_unit(Path::new("/work/my project"), 9090).unwrap();
        assert!(
            unit.contains(" --workdir \"/work/my project\" daemon start"),
            "{unit}"
        );
        assert!(
            unit.contains("\nWorkingDirectory=/work/my project\n"),
            "{unit}"
        );
        assert!(
            unit.contains("\nReadWritePaths=\"/work/my project\" "),
            "{unit}"
        );
    }

    #[test]
    fn systemd_env_escape_handles_quotes_and_slashes() {
        assert_eq!(
            escape_systemd_env_value(r#"roko="info""#),
            r#"roko=\"info\""#
        );
        assert_eq!(escape_systemd_env_value(r#"a\b"#), r#"a\\b"#);
    }
}
