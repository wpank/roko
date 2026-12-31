//! `roko init`: make a directory a roko workspace: `.roko/`, a `roko.toml` written
//! for the project it finds ([`roko_cli::init`]), the signal log, `.roko/` in
//! `.gitignore` and M1's viability policy; then what it found and whether a
//! provider is ready.

use super::util::print_next_step_hint;
use crate::*;
use roko_core::config::schema::RokoConfig;
use roko_fs::RokoLayout;

/// `roko init`'s options, as clap parses them.
#[derive(Debug, clap::Args)]
pub(crate) struct InitArgs {
    /// Directory to initialize (default: `--workdir`, else `--repo`, else
    /// the current directory).
    pub(crate) path: Option<PathBuf>,
    /// Generate cloud-ready defaults for deployment.
    #[arg(long)]
    pub(crate) cloud: bool,
    /// Project profile whose gate rungs to write (rust, typescript, go,
    /// python, solidity, general); detected from the project's files when
    /// not given.
    #[arg(long)]
    pub(crate) profile: Option<String>,
    /// Seed realistic demo data after initialization.
    #[arg(long)]
    pub(crate) demo: bool,
}

/// Run `roko init`: initialize the directory [`init_target`] names, with the
/// global `--model`, when given, as the one model every task runs on. What
/// it prints is a summary for the person who ran it, so it refuses `--json`:
/// a script reads the exit code, then `roko config show --json`.
pub(crate) async fn run_init(cli: &Cli, args: InitArgs) -> Result<i32> {
    if cli.json {
        return Err(roko_cli::cli_output::CommandFailure::json_unsupported("init").into());
    }
    let target = init_target(cli, args.path)?;
    cmd_init(
        target,
        args.cloud,
        args.profile,
        cli.model.clone(),
        args.demo,
    )
    .await?;
    Ok(EXIT_SUCCESS)
}

/// The directory `roko init` initializes: its positional `path`, else the
/// workspace the global `--workdir` or `--repo` names ([`resolve_workdir`]),
/// else the current directory. A positional path that names another
/// directory than those flags is refused rather than one of them ignored.
fn init_target(cli: &Cli, path: Option<PathBuf>) -> Result<PathBuf> {
    let named = (cli.workdir.is_some() || cli.repo.is_some()).then(|| resolve_workdir(cli));
    match (path, named) {
        (Some(path), Some(named)) if !same_directory(&path, &named) => bail!(
            "init {} names another directory than --workdir/--repo {}; give one of them",
            path.display(),
            named.display()
        ),
        (Some(path), _) => Ok(path),
        (None, Some(named)) => Ok(named),
        (None, None) => Ok(PathBuf::from(".")),
    }
}

