+++
id = "gap-a400b5"
kind = "gap"
title = "roko-std's grep matches its pattern literally and ignores the include filter its definition advertises; ACP sessions use it since find-b0ab90"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-std"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "6a97c2137"
source = "R2-6 (acp), find-b0ab90: ACP's own grep used ripgrep regex and a type filter (refactor round 2, 2026-12-16)"
discovered_from = "agent:R2-6 acp (refactor round 2, 2026-12-16)"
anchors = ["crates/roko-std/src/tool/builtin/grep.rs::search"]
links = { depends_on = [], blocks = [], related = ["find-b0ab90"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn grep_matches_a_regex_and_honours_include' crates/roko-std/tests/builtin_handlers.rs && cargo test -p roko-std --test builtin_handlers grep_matches_a_regex_and_honours_include"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:00:31Z"
commit = "6a97c2137"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:38Z"
forced = false
evidence = "6a97c2137: grep.rs compiles the pattern with the regex crate (literal fallback for an invalid regex) and filters files by the include glob (name, or worktree-relative path for a glob with a slash); grep_matches_a_regex_and_honours_include (crates/roko-std/tests/builtin_handlers.rs) was red and passes; rcargo test -p roko-std all pass"
+++

## Problem

roko-std's `grep` tool (`crates/roko-std/src/tool/builtin/grep.rs`) matches its `pattern` as a literal substring
(`line.contains(pattern)`; its doc calls this the day-one version, with a regex backend to follow), and it ignores
the `include` argument its own definition advertises ("Glob filter for files to search"). A model that sends a
regex such as `fn\s+main`, or `include: "*.rs"`, gets no match or every file.

Since find-b0ab90 an editor (ACP) session runs roko-std's `grep` too. ACP's own `grep` used ripgrep, so regex
patterns and a file-type filter worked there; the API-provider tool loops of plan runs have had the literal one all
along.

## Why it matters

Goal core. A tool whose definition promises what its handler ignores misleads every model that reads it; and the
editor sessions lost regex search when they moved to the shared tools.

## Where

- `crates/roko-std/src/tool/builtin/grep.rs`: `Handler::execute`, `search`.
- `crates/roko-std/src/tool/builtin/glob.rs`: `glob_matches`, `segment_match` (an `include` filter can use them).

## Plan

Match `pattern` as a regular expression with the `regex` crate roko-std already depends on, falling back to a
literal match when the pattern is no valid regex, and say so in the description; skip the files whose name (or,
for a pattern with `/`, whose worktree-relative path) the `include` glob does not match. Tests in
`crates/roko-std/tests/builtin_handlers.rs`: a regex pattern finds its line; `include: "*.rs"` keeps a `.txt` match out.

## Done when

The verify passes.
