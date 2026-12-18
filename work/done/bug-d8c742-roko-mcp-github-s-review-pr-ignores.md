+++
id = "bug-d8c742"
kind = "bug"
title = "roko-mcp-github's review_pr ignores the inline comments its schema offers, and merge_pr refuses a call without the merge_method its schema calls optional"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-mcp-github"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "4e4ad1363"
source = "refactor round 2 (R2-N4 docs2) while documenting the tools' arguments for gap-752508"
discovered_from = "gap-752508"
anchors = ["crates/roko-mcp-github/src/main.rs::ReviewPrArguments", "crates/roko-mcp-github/src/main.rs::MergePrArguments", "crates/roko-std/src/tool/builtin/github.rs"]
links = { depends_on = [], blocks = [], related = ["gap-752508"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn tool_schemas_match_handler_arguments' crates/roko-mcp-github/src/main.rs && cargo test -p roko-mcp-github tool_schemas_match_handler_arguments"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T20:35:50Z"
commit = "4e4ad1363"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:38Z"
forced = false
evidence = "4e4ad1363: review_pr sends its inline comments (GitHubClient::review_pr takes ReviewComment), merge_method defaults to merge, list_issues names its states, every argument struct denies unknown fields; tool_schemas_match_handler_arguments was red and passes; review_pr_sends_its_inline_comments; rcargo test -p roko-mcp-github 42 pass"
+++

## Problem

`roko-mcp-github`'s `tools/list` schemas and the structs its handlers parse disagree on two tools
(`crates/roko-mcp-github/src/main.rs`):

- `github.review_pr` advertises an optional `comments` array (inline review comments with `path`, `line` and
  `body`), but `ReviewPrArguments` has no `comments` field and serde ignores unknown fields, so a model that sends
  inline comments gets a review without them and no error.
- `github.merge_pr`'s schema lists only `owner`, `repo` and `number` as required, but `MergePrArguments.merge_method`
  has no `#[serde(default)]`, so a call that leaves `merge_method` out, as the schema allows, fails with
  `invalid github.merge_pr args: missing field merge_method`.

Found by reading the code while documenting the tools' arguments (docs/v3/depth/19-tools/mcp-github.md, gap-752508);
no call was made.

## Why it matters

An agent follows the schema it is shown. One tool silently drops what the agent asked for (inline comments), the
other refuses a call the schema says is valid.

## Where

`crates/roko-mcp-github/src/main.rs`: the `github.review_pr` and `github.merge_pr` entries in the `tools/list`
builder, `ReviewPrArguments`, `MergePrArguments`, `handle_review_pr`, `handle_merge_pr`; `GitHubClient`'s review and
merge calls in `crates/roko-mcp-github/src/lib.rs`. roko-std carries the same schemas
(`crates/roko-std/src/tool/builtin/github.rs`).

## Plan

1. `review_pr`: either send `comments` to GitHub's create-review endpoint (it takes `comments` with `path`, `line`
   and `body`) or drop `comments` from both schemas.
2. `merge_pr`: either give `merge_method` a default (`[github] merge_method` is not visible to the server, so
   GitHub's own default, `merge`, or the schema's first value) or mark it required in both schemas.
3. Add `#[serde(deny_unknown_fields)]` to the argument structs, or a test that each schema's properties are the
   struct's fields, so the two cannot drift again.
4. Update docs/v3/depth/19-tools/mcp-github.md section 2.2, which states the current behaviour.

## Done when

A test pins each tool's schema to what its handler accepts (the verify below), and mcp-github.md describes the fixed
behaviour.
