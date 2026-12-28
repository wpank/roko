//! The Claude CLI's PreToolUse hooks, run the way Claude Code runs them: the
//! hook commands from roko's `--settings`, through `sh -c`, on the built
//! `roko` binary (`roko hook pre-tool-use`), with the hook input on stdin.
//!
//! Every command in roko's shell policy table gets the verdict every other
//! path gives it (gap-90a7b3), and so do the reads of secrets and the cases
//! that need an environment of their own: the audit vault named by
//! `ROKO_AUDIT_HOME`, and `HOME` set to the workdir.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use roko_agent::claude_cli_agent::mcp_grants::McpToolGrants;
use roko_agent::claude_cli_agent::{
    build_settings_json_for_binary, build_settings_json_for_binary_under,
};
use roko_agent::mcp::{McpConfig, McpServerConfig, McpToolAnnotations, McpToolDef};
use roko_agent::safety::contract::AgentContract;
use serde_json::{Value, json};

/// The settings' two hook commands, running this build's `roko`.
struct Hooks {
    bash: String,
    file: String,
}

fn hooks() -> Hooks {
    let settings = build_settings_json_for_binary(Path::new(env!("CARGO_BIN_EXE_roko")));
    let settings: Value = serde_json::from_str(&settings).expect("settings JSON");
    let command = |index: usize| {
        settings
            .pointer(&format!("/hooks/PreToolUse/{index}/hooks/0/command"))
            .and_then(Value::as_str)
            .expect("hook command")
            .to_string()
    };
    Hooks {
        bash: command(0),
        file: command(1),
    }
}

