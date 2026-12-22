//! MCP server for `roko-mcp-github`.
//!
//! This module implements the JSON-RPC 2.0 framing layer used by MCP
//! servers: read line-delimited JSON from stdin and write line-delimited
//! JSON responses to stdout.

#![allow(clippy::missing_const_for_fn)]

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::DateTime;
use reqwest::StatusCode;
use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::header::{ACCEPT, HeaderMap, HeaderValue, RETRY_AFTER, USER_AGENT};
use roko_mcp_github::{GitHubClient, ReviewComment};
use roko_mcp_stdio::{JsonRpcError, JsonRpcRequest, MCP_PROTOCOL_VERSION, serve_stdio};
use serde::Deserialize;
use serde_json::Value;
use std::env;
use std::io;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Deserialize)]
struct ToolsCallParams {
    name: String,
    #[serde(default = "empty_json_object")]
    arguments: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListPrsArguments {
    owner: String,
    repo: String,
    #[serde(default)]
    state: Option<PullRequestState>,
    #[serde(default)]
    head: Option<String>,
    #[serde(default)]
    base: Option<String>,
    #[serde(default)]
    per_page: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListIssuesArguments {
    owner: String,
    repo: String,
    #[serde(default)]
    state: Option<IssueState>,
    #[serde(default)]
    labels: Option<Vec<String>>,
    #[serde(default)]
    assignee: Option<String>,
    #[serde(default)]
    per_page: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GetPrArguments {
    owner: String,
    repo: String,
    number: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreatePrArguments {
    owner: String,
    repo: String,
    title: String,
    body: String,
    head: String,
    base: String,
    #[serde(default)]
    draft: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateIssueArguments {
    owner: String,
    repo: String,
    title: String,
    body: String,
    #[serde(default)]
    labels: Option<Vec<String>>,
    #[serde(default)]
    assignees: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GetFileArguments {
    owner: String,
    repo: String,
    path: String,
    #[serde(rename = "ref")]
    ref_name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchCodeArguments {
    query: String,
    owner: String,
    repo: String,
    #[serde(default)]
    per_page: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommentIssueArguments {
    owner: String,
    repo: String,
    number: u64,
    body: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseIssueArguments {
    owner: String,
    repo: String,
    number: u64,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AddLabelsArguments {
    owner: String,
    repo: String,
    number: u64,
    labels: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateLabelArguments {
    owner: String,
    repo: String,
    name: String,
    color: String,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListCommitsArguments {
    owner: String,
    repo: String,
    #[serde(default)]
    sha: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    since: Option<String>,
    #[serde(default)]
    until: Option<String>,
    #[serde(default)]
    per_page: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBranchArguments {
    owner: String,
    repo: String,
    branch: String,
    from_sha: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GetBranchArguments {
    owner: String,
    repo: String,
    branch: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CompareBranchesArguments {
    owner: String,
    repo: String,
    base: String,
    head: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GetActionsStatusArguments {
    owner: String,
    repo: String,
    #[serde(rename = "ref")]
    ref_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommentPrArguments {
    owner: String,
    repo: String,
    number: u64,
    body: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewPrArguments {
    owner: String,
    repo: String,
    number: u64,
    body: String,
    event: GithubReviewEvent,
    /// Inline comments, each on a line of a file in the pull request's diff.
    #[serde(default)]
    comments: Vec<ReviewCommentArguments>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewCommentArguments {
    path: String,
    line: u64,
    body: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergePrArguments {
    owner: String,
    repo: String,
    number: u64,
    /// Optional, as the schema says: GitHub's own default, a merge commit.
    #[serde(default)]
    merge_method: MergeMethod,
    #[serde(default)]
    commit_title: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum PullRequestState {
    Open,
    Closed,
    All,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum IssueState {
    Open,
    Closed,
    All,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GithubReviewEvent {
    Approve,
    RequestChanges,
    Comment,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum MergeMethod {
    #[default]
    Merge,
    Squash,
    Rebase,
}

impl GithubReviewEvent {
    fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "APPROVE",
            Self::RequestChanges => "REQUEST_CHANGES",
            Self::Comment => "COMMENT",
        }
    }
}

impl PullRequestState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::All => "all",
        }
    }
}

impl IssueState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::All => "all",
        }
    }
}

impl MergeMethod {
    fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        }
    }
}

#[derive(Debug, Deserialize)]
struct GithubPullRequest {
    title: String,
    number: u64,
    #[serde(default)]
    user: Option<GithubUser>,
    #[serde(default)]
    labels: Vec<GithubLabel>,
}

#[derive(Debug, Deserialize)]
struct GithubUser {
    login: String,
}

#[derive(Debug, Deserialize)]
struct GithubLabel {
    name: String,
}

#[derive(Debug, Deserialize)]
struct GithubIssue {
    number: u64,
    title: String,
    state: String,
    #[serde(default)]
    labels: Vec<GithubLabel>,
    #[serde(default)]
    assignee: Option<GithubUser>,
    created_at: Option<String>,
    #[serde(default)]
    pull_request: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct GithubRepositoryRef {
    full_name: String,
    html_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GithubCodeSearchResponse {
    total_count: u64,
    incomplete_results: bool,
    items: Vec<GithubCodeSearchItem>,
}

#[derive(Debug, Deserialize)]
struct GithubCodeSearchItem {
    name: String,
    path: String,
    sha: String,
    html_url: Option<String>,
    git_url: Option<String>,
    repository: GithubRepositoryRef,
    score: f64,
    #[serde(default)]
    text_matches: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct GithubBranchRef {
    label: String,
    #[serde(rename = "ref")]
    ref_name: String,
    sha: String,
    #[serde(default)]
    user: Option<GithubUser>,
    #[serde(default)]
    repo: Option<GithubRepositoryRef>,
}

#[derive(Debug, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
struct GithubPullRequestDetails {
    url: String,
    html_url: Option<String>,
    diff_url: Option<String>,
    patch_url: Option<String>,
    issue_url: Option<String>,
    number: u64,
    state: String,
    title: String,
    body: Option<String>,
    #[serde(default)]
    locked: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    merged: bool,
    merged_at: Option<String>,
    merge_commit_sha: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    closed_at: Option<String>,
    additions: u64,
    deletions: u64,
    changed_files: u64,
    commits: u64,
    comments: u64,
    review_comments: u64,
    #[serde(default)]
    maintainer_can_modify: bool,
    mergeable: Option<bool>,
    mergeable_state: Option<String>,
    #[serde(default)]
    user: Option<GithubUser>,
    #[serde(default)]
    labels: Vec<GithubLabel>,
    #[serde(default)]
    assignees: Vec<GithubUser>,
    #[serde(default)]
    requested_reviewers: Vec<GithubUser>,
    head: GithubBranchRef,
    base: GithubBranchRef,
}

#[derive(Debug, Deserialize)]
struct GithubIssueComment {
    id: u64,
    html_url: Option<String>,
    body: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GithubPullRequestReview {
    id: u64,
    state: GithubReviewState,
    body: Option<String>,
    submitted_at: Option<String>,
    commit_id: Option<String>,
    html_url: Option<String>,
    #[serde(default)]
    user: Option<GithubUser>,
}

#[derive(Debug, Deserialize)]
struct GithubMergePullRequestResponse {
    merged: bool,
    sha: Option<String>,
    message: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GithubReviewState {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
    Pending,
}

impl GithubReviewState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "APPROVED",
            Self::ChangesRequested => "CHANGES_REQUESTED",
            Self::Commented => "COMMENTED",
            Self::Dismissed => "DISMISSED",
            Self::Pending => "PENDING",
        }
    }
}

fn main() -> anyhow::Result<()> {
    serve_stdio(io::stdin().lock(), io::stdout().lock(), handle_request)
}

fn handle_request(request: JsonRpcRequest) -> Result<Value, JsonRpcError> {
    match request.method.as_str() {
        "initialize" => Ok(handle_initialize()),
        "tools/list" => Ok(handle_tools_list()),
        "tools/call" => handle_tools_call(request.params),
        _ => Err(JsonRpcError::method_not_found(&request.method)),
    }
}

fn handle_initialize() -> Value {
    serde_json::json!({
        "protocolVersion": MCP_PROTOCOL_VERSION,
        "capabilities": {
            "tools": {}
        },
        "serverInfo": {
            "name": "roko-mcp-github",
            "version": env!("CARGO_PKG_VERSION")
        }
    })
}

#[allow(clippy::too_many_lines)]
fn handle_tools_list() -> Value {
    serde_json::json!({
        "tools": [
            github_read_tool(
                "github.list_prs",
                "List pull requests in a repository.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "state": {"type": "string", "enum": ["open", "closed", "all"]},
                        "head": {"type": "string"},
                        "base": {"type": "string"},
                        "per_page": {"type": "integer", "minimum": 1}
                    },
                    "required": ["owner", "repo"],
                    "additionalProperties": false
                })
            ),
            github_read_tool(
                "github.get_pr",
                "Get a pull request with diff stats and review summary.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "number": {"type": "integer", "minimum": 1}
                    },
                    "required": ["owner", "repo", "number"],
                    "additionalProperties": false
                })
            ),
            github_write_tool(
                "github.create_pr",
                "Create a pull request.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "title": {"type": "string"},
                        "body": {"type": "string"},
                        "head": {"type": "string"},
                        "base": {"type": "string"},
                        "draft": {"type": "boolean"}
                    },
                    "required": ["owner", "repo", "title", "body", "head", "base"],
                    "additionalProperties": false
                })
            ),
            github_write_tool(
                "github.comment_pr",
                "Comment on a pull request.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "number": {"type": "integer", "minimum": 1},
                        "body": {"type": "string"}
                    },
                    "required": ["owner", "repo", "number", "body"],
                    "additionalProperties": false
                })
            ),
            github_write_tool(
                "github.review_pr",
                "Create a pull request review.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "number": {"type": "integer", "minimum": 1},
                        "event": {"type": "string", "enum": ["APPROVE", "REQUEST_CHANGES", "COMMENT"]},
                        "body": {"type": "string"},
                        "comments": {
                            "type": "array",
                            "description": "Inline comments, each on a line of a file in the pull request's diff.",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "path": {"type": "string"},
                                    "line": {"type": "integer", "minimum": 1},
                                    "body": {"type": "string"}
                                },
                                "required": ["path", "line", "body"],
                                "additionalProperties": false
                            }
                        }
                    },
                    "required": ["owner", "repo", "number", "event", "body"],
                    "additionalProperties": false
                })
            ),
            github_destructive_tool(
                "github.merge_pr",
                "Merge a pull request.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "number": {"type": "integer", "minimum": 1},
                        "merge_method": {"type": "string", "enum": ["merge", "squash", "rebase"], "description": "How to merge; merge (a merge commit) when left out."},
                        "commit_title": {"type": "string"}
                    },
                    "required": ["owner", "repo", "number"],
                    "additionalProperties": false
                })
            ),
            github_read_tool(
                "github.list_issues",
                "List issues in a repository.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "state": {"type": "string", "enum": ["open", "closed", "all"]},
                        "labels": {
                            "type": "array",
                            "items": {"type": "string"}
                        },
                        "assignee": {"type": "string"},
                        "per_page": {"type": "integer", "minimum": 1}
                    },
                    "required": ["owner", "repo"],
                    "additionalProperties": false
                })
            ),
            github_write_tool(
                "github.create_issue",
                "Create an issue.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "title": {"type": "string"},
                        "body": {"type": "string"},
                        "labels": {
                            "type": "array",
                            "items": {"type": "string"}
                        },
                        "assignees": {
                            "type": "array",
                            "items": {"type": "string"}
                        }
                    },
                    "required": ["owner", "repo", "title", "body"],
                    "additionalProperties": false
                })
            ),
            github_write_tool(
                "github.comment_issue",
                "Comment on an issue.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "number": {"type": "integer", "minimum": 1},
                        "body": {"type": "string"}
                    },
                    "required": ["owner", "repo", "number", "body"],
                    "additionalProperties": false
                })
            ),
            github_destructive_tool(
                "github.close_issue",
                "Close an issue.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "number": {"type": "integer", "minimum": 1},
                        "reason": {"type": "string", "enum": ["completed", "not_planned"]}
                    },
                    "required": ["owner", "repo", "number"],
                    "additionalProperties": false
                })
            ),
            github_write_tool(
                "github.add_labels",
                "Add labels to an issue.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "number": {"type": "integer", "minimum": 1},
                        "labels": {
                            "type": "array",
                            "items": {"type": "string"}
                        }
                    },
                    "required": ["owner", "repo", "number", "labels"],
                    "additionalProperties": false
                })
            ),
            github_write_tool(
                "github.create_label",
                "Create a repository label.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "name": {"type": "string"},
                        "color": {"type": "string"},
                        "description": {"type": "string"}
                    },
                    "required": ["owner", "repo", "name", "color"],
                    "additionalProperties": false
                })
            ),
            github_read_tool(
                "github.get_file",
                "Fetch a file from a repository.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "path": {"type": "string"},
                        "ref": {"type": "string"}
                    },
                    "required": ["owner", "repo", "path"],
                    "additionalProperties": false
                })
            ),
            github_read_tool(
                "github.search_code",
                "Search code in GitHub repositories.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "query": {"type": "string"},
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "per_page": {"type": "integer", "minimum": 1}
                    },
                    "required": ["query", "owner", "repo"],
                    "additionalProperties": false
                })
            ),
            github_read_tool(
                "github.list_commits",
                "List commits in a repository.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "sha": {"type": "string"},
                        "path": {"type": "string"},
                        "since": {"type": "string"},
                        "until": {"type": "string"},
                        "per_page": {"type": "integer", "minimum": 1}
                    },
                    "required": ["owner", "repo"],
                    "additionalProperties": false
                })
            ),
            github_write_tool(
                "github.create_branch",
                "Create a branch from a commit SHA.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "branch": {"type": "string"},
                        "from_sha": {"type": "string"}
                    },
                    "required": ["owner", "repo", "branch", "from_sha"],
                    "additionalProperties": false
                })
            ),
            github_read_tool(
                "github.get_branch",
                "Get branch metadata.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "branch": {"type": "string"}
                    },
                    "required": ["owner", "repo", "branch"],
                    "additionalProperties": false
                })
            ),
            github_read_tool(
                "github.compare_branches",
                "Compare two branches.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "base": {"type": "string"},
                        "head": {"type": "string"}
                    },
                    "required": ["owner", "repo", "base", "head"],
                    "additionalProperties": false
                })
            ),
            github_read_tool(
                "github.get_actions_status",
                "Get a ref's CI state: its check runs (GitHub Actions) and commit statuses, folded into one state (failure, pending or success).",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "ref": {"type": "string"}
                    },
                    "required": ["owner", "repo", "ref"],
                    "additionalProperties": false
                })
            ),
        ]
    })
}

