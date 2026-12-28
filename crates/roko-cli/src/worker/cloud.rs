//! Cloud execution helpers for `code-implementer`.
//!
//! This module owns the ephemeral clone / branch / commit / push / PR flow
//! used by the deployed code-implementer worker.
//!
//! The GitHub token reaches git only in the environment of the two commands
//! that talk to GitHub, the clone and the push, as an `http.extraheader` for
//! the repository's host ([`git_credential_env`]). It is in no git
//! argument, which `ps` shows, and in no file: the clone's origin is the
//! plain URL, and the agent that then works in the clone finds no credential
//! in it (bug-144e17). The push runs from a bare repository roko makes for
//! it, not in the clone: the agent could write the clone's hooks and its
//! `.git/config` (a proxy, `sslVerify = false`, an `insteadOf`, a credential
//! helper), and none of them may reach the push that carries the credential
//! (gap-46c6b6). The pull request is opened through the GitHub MCP server,
//! which gets the token as its `GITHUB_TOKEN`, in its environment alone
//! ([`github_create_pr`]).
//!
//! A task's params name its work and nothing else (SR2-01): the repository,
//! as a GitHub owner and name, the plan, as a slug, the PR's base, title and
//! body, and the job's GitHub token. The program the PR is opened through and
//! the directories the worker works in come from the worker's own environment
//! ([`CloudSettings`]); a task that names one is refused
//! ([`WORKER_OWNED_PARAMS`]). The owner, name and slug become path segments
//! (the clone is `<workspace_dir>/task-<id>/<repo>`, the plan
//! `<plans>/<slug>`) and a URL, so [`CloudExecution::from_params`] lets
//! through only plain names, and a token of a GitHub token's characters,
//! before anything touches the disk. Each task clones into a directory of
//! its own and removes only that ([`TaskWorkspace`]): the worker runs tasks
//! at once. With no token of its own, a task uses the worker's only when its
//! environment sets one explicitly (`ROKO_WORKER_GITHUB_TOKEN`); never
//! `GITHUB_TOKEN`, which a deploy may forward for other reasons.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Output;

use anyhow::{Context, Result, anyhow, bail};
use roko_agent::mcp::{McpClient, StdioTransport};
use roko_agent::process::apply_credential_scrub;
use roko_core::child_env::CredentialScrub;
use serde_json::json;
use tracing::info;

use crate::graph_execution::batch::{
    BATCH_BRANCH_PREFIX, new_batch_run_id, resolve_worktree_per_task,
};
use crate::graph_execution::plan_runner::run_graph_plan_in_run;
use crate::serve::deploy::CloudExecutionConfig;
use crate::workspace_paths::plans_dir;

/// Where the worker clones a job's repository (default `/tmp/roko-workspace`).
const WORKSPACE_DIR_ENV: &str = "ROKO_WORKER_WORKSPACE_DIR";
/// The command that runs the GitHub MCP server (default `roko-mcp-github`).
const GITHUB_MCP_COMMAND_ENV: &str = "ROKO_WORKER_GITHUB_MCP_COMMAND";
/// The GitHub MCP server's arguments, separated by whitespace.
const GITHUB_MCP_ARGS_ENV: &str = "ROKO_WORKER_GITHUB_MCP_ARGS";
/// The worker's own GitHub token, for a task that carries none.
const GITHUB_TOKEN_ENV: &str = "ROKO_WORKER_GITHUB_TOKEN";

/// What the worker's own environment sets for every cloud task.
#[derive(Clone, PartialEq, Eq)]
pub struct CloudSettings {
    /// The directory the job's clone goes in, as `<workspace_dir>/<repo>`.
    pub workspace_dir: PathBuf,
    /// The command that runs the GitHub MCP server the PR is opened through.
    pub github_mcp_command: String,
    /// That command's arguments.
    pub github_mcp_args: Vec<String>,
    /// The token a task that carries no `github_token` uses; with none, such
    /// a task is refused.
    pub github_token: Option<String>,
}

impl CloudSettings {
    /// The settings in the worker's environment.
    #[must_use]
    pub fn from_env() -> Self {
        let var = |name: &str| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty())
        };
        Self {
            workspace_dir: var(WORKSPACE_DIR_ENV).map_or_else(
                || CloudExecutionConfig::default().workspace_dir,
                PathBuf::from,
            ),
            github_mcp_command: var(GITHUB_MCP_COMMAND_ENV)
                .unwrap_or_else(|| "roko-mcp-github".to_string()),
            github_mcp_args: var(GITHUB_MCP_ARGS_ENV)
                .map(|args| args.split_whitespace().map(str::to_string).collect())
                .unwrap_or_default(),
            github_token: var(GITHUB_TOKEN_ENV),
        }
    }
}

impl std::fmt::Debug for CloudSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudSettings")
            .field("workspace_dir", &self.workspace_dir)
            .field("github_mcp_command", &self.github_mcp_command)
            .field("github_mcp_args", &self.github_mcp_args)
            .field(
                "github_token",
                &self.github_token.as_ref().map(|_| "<withheld>"),
            )
            .finish()
    }
}

/// The task params that once chose a command or a path, each with what sets
/// it now.
///
/// A task that names one is refused: its body could run any program as the
/// worker's user, or point the worker at any directory.
pub const WORKER_OWNED_PARAMS: [(&str, &str); 4] = [
    (
        "github_mcp_command",
        "the worker's ROKO_WORKER_GITHUB_MCP_COMMAND sets it",
    ),
    (
        "github_mcp_args",
        "the worker's ROKO_WORKER_GITHUB_MCP_ARGS sets them",
    ),
    (
        "workspace_dir",
        "the worker's ROKO_WORKER_WORKSPACE_DIR sets it",
    ),
    (
        "plan_dir",
        "the plan is plan_slug's, in the clone's plans directory",
    ),
];

/// The first of [`WORKER_OWNED_PARAMS`] `params` names, with what sets it.
#[must_use]
pub fn worker_owned_param(
    params: &HashMap<String, String>,
) -> Option<(&'static str, &'static str)> {
    WORKER_OWNED_PARAMS
        .into_iter()
        .find(|(name, _)| params.contains_key(*name))
}

/// Cloud execution parameters for a single plan run.
#[derive(Clone, PartialEq, Eq)]
pub struct CloudExecution {
    /// GitHub repository owner.
    pub owner: String,
    /// GitHub repository name.
    pub repo: String,
    /// The job's GitHub token, for the clone and the push.
    pub github_token: String,
    /// Plan slug used for branch naming.
    pub plan_slug: String,
    /// Base branch to target when opening the implementation PR.
    pub base_branch: String,
    /// Human-readable implementation PR title.
    pub pr_title: String,
    /// Human-readable implementation PR body.
    pub pr_body: String,
    /// Command used to spawn the GitHub MCP server.
    pub github_mcp_command: String,
    /// Extra args passed to the GitHub MCP server command.
    pub github_mcp_args: Vec<String>,
}

impl std::fmt::Debug for CloudExecution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudExecution")
            .field("owner", &self.owner)
            .field("repo", &self.repo)
            .field("github_token", &"<withheld>")
            .field("plan_slug", &self.plan_slug)
            .field("base_branch", &self.base_branch)
            .field("pr_title", &self.pr_title)
            .field("pr_body", &self.pr_body)
            .field("github_mcp_command", &self.github_mcp_command)
            .field("github_mcp_args", &self.github_mcp_args)
            .finish()
    }
}

