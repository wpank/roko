use super::*;
use roko_graph::{GraphMetadata, Node};
use tempfile::tempdir;

fn graph(name: &str, config_value: i64) -> Graph {
    let mut graph = Graph::new(GraphMetadata {
        name: name.to_string(),
        ..GraphMetadata::default()
    });
    graph
        .add_node(Node {
            id: "task-1".to_string(),
            cell_type: "task-executor".to_string(),
            config: toml::Value::Table(toml::map::Map::from_iter([(
                "value".to_string(),
                toml::Value::Integer(config_value),
            )])),
            inputs: Vec::new(),
            outputs: Vec::new(),
            execution_class: roko_graph::ExecutionClass::Activity,
            exclusive: Vec::new(),
        })
        .expect("node");
    graph
}

/// A task node whose task definition declares one authored verify step.
fn verify_graph(name: &str) -> Graph {
    let task_def = serde_json::json!({
        "id": "task-1",
        "title": "Implement the trait",
        "verify": [{ "phase": "structural", "command": "grep -q Trait src/lib.rs" }],
    });
    let mut graph = Graph::new(GraphMetadata {
        name: name.to_string(),
        ..GraphMetadata::default()
    });
    graph
        .add_node(Node {
            id: "task-1".to_string(),
            cell_type: "task-executor".to_string(),
            config: toml::Value::Table(toml::map::Map::from_iter([(
                "task_def_json".to_string(),
                toml::Value::String(task_def.to_string()),
            )])),
            inputs: Vec::new(),
            outputs: Vec::new(),
            execution_class: roko_graph::ExecutionClass::Activity,
            exclusive: Vec::new(),
        })
        .expect("node");
    graph
}

fn verdict_output(text: &str, verdict: Option<TaskGateVerdict>) -> Vec<roko_core::Signal> {
    let mut signals = vec![
        roko_core::Signal::builder(roko_core::Kind::AgentOutput)
            .body(roko_core::Body::text(text))
            .build(),
    ];
    if let Some(verdict) = verdict {
        verdict.stamp(&mut signals);
    }
    signals
}

#[test]
fn only_verify_bearing_task_nodes_require_a_verdict() {
    assert!(verdict_required_nodes(&verify_graph("p")).contains("task-1"));
    assert!(verdict_required_nodes(&graph("p", 1)).is_empty());
}

#[test]
fn resume_reruns_unverified_or_forced_task_records() {
    for verdict in [None, Some(TaskGateVerdict::ForcedAccept)] {
        let dir = tempdir().expect("tempdir");
        let graph = verify_graph("p");
        let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        fresh
            .take_recorder()
            .record(
                "p",
                "task-1",
                0,
                verdict_output("BLOCK: not applied", verdict),
            )
            .expect("record");
        fresh.finish(false).expect("finish");

        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume checkpoint");
        assert_eq!(resumed.replayed_entries(), 0, "verdict {verdict:?}");
        assert_eq!(resumed.invalidated_activities().len(), 1);
        let replayer = resumed.take_replayer().expect("replayer");
        assert!(replayer.lookup("task-1", 0).is_none());
        let summary = resumed.gate_verdicts().expect("gate verdict extension");
        assert_eq!(summary.invalidated_on_resume[0].node_id, "task-1");

        // The re-run appends a verified record; the next resume replays it
        // without tripping the duplicate-record guard.
        resumed
            .take_recorder()
            .record(
                "p",
                "task-1",
                0,
                verdict_output("implemented", Some(TaskGateVerdict::Passed)),
            )
            .expect("record re-run");
        resumed.finish(true).expect("finish");
        let again = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("second resume");
        assert_eq!(again.replayed_entries(), 1);
        assert!(again.invalidated_activities().is_empty());
    }
}

#[test]
fn finish_populates_gate_verdict_extension_from_recorded_outputs() {
    let dir = tempdir().expect("tempdir");
    let graph = verify_graph("p");
    let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    fresh
        .take_recorder()
        .record(
            "p",
            "task-1",
            0,
            verdict_output("done", Some(TaskGateVerdict::Passed)),
        )
        .expect("record");
    fresh.finish(true).expect("finish");

    let summary = fresh.gate_verdicts().expect("gate verdict extension");
    assert_eq!(
        summary.verdicts.get("task-1"),
        Some(&TaskGateVerdict::Passed)
    );
    let extension = fresh
        .extension(GATE_VERDICT_EXTENSION)
        .expect("registered under the canonical key");
    assert_eq!(
        format!("{}@{}", extension.namespace, extension.schema_version),
        GATE_VERDICT_EXTENSION
    );

    let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume checkpoint");
    assert_eq!(resumed.replayed_entries(), 1);
}

#[test]
fn fingerprint_changes_with_execution_config() {
    let dir = tempdir().expect("tempdir");
    let first = GraphIdentity::of(dir.path(), &graph("p", 1)).expect("identity");
    // Without a plan file the identity is the legacy Graph fingerprint.
    assert_eq!(first.current, first.legacy);
    assert_ne!(
        first,
        GraphIdentity::of(dir.path(), &graph("p", 2)).expect("identity")
    );
}

const PLAN_TOML: &str = r#"
[meta]
plan = "p"

[[task]]
id = "T1"
title = "First"

[[task]]
id = "T2"
title = "Second"
depends_on = ["T1"]
"#;

/// Write `content` as plan `p`'s tasks.toml under `workdir` and load it.
fn write_plan(workdir: &Path, content: &str) -> Plan {
    let dir = workdir.join("plans").join("p");
    std::fs::create_dir_all(&dir).expect("plan dir");
    std::fs::write(dir.join("tasks.toml"), content).expect("write tasks.toml");
    Plan {
        id: "p".to_string(),
        dir,
        tasks: TasksFile::parse_str(content).expect("parse tasks.toml"),
    }
}

fn plan_graph(plan: &Plan, options: &ResumeOptions<'_>) -> Graph {
    let tasks = plan_task_infos(plan, |t| options.max_retries.unwrap_or(t.max_retries));
    convert_plan(plan, &tasks).expect("convert plan")
}

/// Start a run of plan `p`, record T1's output, and stop it as failed.
fn record_first_task(workdir: &Path, graph: &Graph) -> GraphCheckpointPaths {
    let mut checkpoint = prepare_graph_checkpoint(workdir, None, "p", 1, graph, false, false)
        .expect("fresh checkpoint");
    checkpoint
        .take_recorder()
        .record("p", "T1", 0, Vec::new())
        .expect("record");
    checkpoint.finish(false).expect("finish");
    checkpoint.paths().clone()
}

fn recorded_fingerprint(path: &Path) -> String {
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).expect("read")).expect("parse");
    value["graph_fingerprint"]
        .as_str()
        .expect("graph_fingerprint")
        .to_string()
}

fn rewrite_fingerprint(path: &Path, fingerprint: &str) {
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).expect("read")).expect("parse");
    value["graph_fingerprint"] = serde_json::Value::String(fingerprint.to_string());
    std::fs::write(path, serde_json::to_vec_pretty(&value).expect("serialize")).expect("write");
}

/// Rewrite `paths`' checkpoint as roko wrote it at `schema_version`
/// (2, 3 or 4), before the manifest was the only cost store: the manifest
/// names its cost ledger, and the ledger holds what the committed
/// generation holds, the raised ceiling with it, which at v4 the ledger
/// alone kept. Before v4 the manifest names no generation.
fn write_as_schema(paths: &GraphCheckpointPaths, schema_version: u32) {
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&paths.manifest).expect("read")).expect("parse");
    let mut committed = manifest["committed"].clone();
    let ledger = serde_json::json!({
        "schema_version": COST_LEDGER_SCHEMA_VERSION,
        "plan_id": manifest["plan_id"],
        "graph_fingerprint": manifest["graph_fingerprint"],
        "run_id": manifest["run_id"],
        "spent_micro_usd": committed["spent_micro_usd"],
        "reserved_micro_usd": committed["reserved_micro_usd"],
        "raised_ceiling_micro_usd": committed["raised_ceiling_micro_usd"],
        "holds": committed.get("holds").cloned().unwrap_or_else(|| serde_json::json!([])),
    });
    std::fs::write(&paths.costs, ledger.to_string()).expect("write the cost ledger");
    let ledger_name = paths.costs.file_name().and_then(|name| name.to_str());
    manifest["schema_version"] = serde_json::json!(schema_version);
    manifest["cost_ledger"] = serde_json::json!(ledger_name.expect("ledger name"));
    let fields = manifest.as_object_mut().expect("manifest object");
    if schema_version < LEDGER_SCHEMA_VERSION {
        fields.remove("generation");
        fields.remove("committed");
    } else if let Some(committed) = committed.as_object_mut() {
        committed.remove("raised_ceiling_micro_usd");
        fields.insert("committed".to_string(), serde_json::json!(committed));
    }
    std::fs::write(&paths.manifest, manifest.to_string()).expect("write the manifest");
}

#[test]
fn plan_checkpoint_records_the_authored_fingerprint() {
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    let graph = plan_graph(&plan, &ResumeOptions::default());
    let identity = GraphIdentity::of(dir.path(), &graph).expect("identity");
    let authored = AuthoredPlan::from_tasks_toml(PLAN_TOML).expect("authored plan");
    assert_eq!(
        identity.current,
        plan_graph_fingerprint(&graph, &authored).expect("fingerprint")
    );
    assert_ne!(identity.current, identity.legacy);

    let paths = record_first_task(dir.path(), &graph);
    assert_eq!(recorded_fingerprint(&paths.manifest), identity.current);
    // The manifest holds the cost: no ledger beside it (schema v5).
    assert!(!paths.costs.exists(), "a v5 checkpoint wrote a cost ledger");
}

#[test]
fn node_config_changes_outside_the_plan_file_keep_the_checkpoint_resumable() {
    // `--max-retries` rewrites every node config, and with it the legacy
    // fingerprint, without changing what the plan's tasks are.
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    let original = plan_graph(&plan, &ResumeOptions::default());
    record_first_task(dir.path(), &original);
    let overridden = plan_graph(
        &plan,
        &ResumeOptions {
            max_retries: Some(7),
            ..ResumeOptions::default()
        },
    );
    assert_ne!(
        legacy_graph_execution_fingerprint(&original).expect("fingerprint"),
        legacy_graph_execution_fingerprint(&overridden).expect("fingerprint")
    );

    let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &overridden, false, false)
        .expect("resume with overridden node configs");
    assert_eq!(resumed.replayed_entries(), 1);
}

#[test]
fn legacy_fingerprint_checkpoint_resumes_and_is_rewritten() {
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    let graph = plan_graph(&plan, &ResumeOptions::default());
    let identity = GraphIdentity::of(dir.path(), &graph).expect("identity");
    let paths = record_first_task(dir.path(), &graph);
    // An older roko recorded the legacy Graph fingerprint, in its
    // manifest and its cost ledger.
    write_as_schema(&paths, LEDGER_SCHEMA_VERSION);
    rewrite_fingerprint(&paths.manifest, &identity.legacy);
    rewrite_fingerprint(&paths.costs, &identity.legacy);
    let preview =
        preview_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false).expect("preview");
    assert_eq!(preview.fingerprint_match, Some(FingerprintMatch::Legacy));
    assert_eq!(preview.action, ResumeAction::Resume);

    let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume legacy checkpoint");
    assert_eq!(resumed.replayed_entries(), 1);
    assert_eq!(recorded_fingerprint(&paths.manifest), identity.current);
    let manifest = read_manifest(&paths.manifest).expect("manifest");
    assert_eq!(manifest.schema_version, CHECKPOINT_SCHEMA_VERSION);
    assert_eq!(
        manifest.cost_ledger, "",
        "a v5 manifest names no cost ledger"
    );
    drop(resumed);
    let preview =
        preview_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false).expect("preview");
    assert_eq!(preview.fingerprint_match, Some(FingerprintMatch::New));
}

#[test]
fn migration_interrupted_between_ledger_and_manifest_stays_resumable() {
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    let graph = plan_graph(&plan, &ResumeOptions::default());
    let identity = GraphIdentity::of(dir.path(), &graph).expect("identity");
    let paths = record_first_task(dir.path(), &graph);
    // An older roko rebound the ledger; the manifest still holds the
    // legacy value.
    write_as_schema(&paths, LEDGER_SCHEMA_VERSION);
    rewrite_fingerprint(&paths.manifest, &identity.legacy);

    let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume half-migrated checkpoint");
    assert_eq!(resumed.replayed_entries(), 1);
    assert_eq!(recorded_fingerprint(&paths.manifest), identity.current);
}