fn handle_tools_call(params: Value) -> Result<Value, JsonRpcError> {
    let params: ToolsCallParams = serde_json::from_value(params)
        .map_err(|err| JsonRpcError::invalid_params(format!("invalid tools/call params: {err}")))?;
    dispatch_tool_call(&params.name, params.arguments)
}

fn dispatch_tool_call(name: &str, arguments: Value) -> Result<Value, JsonRpcError> {
    match name {
        "github.list_prs" => handle_list_prs(arguments),
        "github.get_pr" => handle_get_pr(arguments),
        "github.create_pr" => handle_create_pr(arguments),
        "github.comment_pr" => handle_comment_pr(arguments),
        "github.review_pr" => handle_review_pr(arguments),
        "github.merge_pr" => handle_merge_pr(arguments),
        "github.list_issues" => handle_list_issues(arguments),
        "github.create_issue" => handle_create_issue(arguments),
        "github.comment_issue" => handle_comment_issue(arguments),
        "github.close_issue" => handle_close_issue(arguments),
        "github.add_labels" => handle_add_labels(arguments),
        "github.create_label" => handle_create_label(arguments),
        "github.get_file" => handle_get_file(arguments),
        "github.search_code" => handle_search_code(arguments),
        "github.list_commits" => handle_list_commits(arguments),
        "github.create_branch" => handle_create_branch(arguments),
        "github.get_branch" => handle_get_branch(arguments),
        "github.compare_branches" => handle_compare_branches(arguments),
        "github.get_actions_status" => handle_get_actions_status(arguments),
        _ => Err(JsonRpcError::invalid_params(format!(
            "unknown tool: {name}"
        ))),
    }
}

fn empty_json_object() -> Value {
    Value::Object(serde_json::Map::default())
}

fn handle_list_prs(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: ListPrsArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.list_prs args: {err}"))
    })?;
    let client = reusable_github_client()?;
    let prs = client
        .list_prs_with_filters(
            &args.owner,
            &args.repo,
            args.state.unwrap_or(PullRequestState::Open).as_str(),
            args.head.as_deref(),
            args.base.as_deref(),
            args.per_page.unwrap_or(30),
        )
        .map_err(github_api_error)
        .and_then(|value| {
            serde_json::from_value::<Vec<GithubPullRequest>>(value).map_err(|error| {
                JsonRpcError::internal_error(format!("parse GitHub pull requests: {error}"))
            })
        })?;
    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": summarize_pull_requests(&prs).to_string()
        }],
        "isError": false
    }))
}

fn handle_get_pr(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: GetPrArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.get_pr args: {err}"))
    })?;
    let client = github_client()?;
    let pr = get_pull_request(&client, &args.owner, &args.repo, args.number)?;
    let reviews = list_pull_request_reviews(&client, &args.owner, &args.repo, args.number)?;
    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": summarize_pull_request(&pr, &reviews).to_string()
        }],
        "isError": false
    }))
}

fn handle_create_pr(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: CreatePrArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.create_pr args: {err}"))
    })?;
    let client = reusable_github_client()?;
    let (number, html_url) = client
        .create_pr(
            &args.owner,
            &args.repo,
            &args.title,
            &args.body,
            &args.head,
            &args.base,
            args.draft.unwrap_or(false),
        )
        .map_err(github_api_error)?;

    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "number": number,
                "html_url": html_url
            }).to_string()
        }],
        "isError": false
    }))
}

fn handle_comment_pr(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: CommentPrArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.comment_pr args: {err}"))
    })?;
    let client = reusable_github_client()?;
    let comment: GithubIssueComment = serde_json::from_value(
        client
            .comment_pr(&args.owner, &args.repo, args.number, &args.body)
            .map_err(github_api_error)?,
    )
    .map_err(|error| {
        JsonRpcError::internal_error(format!("parse GitHub issue comment response: {error}"))
    })?;
    let html_url = comment
        .html_url
        .ok_or_else(|| JsonRpcError::internal_error("GitHub API response missing html_url"))?;

    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "id": comment.id,
                "html_url": html_url,
                "body": comment.body
            }).to_string()
        }],
        "isError": false
    }))
}

