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
//! (gap-46c6b6).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Output;

use anyhow::{Context, Result, anyhow, bail};
use roko_agent::mcp::{McpClient, StdioTransport};
use roko_agent::process::apply_credential_scrub;
use roko_core::child_env::CredentialScrub;
use serde::Deserialize;
use serde_json::json;

use crate::graph_execution::batch::{
    BATCH_BRANCH_PREFIX, new_batch_run_id, resolve_worktree_per_task,
};
use crate::graph_execution::plan_runner::run_graph_plan_in_run;
use crate::serve::deploy::CloudExecutionConfig;
use crate::workspace_paths::relative_plans_dir;

/// Cloud execution parameters for a single plan run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudExecution {
    /// GitHub repository owner.
    pub owner: String,
    /// GitHub repository name.
    pub repo: String,
    /// GitHub token used for clone/push and MCP auth.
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

impl CloudExecution {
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

/// Parse cloud execution params from a template invocation.
#[derive(Debug, Deserialize)]
pub struct CloudExecutionParams {
    /// Repository owner.
    pub github_owner: String,
    /// Repository name.
    pub github_repo: String,
    /// GitHub token.
    pub github_token: String,
    /// Plan slug / branch slug.
    pub plan_slug: String,
    /// Optional base branch. Defaults to `main`.
    #[serde(default)]
    pub base_branch: Option<String>,
    /// Optional PR title override.
    #[serde(default)]
    pub pr_title: Option<String>,
    /// Optional PR body override.
    #[serde(default)]
    pub pr_body: Option<String>,
    /// Optional plan directory relative to the cloned workspace.
    #[serde(default)]
    pub plan_dir: Option<PathBuf>,
    /// Optional workspace root directory. Defaults to `/tmp/roko-workspace`.
    #[serde(default)]
    pub workspace_dir: Option<PathBuf>,
    /// Optional GitHub MCP command override.
    #[serde(default)]
    pub github_mcp_command: Option<String>,
    /// Optional GitHub MCP args override.
    #[serde(default)]
    pub github_mcp_args: Option<Vec<String>>,
}

impl CloudExecutionParams {
    /// Parse execution parameters from a flat string map.
    pub fn from_map(params: &HashMap<String, String>) -> Result<Self> {
        let (github_owner, github_repo) = match (
            params.get("github_owner").cloned(),
            params.get("github_repo").cloned(),
        ) {
            (Some(owner), Some(repo)) => (owner, repo),
            _ => parse_owner_repo(params.get("repo_url").ok_or_else(|| {
                anyhow!("missing required params: github_owner/github_repo or repo_url")
            })?)?,
        };

        Ok(Self {
            github_owner,
            github_repo,
            github_token: params
                .get("github_token")
                .cloned()
                .or_else(|| std::env::var("GITHUB_TOKEN").ok())
                .ok_or_else(|| anyhow!("missing required param: github_token"))?,
            plan_slug: params
                .get("plan_slug")
                .cloned()
                .ok_or_else(|| anyhow!("missing required param: plan_slug"))?,
            base_branch: params.get("base_branch").cloned(),
            pr_title: params.get("pr_title").cloned(),
            pr_body: params.get("pr_body").cloned(),
            plan_dir: params.get("plan_dir").cloned().map(PathBuf::from),
            workspace_dir: params.get("workspace_dir").cloned().map(PathBuf::from),
            github_mcp_command: params.get("github_mcp_command").cloned(),
            github_mcp_args: params.get("github_mcp_args").map(|args| {
                args.split_whitespace()
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            }),
        })
    }

    /// Convert parsed params into a concrete execution configuration.
    #[must_use]
    pub fn into_execution(&self) -> CloudExecution {
        let branch = format!("impl/{}", self.plan_slug);
        CloudExecution {
            owner: self.github_owner.clone(),
            repo: self.github_repo.clone(),
            github_token: self.github_token.clone(),
            plan_slug: self.plan_slug.clone(),
            base_branch: self
                .base_branch
                .clone()
                .unwrap_or_else(|| "main".to_string()),
            pr_title: self
                .pr_title
                .clone()
                .unwrap_or_else(|| format!("Implement {}", self.plan_slug)),
            pr_body: self.pr_body.clone().unwrap_or_else(|| {
                format!(
                    "Automated implementation for plan `{}`.\n\nBranch: `{}`",
                    self.plan_slug, branch
                )
            }),
            github_mcp_command: self
                .github_mcp_command
                .clone()
                .unwrap_or_else(|| "roko-mcp-github".to_string()),
            github_mcp_args: self.github_mcp_args.clone().unwrap_or_default(),
        }
    }

    /// Plan directory relative to the cloned workspace.
    #[must_use]
    pub fn plan_dir(&self) -> PathBuf {
        self.plan_dir
            .clone()
            .unwrap_or_else(|| relative_plans_dir().join(&self.plan_slug))
    }

    /// Resolve the workspace root using the configured default when absent.
    #[must_use]
    pub fn workspace_dir(&self) -> PathBuf {
        self.workspace_dir
            .clone()
            .unwrap_or_else(|| CloudExecutionConfig::default().workspace_dir)
    }
}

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
    bail!("unable to parse GitHub owner/repo from repo_url: {repo_url}");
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

/// Remove the workspace directory after execution.
pub async fn git_cleanup(workspace: &Path) -> Result<()> {
    match tokio::fs::remove_dir_all(workspace).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("remove {}", workspace.display())),
    }
}

/// Call the GitHub MCP `github.create_pr` tool.
pub async fn github_create_pr(workspace: &Path, execution: &CloudExecution) -> Result<String> {
    let transport =
        StdioTransport::spawn(&execution.github_mcp_command, &execution.github_mcp_args)
            .map_err(|err| anyhow!("spawn GitHub MCP server: {err}"))?;
    let client = McpClient::new(transport);
    client
        .initialize()
        .await
        .map_err(|err| anyhow!("initialize GitHub MCP server: {err}"))?;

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
        .map_err(|err| anyhow!("github.create_pr call failed: {err}"))?;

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

/// Execute the cloud code-implementer flow end-to-end.
pub async fn run_code_implementer_cloud(
    params: &HashMap<String, String>,
) -> Result<super::handler::TaskResult> {
    let started = std::time::Instant::now();
    let request = CloudExecutionParams::from_map(params)?;
    let execution = request.into_execution();
    let workspace_root = request.workspace_dir();
    let workspace = workspace_root.join(&execution.repo);
    let plan_dir = workspace.join(request.plan_dir());

    if workspace.exists() {
        git_cleanup(&workspace).await.ok();
    }

    let result = async {
        git_clone(&execution.repo_url(), &workspace, &execution.github_token).await?;
        git_checkout_new_branch(&workspace, &execution.branch_name()).await?;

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

    git_cleanup(&workspace).await.ok();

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
    fn params_default_plan_dir() {
        let params = CloudExecutionParams {
            github_owner: "nunchi".into(),
            github_repo: "roko".into(),
            github_token: "token".into(),
            plan_slug: "slug".into(),
            base_branch: None,
            pr_title: None,
            pr_body: None,
            plan_dir: None,
            workspace_dir: None,
            github_mcp_command: None,
            github_mcp_args: None,
        };
        assert_eq!(params.plan_dir(), relative_plans_dir().join("slug"));
    }

    #[test]
    fn parse_https_repo_url() {
        let (owner, repo) = parse_owner_repo("https://github.com/nunchi/roko.git").unwrap();
        assert_eq!(owner, "nunchi");
        assert_eq!(repo, "roko");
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