#[test]
fn tasks_toml_edited_after_loading_keeps_the_legacy_identity() {
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    let graph = plan_graph(&plan, &ResumeOptions::default());
    std::fs::write(
        plan.dir.join("tasks.toml"),
        PLAN_TOML.replace("Second", "Edited"),
    )
    .expect("edit tasks.toml");

    let identity = GraphIdentity::of(dir.path(), &graph).expect("identity");
    assert_eq!(identity.current, identity.legacy);
}

const ACCEPT_PLAN_TOML: &str = r#"
[meta]
plan = "p"

[[task]]
id = "T1"
title = "First"

[task.accept]
files = [
    { src = "accept/t1.test.txt", dest = "src/t1.test.txt", runner = "cat {dest}", count = 1 },
]

[[task.verify]]
phase = "compile"
command = "true"

[[task]]
id = "T2"
title = "Second"
depends_on = ["T1"]
"#;

/// Write plan `p` with the pinned acceptance test `test` and pin it in the store at `store`.
fn pinned_accept_plan(workdir: &Path, store: &Path, test: &str) -> Plan {
    let mut plan = write_plan(workdir, ACCEPT_PLAN_TOML);
    std::fs::create_dir_all(plan.dir.join("accept")).expect("accept dir");
    std::fs::write(plan.dir.join("accept").join("t1.test.txt"), test).expect("accept test");
    task_accept::pin_plans_in(
        &task_accept::AcceptStore::at(store),
        std::slice::from_mut(&mut plan),
        workdir,
    )
    .expect("pin acceptance tests");
    plan
}

/// bug-b0fd73: a run's tasks carry the steps pinning their `[task.accept]` tests, which the
/// file does not. An unchanged accept plan still matches its tasks.toml, its identity covers
/// the pinned hash but not the store's place, and an edited tasks.toml still mismatches.
#[test]
fn an_accept_plan_matches_its_own_tasks_toml() {
    let dir = tempdir().expect("tempdir");
    let test = "test result: ok. 1 passed\n";
    let plan = pinned_accept_plan(dir.path(), &dir.path().join("store-a"), test);
    assert!(task_accept::is_pinned_step(&plan.tasks.tasks[0].verify[0]));
    let graph = plan_graph(&plan, &ResumeOptions::default());
    let identity = GraphIdentity::of(dir.path(), &graph).expect("identity");
    assert_ne!(identity.current, identity.legacy, "matches its tasks.toml");

    let elsewhere = pinned_accept_plan(dir.path(), &dir.path().join("store-b"), test);
    let elsewhere_graph = plan_graph(&elsewhere, &ResumeOptions::default());
    let elsewhere = GraphIdentity::of(dir.path(), &elsewhere_graph).expect("identity");
    assert_eq!(
        elsewhere.current, identity.current,
        "the store's place is not identity"
    );
    assert_ne!(elsewhere.legacy, identity.legacy);

    let changed = pinned_accept_plan(
        dir.path(),
        &dir.path().join("store-c"),
        "test result: ok. 2 passed\n",
    );
    let changed_graph = plan_graph(&changed, &ResumeOptions::default());
    let changed = GraphIdentity::of(dir.path(), &changed_graph).expect("identity");
    assert_ne!(
        changed.current, identity.current,
        "the pinned hash is identity"
    );

    std::fs::write(
        plan.dir.join("tasks.toml"),
        ACCEPT_PLAN_TOML.replace("Second", "Edited"),
    )
    .expect("edit tasks.toml");
    let edited = GraphIdentity::of(dir.path(), &graph).expect("identity");
    assert_eq!(
        edited.current, edited.legacy,
        "an edited tasks.toml mismatches"
    );
}

#[test]
fn inspection_reads_this_runs_records_and_the_newest_archive() {
    let dir = tempdir().expect("tempdir");
    assert!(
        inspect_canonical_checkpoint(dir.path(), "p")
            .expect("inspect")
            .is_none()
    );

    let plan = write_plan(dir.path(), PLAN_TOML);
    let paths = record_first_task(dir.path(), &plan_graph(&plan, &ResumeOptions::default()));
    // A record another run left in the log, and two archived runs.
    ActivityRecorder::create("graph-p-earlier", &paths.activities)
        .expect("recorder")
        .record("p", "T2", 0, Vec::new())
        .expect("record");
    let checkpoint_dir = paths.manifest.parent().expect("checkpoint dir");
    std::fs::write(checkpoint_dir.join("checkpoint.json.bak.100"), "{}").expect("archive");
    std::fs::write(checkpoint_dir.join("activities.jsonl.bak.200"), "").expect("archive");

    let inspection = inspect_canonical_checkpoint(dir.path(), "p")
        .expect("inspect")
        .expect("checkpoint");
    assert_eq!(inspection.manifest.status, GraphCheckpointStatus::Failed);
    assert_eq!(inspection.recorded.keys().collect::<Vec<_>>(), ["T1"]);
    assert_eq!(inspection.replaced_at_ms, Some(200));
    assert_eq!(
        (inspection.spent_micro_usd, inspection.reserved_micro_usd),
        (Some(0), Some(0))
    );
}

#[test]
fn preview_reports_restored_and_pending_tasks_without_changing_files() {
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    let options = ResumeOptions::default();
    let preview = preview_plan_resume(dir.path(), &plan, 1, &options).expect("preview");
    assert_eq!(preview.action, ResumeAction::Start);
    assert_eq!(preview.tasks_to_run, ["T1", "T2"]);

    let paths = record_first_task(dir.path(), &plan_graph(&plan, &options));
    let files = || {
        [&paths.manifest, &paths.activities]
            .map(|path| std::fs::read(path).expect("read checkpoint file"))
    };
    let before = files();
    let preview = preview_plan_resume(dir.path(), &plan, 1, &options).expect("preview");
    assert_eq!(preview.action, ResumeAction::Resume);
    assert_eq!(preview.fingerprint_match, Some(FingerprintMatch::New));
    assert_eq!(preview.status, Some(GraphCheckpointStatus::Failed));
    assert_eq!(preview.restored_tasks, ["T1"]);
    assert_eq!(preview.tasks_to_run, ["T2"]);
    assert_eq!(preview.recorded_tasks, ["T1"]);
    assert_eq!((preview.cause, preview.spent_micro_usd), (None, Some(0)));
    assert_eq!(files(), before);

    let fresh = ResumeOptions {
        fresh: true,
        ..options
    };
    let preview = preview_plan_resume(dir.path(), &plan, 1, &fresh).expect("preview");
    assert_eq!(preview.action, ResumeAction::Archive);
    assert_eq!(preview.tasks_to_run, ["T1", "T2"]);
}

/// Run `run_id` of plan `p`: T1 passes, its attempt accepted onto plan
/// branch `roko/plan/p` when `accepted`, and the run stops failed with
/// T2 left. Starts over (`fresh`) when the plan has a checkpoint.
fn failed_run(
    workdir: &Path,
    graph: &Graph,
    run_id: &str,
    accepted: bool,
) -> PreparedGraphCheckpoint {
    let fresh = workdir.join(".roko/state/graph/p/checkpoint.json").exists();
    let mut checkpoint =
        prepare_graph_checkpoint_for_run(workdir, None, "p", 1, graph, fresh, false, Some(run_id))
            .expect("checkpoint");
    let mut signals = vec![
        roko_core::Signal::builder(roko_core::Kind::AgentOutput)
            .body(roko_core::Body::text("T1 done"))
            .build(),
    ];
    TaskAttempt {
        plan_id: "p".to_string(),
        task_id: "T1".to_string(),
        run_id: Some(run_id.to_string()),
        attempt: 1,
        accepted: accepted.then(|| roko_graph::workspace::WorkspaceAcceptance {
            attempt_commit: "a".repeat(40),
            plan_branch: "roko/plan/p".to_string(),
            accepted_commit: "a".repeat(40),
        }),
        ..TaskAttempt::default()
    }
    .stamp(&mut signals);
    checkpoint
        .take_recorder()
        .record("p", "T1", 0, signals)
        .expect("record");
    checkpoint.finish(false).expect("finish");
    checkpoint
}

const RUN_A: &str = "aaaaaaaa-1111-4111-8111-111111111111";
const RUN_B: &str = "bbbbbbbb-2222-4222-8222-222222222222";

/// bug-cbdb6b: a run that starts the plan over says whose progress it set
/// aside and where, `roko resume <run>` finds the plan by the run's id,
/// and putting the run's checkpoint back sets the newer one aside in its
/// place and resumes where the run stopped.
#[test]
fn a_run_that_starts_over_says_what_it_set_aside_and_the_run_comes_back_by_id() {
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    let graph = plan_graph(&plan, &ResumeOptions::default());
    let first = failed_run(dir.path(), &graph, RUN_A, false);
    assert_eq!(first.set_aside(), None, "nothing to set aside");
    drop(first);

    let set_aside = failed_run(dir.path(), &graph, RUN_B, false)
        .set_aside()
        .cloned()
        .expect("run A set aside");
    assert_eq!(set_aside.run_id.as_deref(), Some(RUN_A));
    assert_eq!(set_aside.status, Some(GraphCheckpointStatus::Failed));
    assert_eq!(set_aside.passed_tasks, ["T1"]);
    assert_eq!(set_aside.tasks_left, ["T2"]);
    let stamp = set_aside_stamp(&set_aside.manifest).expect("a .bak stamp");
    assert_eq!(
        set_aside.manifest,
        dir.path()
            .join(format!(".roko/state/graph/p/checkpoint.json.bak.{stamp}"))
    );
    assert_eq!(
        set_aside.describe(dir.path()),
        format!(
            "set aside run aaaaaaaa (failed; passed T1; left T2) as \
                 .roko/state/graph/p/checkpoint.json.bak.{stamp}; `roko resume aaaaaaaa` puts \
                 it back"
        )
    );

    assert_eq!(plan_of_run(dir.path(), "aaaaaaaa").as_deref(), Some("p"));
    assert_eq!(plan_of_run(dir.path(), RUN_B).as_deref(), Some("p"));
    assert_eq!(plan_of_run(dir.path(), "aaaa"), None, "too short");
    assert_eq!(plan_of_run(dir.path(), "cccccccc"), None);

    let error =
        restore_set_aside_checkpoint(dir.path(), &plan, "cccccccc").expect_err("no such run");
    assert_eq!(
        error.to_string(),
        "plan 'p' has no set-aside checkpoint of run cccccccc; it has aaaaaaaa (failed)"
    );

    let restored = restore_set_aside_checkpoint(dir.path(), &plan, "aaaaaaaa").expect("restore");
    assert_eq!(restored.restored.run_id.as_deref(), Some(RUN_A));
    assert_eq!(restored.restored.action, ResumeAction::Resume);
    assert_eq!(restored.restored.restored_tasks, ["T1"]);
    assert_eq!(restored.restored.tasks_to_run, ["T2"]);
    let replaced = restored.set_aside.expect("run B set aside");
    assert_eq!(replaced.run_id.as_deref(), Some(RUN_B));
    assert_eq!(replaced.passed_tasks, ["T1"]);

    // The plan's checkpoint is run A's again, and a resume continues it.
    let resumed =
        prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false).expect("resume");
    assert_eq!(resumed.run_id(), RUN_A);
    assert_eq!(resumed.replayed_entries(), 1);
    assert_eq!(resumed.set_aside(), None);
    drop(resumed);

    // Run B comes back the same way; asking for the current run moves nothing.
    let again = restore_set_aside_checkpoint(dir.path(), &plan, RUN_B).expect("restore B");
    assert_eq!(again.restored.run_id.as_deref(), Some(RUN_B));
    assert_eq!(
        again
            .set_aside
            .and_then(|set_aside| set_aside.run_id)
            .as_deref(),
        Some(RUN_A)
    );
    let current = restore_set_aside_checkpoint(dir.path(), &plan, RUN_B).expect("current");
    assert_eq!(current.set_aside, None);
}