fn handle_review_pr(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: ReviewPrArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.review_pr args: {err}"))
    })?;
    let client = reusable_github_client()?;
    let comments = args
        .comments
        .into_iter()
        .map(|comment| ReviewComment {
            path: comment.path,
            line: comment.line,
            body: comment.body,
        })
        .collect::<Vec<_>>();
    let review: GithubPullRequestReview = serde_json::from_value(
        client
            .review_pr(
                &args.owner,
                &args.repo,
                args.number,
                &args.body,
                args.event.as_str(),
                &comments,
            )
            .map_err(github_api_error)?,
    )
    .map_err(|error| {
        JsonRpcError::internal_error(format!(
            "parse GitHub pull request review response: {error}"
        ))
    })?;

    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "id": review.id,
                "state": review.state.as_str(),
                "body": review.body,
                "submitted_at": review.submitted_at,
                "html_url": review.html_url,
                "commit_id": review.commit_id,
                "author": review.user.as_ref().map(|user| user.login.clone())
            }).to_string()
        }],
        "isError": false
    }))
}

fn handle_merge_pr(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: MergePrArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.merge_pr args: {err}"))
    })?;
    let client = reusable_github_client()?;
    let merge: GithubMergePullRequestResponse = serde_json::from_value(
        client
            .merge_pr_with_title(
                &args.owner,
                &args.repo,
                args.number,
                args.merge_method.as_str(),
                args.commit_title.as_deref(),
            )
            .map_err(github_api_error)?,
    )
    .map_err(|error| {
        JsonRpcError::internal_error(format!("parse GitHub pull request merge response: {error}"))
    })?;

    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "merged": merge.merged,
                "sha": merge.sha,
                "message": merge.message
            }).to_string()
        }],
        "isError": false
    }))
}

fn handle_list_issues(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: ListIssuesArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.list_issues args: {err}"))
    })?;
    let client = reusable_github_client()?;
    let issues = client
        .list_issues(
            &args.owner,
            &args.repo,
            args.state.unwrap_or(IssueState::Open).as_str(),
            args.labels.as_deref().unwrap_or_default(),
            args.assignee.as_deref(),
            args.per_page.unwrap_or(30),
        )
        .map_err(github_api_error)
        .and_then(|value| {
            serde_json::from_value::<Vec<GithubIssue>>(value).map_err(|error| {
                JsonRpcError::internal_error(format!("parse GitHub issues: {error}"))
            })
        })?
        .into_iter()
        .filter(|issue| issue.pull_request.is_none())
        .collect::<Vec<_>>();
    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": summarize_issues(&issues).to_string()
        }],
        "isError": false
    }))
}

fn handle_create_issue(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: CreateIssueArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.create_issue args: {err}"))
    })?;
    let client = reusable_github_client()?;
    let (number, html_url) = client
        .create_issue_with_assignees(
            &args.owner,
            &args.repo,
            &args.title,
            &args.body,
            args.labels.as_deref().unwrap_or_default(),
            args.assignees.as_deref().unwrap_or_default(),
        )
        .map_err(github_api_error)?;

    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "number": number,
                "html_url": html_url
            }).to_string()
        }],
        "isError": false
    }))
}

fn handle_comment_issue(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: CommentIssueArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.comment_issue args: {err}"))
    })?;
    let client = github_client()?;
    let comment = comment_on_issue(&client, &args)?;
    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "id": comment.id,
                "html_url": comment.html_url,
                "body": comment.body
            }).to_string()
        }],
        "isError": false
    }))
}

fn handle_close_issue(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: CloseIssueArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.close_issue args: {err}"))
    })?;
    let client = reusable_github_client()?;
    client
        .close_issue_with_reason(&args.owner, &args.repo, args.number, args.reason.as_deref())
        .map_err(github_api_error)?;
    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "owner": args.owner,
                "repo": args.repo,
                "number": args.number,
                "state": "closed"
            }).to_string()
        }],
        "isError": false
    }))
}

fn handle_add_labels(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: AddLabelsArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.add_labels args: {err}"))
    })?;
    let client = reusable_github_client()?;
    let labels = serde_json::from_value::<Vec<GithubLabel>>(
        client
            .add_labels(&args.owner, &args.repo, args.number, &args.labels)
            .map_err(github_api_error)?,
    )
    .map_err(|error| {
        JsonRpcError::internal_error(format!("parse GitHub labels response: {error}"))
    })?
    .into_iter()
    .map(|label| label.name)
    .collect::<Vec<_>>();
    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "number": args.number,
                "labels": labels
            }).to_string()
        }],
        "isError": false
    }))
}

fn handle_create_label(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: CreateLabelArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.create_label args: {err}"))
    })?;
    let client = github_client()?;
    let label = create_repo_label(&client, &args)?;
    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "name": label["name"],
                "color": label["color"],
                "description": label["description"]
            }).to_string()
        }],
        "isError": false
    }))
}

fn handle_get_file(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: GetFileArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.get_file args: {err}"))
    })?;
    let client = github_client()?;
    let file = get_repository_file(&client, &args)?;

    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "content": file.content,
                "sha": file.sha,
                "size": file.size
            }).to_string()
        }],
        "isError": false
    }))
}

fn handle_search_code(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: SearchCodeArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.search_code args: {err}"))
    })?;
    let client = github_client()?;
    let results = search_code(&client, &args, "https://api.github.com")?;
    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": summarize_code_search(&results).to_string()
        }],
        "isError": false
    }))
}

fn handle_list_commits(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: ListCommitsArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.list_commits args: {err}"))
    })?;
    let client = github_client()?;
    let commits = list_commits(&client, &args)?;
    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({ "commits": commits }).to_string()
        }],
        "isError": false
    }))
}

fn handle_create_branch(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: CreateBranchArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.create_branch args: {err}"))
    })?;
    let client = reusable_github_client()?;
    let result = client
        .create_branch(&args.owner, &args.repo, &args.branch, &args.from_sha)
        .map_err(github_api_error)?;
    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "ref": result["ref"],
                "sha": result["object"]["sha"]
            }).to_string()
        }],
        "isError": false
    }))
}

fn handle_get_branch(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: GetBranchArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.get_branch args: {err}"))
    })?;
    let client = github_client()?;
    let branch = get_branch(&client, &args)?;
    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "name": branch["name"],
                "sha": branch["commit"]["sha"],
                "protected": branch["protected"]
            }).to_string()
        }],
        "isError": false
    }))
}

fn handle_compare_branches(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: CompareBranchesArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.compare_branches args: {err}"))
    })?;
    let client = github_client()?;
    let comparison = compare_branches(&client, &args)?;
    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "status": comparison["status"],
                "ahead_by": comparison["ahead_by"],
                "behind_by": comparison["behind_by"],
                "total_commits": comparison["total_commits"]
            }).to_string()
        }],
        "isError": false
    }))
}

fn handle_get_actions_status(arguments: Value) -> Result<Value, JsonRpcError> {
    let args: GetActionsStatusArguments = serde_json::from_value(arguments).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid github.get_actions_status args: {err}"))
    })?;
    let client = reusable_github_client()?;
    let status = client
        .get_actions_status(&args.owner, &args.repo, &args.ref_name)
        .map_err(github_api_error)?;
    Ok(serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::json!({
                "state": status["state"],
                "total_count": status["total_count"],
                "statuses": status["statuses"],
                "check_runs": status["check_runs"]
            }).to_string()
        }],
        "isError": false
    }))
}

/// A tool that only reads GitHub: it changes nothing and repeats safely.
fn github_read_tool(name: &str, description: &str, input_schema: Value) -> Value {
    github_tool(
        name,
        description,
        input_schema,
        serde_json::json!({ "readOnlyHint": true, "idempotentHint": true, "openWorldHint": true }),
    )
}

/// A tool that adds to GitHub (a pull request, a comment, a label) and
/// destroys nothing.
fn github_write_tool(name: &str, description: &str, input_schema: Value) -> Value {
    github_tool(
        name,
        description,
        input_schema,
        serde_json::json!({
            "readOnlyHint": false,
            "destructiveHint": false,
            "idempotentHint": false,
            "openWorldHint": true
        }),
    )
}

/// A tool that changes GitHub state beyond adding to it (a merge, a close).
fn github_destructive_tool(name: &str, description: &str, input_schema: Value) -> Value {
    github_tool(
        name,
        description,
        input_schema,
        serde_json::json!({
            "readOnlyHint": false,
            "destructiveHint": true,
            "idempotentHint": false,
            "openWorldHint": true
        }),
    )
}

/// A `tools/list` entry. `annotations` carries the MCP spec's hints, which a
/// client otherwise defaults to the most dangerous reading (open world,
/// destructive): roko's effects policy stages or refuses such a call.
fn github_tool(name: &str, description: &str, input_schema: Value, annotations: Value) -> Value {
    let mut tool = serde_json::Map::new();
    tool.insert("name".to_string(), Value::String(name.to_string()));
    tool.insert(
        "description".to_string(),
        Value::String(description.to_string()),
    );
    tool.insert("inputSchema".to_string(), input_schema);
    tool.insert("annotations".to_string(), annotations);
    Value::Object(tool)
}

#[cfg(not(test))]
fn reusable_github_client() -> Result<GitHubClient, JsonRpcError> {
    GitHubClient::from_env().map_err(github_api_error)
}

#[cfg(test)]
fn reusable_github_client() -> Result<GitHubClient, JsonRpcError> {
    GitHubClient::new("test-token").map_err(github_api_error)
}

fn github_api_error(error: roko_mcp_github::GitHubError) -> JsonRpcError {
    JsonRpcError::internal_error(error.to_string())
}

fn github_client() -> Result<Client, JsonRpcError> {
    let mut headers = HeaderMap::new();
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/vnd.github+json"),
    );
    headers.insert(USER_AGENT, HeaderValue::from_static("roko-mcp-github/0.1"));

    Client::builder()
        .default_headers(headers)
        .build()
        .map_err(|err| JsonRpcError::internal_error(format!("build GitHub client: {err}")))
}

