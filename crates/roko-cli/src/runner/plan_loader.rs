//! Plan discovery and loading — loads `tasks.toml` without scanning `.md`
//! files or applying enrichment.
//!
//! A plan loads only when nothing keeps it from running: [`load_plan`]
//! checks it as `roko plan validate` does ([`validate_plan_text`]) and
//! refuses it on exactly the findings `plan run`'s preflight and the
//! editor's save refuse it on ([`PlanDiagnostics::blocking`]), naming each.
//! A run checks its plans before it loads them, so this refusal is the
//! last line, for a caller that did not, or a plan changed since.
//! [`load_plans`] checks each plan of a set as `plan validate` checks the
//! set: a task may read a file that a plan of the set it depends on
//! (`depends_on_plan`) writes, since the set runs that plan first.
//!
//! The one exception is the one-task plan `roko run "<prompt>"` writes from a
//! request, in its run's directory (`.roko/runs/<run>/`), which no person
//! writes, saves or runs with `plan run`: it is refused only on what keeps
//! any plan from running, that it parses, meets the task schema and keeps
//! the execution policy (`refuses_a_request`). The lint's other rules
//! judge how a plan was written, and on a request they would judge the
//! person's own words (`rewrite the parser, starting from scratch` is a
//! PLAN_033 greenfield claim) or the run's scope for a role that writes
//! nothing (PLAN_036).
//!
//! Also provides [`scaffold_missing_crates`] which creates stub crate
//! directories for plans that reference crates not yet on disk (e.g. when a
//! plan's first task is to *create* a new crate).
//!
//! [`PlanDiagnostics::blocking`]: crate::plan_validate::PlanDiagnostics::blocking

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use roko_fs::RokoLayout;
use tracing::info;

use crate::orchestrator::plan_discovery::PlanDir;
use crate::plan_policy::PlanOutputs;
use crate::plan_rules::{self as rules, Layer};
use crate::plan_validate::{Diagnostic, Severity, collect_plan_output_paths, validate_plan_text};
use crate::task_parser::TasksFile;

/// A loaded plan ready for execution.
#[derive(Debug, Clone)]
pub struct Plan {
    /// Plan identifier (directory name).
    pub id: String,
    /// Directory containing this plan's `tasks.toml`.
    pub dir: PathBuf,
    /// Parsed task definitions.
    pub tasks: TasksFile,
}

/// Load a single plan, returning `None` with a warning if it fails.
///
/// This wraps [`load_plan`] for use in batch-loading contexts where one bad
/// plan directory should not kill the entire run.
pub fn load_plan_lenient(dir: &Path) -> Option<Plan> {
    match load_plan(dir) {
        Ok(plan) => Some(plan),
        Err(e) => {
            tracing::warn!(
                plan_dir = %dir.display(),
                error = %e,
                "skipping invalid plan directory"
            );
            None
        }
    }
}

/// Load a single plan from a directory that must contain `tasks.toml`.
///
/// The plan is checked against the workspace it is in, the nearest
/// directory above it with `.roko/` (without one, against its own text
/// alone), and refused with `plan validation failed for <tasks.toml>:` and
/// a `  - RULE [task]: message` line for each finding that keeps it from
/// running (for a request's plan, see `refuses_a_request`). A finding
/// that does not block is logged, and the plan loads.
pub fn load_plan(dir: &Path) -> Result<Plan> {
    load_plan_of_set(dir, &PlanOutputs::new())
}

/// [`load_plan`] for a plan of a set whose plans write `plan_outputs`
/// ([`collect_plan_output_paths`]), which the plan is checked with.
fn load_plan_of_set(dir: &Path, plan_outputs: &PlanOutputs) -> Result<Plan> {
    let tasks_path = dir.join("tasks.toml");
    let content = match std::fs::read_to_string(&tasks_path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!(
                "No tasks.toml found in {}.\n  hint: run `roko plan generate` to create a plan, or check that the path points to a valid plan directory",
                dir.display()
            );
        }
        Err(e) => {
            return Err(anyhow::Error::new(e).context(format!("read {}", tasks_path.display())));
        }
    };

    let id = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "unnamed".to_string());

    let workdir = find_workspace_root(dir);
    let findings = validate_plan_text(dir, &content, None, workdir.as_deref(), plan_outputs);
    let request = workdir.as_deref().is_some_and(|workdir| {
        dir.parent() == Some(RokoLayout::for_project(workdir).runs_dir().as_path())
    });
    let blocking: Vec<String> = findings
        .blocking()
        .filter(|finding| !request || refuses_a_request(finding))
        .map(|finding| format!("  - {}", finding.to_string().replace('\n', "\n    ")))
        .collect();
    if !blocking.is_empty() {
        bail!(
            "plan validation failed for {}:\n{}",
            tasks_path.display(),
            blocking.join("\n")
        );
    }
    for finding in findings
        .diagnostics
        .iter()
        .filter(|finding| finding.severity == Severity::Error)
    {
        tracing::warn!(
            plan = %tasks_path.display(),
            %finding,
            "plan validation finding; the plan still runs"
        );
    }

    let tasks = TasksFile::parse_str(&content)
        .with_context(|| format!("failed to parse {}", tasks_path.display()))?;
    info!(plan_id = %id, task_count = tasks.tasks.len(), "loaded plan");
    Ok(Plan {
        id,
        dir: dir.to_path_buf(),
        tasks,
    })
}