/// bug-cbdb6b: a run whose passed tasks were accepted onto the plan
/// branch comes back only while the branch's tip is still its own: once
/// another run's work replaced it, a resume would replay T1 without its
/// changes, so the checkpoint stays set aside and nothing moves.
#[test]
fn a_run_whose_plan_branch_moved_on_stays_set_aside() {
    let dir = tempdir().expect("tempdir");
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    let commit_for = |run: &str| {
        git(&[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            &format!("roko: p/T1\n\nRoko-Run: {run}"),
        ]);
        git(&["branch", "-f", "roko/plan/p"]);
    };
    let plan = write_plan(dir.path(), PLAN_TOML);
    let graph = plan_graph(&plan, &ResumeOptions::default());
    failed_run(dir.path(), &graph, RUN_A, true);
    failed_run(dir.path(), &graph, RUN_B, true);
    let current = || {
        manifest_run(&dir.path().join(".roko/state/graph/p/checkpoint.json"))
            .expect("a checkpoint")
            .run_id
    };

    commit_for(RUN_B);
    let error = restore_set_aside_checkpoint(dir.path(), &plan, "aaaaaaaa")
        .expect_err("the plan branch holds run B's work");
    assert_eq!(
        error.to_string(),
        "run aaaaaaaa accepted its passed tasks' work onto roko/plan/p, which now holds run \
             bbbbbbbb's work, so a resume could not build on it; start the plan over instead"
    );
    assert_eq!(current(), RUN_B, "nothing moved");

    commit_for(RUN_A);
    let restored = restore_set_aside_checkpoint(dir.path(), &plan, "aaaaaaaa").expect("restore");
    assert_eq!(restored.restored.run_id.as_deref(), Some(RUN_A));
    assert_eq!(current(), RUN_A);
}

/// bug-cbdb6b: a set-aside checkpoint of an edited plan no longer fits
/// it: putting it back is refused, it stays set aside, and the plan's
/// current checkpoint stays where it was.
#[test]
fn a_set_aside_run_that_no_longer_fits_the_plan_stays_set_aside() {
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    let graph = plan_graph(&plan, &ResumeOptions::default());
    failed_run(dir.path(), &graph, RUN_A, false);
    let edited = write_plan(dir.path(), &PLAN_TOML.replace("Second", "Edited"));
    let edited_graph = plan_graph(&edited, &ResumeOptions::default());
    failed_run(dir.path(), &edited_graph, RUN_B, false);

    let error = restore_set_aside_checkpoint(dir.path(), &edited, RUN_A)
        .expect_err("run A's checkpoint is of the plan before the edit");
    assert_eq!(
        error.to_string(),
        "run aaaaaaaa's checkpoint no longer fits plan 'p' (the converted plan graph has \
             changed), so it stays set aside"
    );
    let current = manifest_run(&dir.path().join(".roko/state/graph/p/checkpoint.json"))
        .expect("a checkpoint");
    assert_eq!(current.run_id, RUN_B);
    let paths = resolve_checkpoint_paths(dir.path(), None, "p", 1).expect("paths");
    let set_aside: Vec<String> = set_aside_checkpoints(&paths, "p")
        .into_iter()
        .map(|(_, recorded)| recorded.run_id)
        .collect();
    assert_eq!(set_aside, [RUN_A]);
}

/// Where a move of `paths`' files is recorded while it runs.
fn move_record(paths: &GraphCheckpointPaths) -> PathBuf {
    paths.manifest.with_file_name("checkpoint.json.moving")
}

/// Record a move of `paths`' files as a set-aside or put-back that is about
/// to rename them does.
fn record_move(paths: &GraphCheckpointPaths, stamp: u128, direction: &str) {
    std::fs::write(
        move_record(paths),
        format!(r#"{{"stamp":{stamp},"direction":"{direction}"}}"#),
    )
    .expect("the move's record");
}

/// bug-6c84f4: a run starting plan `p` over was killed while it set run A's
/// checkpoint aside: its manifest went, its Activity log stayed. The next
/// run finishes that move under the same stamp before anything else, so the
/// log is neither truncated nor split from its manifest, and `roko resume`
/// brings run A back with its passed task.
#[test]
fn a_set_aside_a_crash_cut_short_is_finished_and_the_run_comes_back() {
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    let graph = plan_graph(&plan, &ResumeOptions::default());
    let paths = failed_run(dir.path(), &graph, RUN_A, false).paths().clone();
    let log = std::fs::read(&paths.activities).expect("run A's log");
    let stamp = 1_700_000_000_000;
    record_move(&paths, stamp, "set_aside");
    std::fs::rename(&paths.manifest, set_aside_name(&paths.manifest, stamp))
        .expect("the manifest went");

    let next = failed_run(dir.path(), &graph, RUN_B, false);
    assert_eq!(next.run_id(), RUN_B);
    assert_eq!(
        std::fs::read(set_aside_name(&paths.activities, stamp)).expect("run A's log, set aside"),
        log
    );
    assert!(!move_record(&paths).exists(), "the record stays");
    drop(next);

    let restored = restore_set_aside_checkpoint(dir.path(), &plan, "aaaaaaaa").expect("restore");
    assert_eq!(restored.restored.run_id.as_deref(), Some(RUN_A));
    assert_eq!(restored.restored.action, ResumeAction::Resume);
    assert_eq!(restored.restored.restored_tasks, ["T1"]);
}

/// bug-6c84f4: `roko resume <run>` was killed while it put run A's
/// checkpoint back: its Activity log came back, its manifest did not. The
/// next run finishes the move and resumes run A.
#[test]
fn a_put_back_a_crash_cut_short_is_finished_and_resumes() {
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    let graph = plan_graph(&plan, &ResumeOptions::default());
    drop(failed_run(dir.path(), &graph, RUN_A, false));
    let run_b = failed_run(dir.path(), &graph, RUN_B, false);
    let set_aside = run_b.set_aside().cloned().expect("run A set aside");
    let paths = run_b.paths().clone();
    drop(run_b);
    let stamp = set_aside_stamp(&set_aside.manifest).expect("run A's stamp");
    // The restore set run B aside, recorded the put-back of run A, and
    // moved its log back before it was killed.
    archive_checkpoint_files(&paths).expect("set run B aside");
    record_move(&paths, stamp, "put_back");
    std::fs::rename(set_aside_name(&paths.activities, stamp), &paths.activities)
        .expect("run A's log came back");

    let resumed =
        prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false).expect("resume");
    assert_eq!(resumed.run_id(), RUN_A);
    assert_eq!(resumed.replayed_entries(), 1);
    assert!(!move_record(&paths).exists(), "the record stays");
}

/// bug-6c84f4: starting a plan over never truncates an Activity log that
/// was not set aside: it may hold some run's progress.
#[test]
fn a_fresh_checkpoint_refuses_to_truncate_a_log_left_in_place() {
    let dir = tempdir().expect("tempdir");
    let paths = resolve_checkpoint_paths(dir.path(), None, "p", 1).expect("paths");
    std::fs::create_dir_all(paths.activities.parent().expect("dir")).expect("checkpoint dir");
    let record = b"{\"graph_id\":\"p\"}\n";
    std::fs::write(&paths.activities, record).expect("a log");

    let error = create_fresh_checkpoint(paths.clone(), "p", "fingerprint".to_string(), None)
        .expect_err("a log left in place");
    assert!(
        format!("{error:#}").contains("were not set aside"),
        "{error:#}"
    );
    assert_eq!(std::fs::read(&paths.activities).expect("log"), record);
}

/// bug-693bb3: a run with no run manifest has stopped only while no
/// process holds the workspace's runner lock. A run takes that lock
/// before it touches its checkpoint, so one that is starting, its
/// checkpoint already `running` and its manifest not yet written, runs.
#[test]
fn a_run_without_a_manifest_runs_while_the_runner_lock_is_held() {
    let dir = tempdir().expect("tempdir");
    assert!(running_checkpoint_has_stopped(dir.path(), "starting"));
    let lock = crate::workspace_lock::acquire_runner_lock(&dir.path().join(".roko"))
        .expect("the runner lock");
    assert!(!running_checkpoint_has_stopped(dir.path(), "starting"));
    drop(lock);
    assert!(running_checkpoint_has_stopped(dir.path(), "starting"));
}

/// bug-693bb3: a checkpoint counts each task it committed a pass for
/// once, though a resume ran it again and recorded it a second time, and
/// a forced accept is not a pass.
#[test]
fn passed_tasks_count_a_task_once_across_a_resume() {
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    let graph = plan_graph(&plan, &ResumeOptions::default());
    let output = |verdict| verdict_output("done", Some(verdict));
    let mut first = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    first
        .take_recorder()
        .record("p", "T1", 0, output(TaskGateVerdict::Passed))
        .expect("record T1");
    first.finish(false).expect("finish");
    drop(first);

    let mut resumed =
        prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false).expect("resume");
    let mut recorder = resumed.take_recorder();
    recorder
        .record("p", "T1", 0, output(TaskGateVerdict::Passed))
        .expect("record T1 again");
    recorder
        .record("p", "T2", 0, output(TaskGateVerdict::ForcedAccept))
        .expect("record T2");
    drop(recorder);
    let inspection = inspect_canonical_checkpoint(dir.path(), "p")
        .expect("inspect")
        .expect("a checkpoint");
    assert_eq!(inspection.passed_tasks(), 1);
}

#[test]
fn preview_refuses_an_edited_plan_unless_forced() {
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    record_first_task(dir.path(), &plan_graph(&plan, &ResumeOptions::default()));
    let edited = write_plan(dir.path(), &PLAN_TOML.replace("Second", "Edited"));

    let preview =
        preview_plan_resume(dir.path(), &edited, 1, &ResumeOptions::default()).expect("preview");
    assert_eq!(preview.fingerprint_match, Some(FingerprintMatch::Mismatch));
    assert_eq!(preview.action, ResumeAction::Refuse);
    assert!(
        preview
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("graph has changed"))
    );
    // It says why without the flags, and names the task its run passed,
    // which a run that starts over runs again (bug-b7f6a8).
    assert_eq!(
        preview.cause.as_deref(),
        Some("the converted plan graph has changed")
    );
    assert_eq!(preview.recorded_tasks, ["T1"]);
    assert!(preview.restored_tasks.is_empty());
    let forced = ResumeOptions {
        force_resume: true,
        ..ResumeOptions::default()
    };
    let preview = preview_plan_resume(dir.path(), &edited, 1, &forced).expect("preview");
    assert_eq!(preview.action, ResumeAction::Archive);
    assert_eq!(preview.tasks_to_run, ["T1", "T2"]);

    let error = prepare_graph_checkpoint(
        dir.path(),
        None,
        "p",
        1,
        &plan_graph(&edited, &ResumeOptions::default()),
        false,
        false,
    )
    .expect_err("an edited plan must not resume");
    assert!(error.to_string().contains("graph has changed"));
}

/// gap-7147bb: `--max-tasks` caps a run's concurrency without changing
/// its checkpoint identity, so a run started with one value resumes with
/// another, or with none.
#[test]
fn resume_accepts_a_different_max_tasks() {
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    let with = |max_tasks| ResumeOptions {
        max_tasks,
        ..ResumeOptions::default()
    };
    record_first_task(dir.path(), &plan_graph(&plan, &with(2)));

    for max_tasks in [0, 5] {
        let preview = preview_plan_resume(dir.path(), &plan, 1, &with(max_tasks)).expect("preview");
        assert_eq!(preview.fingerprint_match, Some(FingerprintMatch::New));
        assert_eq!(
            preview.action,
            ResumeAction::Resume,
            "--max-tasks {max_tasks}"
        );
        assert_eq!(preview.restored_tasks, ["T1"]);
    }
    let resumed = prepare_graph_checkpoint(
        dir.path(),
        None,
        "p",
        1,
        &plan_graph(&plan, &with(5)),
        false,
        false,
    )
    .expect("resume with another --max-tasks");
    assert_eq!(resumed.replayed_entries(), 1);
}

/// gap-be7368: a run and the resume preview convert a plan with one
/// mapping ([`plan_task_infos`], [`convert_plan`]). Only their retry
/// budgets differ, and those are not part of the plan's identity.
#[test]
fn retry_budgets_leave_the_preview_identity_unchanged() {
    let dir = tempdir().expect("tempdir");
    let plan = write_plan(dir.path(), PLAN_TOML);
    let identity = |budget: u32| {
        let graph = convert_plan(&plan, &plan_task_infos(&plan, |_| budget)).expect("convert plan");
        GraphIdentity::of(dir.path(), &graph)
            .expect("identity")
            .current
    };
    assert_eq!(identity(0), identity(4));
}