#[cfg(not(test))]
fn github_token() -> Result<String, JsonRpcError> {
    match env::var("GITHUB_TOKEN") {
        Ok(token) if !token.trim().is_empty() => Ok(token),
        Ok(_) => Err(JsonRpcError::internal_error(
            "GITHUB_TOKEN is set but empty",
        )),
        Err(env::VarError::NotPresent) => {
            Err(JsonRpcError::internal_error("GITHUB_TOKEN is not set"))
        }
        Err(err) => Err(JsonRpcError::internal_error(format!(
            "read GITHUB_TOKEN from environment: {err}"
        ))),
    }
}

#[cfg(test)]
fn github_token() -> Result<String, JsonRpcError> {
    Ok("test-token".to_string())
}

const RATE_LIMIT_REMAINING_THRESHOLD: u32 = 10;
const RATE_LIMIT_INITIAL_BACKOFF_MS: u64 = 1_000;
const RATE_LIMIT_MAX_BACKOFF_MS: u64 = 30_000;
const RATE_LIMIT_MAX_RETRIES: u32 = 5;

fn send_github_request<F>(mut build_request: F, context: &str) -> Result<Response, JsonRpcError>
where
    F: FnMut() -> RequestBuilder,
{
    let mut attempt = 0;

    loop {
        let response = build_request().send().map_err(|err| {
            JsonRpcError::internal_error(format!("call GitHub API ({context}): {err}"))
        })?;

        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            if attempt >= RATE_LIMIT_MAX_RETRIES {
                let status = response.status();
                let body = response.text().unwrap_or_else(|err| {
                    format!("failed to read rate limit response body: {err}")
                });
                return Err(JsonRpcError::internal_error(format!(
                    "GitHub API returned {status}: {}",
                    body.trim()
                )));
            }

            let delay = retry_after_delay(response.headers())
                .unwrap_or_else(|| exponential_backoff_delay(attempt));
            thread::sleep(delay);
            attempt += 1;
            continue;
        }

        if let Some(delay) = low_rate_limit_delay(response.headers()) {
            thread::sleep(delay);
        }

        return Ok(response);
    }
}

fn low_rate_limit_delay(headers: &HeaderMap) -> Option<Duration> {
    let remaining = headers
        .get("x-ratelimit-remaining")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u32>().ok())?;

    if remaining >= RATE_LIMIT_REMAINING_THRESHOLD {
        return None;
    }

    if let Some(reset_delay) = reset_delay(headers) {
        return Some(reset_delay);
    }

    Some(Duration::from_secs(1))
}

fn reset_delay(headers: &HeaderMap) -> Option<Duration> {
    let reset_at = headers
        .get("x-ratelimit-reset")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())?;

    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    (reset_at > now).then(|| Duration::from_secs(reset_at - now))
}

fn retry_after_delay(headers: &HeaderMap) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();

    if let Ok(delay_secs) = value.parse::<u64>() {
        return Some(Duration::from_secs(delay_secs));
    }

    let retry_after_at = DateTime::parse_from_rfc2822(value)
        .ok()?
        .with_timezone(&chrono::Utc);
    retry_after_at
        .signed_duration_since(chrono::Utc::now())
        .to_std()
        .ok()
}

fn exponential_backoff_delay(attempt: u32) -> Duration {
    let factor = 1u64.checked_shl(attempt).unwrap_or(u64::MAX);
    let delay_ms = RATE_LIMIT_INITIAL_BACKOFF_MS
        .saturating_mul(factor)
        .min(RATE_LIMIT_MAX_BACKOFF_MS);
    Duration::from_millis(delay_ms)
}

fn get_pull_request(
    client: &Client,
    owner: &str,
    repo: &str,
    number: u64,
) -> Result<GithubPullRequestDetails, JsonRpcError> {
    let url = format!("https://api.github.com/repos/{owner}/{repo}/pulls/{number}");
    let token = github_token()?;
    let response = send_github_request(
        || {
            let mut request = client.get(&url);
            request = request.bearer_auth(&token);
            request
        },
        "get pull request",
    )?;

    let status = response.status();
    let body = response
        .text()
        .map_err(|err| JsonRpcError::internal_error(format!("read GitHub response: {err}")))?;
    if !status.is_success() {
        return Err(JsonRpcError::internal_error(format!(
            "GitHub API returned {status}: {}",
            body.trim()
        )));
    }

    serde_json::from_str(&body)
        .map_err(|err| JsonRpcError::internal_error(format!("parse GitHub pull request: {err}")))
}

fn list_pull_request_reviews(
    client: &Client,
    owner: &str,
    repo: &str,
    number: u64,
) -> Result<Vec<GithubPullRequestReview>, JsonRpcError> {
    let url = format!("https://api.github.com/repos/{owner}/{repo}/pulls/{number}/reviews");
    let token = github_token()?;
    let response = send_github_request(
        || {
            let mut request = client.get(&url);
            request = request.bearer_auth(&token);
            request.query(&[("per_page", "100")])
        },
        "list pull request reviews",
    )?;

    let status = response.status();
    let body = response
        .text()
        .map_err(|err| JsonRpcError::internal_error(format!("read GitHub response: {err}")))?;
    if !status.is_success() {
        return Err(JsonRpcError::internal_error(format!(
            "GitHub API returned {status}: {}",
            body.trim()
        )));
    }

    serde_json::from_str(&body).map_err(|err| {
        JsonRpcError::internal_error(format!("parse GitHub pull request reviews: {err}"))
    })
}

fn get_repository_file(
    client: &Client,
    args: &GetFileArguments,
) -> Result<GithubRepositoryFile, JsonRpcError> {
    let url = format!(
        "https://api.github.com/repos/{}/{}/contents/{}",
        args.owner, args.repo, args.path
    );
    let token = github_token()?;
    let response = send_github_request(
        || {
            let mut request = client.get(&url);
            request = request.bearer_auth(&token);
            if let Some(ref_name) = &args.ref_name {
                request = request.query(&[("ref", ref_name)]);
            }
            request
        },
        "get repository file",
    )?;

    let status = response.status();
    let body = response
        .text()
        .map_err(|err| JsonRpcError::internal_error(format!("read GitHub response: {err}")))?;
    if !status.is_success() {
        return Err(JsonRpcError::internal_error(format!(
            "GitHub API returned {status}: {}",
            body.trim()
        )));
    }

    let value: Value = serde_json::from_str(&body).map_err(|err| {
        JsonRpcError::internal_error(format!("parse GitHub file response: {err}"))
    })?;
    let object = value.as_object().ok_or_else(|| {
        JsonRpcError::internal_error("GitHub contents API returned a directory, not a file")
    })?;
    let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
    if kind != "file" {
        return Err(JsonRpcError::internal_error(format!(
            "GitHub contents API returned {kind:?}, expected file"
        )));
    }

    let content = object
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| JsonRpcError::internal_error("GitHub file response missing content"))?;
    let sha = object
        .get("sha")
        .and_then(Value::as_str)
        .ok_or_else(|| JsonRpcError::internal_error("GitHub file response missing sha"))?
        .to_string();
    let size = object
        .get("size")
        .and_then(Value::as_u64)
        .ok_or_else(|| JsonRpcError::internal_error("GitHub file response missing size"))?;

    let decoded = decode_github_file_content(content)?;
    let decoded = String::from_utf8(decoded).map_err(|err| {
        JsonRpcError::internal_error(format!("GitHub file content is not valid UTF-8: {err}"))
    })?;

    Ok(GithubRepositoryFile {
        content: decoded,
        sha,
        size,
    })
}

fn search_code(
    client: &Client,
    args: &SearchCodeArguments,
    api_base_url: &str,
) -> Result<GithubCodeSearchResponse, JsonRpcError> {
    let owner = args.owner.trim();
    let repo = args.repo.trim();
    let query = args.query.trim();
    if owner.is_empty() {
        return Err(JsonRpcError::invalid_params(
            "github.search_code owner must not be empty",
        ));
    }
    if repo.is_empty() {
        return Err(JsonRpcError::invalid_params(
            "github.search_code repo must not be empty",
        ));
    }
    if query.is_empty() {
        return Err(JsonRpcError::invalid_params(
            "github.search_code query must not be empty",
        ));
    }

    let url = format!("{api_base_url}/search/code");
    let search_query = format!("{query} repo:{owner}/{repo}");
    let mut params: Vec<(&str, String)> = vec![("q", search_query)];
    if let Some(per_page) = args.per_page {
        params.push(("per_page", per_page.clamp(1, 100).to_string()));
    }
    let token = github_token()?;

    let response = send_github_request(
        || {
            let mut request = client.get(&url);
            request = request.bearer_auth(&token);
            request.query(&params)
        },
        "search code",
    )?;

    let status = response.status();
    let body = response
        .text()
        .map_err(|err| JsonRpcError::internal_error(format!("read GitHub response: {err}")))?;
    if !status.is_success() {
        return Err(JsonRpcError::internal_error(format!(
            "GitHub API returned {status}: {}",
            body.trim()
        )));
    }

    serde_json::from_str(&body).map_err(|err| {
        JsonRpcError::internal_error(format!("parse GitHub code search response: {err}"))
    })
}

fn comment_on_issue(
    client: &Client,
    args: &CommentIssueArguments,
) -> Result<GithubIssueComment, JsonRpcError> {
    let url = format!(
        "https://api.github.com/repos/{}/{}/issues/{}/comments",
        args.owner, args.repo, args.number
    );
    let payload = serde_json::json!({ "body": args.body });
    let token = github_token()?;

    let response = send_github_request(
        || {
            let mut request = client.post(&url);
            request = request.bearer_auth(&token);
            request.json(&payload)
        },
        "comment on issue",
    )?;

    let status = response.status();
    let body = response
        .text()
        .map_err(|err| JsonRpcError::internal_error(format!("read GitHub response: {err}")))?;
    if !status.is_success() {
        return Err(JsonRpcError::internal_error(format!(
            "GitHub API returned {status}: {}",
            body.trim()
        )));
    }

    serde_json::from_str(&body).map_err(|err| {
        JsonRpcError::internal_error(format!("parse GitHub comment response: {err}"))
    })
}