/// Whether `a` and `b` name one directory: compared resolved when both exist,
/// else as absolute paths.
fn same_directory(a: &Path, b: &Path) -> bool {
    let resolve = |path: &Path| {
        path.canonicalize()
            .or_else(|_| std::path::absolute(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    resolve(a) == resolve(b)
}

/// `roko init`: make `target` a roko workspace.
pub(crate) async fn cmd_init(
    target: PathBuf,
    cloud: bool,
    profile: Option<String>,
    model: Option<String>,
    demo: bool,
) -> Result<()> {
    let config_path = target.join("roko.toml");
    // What a new roko.toml holds is worked out before anything is written,
    // so an unknown --profile or --model leaves the directory as it was.
    let options = if config_path.exists() {
        None
    } else {
        Some(roko_cli::init::InitOptions::detect(
            &target,
            cloud,
            profile.as_deref(),
            model.as_deref(),
        )?)
    };
    let roko_dir = create_workspace_dirs(&target).await?;

    // The signal log is `signals.jsonl` (bug-a1c99a). A workspace an older
    // roko made may keep it as `engrams.jsonl`, which the log reads only while
    // `signals.jsonl` is absent: it moves into `signals.jsonl`.
    ensure_signal_log(&roko_dir).await?;

    let demo_config = if let Some(options) = &options {
        // The template is checked like `roko config validate` before it is
        // written, so a new workspace never starts with a config that fails.
        let default = roko_cli::init::write_init(&target, options)?;
        println!("wrote {}", config_path.display());
        println!("initialized roko workspace at {}", target.display());
        print_init_summary(&options.gates, &options.models()?);
        RokoConfig::from_toml(&default).ok()
    } else {
        report_existing_config(&target, &config_path, profile.as_deref(), model.is_some()).await
    };
    write_workspace_policy(&target);

    if demo {
        let report = roko_cli::demo_seed::seed_demo_workspace(&target, demo_config.as_ref())?;
        if report.any_seeded() {
            println!("{}", report.summary());
        } else {
            println!("demo data already present; leaving existing files untouched.");
        }
    }

    print_provider_readiness(&target);
    print_next_step_hint(
        "Next: roko doctor (verify setup) · roko setup (configure providers) · roko run \"your task\"\n\
         Tip:  roko serve  — prints a portal URL with a one-time token so you can open the UI instantly",
    );

    Ok(())
}

/// Make `target`, its `.roko/`, the layout's directories (for the
/// subsystems that read roko-fs's layout metadata) and the ones CLI
/// subsystems use beside them (jobs, task outputs, research, subscriptions,
/// templates). Returns the `.roko/` directory.
async fn create_workspace_dirs(target: &Path) -> Result<PathBuf> {
    tokio::fs::create_dir_all(target)
        .await
        .with_context(|| format!("create {}", target.display()))?;
    let layout = RokoLayout::for_project(target);
    let roko_dir = layout.root().to_path_buf();
    roko_core::roko_dir::create_dir_all(&roko_dir)
        .with_context(|| format!("create {}", roko_dir.display()))?;
    layout
        .ensure_dirs()
        .await
        .with_context(|| "create .roko layout directories")?;
    for extra in &[
        roko_dir.join("jobs"),
        roko_dir.join("task-outputs"),
        roko_dir.join("research"),
        roko_dir.join("subscriptions"),
        roko_dir.join("templates"),
    ] {
        roko_core::roko_dir::create_dir_all(extra)
            .with_context(|| format!("create {}", extra.display()))?;
    }
    Ok(roko_dir)
}

/// `roko init` in a workspace whose roko.toml exists: leave it, say what
/// roko found in the project, and the gate rungs it would write when the
/// file has none. Returns the file's config when it parses.
async fn report_existing_config(
    target: &Path,
    config_path: &Path,
    profile: Option<&str>,
    model_given: bool,
) -> Option<RokoConfig> {
    println!(
        "{} already exists; leaving untouched.",
        config_path.display()
    );
    if model_given {
        println!(
            "--model was not applied: set [agent] default_model and the [routing.ladder] \
             rungs in roko.toml"
        );
    }
    let existing = match tokio::fs::read_to_string(config_path).await {
        Ok(text) => RokoConfig::from_toml(&text).ok(),
        Err(_) => None,
    };
    println!("initialized roko workspace at {}", target.display());
    let gates = roko_cli::init::ProjectGates::detect(target, profile);
    print_project(&gates);
    let no_rungs = existing
        .as_ref()
        .is_some_and(|config| config.gates.custom_rungs.is_empty());
    if no_rungs && !gates.rungs.is_empty() {
        println!(
            "roko.toml has no gate rungs, so runs end unverified; for this project roko init \
             writes these [[gates.rungs]]:"
        );
        for line in gates.describe_rungs() {
            println!("  {line}");
        }
    }
    print_ladder_skips(target);
    existing
}

/// Keep roko's state out of git (bug-2e887e), and write M1's shipped
/// viability bounds for a person to edit; an existing policy stays
/// (gap-cad57a). Either one failing is a note, not a failed init.
fn write_workspace_policy(target: &Path) {
    match roko_cli::init::ensure_roko_gitignored(target) {
        Ok(roko_cli::init::GitignoreChange::Created) => {
            println!("created .gitignore with .roko/, so git does not track roko's state");
        }
        Ok(roko_cli::init::GitignoreChange::Appended) => {
            println!("added .roko/ to .gitignore, so git does not track roko's state");
        }
        Ok(roko_cli::init::GitignoreChange::Covered) => {}
        Err(err) => println!("note: could not add .roko/ to .gitignore: {err:#}"),
    }
    match roko_cli::init::write_viability_policy(target) {
        Ok(true) => println!(
            "wrote .roko/policy/viability.toml: M1's shipped viability bounds, which keep it in \
             shadow until you edit them"
        ),
        Ok(false) => {}
        Err(err) => println!("note: could not write .roko/policy/viability.toml: {err:#}"),
    }
}

/// Whether a provider is ready to dispatch agents, and how to get one when
/// none is: informational, never a failed init.
fn print_provider_readiness(target: &Path) {
    let auth = roko_cli::auth_detect::detect_auth_from_config(target);
    println!();
    match &auth {
        roko_cli::auth_detect::AuthMethod::NeedsSetup => {
            println!("warning: no provider credentials found.");
            println!();
            println!("The workspace is initialized but roko cannot dispatch agents yet.");
            println!("Next step:");
            println!("  roko config providers available   # see what providers are supported");
            println!(
                "  put a provider's API key in ~/.roko/.env (`roko setup` creates the file), \
                 or export it"
            );
            println!(
                "Then move roko.toml aside and run `roko init` again: it gives that provider's \
                 models rungs on the model ladder."
            );
        }
        other => {
            println!("provider: {} \u{2014} ready", other.label());
        }
    }
}

/// Give the workspace whose state is `roko_dir` its signal log,
/// `signals.jsonl` (bug-a1c99a), empty when it has none. A legacy
/// `engrams.jsonl` moves into it: its rows go first, then those the log
/// holds already, which are newer, and the old file goes. The log is
/// replaced whole, through a temporary file, so a stop part way leaves it as
/// it was or with every row.
async fn ensure_signal_log(roko_dir: &Path) -> Result<()> {
    let log = roko_dir.join("signals.jsonl");
    let legacy = roko_dir.join("engrams.jsonl");
    if !legacy.exists() {
        if !log.exists() {
            tokio::fs::write(&log, b"")
                .await
                .with_context(|| format!("create {}", log.display()))?;
        }
        return Ok(());
    }
    let mut rows = tokio::fs::read_to_string(&legacy)
        .await
        .with_context(|| format!("read the legacy signal log {}", legacy.display()))?;
    if log.exists() {
        let current = tokio::fs::read_to_string(&log)
            .await
            .with_context(|| format!("read the signal log {}", log.display()))?;
        if !rows.is_empty() && !rows.ends_with('\n') {
            rows.push('\n');
        }
        rows.push_str(&current);
    }
    let staged = roko_dir.join("signals.jsonl.migrating");
    tokio::fs::write(&staged, rows.as_bytes())
        .await
        .with_context(|| format!("write {}", staged.display()))?;
    tokio::fs::rename(&staged, &log)
        .await
        .with_context(|| format!("move {} to {}", staged.display(), log.display()))?;
    tokio::fs::remove_file(&legacy)
        .await
        .with_context(|| format!("remove the legacy signal log {}", legacy.display()))?;
    println!("moved {} into {}", legacy.display(), log.display());
    Ok(())
}

/// Print the project `roko init` found, the gate rungs and model ladder it
/// wrote, and what it left out.
fn print_init_summary(gates: &roko_cli::init::ProjectGates, models: &roko_cli::init::InitModels) {
    print_project(gates);
    if gates.rungs.is_empty() {
        println!("gate rungs: none, so runs end unverified until roko.toml has some");
    } else {
        println!("gate rungs:");
        for line in gates.describe_rungs() {
            println!("  {line}");
        }
    }
    if models.rungs.is_empty() {
        println!("model ladder: none");
    } else {
        println!("model ladder (cheapest first):");
        for line in models.describe_rungs() {
            println!("  {line}");
        }
    }
    for note in gates.notes.iter().chain(&models.notes) {
        println!("note: {note}");
    }
}

/// Print the rungs of the workspace's model ladder that cannot run on this
/// machine, and why, as a run would decide it: a run only logs them
/// (bug-4e336b).
fn print_ladder_skips(target: &Path) {
    let Ok(loaded) = roko_core::config::loader::load_config_validated_with_options(
        target,
        &roko_core::config::loader::LoadOptions::default(),
    ) else {
        return;
    };
    // A rung's alternates are not rungs: a rung goes without one that cannot
    // run (gap-51d2ca).
    let report: Vec<_> = roko_cli::dispatch::model_routing::ladder_report(loaded.config())
        .into_iter()
        .filter(|rung| !rung.alternate)
        .collect();
    let skipped: Vec<_> = report
        .iter()
        .filter_map(|rung| rung.dispatch.as_ref().err().map(|reason| (rung, reason)))
        .collect();
    if skipped.is_empty() {
        return;
    }
    println!(
        "model ladder: {} of {} rungs cannot run here, so a task that would start on one starts \
         on the next rung up that can:",
        skipped.len(),
        report.len()
    );
    for (rung, reason) in skipped {
        println!("  {} ({}): {reason}", rung.rung, rung.model);
    }
}

/// Print the project's profile and where it came from.
fn print_project(gates: &roko_cli::init::ProjectGates) {
    if gates.chosen {
        println!("project profile: {} (--profile)", gates.profile.name());
    } else {
        println!("detected project domain: {}", gates.profile.name());
    }
}