#[test]
fn fresh_checkpoint_then_resume_roundtrips_run_identity() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let run_id = fresh.run_id().to_string();
    fresh
        .take_recorder()
        .record("p", "task-1", 0, Vec::new())
        .expect("record");
    fresh.finish(false).expect("finish");

    let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume checkpoint");
    assert_eq!(resumed.run_id(), run_id);
    assert_eq!(resumed.replayed_entries(), 1);
}

#[test]
fn actual_provider_cost_roundtrips_across_resume() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let ledger = fresh.take_cost_ledger();
    ledger
        .persist(375_000, 0, Vec::new())
        .expect("persist cost");
    fresh.finish(false).expect("finish");

    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume checkpoint");

    assert_eq!(resumed.take_cost_ledger().spent_micro_usd(), 375_000);
}

/// backlog 2118: the plan ceiling the operator raised during a run is
/// committed with the spend, and a resume restores it.
#[test]
fn raised_plan_ceiling_roundtrips_across_resume() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let mut ledger = fresh.take_cost_ledger();
    assert_eq!(ledger.raised_ceiling_micro_usd(), None);
    ledger
        .persist_raised_ceiling(200_000, 150_000, 0, Vec::new())
        .expect("persist the raise");
    ledger
        .persist(175_000, 0, Vec::new())
        .expect("persist cost");
    fresh.finish(false).expect("finish");

    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume checkpoint");
    let ledger = resumed.take_cost_ledger();
    assert_eq!(ledger.spent_micro_usd(), 175_000);
    assert_eq!(ledger.raised_ceiling_micro_usd(), Some(200_000));
}

/// A checkpoint from before generations (v3) holds its cost in its
/// ledger alone: a ledger that does not parse fails the resume closed.
#[test]
fn corrupt_cost_ledger_is_rejected_without_force() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let paths = checkpoint.paths().clone();
    drop(checkpoint);
    write_as_schema(&paths, PRE_GENERATION_SCHEMA_VERSION);
    std::fs::write(&paths.costs, b"not-json").expect("corrupt cost ledger");

    let error = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .err()
        .expect("corrupt cost ledger must fail closed");

    assert!(error.to_string().contains("parse Graph cost ledger"));
}

/// A v3 checkpoint's ledger must belong to it: one for another run fails
/// the resume closed.
#[test]
fn mismatched_cost_ledger_identity_is_rejected_without_force() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let paths = checkpoint.paths().clone();
    drop(checkpoint);
    write_as_schema(&paths, PRE_GENERATION_SCHEMA_VERSION);
    let costs = paths.costs;
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&costs).expect("read cost ledger"))
            .expect("parse cost ledger");
    value["run_id"] = serde_json::Value::String("wrong-run".to_string());
    std::fs::write(
        &costs,
        serde_json::to_vec_pretty(&value).expect("serialize mismatch"),
    )
    .expect("write mismatched ledger");

    let error = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .err()
        .expect("mismatched cost ledger must fail closed");

    assert!(error.to_string().contains("validate Graph cost ledger"));
}

/// find-b6a2af: the committed generation is a v5 checkpoint's only cost
/// store. It writes no cost ledger, and a `costs.json` beside it, gone or
/// garbled, changes nothing: the resume keeps the spend, the holds of the
/// attempt left in flight and the raised ceiling. A missing ledger used
/// to refuse the resume, and `--force-resume` then started over.
#[test]
fn a_v5_checkpoint_resumes_without_its_cost_ledger() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let paths = fresh.paths().clone();
    let mut ledger = fresh.take_cost_ledger();
    ledger
        .persist_raised_ceiling(200_000, 150_000, 0, Vec::new())
        .expect("persist the raise");
    let hold = CommittedHold {
        attempt_key: Some("task-1:1".to_string()),
        spent_micro_usd: 20_000,
        ..CommittedHold::default()
    };
    ledger
        .persist(175_000, 50_000, vec![hold.clone()])
        .expect("persist the hold");
    // The process stops with the attempt in flight.
    drop(fresh);
    assert!(!paths.costs.exists(), "a v5 checkpoint wrote a cost ledger");
    std::fs::write(&paths.costs, b"not-json").expect("a garbled stray ledger");

    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("a v5 checkpoint resumes whatever costs.json holds");

    let settled = resumed
        .settled_holds()
        .expect("the hold is settled")
        .clone();
    assert_eq!(settled.holds, [hold]);
    assert_eq!(settled.spent_before_micro_usd, 175_000);
    let ledger = resumed.take_cost_ledger();
    assert_eq!(ledger.spent_micro_usd(), 195_000);
    assert_eq!(ledger.raised_ceiling_micro_usd(), Some(200_000));
    let committed = read_manifest(&paths.manifest)
        .expect("manifest")
        .committed
        .expect("committed");
    assert_eq!(committed.raised_ceiling_micro_usd, Some(200_000));
    assert_eq!(committed.spent_micro_usd, 195_000);
}

/// find-b6a2af: a v4 checkpoint, written by an older roko, kept the
/// raised ceiling in its cost ledger alone. Its resume keeps it, and
/// commits it in the manifest, so the next resume keeps it without the
/// ledger; a v4 checkpoint whose ledger is gone resumes too, at its
/// committed spend and its configured ceiling.
#[test]
fn a_v4_checkpoint_keeps_the_raised_ceiling_its_ledger_held() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let paths = fresh.paths().clone();
    fresh
        .take_cost_ledger()
        .persist_raised_ceiling(200_000, 150_000, 0, Vec::new())
        .expect("persist the raise");
    fresh.finish(false).expect("finish");
    write_as_schema(&paths, LEDGER_SCHEMA_VERSION);
    let v4 = read_manifest(&paths.manifest).expect("v4 manifest");
    assert_eq!(v4.schema_version, LEDGER_SCHEMA_VERSION);
    assert_eq!(
        v4.committed.expect("committed").raised_ceiling_micro_usd,
        None
    );

    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume a v4 checkpoint");
    let ledger = resumed.take_cost_ledger();
    assert_eq!(ledger.spent_micro_usd(), 150_000);
    assert_eq!(ledger.raised_ceiling_micro_usd(), Some(200_000));
    resumed.finish(false).expect("finish");
    let v5 = read_manifest(&paths.manifest).expect("v5 manifest");
    assert_eq!(v5.schema_version, CHECKPOINT_SCHEMA_VERSION);
    assert_eq!(v5.cost_ledger, "");
    assert_eq!(
        v5.committed.expect("committed").raised_ceiling_micro_usd,
        Some(200_000)
    );
    std::fs::remove_file(&paths.costs).expect("remove the v4 ledger");
    let mut again = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume without the ledger");
    assert_eq!(
        again.take_cost_ledger().raised_ceiling_micro_usd(),
        Some(200_000)
    );
    again.finish(false).expect("finish");

    // A v4 checkpoint whose ledger is gone keeps what its generation
    // committed.
    write_as_schema(&paths, LEDGER_SCHEMA_VERSION);
    std::fs::remove_file(&paths.costs).expect("remove the v4 ledger");
    let mut bare = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("a v4 checkpoint without its ledger resumes");
    let ledger = bare.take_cost_ledger();
    assert_eq!(ledger.spent_micro_usd(), 150_000);
    assert_eq!(ledger.raised_ceiling_micro_usd(), None);
}

/// bug-b7f6a8: a ledger written before holds were kept names no attempt
/// for its reservation. A resume releases it, keeps the spend, and says
/// the dead attempt's spend is unknown, instead of refusing.
#[test]
fn a_reservation_without_holds_is_released_on_resume() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    checkpoint
        .take_cost_ledger()
        .persist(100_000, 250_000, Vec::new())
        .expect("persist unresolved reservation");
    drop(checkpoint);

    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("a reservation left by a stopped process resumes");

    let settled = resumed
        .settled_holds()
        .expect("the reservation is settled")
        .clone();
    assert!(settled.spend_unknown);
    assert_eq!(settled.released_micro_usd, 250_000);
    assert_eq!(settled.charged_micro_usd, 0);
    assert_eq!(resumed.take_cost_ledger().spent_micro_usd(), 100_000);
    let committed = read_manifest(&resumed.paths().manifest)
        .expect("manifest")
        .committed
        .expect("committed");
    assert_eq!(
        (committed.spent_micro_usd, committed.reserved_micro_usd),
        (100_000, 0)
    );
}

/// bug-b7f6a8: a process that stops while an attempt is in flight leaves
/// the attempt's hold committed: what its finished calls cost and the
/// call it had in flight. A resume charges both, the call at its
/// estimate, releases the reservation, and settles the attempt
/// `abandoned` in the run's records; a second resume charges nothing more.
#[test]
fn resume_settles_a_dead_attempts_budget_hold() {
    use roko_learn::telemetry::{
        AttemptIdentity, AttemptKey, AttemptTally, TelemetryWriter, TelemetryWriterConfig,
    };

    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let run_id = checkpoint.run_id().to_string();
    let identity = AttemptIdentity::new(&AttemptKey::new(run_id.as_str(), "p", "task-1", 1));
    let run_dir = RokoLayout::for_project(dir.path()).run_dir(&run_id);
    let writer =
        TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default()).expect("spawn writer");
    assert!(writer.submit(AttemptOpenRecord::new(identity.clone(), 1_000)));
    assert_eq!(writer.close().written, 1);
    // The attempt finished two calls ($0.08) and had a third in flight,
    // expected at $0.041, under a $0.25 hold; the plan had spent $0.10.
    let hold = CommittedHold {
        attempt_key: Some(identity.attempt_key.clone()),
        spent_micro_usd: 80_000,
        booked_micro_usd: 0,
        in_flight: true,
        in_flight_micro_usd: 41_000,
        unpriced: false,
    };
    checkpoint
        .take_cost_ledger()
        .persist(100_000, 250_000, vec![hold.clone()])
        .expect("persist the hold");
    // The process stops: nothing settles the hold.
    drop(checkpoint);
    // A preview says what a resume carries, and settles nothing.
    let preview =
        preview_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false).expect("preview");
    assert_eq!(preview.action, ResumeAction::Resume);
    assert_eq!(preview.spent_micro_usd, Some(221_000));

    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("an attempt left in flight resumes");

    let settled = resumed
        .settled_holds()
        .expect("the hold is settled")
        .clone();
    assert!(!settled.spend_unknown);
    assert_eq!(settled.spent_before_micro_usd, 100_000);
    assert_eq!(settled.released_micro_usd, 250_000);
    assert_eq!(settled.charged_micro_usd, 121_000);
    assert_eq!(settled.holds, [hold]);
    let committed = read_manifest(&resumed.paths().manifest)
        .expect("manifest")
        .committed
        .expect("committed");
    assert_eq!(
        (committed.spent_micro_usd, committed.reserved_micro_usd),
        (221_000, 0)
    );
    assert!(committed.holds.is_empty());
    let recorded: InterruptedAttempts = serde_json::from_value(
        resumed
            .extension(INTERRUPTED_ATTEMPT_EXTENSION)
            .expect("the interrupted attempt is recorded")
            .value
            .clone(),
    )
    .expect("attempts");
    let [attempt] = recorded.attempts.as_slice() else {
        panic!("one interrupted attempt: {recorded:?}");
    };
    assert_eq!(
        (attempt.spent_micro_usd, attempt.estimated_micro_usd),
        (Some(80_000), Some(41_000))
    );
    assert_eq!(resumed.take_cost_ledger().spent_micro_usd(), 221_000);
    // The attempt is settled `abandoned`, charged its spend and the
    // estimate, and still counts as abandoned.
    let records = RunRecords::load(&run_dir).expect("records");
    let [verdict] = records.verdicts.as_slice() else {
        panic!("one verdict: {:?}", records.verdicts);
    };
    let verdict = &verdict.record;
    assert_eq!(verdict.outcome, AttemptOutcome::Abandoned);
    assert_eq!(verdict.identity.attempt_key, identity.attempt_key);
    let usd = |value: Option<f64>| value.map(|usd| (usd * 1_000_000.0).round() as u64);
    assert_eq!(usd(verdict.cost.billed_usd), Some(121_000));
    assert_eq!(usd(verdict.cost.estimated_usd), Some(41_000));
    assert_eq!(verdict.cost.source, CostSource::Estimated);
    let tally = AttemptTally::read(&run_dir).expect("tally");
    assert_eq!((tally.opened, tally.settled, tally.abandoned), (1, 0, 1));
    // The daily cost log counts it.
    let costs_log = dir.path().join(".roko/learn/costs.jsonl");
    let cost_rows = || -> Vec<serde_json::Value> {
        std::fs::read_to_string(&costs_log)
            .expect("costs log")
            .lines()
            .map(|line| serde_json::from_str(line).expect("cost row"))
            .collect()
    };
    let rows = cost_rows();
    let [row] = rows.as_slice() else {
        panic!("one cost row: {rows:?}");
    };
    assert_eq!(row["attempt_key"], identity.attempt_key.as_str());
    assert_eq!(row["outcome"], "abandoned");
    assert_eq!(row["cost_source"], "estimated");
    assert_eq!(usd(row["cost_usd"].as_f64()), Some(121_000));
    resumed.finish(false).expect("finish");

    // A second resume finds nothing held: it charges nothing more and
    // writes no second verdict.
    let resumed_again = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("second resume");
    assert!(resumed_again.settled_holds().is_none());
    assert!(
        resumed_again
            .extension(INTERRUPTED_ATTEMPT_EXTENSION)
            .is_none()
    );
    assert_eq!(
        RunRecords::load(&run_dir).expect("records").verdicts.len(),
        1
    );
    assert_eq!(cost_rows().len(), 1);
}