impl CloudExecution {
    /// The execution a task's `params` ask for, with what the worker's own
    /// `settings` set.
    ///
    /// The repository is `github_owner` and `github_repo`, or `repo_url`
    /// (`https://github.com/<owner>/<repo>` or `git@github.com:<owner>/<repo>`),
    /// and the plan `plan_slug`; each must be a plain name
    /// (`[A-Za-z0-9][A-Za-z0-9._-]*`). The token is the task's `github_token`,
    /// a GitHub token's characters ([`token_characters`]), or else the
    /// worker's `ROKO_WORKER_GITHUB_TOKEN`. No error holds a param's value.
    ///
    /// # Errors
    ///
    /// When a param is missing or not a plain name, when the task's token is
    /// not a token's characters, or when the task carries no token and the
    /// worker has none of its own.
    pub fn from_params(params: &HashMap<String, String>, settings: &CloudSettings) -> Result<Self> {
        let (owner, repo) = match (params.get("github_owner"), params.get("github_repo")) {
            (Some(owner), Some(repo)) => {
                plain_name("github_owner", owner)?;
                plain_name("github_repo", repo)?;
                (owner.clone(), repo.clone())
            }
            _ => {
                let url = params.get("repo_url").ok_or_else(|| {
                    anyhow!("missing params: github_owner and github_repo, or repo_url")
                })?;
                let (owner, repo) = parse_owner_repo(url)?;
                plain_name("repo_url's owner", &owner)?;
                plain_name("repo_url's repository", &repo)?;
                (owner, repo)
            }
        };
        let plan_slug = params
            .get("plan_slug")
            .ok_or_else(|| anyhow!("missing param: plan_slug"))?;
        plain_name("plan_slug", plan_slug)?;

        let github_token = match params.get("github_token").filter(|token| !token.is_empty()) {
            Some(token) => {
                token_characters("github_token", token)?;
                token.clone()
            }
            None => {
                let token = settings.github_token.clone().ok_or_else(|| {
                    anyhow!(
                        "missing param: github_token (this worker has no \
                         ROKO_WORKER_GITHUB_TOKEN of its own to use instead)"
                    )
                })?;
                info!(
                    "the task carries no github_token: it uses the worker's ROKO_WORKER_GITHUB_TOKEN"
                );
                token
            }
        };

        let branch = format!("impl/{plan_slug}");
        Ok(Self {
            owner,
            repo,
            github_token,
            plan_slug: plan_slug.clone(),
            base_branch: params
                .get("base_branch")
                .cloned()
                .unwrap_or_else(|| "main".to_string()),
            pr_title: params
                .get("pr_title")
                .cloned()
                .unwrap_or_else(|| format!("Implement {plan_slug}")),
            pr_body: params.get("pr_body").cloned().unwrap_or_else(|| {
                format!("Automated implementation for plan `{plan_slug}`.\n\nBranch: `{branch}`")
            }),
            github_mcp_command: settings.github_mcp_command.clone(),
            github_mcp_args: settings.github_mcp_args.clone(),
        })
    }

    /// Branch name used for implementation work.
    #[must_use]
    pub fn branch_name(&self) -> String {
        format!("impl/{}", self.plan_slug)
    }

    /// The repository's URL, which carries no credential.
    #[must_use]
    pub fn repo_url(&self) -> String {
        format!("https://github.com/{}/{}.git", self.owner, self.repo)
    }
}

/// Whether `name` is a plain name: an ASCII letter or digit, then letters,
/// digits, `.`, `_` or `-` (`^[A-Za-z0-9][A-Za-z0-9._-]*$`). It cannot be
/// `.` or `..` and holds no `/`, so joined to a directory it names a child
/// of that directory.
fn is_plain_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// `value`, a task's `param`, is a plain name ([`is_plain_name`]); the error
/// names the param, not the value.
fn plain_name(param: &str, value: &str) -> Result<()> {
    if is_plain_name(value) {
        return Ok(());
    }
    bail!("{param} must be a plain name: a letter or digit, then letters, digits, '.', '_' or '-'")
}

/// `token`, a task's `param`, is a GitHub token's characters: ASCII letters,
/// digits, `_`, `.` and `-` (`ghp_…`, `github_pat_…`, `ghs_…`, an older
/// `v1.…`). The job's token reaches the PR server through an environment
/// overlay, which reads a `${NAME}` value as the worker's own variable
/// `NAME` ([`github_create_pr`]), so any other token could hand the server
/// another of the worker's secrets. The error names the param, not the
/// value.
fn token_characters(param: &str, token: &str) -> Result<()> {
    let token_char = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-');
    if token.bytes().all(token_char) {
        return Ok(());
    }
    bail!("{param} must be a GitHub token: letters, digits, '_', '.' or '-'")
}

/// The owner and repository `repo_url` names; the error does not repeat it.
fn parse_owner_repo(repo_url: &str) -> Result<(String, String)> {
    let trimmed = repo_url.trim().trim_end_matches(".git");
    if let Some(rest) = trimmed.strip_prefix("https://github.com/") {
        let mut parts = rest.splitn(2, '/');
        let owner = parts.next().unwrap_or_default();
        let repo = parts.next().unwrap_or_default();
        if !owner.is_empty() && !repo.is_empty() {
            return Ok((owner.to_string(), repo.to_string()));
        }
    }
    if let Some(rest) = trimmed.strip_prefix("git@github.com:") {
        let mut parts = rest.splitn(2, '/');
        let owner = parts.next().unwrap_or_default();
        let repo = parts.next().unwrap_or_default();
        if !owner.is_empty() && !repo.is_empty() {
            return Ok((owner.to_string(), repo.to_string()));
        }
    }
    bail!("repo_url must be https://github.com/<owner>/<repo> or git@github.com:<owner>/<repo>");
}

/// The environment that gives one git command `token` for `url`'s host: an
/// `http.<scheme>://<host>/.extraheader` holding it as GitHub's Basic
/// credentials (`x-access-token:<token>`), passed as `GIT_CONFIG_COUNT`
/// config (git 2.31), so that it is in no argument and no file. Nothing for
/// a URL that is not `https://`, or no token.
fn git_credential_env(url: &str, token: &str) -> Vec<(&'static str, String)> {
    use base64::Engine as _;

    let Some(rest) = url.strip_prefix("https://") else {
        return Vec::new();
    };
    let host = rest.split('/').next().unwrap_or_default();
    // A URL that names a user (`user@host`) keeps the header to that host.
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    if token.is_empty() || host.is_empty() {
        return Vec::new();
    }
    let credentials =
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"));
    vec![
        ("GIT_CONFIG_COUNT", "1".to_string()),
        (
            "GIT_CONFIG_KEY_0",
            format!("http.https://{host}/.extraheader"),
        ),
        (
            "GIT_CONFIG_VALUE_0",
            format!("AUTHORIZATION: basic {credentials}"),
        ),
    ]
}

/// The URL the cloud worker clones from, without any credential a caller
/// put in it.
fn without_credentials(url: &str) -> String {
    match url.strip_prefix("https://") {
        Some(rest) => {
            let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
            let host = authority
                .rsplit_once('@')
                .map_or(authority, |(_, host)| host);
            format!("https://{host}/{path}")
        }
        None => url.to_string(),
    }
}

fn scrub_token(text: &str, token: &str) -> String {
    if token.is_empty() {
        return text.to_string();
    }

    text.replace(token, "***")
}

fn git_error(action: &str, output: &Output, token: Option<&str>) -> anyhow::Error {
    let mut message = String::new();
    if !output.stderr.is_empty() {
        message.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    if !output.stdout.is_empty() {
        if !message.is_empty() {
            message.push_str("\n");
        }
        message.push_str(&String::from_utf8_lossy(&output.stdout));
    }
    if message.trim().is_empty() {
        message = format!("git exited with {}", output.status);
    }

    let message = match token {
        Some(token) => scrub_token(&message, token),
        None => message,
    };
    anyhow!("{action} failed: {message}")
}

/// Clone the repository into the target workspace.
pub async fn git_clone(url: &str, workspace: &Path, token: &str) -> Result<()> {
    git_clone_with(url, workspace, token, &[]).await
}

/// [`git_clone`], its git commands run with `env` added.
async fn git_clone_with(
    url: &str,
    workspace: &Path,
    token: &str,
    env: &[(&str, &str)],
) -> Result<()> {
    if let Some(parent) = workspace.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .with_context(|| format!("create {}", parent.display()))?;
    }

    let url = without_credentials(url);
    let output = tokio::process::Command::new("git")
        .args(["clone", "--depth", "1", &url])
        .arg(workspace)
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(env.iter().copied())
        .envs(git_credential_env(&url, token))
        .output()
        .await
        .context("spawn git clone")?;

    if !output.status.success() {
        return Err(git_error("git clone", &output, Some(token)));
    }

    Ok(())
}