/// Whether `finding`, one that keeps a plan from running, refuses the
/// one-task plan `roko run "<prompt>"` writes from a request: a finding of
/// what any plan needs to run, that it parses (PLAN_001, PLAN_034), meets
/// the task schema (PLAN_035) and keeps the execution policy. A task with
/// no check (PLAN_037) still runs, and ends unverified; `roko run` writes
/// one only when no gate can check the change, and allows it
/// (`[meta] allow_unverified`).
fn refuses_a_request(finding: &Diagnostic) -> bool {
    [&rules::PLAN_001, &rules::PLAN_034, &rules::PLAN_035]
        .into_iter()
        .any(|rule| finding.is(rule))
        || rules::by_id(&finding.rule_id).is_some_and(|rule| rule.layer == Layer::Policy)
}

/// Load plan(s) from a directory.
///
/// - If `dir/tasks.toml` exists, returns a single plan rooted at `dir`.
/// - Otherwise `dir` is a plan set: loads every runnable plan that
///   [`find_plan_dirs`](crate::orchestrator::plan_discovery::find_plan_dirs)
///   discovers — the same plan directories `roko plan list` shows, including
///   nested plan sets and excluding `archive/`, `_meta/` and dot-directories.
///   Each is checked with what the set's plans write, as `plan run`'s
///   preflight checks the set.
/// - Never scans `.md` files or modifies anything on disk.
pub fn load_plans(dir: &Path) -> Result<Vec<Plan>> {
    // Case 1: dir itself is a plan (try reading tasks.toml directly)
    match std::fs::read_to_string(dir.join("tasks.toml")) {
        Ok(_) => return Ok(vec![load_plan(dir)?]),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(anyhow::Error::new(e).context(format!("read {}/tasks.toml", dir.display())));
        }
    }

    // Case 2: a plan set. Plans with only a `plan.md` are not runnable yet.
    let plan_dirs: Vec<PlanDir> = crate::orchestrator::plan_discovery::find_plan_dirs(dir)
        .with_context(|| format!("cannot discover plans in {}", dir.display()))?
        .into_iter()
        .filter(PlanDir::has_tasks)
        .collect();
    let tasks_files: Vec<PathBuf> = plan_dirs
        .iter()
        .map(|plan_dir| plan_dir.dir.join("tasks.toml"))
        .collect();
    let plan_outputs = collect_plan_output_paths(&tasks_files);
    let mut plans = Vec::new();
    for plan_dir in &plan_dirs {
        match load_plan_of_set(&plan_dir.dir, &plan_outputs) {
            Ok(plan) => plans.push(plan),
            Err(e) => {
                tracing::warn!(dir = %plan_dir.dir.display(), err = %e, "skipping plan with parse error");
            }
        }
    }

    if plans.is_empty() {
        bail!(
            "No plans found in {}.\n  hint: run `roko plan list` to check available plans, or `roko plan generate` to create one",
            dir.display()
        );
    }

    // Sort by name for deterministic ordering.
    plans.sort_by(|a, b| a.id.cmp(&b.id));

    info!(count = plans.len(), "discovered plans");
    Ok(plans)
}

// ---------------------------------------------------------------------------
// Cross-plan crate overlap analysis (#195)
// ---------------------------------------------------------------------------

/// A pair of plans that share one or more crate directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrateOverlap {
    /// First plan ID in the overlap pair.
    pub plan_a: String,
    /// Second plan ID in the overlap pair.
    pub plan_b: String,
    /// Crate directories that both plans touch.
    pub crates: Vec<String>,
}