#[test]
fn graph_drift_is_rejected_without_force() {
    let dir = tempdir().expect("tempdir");
    let graph_v1 = graph("p", 1);
    let checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph_v1, false, false)
        .expect("fresh checkpoint");
    drop(checkpoint);

    let error = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph("p", 2), false, false)
        .err()
        .expect("drift must fail");
    assert!(error.to_string().contains("graph has changed"));
}

#[test]
fn force_resume_archives_drifted_state_and_starts_new_run() {
    let dir = tempdir().expect("tempdir");
    let graph_v1 = graph("p", 1);
    let old = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph_v1, false, false)
        .expect("fresh checkpoint");
    let old_run = old.run_id().to_string();
    drop(old);

    let replacement =
        prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph("p", 2), false, true)
            .expect("replacement checkpoint");
    assert_ne!(replacement.run_id(), old_run);
    assert_eq!(replacement.replayed_entries(), 0);
}

#[test]
fn explicit_manifest_is_rejected_for_multiple_plans() {
    let dir = tempdir().expect("tempdir");
    let error = resolve_checkpoint_paths(dir.path(), Some(Path::new("checkpoint.json")), "p", 2)
        .expect_err("ambiguous file must fail");
    assert!(error.to_string().contains("only resume one plan"));
}

#[test]
fn bare_resume_plan_default_maps_to_canonical_root_for_multi_plan_runs() {
    let dir = tempdir().expect("tempdir");
    let canonical = dir.path().join(".roko/state/graph/p/checkpoint.json");
    // The clap `default_missing_value`, relative and as `roko resume`
    // passes it (absolute).
    for requested in [
        PathBuf::from(".roko/state/graph"),
        dir.path().join(".roko/state/graph"),
    ] {
        for plan_count in [1, 8] {
            let paths = resolve_checkpoint_paths(dir.path(), Some(&requested), "p", plan_count)
                .unwrap_or_else(|error| {
                    panic!("{} with {plan_count} plans: {error}", requested.display())
                });
            assert_eq!(paths.manifest, canonical, "{}", requested.display());
        }
    }
}

#[test]
fn checkpoint_records_interrupted_status() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    assert_eq!(checkpoint.status(), GraphCheckpointStatus::Running);
    checkpoint
        .finish_with_status(GraphCheckpointStatus::Interrupted)
        .expect("finish");
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&checkpoint.paths().manifest).expect("read manifest"),
    )
    .expect("parse manifest");
    assert_eq!(manifest["status"], "interrupted");

    // An interrupted checkpoint stays resumable.
    let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume interrupted checkpoint");
    assert_eq!(resumed.run_id(), checkpoint.run_id());
    assert_eq!(resumed.status(), GraphCheckpointStatus::Running);
}

/// Mark the open checkpoint `manifest` interrupted by `by`, as a forced
/// exit marks every open checkpoint; whether it was marked.
fn mark_interrupted(manifest: &Path, by: &'static str) -> bool {
    let marked = mark_open_checkpoints_interrupted_where(by, Duration::from_secs(5), |open| {
        open == manifest
    });
    marked == 1
}

/// bug-4641e3: a forced exit marks a checkpoint that still reads
/// `running` as `interrupted`, and leaves one its run finalized alone.
#[test]
fn a_running_checkpoint_is_marked_interrupted_and_a_finished_one_kept() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let manifest = checkpoint.paths().manifest.clone();
    let by = "SIGHUP";

    assert!(mark_interrupted(&manifest, by));
    assert_eq!(
        canonical_checkpoint_status(dir.path(), "p"),
        Some(GraphCheckpointStatus::Interrupted)
    );
    assert_eq!(
        canonical_stop_cause(dir.path(), "p").as_deref(),
        Some("SIGHUP")
    );
    assert!(!mark_interrupted(&manifest, by), "marked again");

    checkpoint
        .finish_with_status(GraphCheckpointStatus::Failed)
        .expect("finish");
    assert!(!mark_interrupted(&manifest, by), "marked when finished");
    assert_eq!(
        canonical_checkpoint_status(dir.path(), "p"),
        Some(GraphCheckpointStatus::Failed)
    );
}

/// gap-fab2cc: an interrupted run's checkpoint names the stop request
/// that ended it, and a later run that nothing stopped clears the record.
#[test]
fn checkpoint_records_the_stop_cause() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    checkpoint
        .record_stop_cause(Some("deadline"))
        .expect("record the stop");
    checkpoint
        .finish_with_status(GraphCheckpointStatus::Interrupted)
        .expect("finish");
    assert_eq!(
        canonical_stop_cause(dir.path(), "p").as_deref(),
        Some("deadline")
    );

    checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume the interrupted checkpoint");
    checkpoint.record_stop_cause(None).expect("record no stop");
    checkpoint
        .finish_with_status(GraphCheckpointStatus::Succeeded)
        .expect("finish");
    assert_eq!(canonical_stop_cause(dir.path(), "p"), None);
}

// ─── v3 extension and receipt tests ──────────────────────────────────

#[test]
fn fresh_checkpoint_has_v3_schema_and_empty_extensions() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    assert!(checkpoint.extensions().is_empty());
    assert!(checkpoint.receipts().is_empty());
}

#[test]
fn extension_registration_roundtrip() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");

    let ext = CheckpointExtension {
        namespace: "roko.workspace.attempt".into(),
        schema_version: 1,
        required: false,
        fingerprint: "abc123".into(),
        value: serde_json::json!({"lease_id": "lease-1"}),
    };
    checkpoint.register_extension(ext).expect("register");

    let retrieved = checkpoint
        .extension(WORKSPACE_ATTEMPT_EXTENSION)
        .expect("extension exists");
    assert_eq!(retrieved.fingerprint, "abc123");
    assert!(!retrieved.required);
}

#[test]
fn duplicate_extension_same_fingerprint_is_idempotent() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");

    let ext = CheckpointExtension {
        namespace: "roko.test".into(),
        schema_version: 1,
        required: false,
        fingerprint: "same".into(),
        value: serde_json::json!({}),
    };
    checkpoint.register_extension(ext.clone()).expect("first");
    checkpoint
        .register_extension(ext)
        .expect("idempotent second");
    assert_eq!(checkpoint.extensions().len(), 1);
}

#[test]
fn duplicate_extension_different_fingerprint_fails() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");

    let ext1 = CheckpointExtension {
        namespace: "roko.test".into(),
        schema_version: 1,
        required: false,
        fingerprint: "fp-a".into(),
        value: serde_json::json!({}),
    };
    let ext2 = CheckpointExtension {
        namespace: "roko.test".into(),
        schema_version: 1,
        required: false,
        fingerprint: "fp-b".into(),
        value: serde_json::json!({}),
    };
    checkpoint.register_extension(ext1).expect("first");
    let err = checkpoint
        .register_extension(ext2)
        .expect_err("different fingerprint must fail");
    assert!(err.to_string().contains("different fingerprint"));
}

#[test]
fn receipt_lifecycle_prepared_committed_settled() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");

    // Prepare
    let entry = checkpoint
        .prepare_receipt("r1".into(), "test-owner".into(), "corr-1".into())
        .expect("prepare");
    assert_eq!(entry.state, ReceiptState::Prepared);

    // Commit
    let entry = checkpoint
        .commit_receipt("r1", Some("commit-abc".into()))
        .expect("commit");
    assert_eq!(entry.state, ReceiptState::Committed);
    assert_eq!(entry.evidence_ref.as_deref(), Some("commit-abc"));

    // Settle
    let entry = checkpoint.settle_receipt("r1").expect("settle");
    assert_eq!(entry.state, ReceiptState::Settled);
}

#[test]
fn receipt_idempotent_same_state_transitions() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");

    checkpoint
        .prepare_receipt("r1".into(), "owner".into(), "corr".into())
        .expect("prepare");
    // Repeat prepare is idempotent.
    let entry = checkpoint
        .prepare_receipt("r1".into(), "owner".into(), "corr".into())
        .expect("idempotent prepare");
    assert_eq!(entry.state, ReceiptState::Prepared);

    checkpoint.commit_receipt("r1", None).expect("commit");
    // Repeat commit is idempotent.
    let entry = checkpoint
        .commit_receipt("r1", None)
        .expect("idempotent commit");
    assert_eq!(entry.state, ReceiptState::Committed);

    checkpoint.settle_receipt("r1").expect("settle");
    // Repeat settle is idempotent.
    let entry = checkpoint.settle_receipt("r1").expect("idempotent settle");
    assert_eq!(entry.state, ReceiptState::Settled);
}

#[test]
fn receipt_skip_commit_fails() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");

    checkpoint
        .prepare_receipt("r1".into(), "owner".into(), "corr".into())
        .expect("prepare");

    // Try to settle without committing first -- must fail.
    let err = checkpoint
        .settle_receipt("r1")
        .expect_err("skip commit must fail");
    assert!(err.to_string().contains("must commit first"));
}

#[test]
fn receipt_commit_already_settled_is_noop() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");

    checkpoint
        .prepare_receipt("r1".into(), "owner".into(), "corr".into())
        .expect("prepare");
    checkpoint
        .commit_receipt("r1", Some("ev".into()))
        .expect("commit");
    checkpoint.settle_receipt("r1").expect("settle");

    // Commit after settle is a no-op (already past Committed).
    let entry = checkpoint
        .commit_receipt("r1", None)
        .expect("commit after settle is noop");
    assert_eq!(entry.state, ReceiptState::Settled);
}

#[test]
fn receipt_nonexistent_key_fails() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");

    assert!(checkpoint.commit_receipt("nope", None).is_err());
    assert!(checkpoint.settle_receipt("nope").is_err());
}

#[test]
fn record_receipt_error_preserves_state() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");

    checkpoint
        .prepare_receipt("r1".into(), "owner".into(), "corr".into())
        .expect("prepare");
    checkpoint
        .record_receipt_error("r1", "timeout")
        .expect("record error");

    let entry = checkpoint.receipt("r1").expect("receipt exists");
    assert_eq!(entry.state, ReceiptState::Prepared);
    assert_eq!(entry.last_error.as_deref(), Some("timeout"));
}

#[test]
fn v2_manifest_migrates_to_v3_on_resume() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);

    // Create a fresh v3 checkpoint, then manually rewrite the manifest as v2.
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    checkpoint
        .take_recorder()
        .record("p", "task-1", 0, Vec::new())
        .expect("record");
    let manifest_path = checkpoint.paths().manifest.clone();
    checkpoint.finish(false).expect("finish");
    write_as_schema(checkpoint.paths(), 2);

    // Read, downgrade to v2 (remove extensions/receipts), and rewrite.
    let bytes = std::fs::read(&manifest_path).expect("read manifest");
    let mut value: serde_json::Value = serde_json::from_slice(&bytes).expect("parse manifest");
    value["schema_version"] = serde_json::json!(2);
    value.as_object_mut().unwrap().remove("extensions");
    value.as_object_mut().unwrap().remove("receipts");
    std::fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&value).expect("serialize v2"),
    )
    .expect("write v2 manifest");

    // Resume should succeed with in-memory migration to v3.
    let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume v2 manifest");
    assert_eq!(resumed.replayed_entries(), 1);
    assert!(resumed.extensions().is_empty());
    assert!(resumed.receipts().is_empty());
}