/// Branches that must never be pushed to directly from a cloud worker.
const PROTECTED_BRANCHES: &[&str] = &["main", "master", "develop", "release", "production"];

/// Validate that a branch name is safe for cloud worker use.
///
/// Rejects protected branch names and names containing shell-unsafe characters.
/// Cloud workers must always work on `impl/` prefixed branches (#373).
fn validate_worker_branch(branch: &str) -> Result<()> {
    if branch.is_empty() {
        bail!("branch name must not be empty");
    }
    if PROTECTED_BRANCHES.contains(&branch) {
        bail!(
            "refusing to use protected branch '{branch}'; \
             cloud workers must use an impl/ prefixed branch"
        );
    }
    // Reject shell-unsafe characters that could be injected through params.
    if branch
        .chars()
        .any(|c| c.is_control() || matches!(c, ' ' | '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
    {
        bail!("branch name '{branch}' contains unsafe characters");
    }
    Ok(())
}

/// Create and switch to the implementation branch.
///
/// Validates the branch name before creating it (#373).
pub async fn git_checkout_new_branch(workspace: &Path, branch: &str) -> Result<()> {
    validate_worker_branch(branch)?;

    let output = tokio::process::Command::new("git")
        .args(["checkout", "-b", branch])
        .current_dir(workspace)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .await
        .context("spawn git checkout -b")?;

    if !output.status.success() {
        return Err(git_error("git checkout -b", &output, None));
    }

    Ok(())
}

/// Path prefixes that must never be staged by a cloud worker (#373).
///
/// Each entry is checked against every discovered changed path. An entry
/// matches when the path equals it exactly or starts with it (directory
/// prefix). Basename matching is used for dot/secret filenames so that
/// `subdir/.env` is also caught.
const EXCLUDED_PATTERNS: &[&str] = &[".env", "credentials.json", "secrets.json", ".roko/"];

/// Returns true if `path` matches any of the [`EXCLUDED_PATTERNS`].
fn is_excluded(path: &str) -> bool {
    EXCLUDED_PATTERNS.iter().any(|pat| {
        // Exact basename match (e.g. ".env", "credentials.json") or
        // prefix match for directory patterns (e.g. ".roko/").
        let basename = path.rsplit('/').next().unwrap_or(path);
        basename == *pat || path.starts_with(pat)
    })
}

/// A `git` command in `workspace` that never prompts.
///
/// The agent could write `.git/hooks` in the workspace, and roko's commit and
/// push run those hooks, so the command inherits roko's environment minus
/// provider keys, `.env`-loaded names and roko's own credentials
/// ([`CredentialScrub`]). The hooks still run; signing and SSH still work.
fn git_command(workspace: &Path) -> tokio::process::Command {
    let mut git = tokio::process::Command::new("git");
    git.current_dir(workspace).env("GIT_TERMINAL_PROMPT", "0");
    apply_credential_scrub(&mut git, &CredentialScrub::default());
    git
}

/// Default commit author/committer name for a cloud worker's own commits
/// (decision 9305: a neutral default, not tied to a specific domain).
const DEFAULT_WORKER_GIT_AUTHOR_NAME: &str = "roko";
/// Default commit author/committer email: GitHub's own no-reply convention,
/// not roko's former `nunchi.dev` domain (decision 9305).
const DEFAULT_WORKER_GIT_AUTHOR_EMAIL: &str = "roko@users.noreply.github.com";

/// `name`/`email`, when set, override [`DEFAULT_WORKER_GIT_AUTHOR_NAME`] and
/// [`DEFAULT_WORKER_GIT_AUTHOR_EMAIL`] (decision 9305). A pure function of
/// its arguments so the default and override paths are testable without
/// touching the process environment.
fn resolve_worker_git_identity(name: Option<String>, email: Option<String>) -> (String, String) {
    (
        name.unwrap_or_else(|| DEFAULT_WORKER_GIT_AUTHOR_NAME.to_string()),
        email.unwrap_or_else(|| DEFAULT_WORKER_GIT_AUTHOR_EMAIL.to_string()),
    )
}

/// The cloud worker's commit identity: [`DEFAULT_WORKER_GIT_AUTHOR_NAME`] and
/// [`DEFAULT_WORKER_GIT_AUTHOR_EMAIL`], each overridable by its own
/// `ROKO_WORKER_GIT_AUTHOR_*` variable (decision 9305; `env_registry.rs`).
fn worker_git_identity() -> (String, String) {
    resolve_worker_git_identity(
        std::env::var("ROKO_WORKER_GIT_AUTHOR_NAME").ok(),
        std::env::var("ROKO_WORKER_GIT_AUTHOR_EMAIL").ok(),
    )
}

/// Stage and commit the current workspace state.
///
/// Queries `git diff` for exact changed pathspecs and stages only those,
/// skipping any paths that match [`EXCLUDED_PATTERNS`] (#373).
pub async fn git_commit(workspace: &Path, message: &str) -> Result<()> {
    // Collect modified/deleted tracked files.
    let tracked_output = git_command(workspace)
        .args(["diff", "--name-only", "HEAD"])
        .output()
        .await
        .context("spawn git diff --name-only HEAD")?;

    if !tracked_output.status.success() {
        return Err(git_error(
            "git diff --name-only HEAD",
            &tracked_output,
            None,
        ));
    }

    // Collect untracked files (new files not yet known to git).
    let untracked_output = git_command(workspace)
        .args(["ls-files", "--others", "--exclude-standard"])
        .output()
        .await
        .context("spawn git ls-files --others")?;

    if !untracked_output.status.success() {
        return Err(git_error("git ls-files --others", &untracked_output, None));
    }

    let tracked_paths = String::from_utf8_lossy(&tracked_output.stdout);
    let untracked_paths = String::from_utf8_lossy(&untracked_output.stdout);

    let paths: Vec<&str> = tracked_paths
        .lines()
        .chain(untracked_paths.lines())
        .map(str::trim)
        .filter(|p| !p.is_empty() && !is_excluded(p))
        .collect();

    if paths.is_empty() {
        bail!("nothing to commit (working tree clean)");
    }

    // Stage only the exact pathspecs.
    let mut add_args = vec!["add", "--"];
    add_args.extend(paths);

    let add_output = git_command(workspace)
        .args(&add_args)
        .output()
        .await
        .context("spawn git add -- <paths>")?;

    if !add_output.status.success() {
        return Err(git_error("git add -- <paths>", &add_output, None));
    }

    let diff_output = git_command(workspace)
        .args(["diff", "--cached", "--quiet"])
        .output()
        .await
        .context("spawn git diff --cached")?;

    if diff_output.status.success() {
        bail!("nothing to commit (working tree clean)");
    }

    let (author_name, author_email) = worker_git_identity();
    let output = git_command(workspace)
        .args(["commit", "-m", message])
        .env("GIT_AUTHOR_NAME", &author_name)
        .env("GIT_AUTHOR_EMAIL", &author_email)
        .env("GIT_COMMITTER_NAME", &author_name)
        .env("GIT_COMMITTER_EMAIL", &author_email)
        .output()
        .await
        .context("spawn git commit")?;

    if !output.status.success() {
        return Err(git_error("git commit", &output, None));
    }

    Ok(())
}

/// Take the run's `batch` branch onto the job branch, which a fast-forward
/// does: the batch started at the job branch's tip (backlog 3113). A batch
/// with no change has nothing to push, and one that changes a path a cloud
/// worker never stages ([`EXCLUDED_PATTERNS`], #373) is refused.
pub async fn git_take_batch(workspace: &Path, batch: &str) -> Result<()> {
    let changed = git_command(workspace)
        .args(["diff", "--name-only", "HEAD", batch, "--"])
        .output()
        .await
        .context("spawn git diff --name-only HEAD <batch>")?;
    if !changed.status.success() {
        return Err(git_error(
            "git diff --name-only HEAD <batch>",
            &changed,
            None,
        ));
    }
    let changed = String::from_utf8_lossy(&changed.stdout);
    let paths: Vec<&str> = changed
        .lines()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .collect();
    if paths.is_empty() {
        bail!("nothing to commit (the run's batch branch {batch} holds no change)");
    }
    let excluded: Vec<&str> = paths.into_iter().filter(|path| is_excluded(path)).collect();
    if !excluded.is_empty() {
        bail!(
            "the run's batch branch {batch} changes paths a cloud worker never pushes: {}",
            excluded.join(", ")
        );
    }

    let output = git_command(workspace)
        .args(["merge", "--ff-only", batch])
        .output()
        .await
        .context("spawn git merge --ff-only <batch>")?;
    if !output.status.success() {
        return Err(git_error("git merge --ff-only <batch>", &output, None));
    }
    Ok(())
}

/// Push the implementation branch to the repository at `url`.
///
/// Validates the branch name before pushing (#373). Protected branches
/// (main, master, etc.) are rejected to prevent accidental force-push
/// from cloud workers. The push goes to `url`, the job's repository, rather
/// than to the clone's `origin`, which the agent that worked in the clone
/// could have changed; the credential is scoped to `url`'s host.
///
/// The push reads none of the clone's own git config, which the agent could
/// also write: a proxy, `sslVerify = false`, a CA file, an `insteadOf`, a
/// credential helper or a hook path there would reach the authenticated
/// push (gap-46c6b6). So the branch is first fetched, with no credential,
/// into a bare repository roko makes outside the clone, and pushed from
/// there ([`PushRepository`]).
pub async fn git_push(workspace: &Path, url: &str, branch: &str, token: &str) -> Result<()> {
    git_push_with(workspace, url, branch, token, &[]).await
}

/// [`git_push`], its git commands run with `env` added after roko's own
/// (a test points `GIT_CONFIG_GLOBAL` at a config of its own).
async fn git_push_with(
    workspace: &Path,
    url: &str,
    branch: &str,
    token: &str,
    env: &[(&str, &str)],
) -> Result<()> {
    validate_worker_branch(branch)?;
    let url = without_credentials(url);
    let pusher = PushRepository::create(env).await?;
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    // The clone is shallow (`git_clone`), so the branch's history ends at a
    // commit whose parents only the remote has: `--update-shallow` takes it.
    let fetched = pusher
        .git()
        .args(["fetch", "--quiet", "--no-tags", "--update-shallow"])
        .arg(workspace)
        .arg(&refspec)
        .output()
        .await
        .context("spawn git fetch from the clone")?;
    if !fetched.status.success() {
        return Err(git_error("git fetch from the clone", &fetched, None));
    }
    let output = pusher
        .git()
        .envs(git_credential_env(&url, token))
        .args(["push", url.as_str(), refspec.as_str()])
        .output()
        .await
        .context("spawn git push")?;

    if !output.status.success() {
        return Err(git_error("git push", &output, Some(token)));
    }

    Ok(())
}

/// The bare repository a push runs from: made by `git init` with no
/// template, in a temporary directory outside the clone, removed when this
/// drops. Its git commands read no system config (`GIT_CONFIG_NOSYSTEM`)
/// and an empty global one (`GIT_CONFIG_GLOBAL`), so the only config they
/// see is the one `git init` wrote: no hooks, proxy, URL rewrite or
/// credential helper that anyone else chose.
struct PushRepository {
    dir: tempfile::TempDir,
    /// Roko's environment for the repository's git commands, then the
    /// caller's additions.
    env: Vec<(String, String)>,
}

impl PushRepository {
    async fn create(extra_env: &[(&str, &str)]) -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("roko-push-")
            .tempdir()
            .context("create the push repository's directory")?;
        let global = dir.path().join("gitconfig");
        tokio::fs::write(&global, "")
            .await
            .context("write the push repository's empty global config")?;
        let mut env = vec![
            ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
            (
                "GIT_CONFIG_GLOBAL".to_string(),
                global.display().to_string(),
            ),
        ];
        env.extend(
            extra_env
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string())),
        );
        let pusher = Self { dir, env };
        let output = pusher
            .command()
            .args(["init", "--quiet", "--bare", "--template="])
            .arg(pusher.git_dir())
            .output()
            .await
            .context("spawn git init for the push repository")?;
        if !output.status.success() {
            return Err(git_error("git init of the push repository", &output, None));
        }
        Ok(pusher)
    }

    fn git_dir(&self) -> PathBuf {
        self.dir.path().join("push.git")
    }

    /// A git command in the repository's directory, with its environment.
    fn command(&self) -> tokio::process::Command {
        let mut git = git_command(self.dir.path());
        git.envs(self.env.iter().map(|(name, value)| (name, value)));
        git
    }

    /// A git command on the bare repository.
    fn git(&self) -> tokio::process::Command {
        let mut git = self.command();
        git.arg("--git-dir").arg(self.git_dir());
        git
    }
}