/// Compute crate overlaps between all pairs of plans.
///
/// For each plan, collects the union of `crates_touched` from its tasks plus
/// any crate names inferred from `files` entries (patterns like `crates/<name>/...`).
/// Pairs of plans that share at least one crate produce an [`CrateOverlap`] entry.
///
/// Plans without any `crates_touched` metadata are silently skipped (no false
/// positives).
pub fn compute_crate_overlaps(plans: &[Plan]) -> Vec<CrateOverlap> {
    use std::collections::{BTreeSet, HashMap};

    // Build per-plan crate set.
    let mut plan_crates: HashMap<&str, BTreeSet<String>> = HashMap::new();

    for plan in plans {
        let mut crates: BTreeSet<String> = BTreeSet::new();
        for task in &plan.tasks.tasks {
            // Explicit crates_touched field.
            if let Some(ref touched) = task.crates_touched {
                for c in touched {
                    crates.insert(c.clone());
                }
            }
            // Infer from files entries: `crates/<name>/...` -> <name>.
            for file_ref in &task.files {
                let parts: Vec<&str> = file_ref.splitn(3, '/').collect();
                if parts.len() >= 2 && parts[0] == "crates" && !parts[1].is_empty() {
                    crates.insert(parts[1].to_string());
                }
            }
        }
        if !crates.is_empty() {
            plan_crates.insert(&plan.id, crates);
        }
    }

    // Pairwise comparison.
    let plan_ids: Vec<&str> = plan_crates.keys().copied().collect();
    let mut overlaps = Vec::new();

    for i in 0..plan_ids.len() {
        for j in (i + 1)..plan_ids.len() {
            let a = plan_ids[i];
            let b = plan_ids[j];
            let crates_a = &plan_crates[a];
            let crates_b = &plan_crates[b];
            let shared: Vec<String> = crates_a.intersection(crates_b).cloned().collect();
            if !shared.is_empty() {
                overlaps.push(CrateOverlap {
                    plan_a: a.to_string(),
                    plan_b: b.to_string(),
                    crates: shared,
                });
            }
        }
    }

    overlaps
}

/// Log warnings for any crate overlaps detected between plans.
///
/// Called after `load_plans` to alert operators about potential merge conflicts.
pub fn warn_crate_overlaps(overlaps: &[CrateOverlap]) {
    for overlap in overlaps {
        tracing::warn!(
            plan_a = %overlap.plan_a,
            plan_b = %overlap.plan_b,
            crates = %overlap.crates.join(", "),
            "plans {} and {} both touch crate(s) {}; parallel execution may cause merge conflicts",
            overlap.plan_a,
            overlap.plan_b,
            overlap.crates.join(", "),
        );
    }
}

/// Walk up from `start` looking for the workspace root (a directory that
/// contains `.roko/`).  Returns `None` when no such ancestor is found.
fn find_workspace_root(start: &Path) -> Option<PathBuf> {
    let mut current = start.to_path_buf();
    loop {
        if RokoLayout::for_project(&current).root().is_dir() {
            return Some(current);
        }
        match current.parent() {
            Some(parent) => current = parent.to_path_buf(),
            None => return None,
        }
    }
}