#[test]
fn unsupported_schema_version_fails_closed() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);

    let checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let manifest_path = checkpoint.paths().manifest.clone();
    drop(checkpoint);

    // Rewrite as v99 (unsupported).
    let bytes = std::fs::read(&manifest_path).expect("read manifest");
    let mut value: serde_json::Value = serde_json::from_slice(&bytes).expect("parse manifest");
    value["schema_version"] = serde_json::json!(99);
    std::fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&value).expect("serialize v99"),
    )
    .expect("write v99 manifest");

    let err = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect_err("unsupported version must fail");
    assert!(err.to_string().contains("unsupported"));
}

#[test]
fn v1_schema_version_fails_closed() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);

    let checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let manifest_path = checkpoint.paths().manifest.clone();
    drop(checkpoint);

    // Rewrite as v1 (below minimum).
    let bytes = std::fs::read(&manifest_path).expect("read manifest");
    let mut value: serde_json::Value = serde_json::from_slice(&bytes).expect("parse manifest");
    value["schema_version"] = serde_json::json!(1);
    std::fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&value).expect("serialize v1"),
    )
    .expect("write v1 manifest");

    let err = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect_err("v1 schema must fail closed");
    assert!(err.to_string().contains("unsupported"));
}

#[test]
fn extensions_persist_across_checkpoint_roundtrip() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);

    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    checkpoint
        .register_extension(CheckpointExtension {
            namespace: "roko.workspace.attempt".into(),
            schema_version: 1,
            required: false,
            fingerprint: "ws-fp".into(),
            value: serde_json::json!({"lease_id": "lease-42"}),
        })
        .expect("register extension");
    checkpoint
        .prepare_receipt("r1".into(), "test".into(), "corr".into())
        .expect("prepare receipt");
    checkpoint
        .commit_receipt("r1", Some("evidence-1".into()))
        .expect("commit receipt");
    checkpoint
        .take_recorder()
        .record("p", "task-1", 0, Vec::new())
        .expect("record");
    checkpoint.persist_manifest().expect("persist");
    checkpoint.finish(false).expect("finish");

    // Resume and verify extensions and receipts survived.
    let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume checkpoint");
    let ext = resumed
        .extension(WORKSPACE_ATTEMPT_EXTENSION)
        .expect("extension survived resume");
    assert_eq!(ext.fingerprint, "ws-fp");

    let receipt = resumed.receipt("r1").expect("receipt survived resume");
    assert_eq!(receipt.state, ReceiptState::Committed);
    assert_eq!(receipt.evidence_ref.as_deref(), Some("evidence-1"));
}

#[test]
fn resume_records_the_attempts_a_stop_cut_off() {
    use roko_learn::telemetry::{
        AttemptIdentity, AttemptKey, AttemptVerdictRecord, TelemetryWriter, TelemetryWriterConfig,
    };

    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    // task-1 recorded its output, but the process stopped before its
    // verdict line was written.
    fresh
        .take_recorder()
        .record("p", "task-1", 0, Vec::new())
        .expect("record");
    fresh.finish(false).expect("finish");
    let run_id = fresh.run_id().to_string();
    let identity = |plan: &str, task: &str, attempt: u32| {
        AttemptIdentity::new(&AttemptKey::new(run_id.as_str(), plan, task, attempt))
    };
    let open = |plan: &str, task: &str, attempt: u32| {
        AttemptOpenRecord::new(identity(plan, task, attempt), 1_000 * i64::from(attempt))
    };
    let settle = |task: &str, attempt: u32, outcome: AttemptOutcome| {
        AttemptVerdictRecord::settle(identity("p", task, attempt), outcome, true)
    };
    let run_dir = RokoLayout::for_project(dir.path()).run_dir(&run_id);
    let writer =
        TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default()).expect("spawn writer");
    for (plan, task, attempt) in [
        ("p", "task-1", 1),
        ("p", "task-2", 1),
        ("p", "task-2", 2),
        ("p", "task-3", 1),
        ("p", "task-4", 1),
        ("q", "task-5", 1),
    ] {
        assert!(writer.submit(open(plan, task, attempt)));
    }
    assert!(writer.submit(settle("task-2", 1, AttemptOutcome::GateFailed)));
    assert!(writer.submit(settle("task-3", 1, AttemptOutcome::Cancelled)));
    assert!(writer.submit(settle("task-4", 1, AttemptOutcome::GateFailed)));
    assert_eq!(writer.close().written, 9);

    // task-2's second attempt never settled, and the run cancelled
    // task-3's; task-4's attempt failed, and task-5 is another plan's.
    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume checkpoint");
    let value = resumed
        .extension(INTERRUPTED_ATTEMPT_EXTENSION)
        .expect("the interrupted attempts are recorded")
        .value
        .clone();
    let recorded: InterruptedAttempts = serde_json::from_value(value).expect("attempts");
    let expected = |task: &str, attempt: u32, cancelled: bool| InterruptedAttempt {
        task_id: task.to_string(),
        attempt_key: identity("p", task, attempt).attempt_key,
        started_at_ms: Some(1_000 * i64::from(attempt)),
        cancelled,
        spent_micro_usd: None,
        estimated_micro_usd: None,
        refused_micro_usd: None,
    };
    assert_eq!(
        recorded.attempts,
        [expected("task-2", 2, false), expected("task-3", 1, true)]
    );
    let persisted = read_manifest(&resumed.paths().manifest).expect("manifest");
    assert!(
        persisted
            .extensions
            .contains_key(INTERRUPTED_ATTEMPT_EXTENSION)
    );
    // The attempt the stop cut off is settled `abandoned`, with no cost:
    // this ledger held no hold for it (bug-b7f6a8). The cancelled one
    // kept its own verdict.
    let records = RunRecords::load(&run_dir).expect("records");
    let abandoned: Vec<&str> = records
        .verdicts
        .iter()
        .filter(|verdict| verdict.record.outcome == AttemptOutcome::Abandoned)
        .map(|verdict| verdict.record.identity.attempt_key.as_str())
        .collect();
    assert_eq!(abandoned, [identity("p", "task-2", 2).attempt_key]);
    assert_eq!(
        records
            .verdicts
            .last()
            .expect("verdict")
            .record
            .cost
            .billed_usd,
        None
    );

    // Once every task's latest attempt has settled, the next resume drops
    // the record.
    resumed.finish(false).expect("finish");
    let writer =
        TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default()).expect("spawn writer");
    assert!(writer.submit(open("p", "task-3", 2)));
    assert!(writer.submit(settle("task-3", 2, AttemptOutcome::GateFailed)));
    assert_eq!(writer.close().written, 2);
    let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("second resume");
    assert!(resumed.extension(INTERRUPTED_ATTEMPT_EXTENSION).is_none());
}

#[test]
fn resume_sets_aside_a_torn_activity_record() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    fresh
        .take_recorder()
        .record("p", "task-1", 0, Vec::new())
        .expect("record");
    fresh.finish(false).expect("finish");
    let run_id = fresh.run_id().to_string();
    let activities = fresh.paths().activities.clone();
    let committed = std::fs::read(&activities).expect("committed log");
    // The process died while it appended a record, in the middle of a
    // multi-byte character.
    let torn: &[u8] = b"{\"graph_id\":\"p\",\"node_id\":\"task-2\",\"text\":\"\xe2\x82";
    let mut log = std::fs::OpenOptions::new()
        .append(true)
        .open(&activities)
        .expect("open log");
    std::io::Write::write_all(&mut log, torn).expect("tear the log");
    drop(log);

    // The preview changes no file, and expects what the resume does.
    let preview =
        preview_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false).expect("preview");
    assert_eq!(preview.action, ResumeAction::Resume);
    assert_eq!(preview.restored_tasks, ["task-1"]);

    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("a torn record does not block resume");
    assert_eq!(resumed.replayed_entries(), 1);
    assert_eq!(std::fs::read(&activities).expect("log"), committed);
    let set_aside: Vec<Vec<u8>> = std::fs::read_dir(activities.parent().expect("dir"))
        .expect("checkpoint dir")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.to_string_lossy().contains(".uncommitted."))
        .map(|path| std::fs::read(path).expect("set-aside bytes"))
        .collect();
    assert_eq!(set_aside, [torn.to_vec()]);

    // The resumed run appends after the last complete record.
    resumed
        .take_recorder()
        .record("p", "task-2", 0, Vec::new())
        .expect("record");
    let replayer = ActivityReplayer::load_scoped(&activities, "p", &run_id).expect("log");
    assert_eq!(replayer.entry_count(), 2);
}

/// Contents of the files a resume set aside from `path`
/// (`<name>.uncommitted.<unix ms>`), in byte order.
fn set_aside_from(path: &Path) -> Vec<Vec<u8>> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("file name");
    let prefix = format!("{name}.uncommitted.");
    let mut found: Vec<Vec<u8>> = std::fs::read_dir(path.parent().expect("dir"))
        .expect("checkpoint dir")
        .map(|entry| entry.expect("entry").path())
        .filter(|candidate| {
            candidate
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(&prefix))
        })
        .map(|candidate| std::fs::read(candidate).expect("set-aside bytes"))
        .collect();
    found.sort();
    found
}

/// gap-dc1d16: a resume uses exactly the generation the manifest names.
/// A record that reached the log after the last commit and a torn record
/// are set aside, and the committed bytes of the log stay as they were;
/// spend an older roko wrote to its cost ledger after the last commit is
/// not taken.
#[test]
fn resume_selects_single_immutable_generation() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let run_id = fresh.run_id().to_string();
    let paths = fresh.paths().clone();
    // Node A's record and the spend so far are committed.
    fresh
        .take_recorder()
        .record("p", "task-1", 0, Vec::new())
        .expect("record node A");
    fresh
        .take_cost_ledger()
        .persist(125_000, 0, Vec::new())
        .expect("persist the spend");
    let committed = std::fs::read(&paths.activities).expect("committed log");
    let generation = read_manifest(&paths.manifest).expect("manifest").generation;

    // Node B's record and more spend reach the files, but the process
    // dies before it commits them, while it appends another record.
    ActivityRecorder::create(&run_id, &paths.activities)
        .expect("recorder")
        .record("p", "task-2", 0, Vec::new())
        .expect("record node B");
    let torn: &[u8] = b"{\"graph_id\":\"p\",\"node_id\":\"task-3\"";
    let mut log = std::fs::OpenOptions::new()
        .append(true)
        .open(&paths.activities)
        .expect("open log");
    std::io::Write::write_all(&mut log, torn).expect("tear the log");
    drop(log);
    let written = std::fs::read(&paths.activities).expect("log");
    let uncommitted = written[committed.len()..].to_vec();
    // An older roko (v4) wrote more spend to its cost ledger, and died
    // before it committed it.
    write_as_schema(&paths, LEDGER_SCHEMA_VERSION);
    let mut ledger: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&paths.costs).expect("read")).expect("parse");
    ledger["spent_micro_usd"] = serde_json::json!(900_000);
    std::fs::write(&paths.costs, ledger.to_string()).expect("write the ledger");
    drop(fresh);

    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume the committed generation");
    assert_eq!(resumed.replayed_entries(), 1);
    let replayer = resumed.take_replayer().expect("replayer");
    assert!(replayer.lookup("task-1", 0).is_some());
    assert!(replayer.lookup("task-2", 0).is_none());
    assert_eq!(resumed.take_cost_ledger().spent_micro_usd(), 125_000);
    assert_eq!(std::fs::read(&paths.activities).expect("log"), committed);
    assert_eq!(set_aside_from(&paths.activities), [uncommitted]);
    let manifest = read_manifest(&paths.manifest).expect("manifest");
    assert!(manifest.generation > generation);
    let stamp = manifest.committed.expect("the committed generation");
    assert_eq!(stamp.activity_bytes, committed.len() as u64);
    assert_eq!(
        stamp.activity_blake3,
        blake3::hash(&committed).to_hex().to_string()
    );
    assert_eq!(stamp.spent_micro_usd, 125_000);
}