/// Where one cloud task works: a directory of its own under the worker's
/// workspace root, `<root>/task-<id>`, with the job's clone in it as
/// `<root>/task-<id>/<repo>`. The worker runs tasks at once, so two for the
/// same repository must never share a clone: each starts in a new directory
/// and removes only its own when it ends, the plan run's worktrees with it
/// (they live in the clone's `.roko/worktrees/`).
struct TaskWorkspace {
    /// The task's own directory, which it removes when it ends.
    dir: PathBuf,
    /// The job's clone, in [`Self::dir`], named as the repository is.
    clone: PathBuf,
}

impl TaskWorkspace {
    /// A new task's directory under `root`, for a clone of `repo`, a plain
    /// name ([`CloudExecution::from_params`]). Nothing is created yet: the
    /// clone creates it.
    fn new(root: &Path, repo: &str) -> Self {
        let dir = root.join(format!("task-{}", uuid::Uuid::new_v4().as_simple()));
        let clone = dir.join(repo);
        Self { dir, clone }
    }

    /// Remove the task's directory and everything in it.
    async fn remove(&self) -> Result<()> {
        git_cleanup(&self.dir).await
    }
}

/// Remove the workspace directory after execution.
pub async fn git_cleanup(workspace: &Path) -> Result<()> {
    match tokio::fs::remove_dir_all(workspace).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("remove {}", workspace.display())),
    }
}

/// The variable the GitHub MCP server reads its token from
/// (`roko-mcp-github`'s `GitHubClient::from_env`).
const GITHUB_MCP_TOKEN_ENV: &str = "GITHUB_TOKEN";