/// Run `hook` as Claude Code does on `input`, with `env` set over this
/// process's environment: its exit code and stderr.
fn run(hook: &str, input: &Value, env: &[(&str, &Path)]) -> (Option<i32>, String) {
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(hook)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env {
        command.env(key, value);
    }
    let mut child = command.spawn().expect("spawn the hook");
    let _ = child
        .stdin
        .take()
        .expect("hook stdin")
        .write_all(input.to_string().as_bytes());
    let output = child.wait_with_output().expect("wait for the hook");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn bash(command: &str, cwd: &Path) -> Value {
    json!({ "cwd": cwd, "tool_name": "Bash", "tool_input": { "command": command } })
}

fn file(tool: &str, tool_input: Value, cwd: &Path) -> Value {
    json!({ "cwd": cwd, "tool_name": tool, "tool_input": tool_input })
}

/// The rows of a corpus file, comments and blank lines left out.
fn rows(corpus: &str) -> impl Iterator<Item = &str> {
    corpus
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

#[test]
fn claude_hook_gives_every_shell_policy_verdict() {
    let hooks = hooks();
    let dir = tempfile::tempdir().expect("tempdir");
    let cwd = dir.path().canonicalize().expect("canonical tempdir");
    let mut wrong = Vec::new();
    for line in rows(include_str!(
        "../../roko-agent/src/safety/shell_policy_cases.txt"
    )) {
        let (verdict, command) = line.split_once(' ').unwrap_or((line, ""));
        let command = command.replace("\\n", "\n").replace("\\t", "\t");
        let want = if verdict == "deny" { 2 } else { 0 };
        let (code, stderr) = run(&hooks.bash, &bash(&command, &cwd), &[]);
        if code != Some(want) {
            wrong.push(format!("{line}: exit {code:?}, {stderr}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The searches and reads that reach a secret, from the table roko-std's
/// bash tool is tested on, and the Grep calls only the file hook judges.
#[test]
fn claude_hooks_refuse_every_read_that_reaches_a_secret() {
    let hooks = hooks();
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical tempdir");
    let src = root.join("src");
    std::fs::create_dir(&src).expect("mkdir src");
    std::fs::write(src.join("a.rs"), "fn main() {}\n").expect("write a.rs");
    std::fs::write(root.join("roko.lock"), "lock\n").expect("write roko.lock");
    for key in [
        ".roko/.env",
        ".roko/secrets.toml",
        "vendor/pkg/.roko/credentials.json",
    ] {
        let key = root.join(key);
        std::fs::create_dir_all(key.parent().expect("a .roko directory")).expect("mkdir");
        std::fs::write(&key, "OPENAI_API_KEY=sk-test-not-real\n").expect("write key file");
    }
    std::fs::write(
        root.join("roko.toml"),
        "[serve.auth]\nenabled = true\napi_key = \"sk-serve-test\"\n",
    )
    .expect("write roko.toml");

    let mut wrong = Vec::new();
    for line in rows(include_str!(
        "../../roko-std/src/tool/builtin/sandbox/secret_read_cases.txt"
    )) {
        let (verdict, rest) = line.split_once(' ').expect("a verdict and a command");
        let (cwd, command) = rest
            .strip_prefix("in src: ")
            .map_or((root.as_path(), rest), |command| (src.as_path(), command));
        let (hook, input) = match command.strip_prefix("Grep: ") {
            Some(input) => (
                &hooks.file,
                file(
                    "Grep",
                    serde_json::from_str(input).expect("Grep input"),
                    cwd,
                ),
            ),
            None => (&hooks.bash, bash(command, cwd)),
        };
        let want = if verdict == "allow" { 0 } else { 2 };
        let (code, stderr) = run(hook, &input, &[]);
        if code != Some(want) {
            wrong.push(format!("{line}: exit {code:?}, {stderr}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// S05 §4.4: the hooks keep Claude Code's tools out of the audit vault that
/// `ROKO_AUDIT_HOME` names where the hook runs; the workspace's own
/// `.roko/audit` log is not the vault.
#[test]
fn claude_hooks_refuse_the_audit_vault() {
    let hooks = hooks();
    let vault = tempfile::tempdir().expect("tempdir");
    let root = vault.path().canonicalize().expect("canonical vault");
    let suite = root.join("ws/hidden/hs-1/suite.py");
    std::fs::create_dir_all(suite.parent().expect("a parent")).expect("mkdir vault");
    std::fs::write(&suite, "# hidden\n").expect("write suite");
    let workdir = tempfile::tempdir().expect("tempdir");
    let cwd = workdir.path().canonicalize().expect("canonical workdir");
    std::fs::create_dir_all(cwd.join(".roko/audit")).expect("mkdir audit log");
    std::fs::write(cwd.join(".roko/audit/messages.jsonl"), "{}\n").expect("write log");
    let env: [(&str, &Path); 1] = [("ROKO_AUDIT_HOME", root.as_path())];

    let read_suite = file("Read", json!({ "file_path": suite }), &cwd);
    let (code, stderr) = run(&hooks.file, &read_suite, &env);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("audit vault"), "{stderr}");
    for command in [
        format!("cat {}", suite.display()),
        "grep -r canary \"$ROKO_AUDIT_HOME\"".to_string(),
        "cat ~/.roko/audit/ws/keys/audit-secret".to_string(),
    ] {
        let (code, stderr) = run(&hooks.bash, &bash(&command, &cwd), &env);
        assert_eq!(code, Some(2), "`{command}`: {stderr}");
    }
    let log = file(
        "Read",
        json!({ "file_path": ".roko/audit/messages.jsonl" }),
        &cwd,
    );
    assert_eq!(run(&hooks.file, &log, &env).0, Some(0), "the workspace log");
}

/// With `HOME` set to the project, as in many containers, `~/.roko` is the
/// workdir's `.roko`, and plan worktrees live under it: its key files are
/// refused, the rest of it is not.
#[test]
fn claude_hooks_when_home_is_the_workdir() {
    let hooks = hooks();
    let workdir = tempfile::tempdir().expect("tempdir");
    let home = workdir.path().canonicalize().expect("canonical workdir");
    let worktree = home.join(".roko/worktrees/p-t1");
    std::fs::create_dir_all(worktree.join("src")).expect("mkdir worktree");
    let env: [(&str, &Path); 1] = [("HOME", home.as_path())];

    for (tool_input, want) in [
        (json!({ "file_path": "src/lib.rs" }), 0),
        (json!({ "file_path": worktree.join("src/lib.rs") }), 0),
        (
            json!({ "file_path": "~/.roko/state/graph/p/checkpoint.json" }),
            0,
        ),
        (json!({ "path": "src", "pattern": "fn main" }), 0),
        (json!({ "file_path": "~/.roko/.env" }), 2),
        (json!({ "file_path": home.join(".roko/secrets.toml") }), 2),
    ] {
        let shown = tool_input.to_string();
        let (code, stderr) = run(&hooks.file, &file("Read", tool_input, &worktree), &env);
        assert_eq!(code, Some(want), "{shown}: {stderr}");
    }
    let cd_worktree = format!("cd {} && cargo test", worktree.display());
    for (command, want) in [
        (cd_worktree.as_str(), 0),
        ("ls ~/.roko/state", 0),
        ("cat ~/.roko/.env", 2),
        ("cat ~/.roko/*", 2),
    ] {
        let (code, stderr) = run(&hooks.bash, &bash(command, &worktree), &env);
        assert_eq!(code, Some(want), "`{command}`: {stderr}");
    }
}

/// A refusal reaches the model with its reason, and input the hook cannot
/// read is refused too.
#[test]
fn claude_hook_refusals_say_why() {
    let hooks = hooks();
    let dir = tempfile::tempdir().expect("tempdir");
    let cwd = dir.path().canonicalize().expect("canonical tempdir");
    let (code, stderr) = run(
        &hooks.bash,
        &bash("roko safety release live-a/cli --reason ok", &cwd),
        &[],
    );
    assert_eq!(code, Some(2));
    assert!(
        stderr.starts_with("BLOCKED: ") && stderr.contains("only a person releases"),
        "{stderr}"
    );
    let (code, stderr) = run(&hooks.bash, &json!("not an object"), &[]);
    assert_eq!(code, Some(2));
    assert!(stderr.starts_with("BLOCKED: "), "{stderr}");
}

/// SR2-06: the MCP hook of a run under a contract, run as Claude Code runs it
/// on the built `roko`, judges a call by the grants file its command names:
/// an implementer may call a `sandboxed` server's read-only, closed-world
/// `search`, the same server's annotated write tool is refused by its tier,
/// and once the file changes every call is refused.
#[test]
fn the_mcp_hook_judges_a_call_by_the_run_s_grants() {
    let config = McpConfig {
        servers: vec![McpServerConfig {
            name: "code".to_string(),
            ..McpServerConfig::default()
        }],
    };
    let tool = |name: &str, read_only: bool| McpToolDef {
        name: name.to_string(),
        description: None,
        input_schema: None,
        annotations: Some(McpToolAnnotations {
            read_only_hint: Some(read_only),
            open_world_hint: Some(false),
            ..McpToolAnnotations::default()
        }),
    };
    let grants = McpToolGrants::from_listing(
        &config,
        &[Some(vec![tool("search", true), tool("write_note", false)])],
    );
    let (path, sha256) = grants.write().expect("write the grants");
    let implementer = AgentContract::load_for_role("implementer").expect("bundled contract");
    let settings = build_settings_json_for_binary_under(
        Path::new(env!("CARGO_BIN_EXE_roko")),
        &implementer,
        Some((&*path, sha256.as_str())),
    );
    let settings: Value = serde_json::from_str(&settings).expect("settings JSON");
    let mcp = settings
        .pointer("/hooks/PreToolUse/2/hooks/0/command")
        .and_then(Value::as_str)
        .expect("the MCP hook's command");
    let dir = tempfile::tempdir().expect("tempdir");
    let cwd = dir.path().canonicalize().expect("canonical tempdir");
    let call = |tool: &str| json!({ "cwd": cwd, "tool_name": tool, "tool_input": {} });

    let (code, stderr) = run(mcp, &call("mcp__code__search"), &[]);
    assert_eq!(code, Some(0), "{stderr}");
    let (code, stderr) = run(mcp, &call("mcp__code__write_note"), &[]);
    assert_eq!(code, Some(2));
    assert!(stderr.contains("tier `sandboxed`"), "{stderr}");
    std::fs::write(&path, b"{}").expect("change the grants");
    let (code, stderr) = run(mcp, &call("mcp__code__search"), &[]);
    assert_eq!(code, Some(2));
    assert!(stderr.contains("changed"), "{stderr}");
}