/// gap-dc1d16: resuming the same checkpoint twice derives the same state,
/// and neither resume rewrites the log: the record a resume refuses stays
/// in it, and the second resume refuses it again.
#[test]
fn resuming_twice_derives_the_same_state() {
    let dir = tempdir().expect("tempdir");
    let graph = verify_graph("p");
    let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let mut recorder = fresh.take_recorder();
    // task-1's verify steps never passed; task-2 has none to pass.
    recorder
        .record("p", "task-1", 0, verdict_output("BLOCK: not applied", None))
        .expect("record task-1");
    recorder
        .record(
            "p",
            "task-2",
            0,
            verdict_output("done", Some(TaskGateVerdict::Passed)),
        )
        .expect("record task-2");
    drop(recorder);
    fresh
        .take_cost_ledger()
        .persist(40_000, 0, Vec::new())
        .expect("persist the spend");
    fresh.finish(false).expect("finish");
    let log = std::fs::read(&fresh.paths().activities).expect("log");

    let derive = || {
        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume");
        let replayer = resumed.take_replayer().expect("replayer");
        let restored = ["task-1", "task-2"].map(|node| replayer.lookup(node, 0).is_some());
        assert_eq!(
            std::fs::read(&resumed.paths().activities).expect("log"),
            log
        );
        (
            resumed.replayed_entries(),
            restored,
            resumed.invalidated_activities().to_vec(),
            resumed.gate_verdicts(),
            resumed.take_cost_ledger().spent_micro_usd(),
        )
    };
    let first = derive();
    assert_eq!(first.1, [false, true]);
    assert_eq!(first.2.len(), 1);
    assert_eq!(first.2[0].node_id, "task-1");
    assert_eq!(first.4, 40_000);
    assert_eq!(derive(), first);
}

/// gap-dc1d16: a checkpoint from before generations (schema v3) resumes
/// as generation 0, with its log's complete records and its ledger's
/// cost, and carries a generation from then on.
#[test]
fn a_v3_checkpoint_resumes_as_generation_zero() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    fresh
        .take_recorder()
        .record("p", "task-1", 0, Vec::new())
        .expect("record");
    fresh
        .take_cost_ledger()
        .persist(70_000, 0, Vec::new())
        .expect("persist the spend");
    fresh.finish(false).expect("finish");
    let paths = fresh.paths().clone();
    let committed = std::fs::read(&paths.activities).expect("log");
    // An older roko wrote the manifest and its cost ledger, and died
    // while it appended.
    write_as_schema(&paths, PRE_GENERATION_SCHEMA_VERSION);
    let mut log = std::fs::OpenOptions::new()
        .append(true)
        .open(&paths.activities)
        .expect("open log");
    std::io::Write::write_all(&mut log, b"{\"graph_id\":").expect("tear the log");
    drop(log);

    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume a v3 checkpoint");
    assert_eq!(resumed.replayed_entries(), 1);
    assert_eq!(resumed.take_cost_ledger().spent_micro_usd(), 70_000);
    assert_eq!(std::fs::read(&paths.activities).expect("log"), committed);
    let manifest = read_manifest(&paths.manifest).expect("manifest");
    assert_eq!(manifest.schema_version, CHECKPOINT_SCHEMA_VERSION);
    assert_eq!(manifest.generation, 1);
    let stamp = manifest.committed.expect("the committed generation");
    assert_eq!(stamp.activity_bytes, committed.len() as u64);
    assert_eq!(stamp.spent_micro_usd, 70_000);
}

/// gap-dc1d16: a resume fails closed, and changes no file, when bytes a
/// generation committed have changed.
#[test]
fn resume_fails_closed_when_committed_records_change() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    fresh
        .take_recorder()
        .record("p", "task-1", 0, Vec::new())
        .expect("record");
    fresh.finish(false).expect("finish");
    let paths = fresh.paths().clone();
    let log = std::fs::read_to_string(&paths.activities).expect("log");
    let edited = log.replace("task-1", "task-9");
    std::fs::write(&paths.activities, &edited).expect("edit the log");
    let manifest = std::fs::read(&paths.manifest).expect("manifest");

    let error = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect_err("changed committed records must fail closed");
    assert!(format!("{error:#}").contains("changed after generation"));
    assert_eq!(
        std::fs::read_to_string(&paths.activities).expect("log"),
        edited
    );
    assert_eq!(std::fs::read(&paths.manifest).expect("manifest"), manifest);
}

/// gap-dc1d16: a forced exit marks an open checkpoint interrupted through
/// its commit point, so a record committed afterwards keeps the status.
#[test]
fn a_commit_after_a_forced_exit_mark_keeps_the_interrupted_status() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let manifest = checkpoint.paths().manifest.clone();
    assert!(mark_interrupted(&manifest, "SIGHUP"));
    checkpoint
        .take_recorder()
        .record("p", "task-1", 0, Vec::new())
        .expect("record");
    assert_eq!(
        canonical_checkpoint_status(dir.path(), "p"),
        Some(GraphCheckpointStatus::Interrupted)
    );
    let committed = read_manifest(&manifest)
        .expect("manifest")
        .committed
        .expect("the committed generation");
    let log = std::fs::read(&checkpoint.paths().activities).expect("log");
    assert_eq!(committed.activity_bytes, log.len() as u64);
}

/// bug-4026d8: a forced exit's mark whose manifest write fails leaves the
/// checkpoint `running`, in memory as on disk, so the next mark writes it;
/// the failed write leaves no staging file behind.
#[test]
fn a_mark_whose_write_failed_is_written_by_the_next_one() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let manifest = checkpoint.paths().manifest.clone();
    // A directory where the manifest goes: the write's rename fails.
    std::fs::remove_file(&manifest).expect("remove the manifest");
    std::fs::create_dir(&manifest).expect("a directory in its place");
    std::fs::write(manifest.join("keep"), b"").expect("keep it non-empty");

    assert!(!mark_interrupted(&manifest, "SIGTERM"), "the write failed");
    let staging: Vec<String> = std::fs::read_dir(manifest.parent().expect("dir"))
        .expect("checkpoint dir")
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.contains(".tmp."))
        .collect();
    assert!(staging.is_empty(), "staging files left: {staging:?}");

    std::fs::remove_dir_all(&manifest).expect("clear the way");
    assert!(
        mark_interrupted(&manifest, "SIGTERM"),
        "the next mark writes it"
    );
    assert_eq!(
        canonical_checkpoint_status(dir.path(), "p"),
        Some(GraphCheckpointStatus::Interrupted)
    );
    assert_eq!(
        canonical_stop_cause(dir.path(), "p").as_deref(),
        Some("SIGTERM")
    );
    drop(checkpoint);
}

/// bug-f61fca: a raise of the plan ceiling whose commit failed is not kept,
/// as `persist_raised_ceiling` tells the operator, so the next commit that
/// lands, an Activity record's, writes the ceiling as it was; the spend the
/// failed commit counted stays counted.
#[test]
fn a_raise_whose_commit_failed_is_not_written_later() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let manifest = checkpoint.paths().manifest.clone();
    let mut ledger = checkpoint.take_cost_ledger();
    // A directory where the manifest goes: the raise's write fails.
    std::fs::remove_file(&manifest).expect("remove the manifest");
    std::fs::create_dir(&manifest).expect("a directory in its place");
    std::fs::write(manifest.join("keep"), b"").expect("keep it non-empty");

    ledger
        .persist_raised_ceiling(200_000, 150_000, 0, Vec::new())
        .expect_err("the raise's commit fails");
    assert_eq!(
        ledger.raised_ceiling_micro_usd(),
        None,
        "the raise is not kept"
    );

    std::fs::remove_dir_all(&manifest).expect("clear the way");
    checkpoint
        .take_recorder()
        .record("p", "task-1", 0, Vec::new())
        .expect("record");
    let committed = read_manifest(&manifest)
        .expect("manifest")
        .committed
        .expect("the committed generation");
    assert_eq!(
        committed.raised_ceiling_micro_usd, None,
        "the next commit wrote the raise that failed"
    );
    assert_eq!(
        committed.spent_micro_usd, 150_000,
        "the spend stays counted"
    );
    drop(checkpoint);
}

/// A file size limit for this process (`RLIMIT_FSIZE`), with `SIGXFSZ`
/// ignored: a write past it writes what fits and then fails with `EFBIG`, as
/// a write to a full disk does. The old limit comes back on drop. Only a
/// child test process sets one, since it holds for the whole process.
#[cfg(unix)]
struct FileSizeLimit {
    previous: libc::rlimit,
}

#[cfg(unix)]
impl FileSizeLimit {
    fn set(bytes: u64) -> Self {
        let mut previous = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: signal(2), getrlimit(2) and setrlimit(2) change only this
        // process's own settings, through pointers to live locals.
        #[allow(unsafe_code)]
        unsafe {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            assert_eq!(libc::getrlimit(libc::RLIMIT_FSIZE, &mut previous), 0);
            let lowered = libc::rlimit {
                rlim_cur: bytes,
                rlim_max: previous.rlim_max,
            };
            assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &lowered), 0);
        }
        Self { previous }
    }
}

#[cfg(unix)]
impl Drop for FileSizeLimit {
    fn drop(&mut self) {
        // SAFETY: as in `set`.
        #[allow(unsafe_code)]
        unsafe {
            libc::setrlimit(libc::RLIMIT_FSIZE, &self.previous);
        }
    }
}

/// Set by [`a_failed_activity_record_keeps_the_checkpoint_resumable`] for
/// its child test process.
#[cfg(unix)]
const FAILED_RECORD_CHILD: &str = "ROKO_CHECKPOINT_FAILED_RECORD_CHILD";

/// bug-95c38a: the disk fills while a plan records its tasks: one task's
/// Activity record fails part way, and the next task's record commits. The
/// checkpoint still resumes, with both committed tasks, since the failed
/// record left no bytes for the commit to miss. The write fails for real in
/// a child test process, under a file size limit.
#[cfg(unix)]
#[test]
fn a_failed_activity_record_keeps_the_checkpoint_resumable() {
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "graph_checkpoint::tests::failed_activity_record_child",
            "--nocapture",
        ])
        .env(FAILED_RECORD_CHILD, "1")
        .output()
        .expect("run the child test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(
        stdout.contains("1 passed"),
        "the child test did not run: {stdout}"
    );
}

/// The child of [`a_failed_activity_record_keeps_the_checkpoint_resumable`].
/// Outside that test it does nothing.
#[cfg(unix)]
#[test]
fn failed_activity_record_child() {
    if std::env::var_os(FAILED_RECORD_CHILD).is_none() {
        return;
    }
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let activities = fresh.paths().activities.clone();
    let mut recorder = fresh.take_recorder();
    recorder
        .record("p", "task-1", 0, Vec::new())
        .expect("record task-1");
    let durable = std::fs::metadata(&activities).expect("log").len();
    {
        let _full = FileSizeLimit::set(durable + 10);
        recorder
            .record("p", "task-2", 0, Vec::new())
            .expect_err("the disk is full");
    }
    recorder
        .record("p", "task-3", 0, Vec::new())
        .expect("record task-3");
    drop(recorder);
    fresh.finish(false).expect("finish");

    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("the checkpoint resumes");
    assert_eq!(resumed.replayed_entries(), 2);
    let replayer = resumed.take_replayer().expect("replayer");
    assert!(replayer.lookup("task-1", 0).is_some());
    assert!(replayer.lookup("task-2", 0).is_none(), "the failed record");
    assert!(replayer.lookup("task-3", 0).is_some());
}

#[test]
fn checkpoint_writes_store_the_safety_provenance_summary() {
    use roko_agent::safety::{ProvenanceCall, ProvenanceIntent, SafetyProvenanceSink};
    use roko_core::extension::CamelTaintLevel;

    use crate::safety_provenance::SafetyProvenanceSummary;

    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let stored = |checkpoint: &PreparedGraphCheckpoint| -> Option<SafetyProvenanceSummary> {
        let manifest = read_manifest(&checkpoint.paths().manifest).expect("manifest");
        let extension = manifest.extensions.get(EXT_SAFETY_PROVENANCE)?;
        Some(serde_json::from_value(extension.value.clone()).expect("summary"))
    };
    checkpoint.persist_manifest().expect("persist");
    assert_eq!(
        stored(&checkpoint),
        None,
        "without a sink there is no extension"
    );

    let sink = Arc::new(GraphProvenanceSink::open(dir.path()).expect("provenance sink"));
    checkpoint.attach_safety_provenance(Arc::clone(&sink));
    checkpoint.persist_manifest().expect("persist");
    assert_eq!(stored(&checkpoint).expect("extension").records, 0);

    // A terminal write stores the summary as it stands then.
    let intent = ProvenanceIntent {
        call: ProvenanceCall {
            run_id: checkpoint.run_id().to_string(),
            task_id: "task-1".to_string(),
            attempt_id: "1".to_string(),
            turn_id: "1".to_string(),
            call_id: "call-1".to_string(),
            tool: "read_file".to_string(),
            args_digest: roko_core::ContentHash::keyed(&sink.digest_key(), b"arguments"),
        },
        taint: CamelTaintLevel::Untrusted,
    };
    sink.record_intent(&intent).expect("record the intent");
    checkpoint.finish(false).expect("finish");
    let summary = stored(&checkpoint).expect("extension");
    assert_eq!(summary.records, 1);
    assert_eq!(summary, sink.summary());
}