/// Validate that a crate name is safe and follows Rust naming conventions.
///
/// Rejects:
/// - Empty names
/// - Names starting with `-` or `.`
/// - Names containing `..` (directory traversal)
/// - Names containing `/` or `\` (path separators)
/// - Names with characters outside `[a-zA-Z0-9_-]`
fn is_valid_crate_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.starts_with('.')
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Scan all tasks across `plans` for file references to crates that don't
/// exist yet, then scaffold those crates (`Cargo.toml` + `src/lib.rs`) and
/// register them in the workspace `Cargo.toml` members list.
///
/// This handles the common case where a plan's first task is to *create* a new
/// crate — the gate would fail (`cargo check` can't find the crate) unless a
/// minimal scaffold is present.
///
/// Returns the names of any newly created crates.
pub fn scaffold_missing_crates(workdir: &Path, plans: &[Plan]) -> Result<Vec<String>> {
    let crates_dir = workdir.join("crates");
    let mut scaffolded: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    info!(
        workdir = %workdir.display(),
        plan_count = plans.len(),
        "scaffold_missing_crates: scanning plans"
    );

    // First pass: collect crate names and whether any file ref mentions src/main.rs.
    let mut crate_needs_main: HashSet<String> = HashSet::new();
    for plan in plans {
        let task_count = plan.tasks.tasks.len();
        let total_files: usize = plan.tasks.tasks.iter().map(|t| t.files.len()).sum();
        info!(
            plan_id = %plan.id,
            task_count,
            total_files,
            "scaffold: scanning plan"
        );
        for task in &plan.tasks.tasks {
            for file_ref in &task.files {
                let parts: Vec<&str> = file_ref.splitn(3, '/').collect();
                if parts.len() >= 2 && parts[0] == "crates" {
                    let crate_name = parts[1].to_string();
                    if crate_name.is_empty() || crate_name.contains('*') {
                        continue;
                    }
                    // Validate crate name to prevent directory traversal and
                    // invalid Rust crate names.
                    if !is_valid_crate_name(&crate_name) {
                        info!(
                            crate_name = %crate_name,
                            "scaffold: skipping invalid crate name"
                        );
                        continue;
                    }
                    // Track if any file ref for this crate mentions src/main.rs.
                    if parts.len() == 3 && parts[2] == "src/main.rs" {
                        crate_needs_main.insert(crate_name.clone());
                    }
                    if !seen.insert(crate_name.clone()) {
                        continue;
                    }
                    let crate_dir = crates_dir.join(&crate_name);
                    if crate_dir.exists() {
                        continue;
                    }

                    scaffolded.push(crate_name);
                }
            }
        }
    }

    // Second pass: create scaffold files for each new crate.
    for crate_name in &scaffolded {
        let crate_dir = crates_dir.join(crate_name);
        let src_dir = crate_dir.join("src");
        std::fs::create_dir_all(&src_dir)
            .with_context(|| format!("scaffold: create {}", src_dir.display()))?;

        let is_bin = crate_needs_main.contains(crate_name.as_str());

        // Infer inter-crate dependencies from task graph:
        // If any task targets this crate and depends_on tasks in other crates,
        // those other crates are likely dependencies.
        let mut deps: Vec<String> = Vec::new();
        for plan in plans {
            for task in &plan.tasks.tasks {
                let targets_this = task.files.iter().any(|f| {
                    f.starts_with(&format!("crates/{crate_name}/"))
                        || f.starts_with(&format!("crates/{}/", crate_name.replace('-', "_")))
                });
                if targets_this {
                    for dep_id in &task.depends_on {
                        // Find the dependency task and extract its target crate
                        for other_task in &plan.tasks.tasks {
                            if &other_task.id == dep_id {
                                for f in &other_task.files {
                                    if let Some(rest) = f.strip_prefix("crates/") {
                                        if let Some(dep_crate) = rest.split('/').next() {
                                            if dep_crate != crate_name
                                                && !deps.contains(&dep_crate.to_string())
                                            {
                                                deps.push(dep_crate.to_string());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let deps_section = if deps.is_empty() {
            String::new()
        } else {
            let mut s = String::from("\n[dependencies]\n");
            for dep in &deps {
                s.push_str(&format!(
                    "{} = {{ path = \"../{dep}\" }}\n",
                    dep.replace('-', "_")
                ));
            }
            s
        };
        tracing::debug!(
            crate_name,
            dep_count = deps.len(),
            deps = ?deps,
            "scaffold: inferred inter-crate dependencies"
        );

        let cargo_toml = if is_bin {
            format!(
                "[package]\nname = \"{crate_name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[[bin]]\nname = \"{crate_name}\"\npath = \"src/main.rs\"\n{deps_section}"
            )
        } else {
            format!(
                "[package]\nname = \"{crate_name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{deps_section}"
            )
        };
        std::fs::write(crate_dir.join("Cargo.toml"), cargo_toml)
            .with_context(|| format!("scaffold: write {}/Cargo.toml", crate_dir.display()))?;

        if is_bin {
            std::fs::write(src_dir.join("main.rs"), "fn main() {}\n")
                .with_context(|| format!("scaffold: write {}/src/main.rs", crate_dir.display()))?;
        } else {
            std::fs::write(src_dir.join("lib.rs"), "")
                .with_context(|| format!("scaffold: write {}/src/lib.rs", crate_dir.display()))?;
        }

        info!("scaffolded new crate crates/{crate_name}/ (bin={is_bin})");
    }

    // Register scaffolded crates in workspace Cargo.toml members.
    if !scaffolded.is_empty() {
        let ws_cargo_path = workdir.join("Cargo.toml");

        // Try to read the existing workspace Cargo.toml. If it doesn't exist,
        // create a minimal manifest so `cargo check` can succeed.
        let ws_content = match std::fs::read_to_string(&ws_cargo_path) {
            Ok(content) => content,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let minimal = "[workspace]\nresolver = \"2\"\nmembers = [\n]\n".to_string();
                std::fs::write(&ws_cargo_path, &minimal)
                    .context("scaffold: create workspace Cargo.toml")?;
                info!(
                    "created minimal workspace Cargo.toml at {}",
                    ws_cargo_path.display()
                );
                minimal
            }
            Err(e) => {
                return Err(anyhow::Error::new(e).context("scaffold: read workspace Cargo.toml"));
            }
        };

        let mut new_content = ws_content.clone();
        for name in &scaffolded {
            let member_entry = format!("\"crates/{name}\"");
            if new_content.contains(&member_entry) {
                continue;
            }
            // Find the `members = [` line, then locate the matching `]`.
            // Skip comment lines and nested brackets to handle:
            //   members = [
            //     # core crates
            //     "crates/roko-core",
            //   ]
            if let Some(members_pos) = new_content.find("members") {
                if let Some(open_bracket) = new_content[members_pos..].find('[') {
                    let search_start = members_pos + open_bracket + 1;
                    let mut depth = 1i32;
                    let mut close_pos = None;
                    for (i, ch) in new_content[search_start..].char_indices() {
                        match ch {
                            '[' => depth += 1,
                            ']' => {
                                depth -= 1;
                                if depth == 0 {
                                    close_pos = Some(search_start + i);
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    if let Some(insert_at) = close_pos {
                        let insertion = format!("    {member_entry},\n");
                        new_content.insert_str(insert_at, &insertion);
                    }
                }
            }
        }

        if new_content != ws_content {
            std::fs::write(&ws_cargo_path, &new_content)
                .context("scaffold: write workspace Cargo.toml")?;
            info!(
                "added {} new crate(s) to workspace members: {:?}",
                scaffolded.len(),
                scaffolded
            );
        }
    }

    Ok(scaffolded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan_policy::{PlanExecutionPolicy, validate_plan_context};
    use std::fs;

    fn write_tasks_toml(dir: &Path, content: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("tasks.toml"), content).unwrap();
    }

    const MINIMAL_TASKS: &str = r#"
[meta]
plan = "test-plan"

[[task]]
id = "T1"
title = "Do something"
role = "researcher"

[[task.verify]]
phase = "test"
command = "echo ok"
"#;

    #[test]
    fn load_single_plan() {
        let tmp = tempfile::tempdir().unwrap();
        let plan_dir = tmp.path().join("my-plan");
        write_tasks_toml(&plan_dir, MINIMAL_TASKS);

        let plan = load_plan(&plan_dir).unwrap();
        assert_eq!(plan.id, "my-plan");
        assert_eq!(plan.tasks.tasks.len(), 1);
        assert_eq!(plan.tasks.meta.plan, "test-plan");
    }

    #[test]
    fn load_plan_missing_tasks_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let result = load_plan(tmp.path());
        assert!(result.is_err());
    }

    #[test]
    fn load_plan_rejects_schema_issues() {
        let tmp = tempfile::tempdir().unwrap();
        let plan_dir = tmp.path().join("bad-plan");
        write_tasks_toml(
            &plan_dir,
            r#"
[meta]
plan = "bad-plan"

[[task]]
id = "T1"
title = "Missing implementer fields"
role = "implementer"
"#,
        );

        let error = load_plan(&plan_dir).unwrap_err().to_string();
        assert!(error.contains("plan validation failed"), "{error}");
        // PLAN_037 says what the schema's "missing 'verify'" would.
        assert!(error.contains("\n  - PLAN_037 [T1]: "), "{error}");
        assert!(
            error.contains("\n  - PLAN_035: schema validation failed: T1: missing 'files'"),
            "{error}"
        );
    }

    #[test]
    fn load_plans_direct() {
        let tmp = tempfile::tempdir().unwrap();
        write_tasks_toml(tmp.path(), MINIMAL_TASKS);

        let plans = load_plans(tmp.path()).unwrap();
        assert_eq!(plans.len(), 1);
    }

    #[test]
    fn load_plans_subdirs() {
        let tmp = tempfile::tempdir().unwrap();
        write_tasks_toml(&tmp.path().join("plan-a"), MINIMAL_TASKS);
        write_tasks_toml(
            &tmp.path().join("plan-b"),
            &MINIMAL_TASKS.replace("test-plan", "plan-b"),
        );

        let plans = load_plans(tmp.path()).unwrap();
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].id, "plan-a");
        assert_eq!(plans[1].id, "plan-b");
    }

    #[test]
    fn load_plans_skips_invalid_keeps_valid() {
        let tmp = tempfile::tempdir().unwrap();
        // Valid plan
        write_tasks_toml(&tmp.path().join("good-plan"), MINIMAL_TASKS);
        // Invalid plan: broken TOML
        let bad_dir = tmp.path().join("bad-plan");
        fs::create_dir_all(&bad_dir).unwrap();
        fs::write(bad_dir.join("tasks.toml"), "this is not valid toml {{{{").unwrap();

        let plans = load_plans(tmp.path()).unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].id, "good-plan");
    }

    #[test]
    fn load_plan_lenient_returns_none_for_invalid() {
        let tmp = tempfile::tempdir().unwrap();
        let bad_dir = tmp.path().join("bad-plan");
        fs::create_dir_all(&bad_dir).unwrap();
        fs::write(bad_dir.join("tasks.toml"), "not valid toml").unwrap();

        assert!(load_plan_lenient(&bad_dir).is_none());
    }

    #[test]
    fn load_plan_lenient_returns_some_for_valid() {
        let tmp = tempfile::tempdir().unwrap();
        let plan_dir = tmp.path().join("ok-plan");
        write_tasks_toml(&plan_dir, MINIMAL_TASKS);

        let plan = load_plan_lenient(&plan_dir);
        assert!(plan.is_some());
        assert_eq!(plan.unwrap().id, "ok-plan");
    }

    #[test]
    fn load_plans_skips_non_dir_entries() {
        let tmp = tempfile::tempdir().unwrap();
        // Valid plan
        write_tasks_toml(&tmp.path().join("good-plan"), MINIMAL_TASKS);
        // A file that is not a directory
        fs::write(tmp.path().join("not-a-dir"), "hello").unwrap();

        let plans = load_plans(tmp.path()).unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].id, "good-plan");
    }

    #[test]
    fn load_plans_skips_empty_tasks_toml() {
        let tmp = tempfile::tempdir().unwrap();
        // Valid plan
        write_tasks_toml(&tmp.path().join("good-plan"), MINIMAL_TASKS);
        // Plan dir with empty tasks.toml
        let empty_dir = tmp.path().join("empty-plan");
        fs::create_dir_all(&empty_dir).unwrap();
        fs::write(empty_dir.join("tasks.toml"), "").unwrap();

        let plans = load_plans(tmp.path()).unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].id, "good-plan");
    }

    #[test]
    fn load_plans_empty_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let result = load_plans(tmp.path());
        assert!(result.is_err());
    }

    #[test]
    fn load_plans_matches_discovery_for_nested_plan_sets() {
        let tmp = tempfile::tempdir().unwrap();
        write_tasks_toml(&tmp.path().join("top-plan"), MINIMAL_TASKS);
        write_tasks_toml(
            &tmp.path().join("programme/01-backend"),
            &MINIMAL_TASKS.replace("test-plan", "01-backend"),
        );
        write_tasks_toml(&tmp.path().join("archive/old-plan"), MINIMAL_TASKS);
        write_tasks_toml(&tmp.path().join("_meta/meta-plan"), MINIMAL_TASKS);

        let loaded: Vec<String> = load_plans(tmp.path())
            .unwrap()
            .into_iter()
            .map(|plan| plan.id)
            .collect();
        assert_eq!(loaded, vec!["01-backend", "top-plan"]);

        let discovered: Vec<String> = crate::orchestrator::discover_plans(tmp.path())
            .unwrap()
            .into_iter()
            .map(|plan| plan.base)
            .collect();
        assert_eq!(discovered, loaded);
    }

    #[test]
    fn load_plans_rejects_duplicate_plan_ids_across_sets() {
        let tmp = tempfile::tempdir().unwrap();
        write_tasks_toml(&tmp.path().join("set-a/01-same"), MINIMAL_TASKS);
        write_tasks_toml(&tmp.path().join("set-b/01-same"), MINIMAL_TASKS);

        let error = format!("{:#}", load_plans(tmp.path()).unwrap_err());
        assert!(error.contains("duplicate plan id '01-same'"), "{error}");
        assert!(
            error.contains("set-a") && error.contains("set-b"),
            "{error}"
        );
    }

    const TASKS_WITH_CRATE_FILES: &str = r#"
[meta]
plan = "test-plan"

[[task]]
id = "T1"
title = "Create new crate"
role = "implementer"
files = ["crates/my-new-crate/src/lib.rs", "crates/my-new-crate/Cargo.toml"]

[[task.verify]]
phase = "test"
command = "echo ok"
"#;

    #[test]
    fn scaffold_creates_missing_crate() {
        let tmp = tempfile::tempdir().unwrap();
        let plan_dir = tmp.path().join("plan");
        write_tasks_toml(&plan_dir, TASKS_WITH_CRATE_FILES);

        let plans = load_plans(&plan_dir).unwrap();
        let scaffolded = scaffold_missing_crates(tmp.path(), &plans).unwrap();

        assert_eq!(scaffolded, vec!["my-new-crate"]);
        assert!(tmp.path().join("crates/my-new-crate/src/lib.rs").exists());
        assert!(tmp.path().join("crates/my-new-crate/Cargo.toml").exists());
        // Workspace Cargo.toml should have been created.
        let ws = fs::read_to_string(tmp.path().join("Cargo.toml")).unwrap();
        assert!(ws.contains("\"crates/my-new-crate\""));
    }

    #[test]
    fn scaffold_skips_existing_crate() {
        let tmp = tempfile::tempdir().unwrap();
        // Pre-create the crate directory.
        fs::create_dir_all(tmp.path().join("crates/my-new-crate/src")).unwrap();
        fs::write(tmp.path().join("crates/my-new-crate/Cargo.toml"), "").unwrap();

        let plan_dir = tmp.path().join("plan");
        write_tasks_toml(&plan_dir, TASKS_WITH_CRATE_FILES);

        let plans = load_plans(&plan_dir).unwrap();
        let scaffolded = scaffold_missing_crates(tmp.path(), &plans).unwrap();

        assert!(scaffolded.is_empty());
    }

    #[test]
    fn scaffold_ignores_non_crate_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let tasks = r#"
[meta]
plan = "test-plan"

[[task]]
id = "T1"
title = "Edit root file"
role = "implementer"
files = ["src/main.rs", "README.md"]

[[task.verify]]
phase = "test"
command = "echo ok"
"#;
        let plan_dir = tmp.path().join("plan");
        write_tasks_toml(&plan_dir, tasks);

        let plans = load_plans(&plan_dir).unwrap();
        let scaffolded = scaffold_missing_crates(tmp.path(), &plans).unwrap();
        assert!(scaffolded.is_empty());
    }

    #[test]
    fn scaffold_creates_bin_crate_for_main_rs() {
        let tmp = tempfile::tempdir().unwrap();
        let tasks = r#"
[meta]
plan = "test-plan"

[[task]]
id = "T1"
title = "Create CLI crate"
role = "implementer"
files = ["crates/my-cli/src/main.rs", "crates/my-cli/Cargo.toml"]

[[task.verify]]
phase = "test"
command = "echo ok"
"#;
        let plan_dir = tmp.path().join("plan");
        write_tasks_toml(&plan_dir, tasks);

        let plans = load_plans(&plan_dir).unwrap();
        let scaffolded = scaffold_missing_crates(tmp.path(), &plans).unwrap();

        assert_eq!(scaffolded, vec!["my-cli"]);
        // Should have main.rs, not lib.rs.
        assert!(tmp.path().join("crates/my-cli/src/main.rs").exists());
        assert!(!tmp.path().join("crates/my-cli/src/lib.rs").exists());
        // main.rs should contain fn main().
        let main_content =
            fs::read_to_string(tmp.path().join("crates/my-cli/src/main.rs")).unwrap();
        assert!(main_content.contains("fn main()"));
        // Cargo.toml should have [[bin]] section.
        let cargo = fs::read_to_string(tmp.path().join("crates/my-cli/Cargo.toml")).unwrap();
        assert!(cargo.contains("[[bin]]"));
    }

    /// gap-9310eb: the loader refuses a plan on what keeps it from running,
    /// as `plan run`'s preflight and the editor's save do, and names it: here
    /// an open question (PLAN_045), which only the lint's own rules find. The
    /// overlapping writers beside it refuse nothing.
    #[test]
    fn load_plan_refuses_what_blocks_a_run() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join(".roko")).unwrap();
        let plan_dir = tmp.path().join("questions");
        write_tasks_toml(
            &plan_dir,
            r#"
[meta]
plan = "questions"
max_parallel = 2

[[task]]
id = "T1"
title = "Write the parser"
role = "implementer"
files = ["src/parser.rs"]
open_questions = ["Which grammar?"]

[[task.verify]]
phase = "test"
command = "test -f src/parser.rs"

[[task]]
id = "T2"
title = "Document the parser"
role = "implementer"
files = ["src/parser.rs"]

[[task.verify]]
phase = "test"
command = "grep -q '///' src/parser.rs"
"#,
        );

        let error = format!("{:#}", load_plan(&plan_dir).unwrap_err());

        assert!(error.contains("\n  - PLAN_045 [T1]: "), "{error}");
        assert!(!error.contains("PLAN_CONCURRENT_OVERLAP"), "{error}");
    }

    /// gap-9310eb: the one-task plan `roko run "<prompt>"` writes from a
    /// request, in its run's directory, is refused only on what any plan
    /// needs to run. The person's own words (a PLAN_033 greenfield claim in a
    /// workspace with crates) and the run's scope for a role that writes
    /// nothing (PLAN_036) refuse the same plan written under `plans/`, and
    /// not the request; a files entry out of the workspace refuses both.
    #[test]
    fn a_request_is_refused_only_on_what_any_plan_needs() {
        let tmp = tempfile::tempdir().unwrap();
        let layout = RokoLayout::for_project(tmp.path());
        fs::create_dir_all(layout.root()).unwrap();
        fs::create_dir_all(tmp.path().join("crates/demo/src")).unwrap();
        let request = r#"
[meta]
plan = "run-1"
max_parallel = 1
skip_enrichment = true

[[task]]
id = "T1"
title = "Rewrite the parser, starting from scratch"
description = "Rewrite the parser, starting from scratch."
role = "researcher"
files = ["crates"]

[[task.verify]]
phase = "test"
command = "test -d crates"
"#;
        let run_dir = layout.run_dir("run-1");
        write_tasks_toml(&run_dir, request);
        assert_eq!(load_plan(&run_dir).unwrap().tasks.tasks.len(), 1);

        let authored = tmp.path().join("plans").join("rewrite");
        write_tasks_toml(&authored, request);
        let error = format!("{:#}", load_plan(&authored).unwrap_err());
        assert!(error.contains("\n  - PLAN_033 [T1]: "), "{error}");
        assert!(error.contains("\n  - PLAN_036 [T1]: "), "{error}");

        write_tasks_toml(
            &run_dir,
            &request.replace(r#"files = ["crates"]"#, r#"files = ["../outside.txt"]"#),
        );
        let error = format!("{:#}", load_plan(&run_dir).unwrap_err());
        assert!(error.contains("\n  - PLAN_OUTPUT_PATH [T1]: "), "{error}");
        assert!(!error.contains("PLAN_036"), "{error}");
    }

    /// gap-4f0538: plan `b` of a set reads `b-input.md`, which plan `a`, the
    /// plan `b` depends on (`depends_on_plan`), writes, so the set runs `a`
    /// first. The set passes what `plan run`'s preflight refuses on (its
    /// validation as a refusal reads it) and loads both plans. `b` loaded on
    /// its own is still refused: nothing it waits for writes the file.
    #[test]
    fn a_read_prerequisite_another_plan_creates_runs() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join(".roko")).unwrap();
        let plans = tmp.path().join("plans");
        write_tasks_toml(
            &plans.join("a"),
            r#"
[meta]
plan = "a"

[[task]]
id = "T1"
title = "Write the input"
role = "implementer"
files = ["b-input.md"]

[[task.verify]]
phase = "test"
command = "test -f b-input.md"
"#,
        );
        write_tasks_toml(
            &plans.join("b"),
            r#"
[meta]
plan = "b"

[[task]]
id = "T1"
title = "Summarize the input"
role = "implementer"
files = ["b-summary.md"]
depends_on_plan = ["a"]

[task.context]
read_files = [{ path = "b-input.md", why = "plan a writes it" }]

[[task.verify]]
phase = "test"
command = "test -f b-summary.md"
"#,
        );

        let refusal =
            crate::plan_validate::validate_plans_dir_with_workdir(&plans, None, Some(tmp.path()))
                .unwrap()
                .as_refusal();
        assert_eq!(refusal.totals.errors, 0, "{refusal:#?}");
        let loaded: Vec<String> = load_plans(&plans)
            .unwrap()
            .into_iter()
            .map(|plan| plan.id)
            .collect();
        assert_eq!(loaded, ["a", "b"]);

        let error = format!("{:#}", load_plan(&plans.join("b")).unwrap_err());
        assert!(
            error.contains("\n  - PLAN_CONTEXT_MISSING [T1]: declared context file `b-input.md`"),
            "{error}"
        );
    }

    /// gap-a8d786: two tasks that can run together and write the same file
    /// earn `PLAN_CONCURRENT_OVERLAP`, but the plan still loads: the engine
    /// runs such tasks one after the other.
    #[test]
    fn load_plan_keeps_a_plan_whose_concurrent_tasks_share_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join(".roko")).unwrap();
        let plan_dir = tmp.path().join("overlap-plan");
        write_tasks_toml(
            &plan_dir,
            r#"
[meta]
plan = "overlap-plan"
max_parallel = 2

[[task]]
id = "T1"
title = "Write the parser"
role = "implementer"
files = ["src/parser.rs"]

[[task.verify]]
command = "test -f src/parser.rs"

[[task]]
id = "T2"
title = "Document the parser"
role = "implementer"
files = ["src/parser.rs"]

[[task.verify]]
command = "grep -q '///' src/parser.rs"
"#,
        );

        let plan = load_plan(&plan_dir).unwrap();
        assert_eq!(plan.tasks.tasks.len(), 2);
        let issues = validate_plan_context(
            &plan.tasks,
            tmp.path(),
            &plan_dir,
            PlanExecutionPolicy::normal(),
            &PlanOutputs::new(),
            &PlanOutputs::new(),
        );
        assert!(
            issues
                .iter()
                .any(|issue| issue.rule == &crate::plan_rules::PLAN_CONCURRENT_OVERLAP),
            "{issues:?}"
        );
    }
}