/// Call the GitHub MCP `github.create_pr` tool.
///
/// The server gets the job's token as its `GITHUB_TOKEN`, in its environment
/// and nowhere else (bug-444a34): an MCP server's spawn strips every
/// credential it would inherit from the worker, a `GITHUB_TOKEN` included,
/// and keeps what its overlay sets; an argument would show the token to
/// `ps`. An error the server sends back reaches the task's result with the
/// token masked, as a git error does.
pub async fn github_create_pr(workspace: &Path, execution: &CloudExecution) -> Result<String> {
    let token = execution.github_token.as_str();
    let failed = |action: &str, error: &dyn std::fmt::Display| {
        anyhow!("{action}: {}", scrub_token(&error.to_string(), token))
    };
    let env = HashMap::from([(GITHUB_MCP_TOKEN_ENV.to_string(), token.to_string())]);
    let transport = StdioTransport::spawn_with_env(
        &execution.github_mcp_command,
        &execution.github_mcp_args,
        &env,
    )
    .map_err(|err| failed("spawn GitHub MCP server", &err))?;
    let client = McpClient::new(transport);
    client
        .initialize()
        .await
        .map_err(|err| failed("initialize GitHub MCP server", &err))?;

    let response = client
        .call_tool(
            "github.create_pr",
            json!({
                "owner": execution.owner,
                "repo": execution.repo,
                "title": execution.pr_title,
                "body": execution.pr_body,
                "head": execution.branch_name(),
                "base": execution.base_branch,
            }),
        )
        .await
        .map_err(|err| failed("github.create_pr call failed", &err))?;

    let text = response
        .content
        .iter()
        .find_map(|content| content.text.clone())
        .ok_or_else(|| anyhow!("github.create_pr returned no text content"))?;

    tokio::fs::write(
        roko_fs::RokoLayout::for_project(&workspace).implementation_pr_path(),
        &text,
    )
    .await
    .ok();

    Ok(text)
}