/// Record one tool call of run `run_id` with `sink`, its turn tainted at
/// `taint`: an intent, then its outcome. Returns the call's argument and
/// result digests.
fn record_tool_call(
    sink: &GraphProvenanceSink,
    run_id: &str,
    taint: roko_core::extension::CamelTaintLevel,
) -> (roko_core::ContentHash, roko_core::ContentHash) {
    use roko_agent::safety::{
        ProvenanceCall, ProvenanceIntent, ProvenanceOutcome, ProvenanceVerdict,
        SafetyProvenanceSink,
    };

    let key = sink.digest_key();
    let call = ProvenanceCall {
        run_id: run_id.to_string(),
        task_id: "task-1".to_string(),
        attempt_id: "1".to_string(),
        turn_id: "1".to_string(),
        call_id: "call-1".to_string(),
        tool: "fetch".to_string(),
        args_digest: roko_core::ContentHash::keyed(&key, b"arguments"),
    };
    let intent = ProvenanceIntent {
        call: call.clone(),
        taint,
    };
    let ack = sink.record_intent(&intent).expect("record the intent");
    let result = roko_core::ContentHash::keyed(&key, b"result");
    let outcome = ProvenanceOutcome {
        call: call.clone(),
        intent: Some(ack.record_id),
        verdict: ProvenanceVerdict::Succeeded,
        reason: None,
        result_digest: Some(result),
        taint,
    };
    sink.record_outcome(&outcome).expect("record the outcome");
    (call.args_digest, result)
}

/// Run plan `p` once in `dir`, recording one untrusted tool call, and
/// finish it failed so that it can resume.
fn run_with_provenance(dir: &Path, graph: &Graph) {
    let mut checkpoint =
        prepare_graph_checkpoint(dir, None, "p", 1, graph, false, false).expect("fresh checkpoint");
    let sink = checkpoint
        .open_safety_provenance(dir)
        .expect("open provenance");
    let run_id = checkpoint.run_id().to_string();
    let untrusted = roko_core::extension::CamelTaintLevel::Untrusted;
    record_tool_call(&sink, &run_id, untrusted);
    checkpoint.finish(false).expect("finish");
}

/// How resuming plan `p` in `dir` fails to restore its safety provenance.
fn restore_error(dir: &Path, graph: &Graph) -> String {
    let mut resumed = prepare_graph_checkpoint(dir, None, "p", 1, graph, false, false)
        .expect("resume checkpoint");
    let error = resumed
        .open_safety_provenance(dir)
        .expect_err("the restore must fail closed");
    format!("{error:#}")
}

#[test]
fn safety_provenance_restores_taint_after_restart() {
    use roko_core::extension::CamelTaintLevel;

    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut first = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let sink = first
        .open_safety_provenance(dir.path())
        .expect("open provenance");
    let run_id = first.run_id().to_string();
    let (args, result) = record_tool_call(&sink, &run_id, CamelTaintLevel::Untrusted);
    first.finish(false).expect("finish");
    drop((first, sink));

    // Another process resumes the run, and the lineage comes back first.
    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume checkpoint");
    let restored = resumed
        .open_safety_provenance(dir.path())
        .expect("restore provenance");
    let taint = restored.taint();
    assert_eq!(taint.get_level(&args), Some(CamelTaintLevel::Untrusted));
    assert_eq!(taint.get_level(&result), Some(CamelTaintLevel::Untrusted));
    assert_eq!(taint.derived_from(&result), [args]);
    assert_eq!(restored.summary().records, 2);
    let stored = resumed
        .stored_safety_provenance()
        .expect("stored provenance")
        .expect("a summary");
    assert_eq!(stored, restored.summary());
}

#[test]
fn safety_provenance_restore_tracks_calls_after_the_last_save() {
    use roko_core::extension::CamelTaintLevel;

    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    let mut first = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("fresh checkpoint");
    let sink = first
        .open_safety_provenance(dir.path())
        .expect("open provenance");
    let run_id = first.run_id().to_string();
    // The process dies after the call, before another checkpoint write.
    let (args, result) = record_tool_call(&sink, &run_id, CamelTaintLevel::External);
    drop((first, sink));

    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume checkpoint");
    let restored = resumed
        .open_safety_provenance(dir.path())
        .expect("restore provenance");
    let taint = restored.taint();
    assert_eq!(taint.get_level(&result), Some(CamelTaintLevel::External));
    assert_eq!(taint.derived_from(&result), [args]);
}

#[test]
fn safety_provenance_restore_fails_closed_on_a_tampered_custody_log() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    run_with_provenance(dir.path(), &graph);
    let log = RokoLayout::for_project(dir.path()).custody_log();
    let text = std::fs::read_to_string(&log).expect("custody log");
    let tampered = text.replacen("tool_outcome:fetch", "tool_outcome:fetch2", 1);
    assert_ne!(tampered, text);
    std::fs::write(&log, tampered).expect("tamper with the custody log");

    let error = restore_error(dir.path(), &graph);
    assert!(error.contains("custody chain"), "{error}");
}

#[test]
fn safety_provenance_restore_fails_closed_on_a_missing_witness_root() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    run_with_provenance(dir.path(), &graph);
    let log = RokoLayout::for_project(dir.path()).witness_log();
    std::fs::remove_file(&log).expect("remove the witness log");

    let error = restore_error(dir.path(), &graph);
    assert!(error.contains("witness"), "{error}");
}

#[test]
fn safety_provenance_restore_fails_closed_on_a_taint_downgrade() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    run_with_provenance(dir.path(), &graph);
    let path = dir.path().join(".roko/state/graph/p/checkpoint.json");
    let mut manifest = read_manifest(&path).expect("manifest");
    let extension = manifest
        .extensions
        .get_mut(EXT_SAFETY_PROVENANCE)
        .expect("the provenance extension");
    // Everything the run proved tainted now reads as trusted.
    extension.value["taint"] = roko_agent::safety::TaintTracker::new().to_json();
    write_manifest_atomic(&path, &manifest).expect("write the manifest");

    let error = restore_error(dir.path(), &graph);
    assert!(error.contains("taint index"), "{error}");
}

#[test]
fn safety_provenance_restore_fails_closed_on_an_unknown_version() {
    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    run_with_provenance(dir.path(), &graph);
    let path = dir.path().join(".roko/state/graph/p/checkpoint.json");
    let mut manifest = read_manifest(&path).expect("manifest");
    manifest.extensions.insert(
        "roko.safety-provenance@2".to_string(),
        CheckpointExtension {
            namespace: "roko.safety-provenance".into(),
            schema_version: 2,
            required: false,
            fingerprint: "from-a-later-build".into(),
            value: serde_json::json!({}),
        },
    );
    write_manifest_atomic(&path, &manifest).expect("write the manifest");

    let error = restore_error(dir.path(), &graph);
    assert!(error.contains("cannot read"), "{error}");
}

#[test]
fn safety_provenance_starts_on_broken_history_and_checks_only_its_own_records() {
    use roko_agent::safety::provenance::{Custody, CustodyLogger};

    let dir = tempdir().expect("tempdir");
    let graph = graph("p", 1);
    // Custody history no run can verify, as older builds and concurrent
    // processes leave it: a garbage line, a record edited after it was
    // sealed, and a record appended twice.
    let log = RokoLayout::for_project(dir.path()).custody_log();
    let logger = CustodyLogger::new(&log);
    let old = |action: &str, when: i64| Custody::new(action, "older-build", when, Vec::new());
    crate::custody::log_chained(&logger, old("old-a", 1)).expect("old record");
    crate::custody::log_chained(&logger, old("old-b", 2)).expect("old record");
    let text = std::fs::read_to_string(&log).expect("custody log");
    let first = text.lines().next().expect("a first record").to_string();
    let edited = text.replacen("old-b", "old-B", 1);
    std::fs::write(&log, format!("not json at all\n{edited}{first}\n")).expect("break it");
    assert!(crate::custody::cmd_custody_verify(dir.path()).is_err());

    // A fresh run still records its calls, and its resume checks only them.
    run_with_provenance(dir.path(), &graph);
    let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
        .expect("resume checkpoint");
    let restored = resumed
        .open_safety_provenance(dir.path())
        .expect("restore provenance");
    assert_eq!(restored.summary().records, 2);
    drop((resumed, restored));

    // Tampering with the run's own records still fails its resume closed.
    let text = std::fs::read_to_string(&log).expect("custody log");
    let tampered = text.replacen("tool_outcome:fetch", "tool_outcome:fetch2", 1);
    std::fs::write(&log, tampered).expect("tamper with the run's records");
    let error = restore_error(dir.path(), &graph);
    assert!(error.contains("custody chain"), "{error}");
}

#[test]
fn receipt_state_ordering() {
    assert!(ReceiptState::Prepared < ReceiptState::Committed);
    assert!(ReceiptState::Committed < ReceiptState::Settled);
}

#[test]
fn checkpoint_extension_serde_roundtrip() {
    let ext = CheckpointExtension {
        namespace: "roko.gate.verdict".into(),
        schema_version: 1,
        required: true,
        fingerprint: "fp-gate".into(),
        value: serde_json::json!({"passed": true, "rung": 3}),
    };
    let json = serde_json::to_string(&ext).expect("serialize");
    let deser: CheckpointExtension = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(ext, deser);
}

#[test]
fn receipt_ledger_entry_serde_roundtrip() {
    let entry = ReceiptLedgerEntry {
        idempotency_key: "key-1".into(),
        owner: "graph-dispatch".into(),
        correlation_id: "corr-42".into(),
        state: ReceiptState::Committed,
        evidence_ref: Some("sha256:abc".into()),
        updated_at_ms: 1_000_000,
        last_error: None,
    };
    let json = serde_json::to_string(&entry).expect("serialize");
    let deser: ReceiptLedgerEntry = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(entry, deser);
}

/// gap-4ec59f: `roko plan status` finds where a delivered plan's work
/// went in its checkpoint, and nothing for a plan whose delivery failed.
/// bug-2f70cd: with what its check started from, such as a cold check.
#[test]
fn recorded_batch_delivery_reads_only_a_delivered_plan() {
    let dir = tempdir().expect("tempdir");
    let cold = "a cold check: the regression checkout starts from no build trees";
    for (plan, state) in [("p-delivered", "delivered"), ("p-conflict", "conflict")] {
        let checkpoint = dir.path().join(".roko/state/graph").join(plan);
        std::fs::create_dir_all(&checkpoint).expect("checkpoint dir");
        let manifest = serde_json::json!({
            "extensions": {
                BATCH_EXTENSION: {"value": {
                    "branch": "roko/batch/run-1",
                    "state": state,
                    "merge_commit": "a".repeat(40),
                }},
                DELIVERY_EXTENSION: {"value": {"receipt": {"extensions": {
                    DELIVERY_BUILD_TREES_EXTENSION: {"cold": true, "started_from": cold},
                }}}},
            }
        });
        std::fs::write(checkpoint.join("checkpoint.json"), manifest.to_string())
            .expect("checkpoint");
    }

    assert_eq!(
        recorded_batch_delivery(dir.path(), "p-delivered"),
        Some(RecordedBatchDelivery {
            branch: "roko/batch/run-1".to_string(),
            merge_commit: "a".repeat(40),
            checks: Vec::new(),
            check_log: None,
            build_trees: Some(DeliveryBuildTrees {
                cold: true,
                started_from: cold.to_string(),
            }),
            partial: false,
        })
    );
    assert_eq!(recorded_batch_delivery(dir.path(), "p-conflict"), None);
    assert_eq!(recorded_batch_delivery(dir.path(), "p-missing"), None);
}

#[test]
fn known_extension_namespace_constants_format() {
    assert_eq!(WORKSPACE_ATTEMPT_EXTENSION, "roko.workspace.attempt@1");
    assert_eq!(GATE_VERDICT_EXTENSION, "roko.gate.verdict@1");
}