fn create_repo_label(client: &Client, args: &CreateLabelArguments) -> Result<Value, JsonRpcError> {
    let url = format!(
        "https://api.github.com/repos/{}/{}/labels",
        args.owner, args.repo
    );
    let mut payload = serde_json::json!({
        "name": args.name,
        "color": args.color,
    });
    if let Some(description) = &args.description {
        payload["description"] = Value::String(description.clone());
    }
    let token = github_token()?;

    let response = send_github_request(
        || {
            let mut request = client.post(&url);
            request = request.bearer_auth(&token);
            request.json(&payload)
        },
        "create label",
    )?;

    let status = response.status();
    let body = response
        .text()
        .map_err(|err| JsonRpcError::internal_error(format!("read GitHub response: {err}")))?;
    if !status.is_success() {
        return Err(JsonRpcError::internal_error(format!(
            "GitHub API returned {status}: {}",
            body.trim()
        )));
    }

    serde_json::from_str(&body)
        .map_err(|err| JsonRpcError::internal_error(format!("parse GitHub label response: {err}")))
}

fn list_commits(client: &Client, args: &ListCommitsArguments) -> Result<Vec<Value>, JsonRpcError> {
    let url = format!(
        "https://api.github.com/repos/{}/{}/commits",
        args.owner, args.repo
    );
    let mut query: Vec<(&str, String)> = Vec::with_capacity(6);
    if let Some(sha) = &args.sha {
        query.push(("sha", sha.clone()));
    }
    if let Some(path) = &args.path {
        query.push(("path", path.clone()));
    }
    if let Some(since) = &args.since {
        query.push(("since", since.clone()));
    }
    if let Some(until) = &args.until {
        query.push(("until", until.clone()));
    }
    query.push((
        "per_page",
        args.per_page.unwrap_or(30).clamp(1, 100).to_string(),
    ));
    let token = github_token()?;

    let response = send_github_request(
        || {
            let mut request = client.get(&url);
            request = request.bearer_auth(&token);
            request.query(&query)
        },
        "list commits",
    )?;

    let status = response.status();
    let body = response
        .text()
        .map_err(|err| JsonRpcError::internal_error(format!("read GitHub response: {err}")))?;
    if !status.is_success() {
        return Err(JsonRpcError::internal_error(format!(
            "GitHub API returned {status}: {}",
            body.trim()
        )));
    }

    let commits: Vec<Value> = serde_json::from_str(&body).map_err(|err| {
        JsonRpcError::internal_error(format!("parse GitHub commits response: {err}"))
    })?;
    Ok(commits
        .into_iter()
        .map(|c| {
            serde_json::json!({
                "sha": c["sha"],
                "message": c["commit"]["message"],
                "author": c["commit"]["author"]["name"],
                "date": c["commit"]["author"]["date"],
                "html_url": c["html_url"]
            })
        })
        .collect())
}

fn get_branch(client: &Client, args: &GetBranchArguments) -> Result<Value, JsonRpcError> {
    let url = format!(
        "https://api.github.com/repos/{}/{}/branches/{}",
        args.owner, args.repo, args.branch
    );
    let token = github_token()?;

    let response = send_github_request(
        || {
            let mut request = client.get(&url);
            request = request.bearer_auth(&token);
            request
        },
        "get branch",
    )?;

    let status = response.status();
    let body = response
        .text()
        .map_err(|err| JsonRpcError::internal_error(format!("read GitHub response: {err}")))?;
    if !status.is_success() {
        return Err(JsonRpcError::internal_error(format!(
            "GitHub API returned {status}: {}",
            body.trim()
        )));
    }

    serde_json::from_str(&body)
        .map_err(|err| JsonRpcError::internal_error(format!("parse GitHub branch response: {err}")))
}

fn compare_branches(
    client: &Client,
    args: &CompareBranchesArguments,
) -> Result<Value, JsonRpcError> {
    let url = format!(
        "https://api.github.com/repos/{}/{}/compare/{}...{}",
        args.owner, args.repo, args.base, args.head
    );
    let token = github_token()?;

    let response = send_github_request(
        || {
            let mut request = client.get(&url);
            request = request.bearer_auth(&token);
            request
        },
        "compare branches",
    )?;

    let status = response.status();
    let body = response
        .text()
        .map_err(|err| JsonRpcError::internal_error(format!("read GitHub response: {err}")))?;
    if !status.is_success() {
        return Err(JsonRpcError::internal_error(format!(
            "GitHub API returned {status}: {}",
            body.trim()
        )));
    }

    serde_json::from_str(&body).map_err(|err| {
        JsonRpcError::internal_error(format!("parse GitHub comparison response: {err}"))
    })
}

fn decode_github_file_content(content: &str) -> Result<Vec<u8>, JsonRpcError> {
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    BASE64
        .decode(compact.as_bytes())
        .map_err(|err| JsonRpcError::internal_error(format!("decode GitHub file content: {err}")))
}

fn summarize_pull_request(
    pr: &GithubPullRequestDetails,
    reviews: &[GithubPullRequestReview],
) -> Value {
    let latest_review_state = reviews
        .iter()
        .filter_map(|review| {
            review
                .submitted_at
                .as_ref()
                .map(|submitted_at| (submitted_at.as_str(), review.state.as_str()))
        })
        .max_by_key(|(submitted_at, _)| *submitted_at)
        .map(|(_, state)| state);

    let mut review_counts = serde_json::Map::new();
    for state in [
        GithubReviewState::Approved,
        GithubReviewState::ChangesRequested,
        GithubReviewState::Commented,
        GithubReviewState::Dismissed,
        GithubReviewState::Pending,
    ] {
        let count = reviews
            .iter()
            .filter(|review| review.state == state)
            .count();
        review_counts.insert(state.as_str().to_string(), Value::from(count as u64));
    }

    serde_json::json!({
        "pull_request": {
            "number": pr.number,
            "title": pr.title.clone(),
            "body": pr.body.clone(),
            "state": pr.state.clone(),
            "draft": pr.draft,
            "locked": pr.locked,
            "merged": pr.merged,
            "merged_at": pr.merged_at.clone(),
            "merge_commit_sha": pr.merge_commit_sha.clone(),
            "created_at": pr.created_at.clone(),
            "updated_at": pr.updated_at.clone(),
            "closed_at": pr.closed_at.clone(),
            "url": pr.url.clone(),
            "html_url": pr.html_url.clone(),
            "diff_url": pr.diff_url.clone(),
            "patch_url": pr.patch_url.clone(),
            "issue_url": pr.issue_url.clone(),
            "author": pr.user.as_ref().map(|user| user.login.clone()),
            "labels": pr.labels.iter().map(|label| label.name.clone()).collect::<Vec<_>>(),
            "assignees": pr.assignees.iter().map(|user| user.login.clone()).collect::<Vec<_>>(),
            "requested_reviewers": pr.requested_reviewers.iter().map(|user| user.login.clone()).collect::<Vec<_>>(),
            "head": {
                "label": pr.head.label.clone(),
                "ref": pr.head.ref_name.clone(),
                "sha": pr.head.sha.clone(),
                "repo": pr.head.repo.as_ref().map(|repo| serde_json::json!({
                    "full_name": repo.full_name.clone(),
                    "html_url": repo.html_url.clone()
                })),
                "author": pr.head.user.as_ref().map(|user| user.login.clone())
            },
            "base": {
                "label": pr.base.label.clone(),
                "ref": pr.base.ref_name.clone(),
                "sha": pr.base.sha.clone(),
                "repo": pr.base.repo.as_ref().map(|repo| serde_json::json!({
                    "full_name": repo.full_name.clone(),
                    "html_url": repo.html_url.clone()
                })),
                "author": pr.base.user.as_ref().map(|user| user.login.clone())
            },
            "diff_stats": {
                "additions": pr.additions,
                "deletions": pr.deletions,
                "changed_files": pr.changed_files,
                "commits": pr.commits,
                "comments": pr.comments,
                "review_comments": pr.review_comments
            },
            "mergeability": {
                "mergeable": pr.mergeable,
                "mergeable_state": pr.mergeable_state,
                "maintainer_can_modify": pr.maintainer_can_modify
            },
            "review_state": {
                "latest": latest_review_state,
                "counts": review_counts,
                "reviews": reviews.iter().map(|review| serde_json::json!({
                    "id": review.id,
                    "state": review.state.as_str(),
                    "body": review.body,
                    "submitted_at": review.submitted_at,
                    "commit_id": review.commit_id,
                    "html_url": review.html_url,
                    "author": review.user.as_ref().map(|user| user.login.clone())
                })).collect::<Vec<_>>()
            }
        }
    })
}

fn summarize_pull_requests(prs: &[GithubPullRequest]) -> Value {
    serde_json::json!({
        "pull_requests": prs.iter().map(|pr| {
            serde_json::json!({
                "title": pr.title.clone(),
                "number": pr.number,
                "author": pr.user.as_ref().map(|user| user.login.clone()),
                "labels": pr.labels.iter().map(|label| label.name.clone()).collect::<Vec<_>>()
            })
        }).collect::<Vec<_>>()
    })
}

fn summarize_issues(issues: &[GithubIssue]) -> Value {
    serde_json::json!({
        "issues": issues.iter().map(|issue| {
            serde_json::json!({
                "number": issue.number,
                "title": issue.title.clone(),
                "state": issue.state.clone(),
                "labels": issue.labels.iter().map(|label| label.name.clone()).collect::<Vec<_>>(),
                "assignee": issue.assignee.as_ref().map(|user| user.login.clone()),
                "created_at": issue.created_at.clone()
            })
        }).collect::<Vec<_>>()
    })
}