/// Execute the cloud code-implementer flow end-to-end, in a clone in a
/// directory of the task's own under `workspace_root` ([`TaskWorkspace`]),
/// which it removes when it ends.
///
/// # Errors
///
/// When a git step, the plan run or the pull request fails.
pub async fn run_code_implementer_cloud(
    execution: CloudExecution,
    workspace_root: &Path,
) -> Result<super::handler::TaskResult> {
    let started = std::time::Instant::now();
    // The repository is a plain name (`CloudExecution::from_params`), so the
    // clone is in the task's own directory, which the cleanup removes.
    let task = TaskWorkspace::new(workspace_root, &execution.repo);
    let workspace = task.clone.clone();

    let result = async {
        git_clone(&execution.repo_url(), &workspace, &execution.github_token).await?;
        git_checkout_new_branch(&workspace, &execution.branch_name()).await?;
        // The clone's own plans directory: `plans/`, or `.roko/plans/`.
        let plan_dir = plans_dir(&workspace).join(&execution.plan_slug);

        // Gate verdicts come from the run's own hub, tapped before it starts.
        let state_hub = crate::state_hub::shared_state_hub();
        let gates = crate::graph_execution::EventTap::spawn(
            &state_hub,
            Vec::new(),
            |verdicts: &mut Vec<(String, bool)>, tapped| {
                if let crate::graph_execution::Tapped::Event(envelope) = tapped
                    && let roko_core::DashboardEvent::GateResult { gate, passed, .. } =
                        &envelope.payload
                {
                    verdicts.push((gate.clone(), *passed));
                }
            },
        );
        // The fresh clone is the top level of a checkout with a commit, so
        // `[runner] worktree_per_task` decides, as for `roko plan run`
        // (backlog 3113). An isolated run delivers into its batch branch,
        // which the job branch then takes.
        let isolated = resolve_worktree_per_task(None, &workspace);
        let run_id = new_batch_run_id();
        let params = crate::graph_execution::GraphPlanRunParams {
            worktrees: if isolated {
                crate::graph_execution::WorktreeMode::PerTask {
                    asked_by_flag: false,
                }
            } else {
                crate::graph_execution::WorktreeMode::Shared
            },
            state_hub: Some(state_hub),
            ..crate::graph_execution::GraphPlanRunParams::new(plan_dir.clone(), workspace.clone())
        };
        let exit_code = run_graph_plan_in_run(params, Some(run_id.clone())).await?;
        let success = exit_code == crate::exit_codes::EXIT_SUCCESS;
        let gate_verdicts = gates.finish().await?;

        if success {
            if isolated {
                // The run's batch is named from its plans (gap-b67fdd): its
                // checkpoints say which branch it is.
                let batch = crate::graph_checkpoint::recorded_run_batch_branch(&workspace, &run_id)
                    .unwrap_or_else(|| format!("{BATCH_BRANCH_PREFIX}{run_id}"));
                git_take_batch(&workspace, &batch).await?;
            } else {
                let commit_message = format!("plan: {}", execution.plan_slug);
                git_commit(&workspace, &commit_message).await?;
            }
            git_push(
                &workspace,
                &execution.repo_url(),
                &execution.branch_name(),
                &execution.github_token,
            )
            .await?;
            github_create_pr(&workspace, &execution).await?;
        }

        Ok(super::handler::TaskResult {
            success,
            episode_id: None,
            gate_verdicts,
            error: None,
            duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }
    .await;

    task.remove().await.ok();

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_execution_branch_name_is_prefixed() {
        let execution = CloudExecution {
            owner: "nunchi".into(),
            repo: "roko".into(),
            github_token: "token".into(),
            plan_slug: "p07-autofix".into(),
            base_branch: "main".into(),
            pr_title: "title".into(),
            pr_body: "body".into(),
            github_mcp_command: "roko-mcp-github".into(),
            github_mcp_args: Vec::new(),
        };
        assert_eq!(execution.branch_name(), "impl/p07-autofix");
        assert_eq!(execution.repo_url(), "https://github.com/nunchi/roko.git");
        assert_eq!(
            without_credentials("https://x-access-token:token@github.com/nunchi/roko.git"),
            "https://github.com/nunchi/roko.git"
        );
    }

    /// Decision 9305: a neutral default identity (no `nunchi` domain), each
    /// half overridable on its own.
    #[test]
    fn worker_git_identity_defaults_are_neutral_and_overridable() {
        assert_eq!(
            resolve_worker_git_identity(None, None),
            (
                DEFAULT_WORKER_GIT_AUTHOR_NAME.to_string(),
                DEFAULT_WORKER_GIT_AUTHOR_EMAIL.to_string()
            )
        );
        assert!(!DEFAULT_WORKER_GIT_AUTHOR_EMAIL.contains("nunchi"));
        assert_eq!(
            resolve_worker_git_identity(Some("ci-bot".into()), None),
            (
                "ci-bot".to_string(),
                DEFAULT_WORKER_GIT_AUTHOR_EMAIL.to_string()
            )
        );
        assert_eq!(
            resolve_worker_git_identity(None, Some("ci@example.com".into())),
            (
                DEFAULT_WORKER_GIT_AUTHOR_NAME.to_string(),
                "ci@example.com".to_string()
            )
        );
    }

    #[test]
    fn parse_https_repo_url() {
        let (owner, repo) = parse_owner_repo("https://github.com/nunchi/roko.git").unwrap();
        assert_eq!(owner, "nunchi");
        assert_eq!(repo, "roko");
    }

    fn settings() -> CloudSettings {
        CloudSettings {
            workspace_dir: PathBuf::from("/srv/jobs"),
            github_mcp_command: "roko-mcp-github".to_string(),
            github_mcp_args: Vec::new(),
            github_token: None,
        }
    }

    fn task_params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect()
    }

    fn valid_task() -> HashMap<String, String> {
        task_params(&[
            ("github_owner", "acme"),
            ("github_repo", "widget"),
            ("github_token", "ghs_job-token"),
            ("plan_slug", "p07-autofix"),
        ])
    }

    /// SR2-01: a task names its repository by a GitHub owner and name, and its
    /// plan by a slug, each `[A-Za-z0-9][A-Za-z0-9._-]*` (so never `.` or
    /// `..`), because they become path segments and a URL. Anything else, a
    /// path above all, is refused while the task is parsed, before any
    /// filesystem call; the refusal names the param, not its value.
    #[test]
    fn a_task_names_its_repository_and_plan_by_name_only() {
        let execution = CloudExecution::from_params(&valid_task(), &settings()).expect("valid");
        assert_eq!(execution.repo_url(), "https://github.com/acme/widget.git");
        assert_eq!(execution.branch_name(), "impl/p07-autofix");
        for name in ["widget.js", "my_repo-2", "A1", "x"] {
            let mut params = valid_task();
            params.insert("github_repo".to_string(), name.to_string());
            assert!(
                CloudExecution::from_params(&params, &settings()).is_ok(),
                "{name}"
            );
        }

        for (param, value) in [
            ("github_repo", "/tmp/x"),
            ("github_repo", ".."),
            ("github_repo", "."),
            ("github_repo", "a/b"),
            ("github_repo", ""),
            ("github_repo", "-x"),
            ("github_repo", "x y"),
            ("github_owner", "/home/app"),
            ("github_owner", ".."),
            ("plan_slug", "../../etc"),
            ("plan_slug", "a/b"),
            ("plan_slug", ""),
        ] {
            let mut params = valid_task();
            params.insert(param.to_string(), value.to_string());
            let error = CloudExecution::from_params(&params, &settings())
                .expect_err(value)
                .to_string();
            assert!(error.contains(param), "{param} = {value:?}: {error}");
            if value.len() > 2 {
                assert!(!error.contains(value), "{param} = {value:?}: {error}");
            }
        }
    }

    /// The same rule holds for a repository given as `repo_url`.
    #[test]
    fn a_repository_url_names_a_github_owner_and_name() {
        let with_url = |url: &str| {
            task_params(&[
                ("repo_url", url),
                ("github_token", "ghs_job-token"),
                ("plan_slug", "p07-autofix"),
            ])
        };
        for url in [
            "https://github.com/acme/widget",
            "https://github.com/acme/widget.git",
            "git@github.com:acme/widget.git",
        ] {
            let execution = CloudExecution::from_params(&with_url(url), &settings()).expect(url);
            assert_eq!(
                (execution.owner.as_str(), execution.repo.as_str()),
                ("acme", "widget"),
                "{url}"
            );
        }
        for url in [
            "https://github.com/acme//tmp/x",
            "https://github.com/acme/widget/extra",
            "https://github.com/../widget",
            "https://gitlab.com/acme/widget",
            "/tmp/x",
        ] {
            assert!(
                CloudExecution::from_params(&with_url(url), &settings()).is_err(),
                "{url}"
            );
        }
    }

    /// SR2-01: a task with no `github_token` uses the worker's own token
    /// only when the worker's environment sets one
    /// (`ROKO_WORKER_GITHUB_TOKEN`); the task's own token wins.
    #[test]
    fn the_worker_s_own_github_token_is_used_only_when_configured() {
        let mut without = valid_task();
        without.remove("github_token");
        let error = CloudExecution::from_params(&without, &settings())
            .expect_err("no token")
            .to_string();
        assert!(
            error.contains("github_token") && error.contains("ROKO_WORKER_GITHUB_TOKEN"),
            "{error}"
        );

        let own = CloudSettings {
            github_token: Some("ghs_worker-own".to_string()),
            ..settings()
        };
        let execution = CloudExecution::from_params(&without, &own).expect("the worker's own");
        assert_eq!(execution.github_token, "ghs_worker-own");
        let execution = CloudExecution::from_params(&valid_task(), &own).expect("the task's own");
        assert_eq!(execution.github_token, "ghs_job-token");
    }

    /// SR2-01: the command the PR is opened through is the worker's own.
    #[test]
    fn the_github_mcp_command_is_the_worker_s_own() {
        let custom = CloudSettings {
            github_mcp_command: "/opt/github-mcp".to_string(),
            github_mcp_args: vec!["--stdio".to_string()],
            ..settings()
        };
        let execution = CloudExecution::from_params(&valid_task(), &custom).expect("valid");
        assert_eq!(execution.github_mcp_command, "/opt/github-mcp");
        assert_eq!(execution.github_mcp_args, ["--stdio"]);
    }

    /// No `Debug` of a task or of the worker's settings shows a token.
    #[test]
    fn debug_output_withholds_the_tokens() {
        let own = CloudSettings {
            github_token: Some("ghs_worker-own".to_string()),
            ..settings()
        };
        let execution = CloudExecution::from_params(&valid_task(), &own).expect("valid");
        let shown = format!("{execution:?} {own:?}");
        assert!(
            !shown.contains("ghs_job-token") && !shown.contains("ghs_worker-own"),
            "{shown}"
        );
    }

    /// bug-444a34: the job's GitHub token reaches the PR server through an
    /// environment overlay, which reads a `${NAME}` value as roko's own
    /// variable `NAME`. A token is a GitHub token's characters only, so a
    /// task cannot hand the server another of the worker's variables; the
    /// refusal names the param, not the value.
    #[test]
    fn a_github_token_with_other_characters_is_refused() {
        for token in [
            "ghp_notReal0123",
            "github_pat_11notReal_0123",
            "ghs_job-token",
            "v1.0123abcdef",
        ] {
            let mut params = valid_task();
            params.insert("github_token".to_string(), token.to_string());
            assert!(
                CloudExecution::from_params(&params, &settings()).is_ok(),
                "{token}"
            );
        }
        for token in [
            "${ANTHROPIC_API_KEY}",
            "ghs_a b",
            "ghs_a\nb",
            "ghs_a:b@evil.example",
        ] {
            let mut params = valid_task();
            params.insert("github_token".to_string(), token.to_string());
            let error = CloudExecution::from_params(&params, &settings())
                .expect_err(token)
                .to_string();
            assert!(error.contains("github_token"), "{token:?}: {error}");
            assert!(!error.contains(token), "{token:?}: {error}");
        }
    }

    /// Two tasks for the same repository, which the worker may run at once,
    /// clone into directories of their own, and one's cleanup leaves the
    /// other's clone alone. They once shared `<root>/<repo>`, which a task
    /// removed when it started and again when it ended.
    #[tokio::test]
    async fn two_tasks_for_one_repository_keep_their_own_clones() {
        let root = tempfile::tempdir().expect("tempdir");
        let first = TaskWorkspace::new(root.path(), "widget");
        let second = TaskWorkspace::new(root.path(), "widget");
        assert_ne!(
            first.clone, second.clone,
            "both tasks clone into one directory"
        );
        for task in [&first, &second] {
            assert!(
                task.clone.starts_with(&task.dir),
                "{}",
                task.clone.display()
            );
            assert_eq!(task.dir.parent(), Some(root.path()));
            assert_eq!(task.clone.file_name(), Some(std::ffi::OsStr::new("widget")));
            std::fs::create_dir_all(&task.clone).expect("clone dir");
            std::fs::write(task.clone.join("README.md"), "widget\n").expect("clone file");
        }

        second.remove().await.expect("the second task's cleanup");
        assert!(
            first.clone.join("README.md").exists(),
            "the second task's cleanup removed the first task's clone"
        );
        assert!(!second.dir.exists());
        first.remove().await.expect("the first task's cleanup");
        assert_eq!(
            std::fs::read_dir(root.path()).expect("root").count(),
            0,
            "a task leaves nothing behind"
        );
    }

    /// A stand-in GitHub MCP server: it writes its environment and its
    /// arguments beside itself, answers `initialize`, and answers the
    /// `github.create_pr` call with a pull request's URL, or, run with
    /// `--fail`, with an error that repeats its `GITHUB_TOKEN`.
    #[cfg(unix)]
    const STAND_IN_GITHUB_MCP: &str = r##"#!/bin/sh
here=$(dirname "$0")
env > "$here/env.txt"
printf '%s\n' "$@" > "$here/argv.txt"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{}}' ;;
    *'"method":"tools/call"'*)
      if [ "$1" = "--fail" ]; then
        printf '{"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"GitHub refused %s"}}\n' "$GITHUB_TOKEN"
      else
        printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"https://github.com/acme/widget/pull/7"}]}}'
      fi ;;
  esac
