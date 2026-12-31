+++
id = "gap-c14e25"
kind = "gap"
title = "roko plan generate --help and roko run --help describe SOURCE, --from-file and --complexity as the code does not behave"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/plan-run"]
created = 2026-10-27
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "c8bfd5b9f"
source = "gap-d2b605 (2026-10-27)"
discovered_from = "gap-d2b605"
anchors = ["crates/roko-cli/src/commands/plan.rs::PlanCmd", "crates/roko-cli/src/commands/run_cmd.rs::RunArgs", "crates/roko-cli/src/main.rs::RunComplexity"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["gap-d2b605", "bug-f12b2d"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qF 'free-text prompt, or path to a file' crates/roko-cli/src/commands/plan.rs && ! grep -qF 'Treat source as a file path' crates/roko-cli/src/commands/plan.rs && ! grep -rqF 'standard and complex write a plan first' crates/roko-cli/src/main.rs crates/roko-cli/src/commands/run_cmd.rs"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T22:41:16Z"
commit = "c8bfd5b9f"
forced = false
evidence = "plan generate --help: SOURCE is the request as free text (never a file to read; a markdown file it names is read for its checks when it states none), --from-file reads the request from its own file, and clap now refuses SOURCE with --from-file (conflicts_with) instead of dropping the words, the smaller clearly right change. roko run --help: --complexity says trivial and simple run one task, medium and complex write a plan (standard accepted for medium), and RunComplexity value descriptions say what each does, aliases included. docs/v3/28-CLI.md --from-file row updated. The item verify passes; checked against plan generate and run --help output of the built binary."
+++

## Problem

Three doc comments that clap prints in `--help` say what the code does not do:

- `PlanCmd::Generate::source` (`roko plan generate [SOURCE]...`): "Source: free-text prompt, or path
  to a file (spec, requirements, etc)." The words are always the request's text
  (`source.join(" ")`); a path among them is not read as the source. A markdown document of the
  workspace that the words name is read only for its checks, and only when the words state none
  (`plan_generate/source_checks.rs::named_documents`).
- `PlanCmd::Generate::from_file`: "Treat source as a file path to read (instead of inline text)."
  `--from-file <FROM_FILE>` takes its own path and reads that file; the words are then ignored.
- `Command::Run::complexity` (`roko run --complexity`): "trivial and simple run one task, standard
  and complex write a plan first." The values `--help` lists are `trivial`, `simple`, `medium` and
  `complex`; `standard` is an alias of `medium` (`RunComplexity`).

gap-d2b605 corrected these rows in `docs/v3/28-CLI.md`; it was docs-only, so the help text still
says the old thing.

## Why it matters

`--help` is the first reference an operator or agent reads. `roko plan generate docs/spec.txt`
gives the planner the words "docs/spec.txt" as the request, not the file's text, and
`--complexity standard` is a value `--help` does not list.

## Where

- `crates/roko-cli/src/commands/plan.rs::PlanCmd`: `Generate::source`, `Generate::from_file`.
- `crates/roko-cli/src/main.rs::Command`: `Run::complexity`, with the values of `RunComplexity`.

## Current state

Checked 2026-10-27 at 0c8c3d69a against the code paths named above.

## Plan

Rewrite the three doc comments from those code paths, in the words `docs/v3/28-CLI.md` now uses.

## Done when

`roko plan generate --help` and `roko run --help` describe the three as the code behaves, and
`[[verify]]` passes. The verify checks that the three stale sentences are gone; a reviewer reads the
new text against the code.

## Notes

Found while doing gap-d2b605. No behaviour changes: doc comments only. `--force-resume`'s stale help
text is bug-f12b2d, so it is left out here.

2026-12-22 sweep (0fce7fe60): still open. The two PlanCmd::Generate doc comments are unchanged at commands/plan.rs:162 and :164. 3153a3b81 moved roko run's options into RunArgs (commands/run_cmd.rs:130), and the stale --complexity sentence moved with them to run_cmd.rs:144-145; RunComplexity is still main.rs:146 (trivial, simple, medium with alias standard, complex). The verify's third clause still greps main.rs, which no longer holds that sentence, so it passes whatever run_cmd.rs says; it should grep run_cmd.rs.