fn summarize_code_search(results: &GithubCodeSearchResponse) -> Value {
    serde_json::json!({
        "total_count": results.total_count,
        "incomplete_results": results.incomplete_results,
        "items": results.items.iter().map(|item| {
            serde_json::json!({
                "name": item.name.clone(),
                "path": item.path.clone(),
                "sha": item.sha.clone(),
                "html_url": item.html_url.clone(),
                "git_url": item.git_url.clone(),
                "repository": {
                    "full_name": item.repository.full_name.clone(),
                    "html_url": item.repository.html_url.clone(),
                },
                "score": item.score,
                "text_matches": &item.text_matches,
            })
        }).collect::<Vec<_>>()
    })
}

#[derive(Debug)]
struct GithubRepositoryFile {
    content: String,
    sha: String,
    size: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn initialize_returns_server_capabilities() {
        let result = handle_initialize();

        assert_eq!(result["protocolVersion"], MCP_PROTOCOL_VERSION);
        assert_eq!(result["capabilities"]["tools"], json!({}));
        assert_eq!(result["serverInfo"]["name"], "roko-mcp-github");
        assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn tools_list_returns_all_tool_definitions() {
        let result = handle_tools_list();
        let tools = result["tools"].as_array().expect("tools array");

        assert_eq!(tools.len(), 19);
        assert_eq!(tools[0]["name"], "github.list_prs");
        assert_eq!(tools[18]["name"], "github.get_actions_status");

        let get_pr = tools
            .iter()
            .find(|tool| tool["name"] == "github.get_pr")
            .expect("github.get_pr tool");
        assert_eq!(
            get_pr["description"],
            "Get a pull request with diff stats and review summary."
        );
        let required = get_pr["inputSchema"]["required"]
            .as_array()
            .expect("required array");
        assert!(required.contains(&json!("owner")));
        assert!(required.contains(&json!("repo")));
        assert!(required.contains(&json!("number")));
        assert!(
            get_pr["inputSchema"]["properties"]
                .get("include_diff")
                .is_none()
        );
    }

    /// Parses `arguments` as the handler of tool `name` does.
    fn parse_tool_arguments(name: &str, arguments: Value) -> Result<(), serde_json::Error> {
        fn parse<T: serde::de::DeserializeOwned>(
            arguments: Value,
        ) -> Result<(), serde_json::Error> {
            serde_json::from_value::<T>(arguments).map(drop)
        }
        match name {
            "github.list_prs" => parse::<ListPrsArguments>(arguments),
            "github.get_pr" => parse::<GetPrArguments>(arguments),
            "github.create_pr" => parse::<CreatePrArguments>(arguments),
            "github.comment_pr" => parse::<CommentPrArguments>(arguments),
            "github.review_pr" => parse::<ReviewPrArguments>(arguments),
            "github.merge_pr" => parse::<MergePrArguments>(arguments),
            "github.list_issues" => parse::<ListIssuesArguments>(arguments),
            "github.create_issue" => parse::<CreateIssueArguments>(arguments),
            "github.comment_issue" => parse::<CommentIssueArguments>(arguments),
            "github.close_issue" => parse::<CloseIssueArguments>(arguments),
            "github.add_labels" => parse::<AddLabelsArguments>(arguments),
            "github.create_label" => parse::<CreateLabelArguments>(arguments),
            "github.get_file" => parse::<GetFileArguments>(arguments),
            "github.search_code" => parse::<SearchCodeArguments>(arguments),
            "github.list_commits" => parse::<ListCommitsArguments>(arguments),
            "github.create_branch" => parse::<CreateBranchArguments>(arguments),
            "github.get_branch" => parse::<GetBranchArguments>(arguments),
            "github.compare_branches" => parse::<CompareBranchesArguments>(arguments),
            "github.get_actions_status" => parse::<GetActionsStatusArguments>(arguments),
            other => panic!("no argument type for tool {other}"),
        }
    }

    /// A value `schema` allows: its first `enum` value, a one-item array of
    /// its `items`, or an object of its properties (the required ones only
    /// when `required_only`).
    fn sample(schema: &Value, required_only: bool) -> Value {
        if let Some(first) = schema["enum"].as_array().and_then(|values| values.first()) {
            return first.clone();
        }
        match schema["type"].as_str() {
            Some("string") => json!("x"),
            Some("integer") => json!(1),
            Some("boolean") => json!(true),
            Some("array") => json!([sample(&schema["items"], required_only)]),
            Some("object") => {
                let required = schema["required"].as_array().cloned().unwrap_or_default();
                let properties = schema["properties"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                Value::Object(
                    properties
                        .iter()
                        .filter(|(name, _)| !required_only || required.contains(&json!(name)))
                        .map(|(name, property)| (name.clone(), sample(property, required_only)))
                        .collect(),
                )
            }
            other => panic!("no sample for a schema of type {other:?}: {schema}"),
        }
    }

    /// bug-d8c742: each tool's handler takes what its schema offers and
    /// nothing more: every property the schema lists, only the required
    /// ones, and no property the schema does not list
    /// (`additionalProperties: false`).
    #[test]
    fn tool_schemas_match_handler_arguments() {
        let tools = handle_tools_list();
        for tool in tools["tools"].as_array().expect("tools array") {
            let name = tool["name"].as_str().expect("tool name");
            let schema = &tool["inputSchema"];
            if let Err(error) = parse_tool_arguments(name, sample(schema, false)) {
                panic!("{name} refuses the properties its schema lists: {error}");
            }
            if let Err(error) = parse_tool_arguments(name, sample(schema, true)) {
                panic!("{name} refuses its schema's required properties alone: {error}");
            }
            let mut extra = sample(schema, false);
            extra["not_in_the_schema"] = json!(1);
            assert!(
                parse_tool_arguments(name, extra).is_err(),
                "{name} takes a property its schema does not list"
            );
        }
    }

    /// Every tool says what it does in the MCP spec's hints, so a client
    /// need not fall back to the spec's defaults (open world, destructive):
    /// each reaches GitHub, the reads change nothing, and only a merge and a
    /// close are more than additive. roko-std's catalog
    /// (`roko_std::tool::builtin::github`) splits reads from writes the same
    /// way.
    #[test]
    fn tools_list_declares_each_tools_hints() {
        const READS: [&str; 9] = [
            "github.list_prs",
            "github.get_pr",
            "github.list_issues",
            "github.get_file",
            "github.search_code",
            "github.list_commits",
            "github.get_branch",
            "github.compare_branches",
            "github.get_actions_status",
        ];
        const DESTRUCTIVE: [&str; 2] = ["github.merge_pr", "github.close_issue"];
        let result = handle_tools_list();
        for tool in result["tools"].as_array().expect("tools array") {
            let name = tool["name"].as_str().expect("name");
            let hints = &tool["annotations"];
            let read_only = READS.contains(&name);
            assert_eq!(hints["readOnlyHint"], json!(read_only), "{name}");
            assert_eq!(hints["openWorldHint"], json!(true), "{name}");
            assert_eq!(hints["idempotentHint"], json!(read_only), "{name}");
            if read_only {
                assert!(hints.get("destructiveHint").is_none(), "{name}");
            } else {
                assert_eq!(
                    hints["destructiveHint"],
                    json!(DESTRUCTIVE.contains(&name)),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn decode_github_file_content_strips_whitespace_and_decodes_base64() {
        let decoded = decode_github_file_content("SGVs\nbG8gV29y\nbGQh").expect("decoded");

        assert_eq!(decoded, b"Hello World!");
    }

    #[test]
    fn low_rate_limit_delay_triggers_below_threshold() {
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-remaining", HeaderValue::from_static("9"));

        assert_eq!(low_rate_limit_delay(&headers), Some(Duration::from_secs(1)));
    }

    #[test]
    fn low_rate_limit_delay_does_not_trigger_at_threshold() {
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-remaining", HeaderValue::from_static("10"));

        assert_eq!(low_rate_limit_delay(&headers), None);
    }

    #[test]
    fn exponential_backoff_delay_doubles_and_caps() {
        assert_eq!(exponential_backoff_delay(0), Duration::from_secs(1));
        assert_eq!(exponential_backoff_delay(1), Duration::from_secs(2));
        assert_eq!(exponential_backoff_delay(6), Duration::from_secs(30));
    }

    #[test]
    fn retry_after_delay_parses_delta_seconds_and_http_dates() {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("3"));
        assert_eq!(retry_after_delay(&headers), Some(Duration::from_secs(3)));

        let retry_after = chrono::Utc::now() + chrono::Duration::seconds(10);
        headers.insert(
            RETRY_AFTER,
            HeaderValue::from_str(&retry_after.to_rfc2822()).expect("valid retry-after header"),
        );

        let delay = retry_after_delay(&headers).expect("date retry-after");
        assert!(
            delay.as_secs() <= 10 && delay.as_secs() >= 8,
            "expected a short delay, got {delay:?}"
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn summarize_pull_request_includes_diff_stats_and_review_state() {
        let pr = GithubPullRequestDetails {
            url: "https://api.github.com/repos/octo/hello-world/pulls/17".to_string(),
            html_url: Some("https://github.com/octo/hello-world/pull/17".to_string()),
            diff_url: Some("https://github.com/octo/hello-world/pull/17.diff".to_string()),
            patch_url: Some("https://github.com/octo/hello-world/pull/17.patch".to_string()),
            issue_url: Some("https://api.github.com/repos/octo/hello-world/issues/17".to_string()),
            number: 17,
            state: "open".to_string(),
            title: "Fix login flow".to_string(),
            body: Some("This fixes the login redirect.".to_string()),
            locked: false,
            draft: false,
            merged: false,
            merged_at: None,
            merge_commit_sha: None,
            created_at: Some("2026-04-08T10:00:00Z".to_string()),
            updated_at: Some("2026-04-08T12:00:00Z".to_string()),
            closed_at: None,
            additions: 12,
            deletions: 3,
            changed_files: 2,
            commits: 4,
            comments: 1,
            review_comments: 5,
            maintainer_can_modify: true,
            mergeable: Some(true),
            mergeable_state: Some("clean".to_string()),
            user: Some(GithubUser {
                login: "octocat".to_string(),
            }),
            labels: vec![GithubLabel {
                name: "bug".to_string(),
            }],
            assignees: vec![GithubUser {
                login: "maintainer".to_string(),
            }],
            requested_reviewers: vec![GithubUser {
                login: "reviewer".to_string(),
            }],
            head: GithubBranchRef {
                label: "octo:feature/login-fix".to_string(),
                ref_name: "feature/login-fix".to_string(),
                sha: "abc123".to_string(),
                user: Some(GithubUser {
                    login: "octo".to_string(),
                }),
                repo: Some(GithubRepositoryRef {
                    full_name: "octo/hello-world".to_string(),
                    html_url: Some("https://github.com/octo/hello-world".to_string()),
                }),
            },
            base: GithubBranchRef {
                label: "octo:main".to_string(),
                ref_name: "main".to_string(),
                sha: "def456".to_string(),
                user: Some(GithubUser {
                    login: "octo".to_string(),
                }),
                repo: Some(GithubRepositoryRef {
                    full_name: "octo/hello-world".to_string(),
                    html_url: Some("https://github.com/octo/hello-world".to_string()),
                }),
            },
        };
        let reviews = vec![
            GithubPullRequestReview {
                id: 1,
                state: GithubReviewState::Approved,
                body: Some("Looks good".to_string()),
                submitted_at: Some("2026-04-08T11:00:00Z".to_string()),
                commit_id: Some("abc123".to_string()),
                html_url: Some("https://github.com/octo/hello-world/pull/17#review-1".to_string()),
                user: Some(GithubUser {
                    login: "reviewer".to_string(),
                }),
            },
            GithubPullRequestReview {
                id: 2,
                state: GithubReviewState::Commented,
                body: Some("One note".to_string()),
                submitted_at: Some("2026-04-08T13:00:00Z".to_string()),
                commit_id: Some("abc123".to_string()),
                html_url: Some("https://github.com/octo/hello-world/pull/17#review-2".to_string()),
                user: Some(GithubUser {
                    login: "reviewer".to_string(),
                }),
            },
        ];

        let summary = summarize_pull_request(&pr, &reviews);

        assert_eq!(summary["pull_request"]["number"], 17);
        assert_eq!(summary["pull_request"]["diff_stats"]["additions"], 12);
        assert_eq!(summary["pull_request"]["diff_stats"]["changed_files"], 2);
        assert_eq!(
            summary["pull_request"]["review_state"]["latest"],
            "COMMENTED"
        );
        assert_eq!(
            summary["pull_request"]["review_state"]["counts"]["APPROVED"],
            1
        );
        assert_eq!(
            summary["pull_request"]["review_state"]["counts"]["COMMENTED"],
            1
        );
        assert_eq!(
            summary["pull_request"]["head"]["repo"]["full_name"],
            "octo/hello-world"
        );
    }

    #[test]
    fn tools_call_rejects_missing_get_pr_args() {
        let err = handle_tools_call(json!({
            "name": "github.get_pr",
            "arguments": {
                "owner": "octo",
                "repo": "hello-world"
            }
        }))
        .expect_err("missing number should fail");

        assert_eq!(err.code, JsonRpcError::INVALID_REQUEST);
        assert!(err.message.contains("github.get_pr"));
    }

    #[test]
    fn tools_call_rejects_unknown_tool_names() {
        let err = handle_tools_call(json!({
            "name": "github.not_real",
            "arguments": {}
        }))
        .expect_err("unknown tool should fail");

        assert_eq!(err.code, JsonRpcError::INVALID_REQUEST);
        assert!(err.message.contains("unknown tool"));
    }

    #[test]
    fn summarize_pull_requests_extracts_expected_fields() {
        let prs = vec![
            GithubPullRequest {
                title: "Fix login flow".to_string(),
                number: 17,
                user: Some(GithubUser {
                    login: "octocat".to_string(),
                }),
                labels: vec![
                    GithubLabel {
                        name: "bug".to_string(),
                    },
                    GithubLabel {
                        name: "priority".to_string(),
                    },
                ],
            },
            GithubPullRequest {
                title: "Update docs".to_string(),
                number: 18,
                user: None,
                labels: vec![],
            },
        ];

        let summary = summarize_pull_requests(&prs);

        assert_eq!(
            summary,
            json!({
                "pull_requests": [
                    {
                        "title": "Fix login flow",
                        "number": 17,
                        "author": "octocat",
                        "labels": ["bug", "priority"]
                    },
                    {
                        "title": "Update docs",
                        "number": 18,
                        "author": null,
                        "labels": []
                    }
                ]
            })
        );
    }

    #[test]
    fn summarize_issues_extracts_expected_fields() {
        let issues = vec![
            GithubIssue {
                number: 101,
                title: "Bug: login redirect".to_string(),
                state: "open".to_string(),
                labels: vec![
                    GithubLabel {
                        name: "bug".to_string(),
                    },
                    GithubLabel {
                        name: "urgent".to_string(),
                    },
                ],
                assignee: Some(GithubUser {
                    login: "octocat".to_string(),
                }),
                created_at: Some("2026-04-08T09:00:00Z".to_string()),
                pull_request: None,
            },
            GithubIssue {
                number: 102,
                title: "Add docs".to_string(),
                state: "closed".to_string(),
                labels: vec![],
                assignee: None,
                created_at: None,
                pull_request: None,
            },
        ];

        let summary = summarize_issues(&issues);

        assert_eq!(
            summary,
            json!({
                "issues": [
                    {
                        "number": 101,
                        "title": "Bug: login redirect",
                        "state": "open",
                        "labels": ["bug", "urgent"],
                        "assignee": "octocat",
                        "created_at": "2026-04-08T09:00:00Z"
                    },
                    {
                        "number": 102,
                        "title": "Add docs",
                        "state": "closed",
                        "labels": [],
                        "assignee": null,
                        "created_at": null
                    }
                ]
            })
        );
    }

    #[test]
    fn search_code_queries_the_repositories_endpoint_and_summarizes_results() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr");

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept request");
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut request_line = String::new();
            reader
                .read_line(&mut request_line)
                .expect("read request line");
            assert!(
                request_line.starts_with(
                    "GET /search/code?q=handle_search+repo%3Aocto%2Fhello-world&per_page=2 HTTP/1.1"
                ),
                "unexpected request line: {request_line}"
            );

            loop {
                let mut header_line = String::new();
                reader.read_line(&mut header_line).expect("read header");
                if header_line.trim_end().is_empty() {
                    break;
                }
            }

            let body = serde_json::json!({
                "total_count": 1,
                "incomplete_results": false,
                "items": [
                    {
                        "name": "mod.rs",
                        "path": "crates/roko-agent/src/mcp/mod.rs",
                        "sha": "abc123",
                        "html_url": "https://github.com/octo/hello-world/blob/main/crates/roko-agent/src/mcp/mod.rs",
                        "git_url": "https://api.github.com/repos/octo/hello-world/git/blobs/abc123",
                        "repository": {
                            "full_name": "octo/hello-world",
                            "html_url": "https://github.com/octo/hello-world"
                        },
                        "score": 42.5
                    }
                ]
            })
            .to_string();

            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream
                .write_all(response.as_bytes())
                .expect("write response");
        });

        let client = github_client().expect("client");
        let args = SearchCodeArguments {
            query: "handle_search".to_string(),
            owner: "octo".to_string(),
            repo: "hello-world".to_string(),
            per_page: Some(2),
        };

        let results = search_code(&client, &args, &format!("http://{addr}")).expect("search code");
        let summary = summarize_code_search(&results);

        assert_eq!(summary["total_count"], 1);
        assert_eq!(summary["incomplete_results"], false);
        assert_eq!(summary["items"][0]["name"], "mod.rs");
        assert_eq!(
            summary["items"][0]["repository"]["full_name"],
            "octo/hello-world"
        );
        assert_eq!(summary["items"][0]["score"], 42.5);

        server.join().expect("server thread");
    }

    #[test]
    fn create_issue_posts_expected_payload_and_returns_url() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr");

        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept request");
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut request_line = String::new();
            reader
                .read_line(&mut request_line)
                .expect("read request line");
            assert!(request_line.starts_with("POST /repos/octo/hello-world/issues HTTP/1.1"));

            let mut content_length = 0usize;
            loop {
                let mut header_line = String::new();
                reader.read_line(&mut header_line).expect("read header");
                let header = header_line.trim_end();
                if header.is_empty() {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length: ") {
                    content_length = value.parse().expect("parse content length");
                }
            }

            let mut body = vec![0u8; content_length];
            reader.read_exact(&mut body).expect("read request body");
            let body_json: Value = serde_json::from_slice(&body).expect("parse request body");
            assert_eq!(
                body_json,
                json!({
                    "title": "Bug: login redirect",
                    "body": "This blocks sign-in.",
                    "labels": ["bug", "urgent"],
                    "assignees": ["octocat", "maintainer"]
                })
            );

            let mut writer = stream;
            let response_body = json!({
                "number": 101,
                "html_url": "https://github.com/octo/hello-world/issues/101"
            })
            .to_string();
            write!(
                writer,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            )
            .expect("write response");
        });

        let client = GitHubClient::new("test-token")
            .expect("client")
            .with_api_base(format!("http://{addr}"));
        let args = CreateIssueArguments {
            owner: "octo".to_string(),
            repo: "hello-world".to_string(),
            title: "Bug: login redirect".to_string(),
            body: "This blocks sign-in.".to_string(),
            labels: Some(vec!["bug".to_string(), "urgent".to_string()]),
            assignees: Some(vec!["octocat".to_string(), "maintainer".to_string()]),
        };

        let (number, html_url) = client
            .create_issue_with_assignees(
                &args.owner,
                &args.repo,
                &args.title,
                &args.body,
                args.labels.as_deref().unwrap_or_default(),
                args.assignees.as_deref().unwrap_or_default(),
            )
            .expect("create issue");
        assert_eq!(number, 101);
        assert_eq!(html_url, "https://github.com/octo/hello-world/issues/101");

        server.join().expect("server thread");
    }

    #[test]
    fn list_issues_queries_expected_params_and_filters_pull_requests() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr");

        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept request");
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut request_line = String::new();
            reader
                .read_line(&mut request_line)
                .expect("read request line");
            assert!(request_line.starts_with("GET /repos/octo/hello-world/issues?"));

            loop {
                let mut header_line = String::new();
                reader.read_line(&mut header_line).expect("read header");
                let header = header_line.trim_end();
                if header.is_empty() {
                    break;
                }
            }

            let mut writer = stream;
            let response_body = json!([
                {
                    "number": 101,
                    "title": "Bug: login redirect",
                    "state": "open",
                    "labels": [
                        {"name": "bug"},
                        {"name": "urgent"}
                    ],
                    "assignee": {"login": "octocat"},
                    "created_at": "2026-04-08T09:00:00Z"
                },
                {
                    "number": 202,
                    "title": "Actually a pull request",
                    "state": "open",
                    "labels": [],
                    "created_at": "2026-04-08T10:00:00Z",
                    "pull_request": {}
                }
            ])
            .to_string();
            write!(
                writer,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            )
            .expect("write response");
        });

        let client = GitHubClient::new("test-token")
            .expect("client")
            .with_api_base(format!("http://{addr}"));
        let args = ListIssuesArguments {
            owner: "octo".to_string(),
            repo: "hello-world".to_string(),
            state: Some(IssueState::Open),
            labels: Some(vec!["bug".to_string(), "urgent".to_string()]),
            assignee: Some("octocat".to_string()),
            per_page: Some(50),
        };

        let issues_value = client
            .list_issues(
                &args.owner,
                &args.repo,
                args.state.unwrap_or(IssueState::Open).as_str(),
                args.labels.as_deref().unwrap_or_default(),
                args.assignee.as_deref(),
                args.per_page.unwrap_or(30),
            )
            .expect("list issues");
        let issues: Vec<GithubIssue> = serde_json::from_value::<Vec<GithubIssue>>(issues_value)
            .expect("parse issues")
            .into_iter()
            .filter(|issue: &GithubIssue| issue.pull_request.is_none())
            .collect();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].number, 101);
        assert_eq!(issues[0].title, "Bug: login redirect");
        assert_eq!(
            issues[0].assignee.as_ref().map(|user| user.login.as_str()),
            Some("octocat")
        );

        server.join().expect("server thread");
    }

    #[test]
    fn create_pull_request_posts_expected_payload_and_returns_url() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr");

        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept request");
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut request_line = String::new();
            reader
                .read_line(&mut request_line)
                .expect("read request line");
            assert!(request_line.starts_with("POST /repos/octo/hello-world/pulls HTTP/1.1"));

            let mut content_length = 0usize;
            loop {
                let mut header_line = String::new();
                reader.read_line(&mut header_line).expect("read header");
                let header = header_line.trim_end();
                if header.is_empty() {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length: ") {
                    content_length = value.parse().expect("parse content length");
                }
            }

            let mut body = vec![0u8; content_length];
            reader.read_exact(&mut body).expect("read request body");
            let body_json: Value = serde_json::from_slice(&body).expect("parse request body");
            assert_eq!(
                body_json,
                json!({
                    "title": "Fix login flow",
                    "body": "This fixes the login redirect.",
                    "head": "feature/login-fix",
                    "base": "main",
                    "draft": true
                })
            );

            let mut writer = stream;
            let response_body = json!({
                "number": 17,
                "html_url": "https://github.com/octo/hello-world/pull/17"
            })
            .to_string();
            write!(
                writer,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            )
            .expect("write response");
        });

        let client = GitHubClient::new("test-token")
            .expect("client")
            .with_api_base(format!("http://{addr}"));
        let args = CreatePrArguments {
            owner: "octo".to_string(),
            repo: "hello-world".to_string(),
            title: "Fix login flow".to_string(),
            body: "This fixes the login redirect.".to_string(),
            head: "feature/login-fix".to_string(),
            base: "main".to_string(),
            draft: Some(true),
        };

        let (number, html_url) = client
            .create_pr(
                &args.owner,
                &args.repo,
                &args.title,
                &args.body,
                &args.head,
                &args.base,
                args.draft.unwrap_or(false),
            )
            .expect("create pr");
        assert_eq!(number, 17);
        assert_eq!(html_url, "https://github.com/octo/hello-world/pull/17");

        server.join().expect("server thread");
    }

    #[test]
    fn submit_pull_request_review_posts_expected_payload_and_returns_review() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr");

        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept request");
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut request_line = String::new();
            reader
                .read_line(&mut request_line)
                .expect("read request line");
            assert!(
                request_line.starts_with("POST /repos/octo/hello-world/pulls/17/reviews HTTP/1.1")
            );

            let mut content_length = 0usize;
            loop {
                let mut header_line = String::new();
                reader.read_line(&mut header_line).expect("read header");
                let header = header_line.trim_end();
                if header.is_empty() {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length: ") {
                    content_length = value.parse().expect("parse content length");
                }
            }

            let mut body = vec![0u8; content_length];
            reader.read_exact(&mut body).expect("read request body");
            let body_json: Value = serde_json::from_slice(&body).expect("parse request body");
            assert_eq!(
                body_json,
                json!({
                    "body": "Looks good to me.",
                    "event": "APPROVE"
                })
            );

            let mut writer = stream;
            let response_body = json!({
                "id": 88,
                "state": "APPROVED",
                "body": "Looks good to me.",
                "submitted_at": "2026-04-08T15:30:00Z",
                "commit_id": "abc123",
                "html_url": "https://github.com/octo/hello-world/pull/17#pullrequestreview-88",
                "user": {
                    "login": "octocat"
                }
            })
            .to_string();
            write!(
                writer,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            )
            .expect("write response");
        });

        let client = GitHubClient::new("test-token")
            .expect("client")
            .with_api_base(format!("http://{addr}"));
        let args = ReviewPrArguments {
            owner: "octo".to_string(),
            repo: "hello-world".to_string(),
            number: 17,
            body: "Looks good to me.".to_string(),
            event: GithubReviewEvent::Approve,
            comments: Vec::new(),
        };

        let review: GithubPullRequestReview = serde_json::from_value(
            client
                .review_pr(
                    &args.owner,
                    &args.repo,
                    args.number,
                    &args.body,
                    args.event.as_str(),
                    &[],
                )
                .expect("submit review"),
        )
        .expect("parse review");
        assert_eq!(review.id, 88);
        assert_eq!(review.state, GithubReviewState::Approved);
        assert_eq!(review.body.as_deref(), Some("Looks good to me."));
        assert_eq!(
            review.html_url.as_deref(),
            Some("https://github.com/octo/hello-world/pull/17#pullrequestreview-88")
        );

        server.join().expect("server thread");
    }

    #[test]
    fn merge_pull_request_puts_expected_payload_and_returns_merge_result() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr");

        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept request");
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut request_line = String::new();
            reader
                .read_line(&mut request_line)
                .expect("read request line");
            assert!(
                request_line.starts_with("PUT /repos/octo/hello-world/pulls/17/merge HTTP/1.1")
            );

            let mut content_length = 0usize;
            loop {
                let mut header_line = String::new();
                reader.read_line(&mut header_line).expect("read header");
                let header = header_line.trim_end();
                if header.is_empty() {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length: ") {
                    content_length = value.parse().expect("parse content length");
                }
            }

            let mut body = vec![0u8; content_length];
            reader.read_exact(&mut body).expect("read request body");
            let body_json: Value = serde_json::from_slice(&body).expect("parse request body");
            assert_eq!(
                body_json,
                json!({
                    "merge_method": "squash",
                    "commit_title": "Release v1.2.3"
                })
            );

            let mut writer = stream;
            let response_body = json!({
                "sha": "abc123",
                "merged": true,
                "message": "Pull Request successfully merged"
            })
            .to_string();
            write!(
                writer,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            )
            .expect("write response");
        });

        let client = GitHubClient::new("test-token")
            .expect("client")
            .with_api_base(format!("http://{addr}"));
        let args = MergePrArguments {
            owner: "octo".to_string(),
            repo: "hello-world".to_string(),
            number: 17,
            merge_method: MergeMethod::Squash,
            commit_title: Some("Release v1.2.3".to_string()),
        };

        let merge: GithubMergePullRequestResponse = serde_json::from_value(
            client
                .merge_pr_with_title(
                    &args.owner,
                    &args.repo,
                    args.number,
                    args.merge_method.as_str(),
                    args.commit_title.as_deref(),
                )
                .expect("merge pr"),
        )
        .expect("parse merge response");
        assert!(merge.merged);
        assert_eq!(merge.sha.as_deref(), Some("abc123"));
        assert_eq!(
            merge.message.as_deref(),
            Some("Pull Request successfully merged")
        );

        server.join().expect("server thread");
    }
}