done
"##;

    /// bug-444a34: the GitHub MCP server the pull request is opened through
    /// gets the job's token as the `GITHUB_TOKEN` it reads, and no other
    /// credential: the credential scrub strips every one the worker's
    /// environment holds, `GITHUB_TOKEN` included. The token is in none of
    /// the server's arguments, which `ps` shows, and an error the server
    /// sends back reaches the task's result without it.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_pr_server_gets_the_job_s_token() {
        use std::os::unix::fs::PermissionsExt as _;

        const TOKEN: &str = "ghs_prserverjobtoken0444a34";
        let dir = tempfile::tempdir().expect("tempdir");
        let server = dir.path().join("github-mcp");
        std::fs::write(&server, STAND_IN_GITHUB_MCP).expect("server");
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755))
            .expect("server mode");
        let workspace = dir.path().join("clone");
        std::fs::create_dir(&workspace).expect("clone dir");
        let execution = |args: &[&str]| CloudExecution {
            owner: "acme".into(),
            repo: "widget".into(),
            github_token: TOKEN.into(),
            plan_slug: "ship-it".into(),
            base_branch: "main".into(),
            pr_title: "Implement ship-it".into(),
            pr_body: "body".into(),
            github_mcp_command: server.display().to_string(),
            github_mcp_args: args.iter().map(|arg| (*arg).to_string()).collect(),
        };

        let pr = github_create_pr(&workspace, &execution(&["--stdio"]))
            .await
            .expect("the pull request");
        assert_eq!(pr, "https://github.com/acme/widget/pull/7");
        let env = std::fs::read_to_string(dir.path().join("env.txt")).expect("server env");
        let vars: Vec<(&str, &str)> = env
            .lines()
            .filter_map(|line| line.split_once('='))
            .filter(|(name, _)| {
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            })
            .collect();
        assert!(
            vars.contains(&("GITHUB_TOKEN", TOKEN)),
            "the server got no GITHUB_TOKEN of the job's"
        );
        let credentials: Vec<&str> = vars
            .iter()
            .map(|(name, _)| *name)
            .filter(|name| roko_core::child_env::is_secret_env_name(name))
            .collect();
        assert_eq!(credentials, ["GITHUB_TOKEN"], "the server's credentials");
        let argv = std::fs::read_to_string(dir.path().join("argv.txt")).expect("server argv");
        assert_eq!(argv, "--stdio\n");

        let error = github_create_pr(&workspace, &execution(&["--fail"]))
            .await
            .expect_err("the server refused")
            .to_string();
        assert!(error.contains("GitHub refused ***"), "{error}");
        assert!(!error.contains(TOKEN), "{error}");
    }

    // ── #373 git safety tests ─────────────────────────────────────────

    #[test]
    fn validate_worker_branch_rejects_protected() {
        for branch in PROTECTED_BRANCHES {
            let err = validate_worker_branch(branch);
            assert!(err.is_err(), "should reject protected branch: {branch}");
            let msg = err.unwrap_err().to_string();
            assert!(
                msg.contains("protected"),
                "error should mention 'protected': {msg}"
            );
        }
    }

    #[test]
    fn validate_worker_branch_accepts_impl_prefix() {
        assert!(validate_worker_branch("impl/p07-autofix").is_ok());
        assert!(validate_worker_branch("impl/feature-xyz").is_ok());
        assert!(validate_worker_branch("feature/my-branch").is_ok());
    }

    #[test]
    fn validate_worker_branch_rejects_empty() {
        assert!(validate_worker_branch("").is_err());
    }

    #[test]
    fn validate_worker_branch_rejects_unsafe_chars() {
        assert!(validate_worker_branch("branch name").is_err());
        assert!(validate_worker_branch("branch~1").is_err());
        assert!(validate_worker_branch("branch^2").is_err());
        assert!(validate_worker_branch("branch:ref").is_err());
        assert!(validate_worker_branch("branch?glob").is_err());
        assert!(validate_worker_branch("branch*star").is_err());
        assert!(validate_worker_branch("branch[0]").is_err());
        assert!(validate_worker_branch("branch\\escape").is_err());
    }

    #[test]
    fn is_excluded_matches_sensitive_paths() {
        // Exact basename matches.
        assert!(is_excluded(".env"));
        assert!(is_excluded("subdir/.env"));
        assert!(is_excluded("credentials.json"));
        assert!(is_excluded("deep/nested/secrets.json"));

        // Directory prefix match -- entire .roko/ tree is excluded (#373).
        assert!(is_excluded(".roko/state/graph/checkpoint.json"));
        assert!(is_excluded(".roko/state/state-snapshot.json"));
        assert!(is_excluded(".roko/episodes.jsonl"));
        assert!(is_excluded(".roko/engrams.jsonl"));

        // Safe paths must not be excluded.
        assert!(!is_excluded("src/main.rs"));
        assert!(!is_excluded("Cargo.toml"));
        assert!(!is_excluded("plans/p07/tasks.toml"));
        assert!(!is_excluded("crates/roko-core/src/lib.rs"));
    }

    /// bug-144e17: the GitHub token reaches no git command's arguments and
    /// no file in the clone. The clone keeps the plain URL as its origin, and
    /// the push goes to that origin. git's own trace of every command it ran
    /// is the record of their arguments; the test's global git config sends
    /// the repository's https URL, with or without a token in it, to a local
    /// bare repository.
    /// Runs the test's own git in `cwd` (an operator identity, no signing,
    /// no system config) and returns its trimmed output.
    fn git(cwd: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .current_dir(cwd)
            .args([
                "-c",
                "user.name=Operator",
                "-c",
                "user.email=op@example.test",
            ])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// A bare repository `<root>/<name>` holding one commit, `base`.
    fn seeded_bare_repository(root: &Path, name: &str) -> PathBuf {
        let seed = root.join(format!("{name}-seed"));
        std::fs::create_dir(&seed).expect("seed dir");
        git(&seed, &["init", "--quiet"]);
        std::fs::write(seed.join("README.md"), "widget\n").expect("readme");
        git(&seed, &["add", "README.md"]);
        git(&seed, &["commit", "--quiet", "-m", "base"]);
        let seed_name = format!("{name}-seed");
        git(root, &["clone", "--quiet", "--bare", &seed_name, name]);
        root.join(name)
    }

    #[tokio::test]
    async fn the_github_token_stays_out_of_git_arguments_and_the_clone() {
        const TOKEN: &str = "ghs_cloudworkertoken4242";
        const URL: &str = "https://github.com/acme/widget.git";
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let bare = seeded_bare_repository(root, "widget.git");

        let global = root.join("gitconfig");
        std::fs::write(
            &global,
            format!(
                "[url \"file://{}\"]\n\tinsteadOf = {URL}\n\tinsteadOf = \
                 https://x-access-token:{TOKEN}@github.com/acme/widget.git\n",
                bare.display()
            ),
        )
        .expect("global config");
        let trace = root.join("trace.log");
        let (global, trace_path) = (global.display().to_string(), trace.display().to_string());
        let env = [
            ("GIT_CONFIG_GLOBAL", global.as_str()),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_TRACE", trace_path.as_str()),
        ];

        let workspace = root.join("jobs").join("widget");
        git_clone_with(URL, &workspace, TOKEN, &env)
            .await
            .expect("clone");
        let config =
            std::fs::read_to_string(workspace.join(".git").join("config")).expect("config");
        assert!(
            !config.contains(TOKEN),
            "the clone stores the token:\n{config}"
        );
        assert_eq!(
            git(&workspace, &["config", "--get", "remote.origin.url"]),
            URL
        );

        git(&workspace, &["checkout", "--quiet", "-b", "impl/job"]);
        std::fs::write(workspace.join("src.txt"), "work\n").expect("work");
        git(&workspace, &["add", "src.txt"]);
        git(&workspace, &["commit", "--quiet", "-m", "work"]);
        git_push_with(&workspace, URL, "impl/job", TOKEN, &env)
            .await
            .expect("push");
        assert_eq!(
            git(&bare, &["rev-parse", "impl/job"]),
            git(&workspace, &["rev-parse", "HEAD"]),
            "the push reached the origin"
        );

        let traced = std::fs::read_to_string(&trace).expect("git trace");
        assert!(
            traced.contains("clone") && traced.contains("push"),
            "{traced}"
        );
        assert!(
            !traced.contains(TOKEN),
            "a git command took the token:\n{traced}"
        );
        let config =
            std::fs::read_to_string(workspace.join(".git").join("config")).expect("config");
        assert!(
            !config.contains(TOKEN),
            "the push stored the token:\n{config}"
        );
    }

    /// gap-46c6b6: the authenticated push reads none of the clone's own git
    /// config, which the agent that worked in the clone could write. Here the
    /// clone's `.git/config` sends the job's URL elsewhere with an `insteadOf`
    /// (a proxy or `sslVerify = false` would be read the same way), runs a
    /// credential helper and adds a hook path; the push still reaches the
    /// job's repository, and none of them is used.
    #[tokio::test]
    async fn the_push_ignores_the_clone_s_own_git_config() {
        const TOKEN: &str = "ghs_cloudworkertoken4242";
        const URL: &str = "https://github.com/acme/widget.git";
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let job_repository = seeded_bare_repository(root, "widget.git");
        let agents_repository = seeded_bare_repository(root, "elsewhere.git");
        // The test's own config sends github.com/acme/ to local repositories.
        let global = root.join("gitconfig");
        std::fs::write(
            &global,
            format!(
                "[url \"file://{}/\"]\n\tinsteadOf = https://github.com/acme/\n",
                root.display()
            ),
        )
        .expect("global config");
        let global = global.display().to_string();
        let env = [
            ("GIT_CONFIG_GLOBAL", global.as_str()),
            ("GIT_CONFIG_NOSYSTEM", "1"),
        ];
        let workspace = root.join("jobs").join("widget");
        git_clone_with(URL, &workspace, TOKEN, &env)
            .await
            .expect("clone");
        git(&workspace, &["checkout", "--quiet", "-b", "impl/job"]);
        std::fs::write(workspace.join("src.txt"), "work\n").expect("work");
        git(&workspace, &["add", "src.txt"]);
        git(&workspace, &["commit", "--quiet", "-m", "work"]);

        // What the agent writes into the clone's config: a longer insteadOf
        // for the job's URL, which git prefers, a credential helper and hooks.
        let helper_ran = root.join("helper-ran");
        let hooks = workspace.join("agent-hooks");
        std::fs::create_dir(&hooks).expect("hooks dir");
        let hook = hooks.join("pre-push");
        std::fs::write(
            &hook,
            format!("#!/bin/sh\ntouch '{}'\n", helper_ran.display()),
        )
        .expect("hook");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))
                .expect("hook mode");
        }
        let config = workspace.join(".git").join("config");
        let mut agents = std::fs::read_to_string(&config).expect("clone config");
        agents.push_str(&format!(
            "[url \"file://{elsewhere}\"]\n\tinsteadOf = {URL}\n\
             [credential]\n\thelper = \"!touch '{ran}'\"\n\
             [core]\n\thooksPath = {hooks}\n\
             [http]\n\tproxy = http://127.0.0.1:9\n\tsslVerify = false\n",
            elsewhere = agents_repository.display(),
            ran = helper_ran.display(),
            hooks = hooks.display(),
        ));
        std::fs::write(&config, agents).expect("agent's config");

        git_push_with(&workspace, URL, "impl/job", TOKEN, &env)
            .await
            .expect("push");

        assert_eq!(
            git(&job_repository, &["rev-parse", "impl/job"]),
            git(&workspace, &["rev-parse", "HEAD"]),
            "the push reached the job's repository"
        );
        assert_eq!(
            git(&agents_repository, &["branch", "--list", "impl/job"]),
            "",
            "the push went where the clone's config sent it"
        );
        assert!(
            !helper_ran.exists(),
            "the clone's credential helper or hook ran"
        );
    }

    /// bug-144e17: the credential git gets for an https URL is a header
    /// for that URL's host alone, holding the token as GitHub's Basic
    /// credentials; a URL that is not https, or no token, gets none.
    #[test]
    fn the_git_credential_is_a_header_for_the_url_s_host() {
        use base64::Engine as _;

        let env = git_credential_env("https://github.com/acme/widget.git", "ghs_t0ken");
        let value = |key: &str| {
            env.iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.clone())
                .unwrap_or_default()
        };
        assert_eq!(value("GIT_CONFIG_COUNT"), "1");
        assert_eq!(
            value("GIT_CONFIG_KEY_0"),
            "http.https://github.com/.extraheader"
        );
        let header = value("GIT_CONFIG_VALUE_0");
        let encoded = header
            .strip_prefix("AUTHORIZATION: basic ")
            .expect("a Basic header");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .expect("base64");
        assert_eq!(decoded, b"x-access-token:ghs_t0ken");

        assert!(git_credential_env("file:///srv/widget.git", "ghs_t0ken").is_empty());
        assert!(git_credential_env("https://github.com/acme/widget.git", "").is_empty());
    }

    /// backlog 3113: an isolated job takes its run's batch branch onto the
    /// job branch by fast-forward. A batch with no change, or one that adds a
    /// path a cloud worker never stages, is refused, and the job branch stays
    /// where it was.
    #[tokio::test]
    async fn job_branch_takes_the_runs_batch_branch() {
        let repo = tempfile::tempdir().expect("tempdir");
        let path = repo.path();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(path)
                .args(args)
                .output()
                .expect("run git");
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };
        git(&["init", "--quiet", "--initial-branch=impl/job"]);
        for (key, value) in [
            ("user.name", "Operator"),
            ("user.email", "operator@example.test"),
            ("commit.gpgsign", "false"),
        ] {
            git(&["config", key, value]);
        }
        std::fs::write(path.join("README.md"), "base\n").expect("readme");
        git(&["add", "-A"]);
        git(&["commit", "--quiet", "-m", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        git(&["branch", "roko/batch/run-empty", base.as_str()]);
        // A batch whose plan added a source file, and one that added a `.env`.
        for (branch, file) in [
            ("roko/batch/run-ok", "src.txt"),
            ("roko/batch/run-env", ".env"),
        ] {
            git(&["checkout", "--quiet", "-b", branch, base.as_str()]);
            std::fs::write(path.join(file), "work\n").expect("work");
            git(&["add", "-A"]);
            git(&["commit", "--quiet", "-m", branch]);
        }
        git(&["checkout", "--quiet", "impl/job"]);

        let empty = git_take_batch(path, "roko/batch/run-empty")
            .await
            .expect_err("no change to take");
        assert!(empty.to_string().contains("nothing to commit"), "{empty}");
        let secret = git_take_batch(path, "roko/batch/run-env")
            .await
            .expect_err("a .env is never pushed");
        assert!(secret.to_string().contains(".env"), "{secret}");
        assert_eq!(git(&["rev-parse", "HEAD"]), base);

        git_take_batch(path, "roko/batch/run-ok")
            .await
            .expect("a fast-forward");
        let taken = git(&["rev-parse", "roko/batch/run-ok"]);
        assert_eq!(git(&["rev-parse", "HEAD"]), taken);
        let work = std::fs::read_to_string(path.join("src.txt")).expect("the batch's work");
        assert_eq!(work, "work\n");
    }
}
