+++
id = "gap-9ef2f1"
kind = "gap"
title = "CI hygiene: the Portal browser check is still continue-on-error after 12 green runs on ubuntu-24.04, and deny.toml keeps four advisory ignores that cargo-deny 0.22 never matches, since it reports unmaintained advisories only for direct dependencies"
status = "done"
triage = "verified"
severity = "p3"
goal = "release"
size = "S"
subsystem = ["ci"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "5fc77f7b6"
source = "refactor round 2026-12-09, worker W3 (the lead's task)"
discovered_from = "agent:W3 (refactor round 2026-12-09)"
anchors = [".github/workflows/ci.yml", "deny.toml"]
links = { depends_on = [], blocks = [], related = ["bug-044a2d", "bug-37a893", "find-8cc7ac"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "J=\"$(awk '/^  portal-browser:/{f=1;next} /^  [a-z][a-z-]*:$/{f=0} f' .github/workflows/ci.yml)\" && test -n \"$J\" && ! printf '%s\\n' \"$J\" | grep -q 'continue-on-error' && ! grep -Eq 'RUSTSEC-2024-0436|RUSTSEC-2024-0449|RUSTSEC-2026-0173|RUSTSEC-2026-0441' deny.toml && grep -Eq '^unmaintained = \"workspace\"' deny.toml && cargo deny check"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T15:14:22Z"
commit = "5fc77f7b6"
by = "W3 (refactor round 2026-12-09)"
executor = "claude-agent"
via = "manual"
model = "claude-opus-5-5"
forced = false
evidence = "5fc77f7b6: ci.yml's portal-browser job has no continue-on-error, after 12 of 12 green runs on ubuntu-24.04 since ed5325f43 (runs 44518589917 to 48122282751, 2026-11-19 to 2026-12-08). deny.toml sets unmaintained = workspace (cargo-deny 0.22's default) and drops the ignores RUSTSEC-2024-0436, RUSTSEC-2024-0449, RUSTSEC-2026-0173 and RUSTSEC-2026-0441. cargo deny --locked check passes with cargo-deny 0.20.2 and with 0.22.3 (CI's version), with no advisory-not-detected warning; 0.22.3 on the old deny.toml reproduces the four warnings of CI run 48122282711. The verify's static part fails at e440a3d02 and passes at 5fc77f7b6."
+++

## Problem

Two leftovers in CI's configuration, found on 2026-12-09 with read-only `gh` queries:

1. `.github/workflows/ci.yml`, job `portal-browser` ("Portal browser check (fake agent)"), still has
   `continue-on-error: true`, under the comment "Non-blocking until it has a record on Linux runners; remove
   continue-on-error once it does." It has that record. Since `ed5325f43` (bug-044a2d: ubuntu-24.04 and a git
   identity) the job passed in all 12 CI runs, from run 44518589917 (2026-11-19) to run 48122282751 (2026-12-08,
   `main` at `336650bb7`), its "Portal check" step green each time, also in the runs whose workflow failed for other
   reasons. The 8 earlier failures among the last 20 runs were all on ubuntu-latest: no Playwright Chromium for
   ubuntu-26.04 (2026-11-12 and 2026-11-19, bug-044a2d) and no git identity for delivery's merge commit (October,
   bug-37a893). While the job is `continue-on-error`, a broken portal flow passes CI.
2. `deny.toml` ignores four advisories that CI's cargo-deny reports as matching nothing
   (`warning[advisory-not-detected]: advisory was not encountered`, cargo-deny run 48122282711 at `336650bb7`):
   RUSTSEC-2024-0436 (paste), RUSTSEC-2024-0449 (unsafe-libyaml), RUSTSEC-2026-0173 (proc-macro-error2) and
   RUSTSEC-2026-0441 (pin-utils). The crates are still in `Cargo.lock`. All four advisories are
   `informational = "unmaintained"`, and all four crates are transitive dependencies. CI installs cargo-deny@latest
   (0.22.3), and cargo-deny 0.22.0 (2026-11-19) changed `[advisories] unmaintained` to default to `workspace`
   (report a crate only when a workspace crate depends on it directly) instead of `all`. The unmaintained advisories
   that still match, chrono and chrono-tz, are direct dependencies. cargo-deny 0.18.2 to 0.21 (such as the 0.20.2 in
   `~/.cargo/bin`) still default to `all`: there the four ignores do match, and removing them alone fails
   `cargo deny check`.

## Why it matters

Goal release: a CI job should block on what it checks. A non-blocking job lets a broken portal flow through, and
ignores that match nothing add noise to every audit log and blur which reviews still apply.
Related: bug-044a2d (the pin that made the job pass), bug-37a893 (roko still needs the git identity CI gives it),
find-8cc7ac (required checks; its recommendation leaves this job out because it was `continue-on-error`).

## Where

- `.github/workflows/ci.yml`, job `portal-browser`.
- `deny.toml`, `[advisories]`.

## Plan

1. Remove `continue-on-error: true` from `portal-browser`, and say in its comment why it blocks.
2. Set `unmaintained = "workspace"` in `[advisories]`, which is what CI's cargo-deny does since 0.22, so every
   cargo-deny from 0.18.2 on applies the same policy. Then remove the four ignores that match nothing, and keep those
   still encountered.
3. Run `cargo deny check` with the local cargo-deny and with CI's version: it passes, with no
   `advisory-not-detected` warning.

The stricter alternative is `unmaintained = "all"` with the four ignores kept: transitive unmaintained crates stay
under review, and a new one fails the Supply-chain audit. That would undo, for this repository, what cargo-deny
0.22's default does in CI today. Will can choose it instead.

## Done when

- `portal-browser` has no `continue-on-error`.
- `deny.toml` has none of the four ids and sets `unmaintained = "workspace"`; `cargo deny check` passes.
- The `[[verify]]` passes.

## Notes

- Required checks and branch protection are Will's decision (find-8cc7ac); this item changes neither.
- CI's cargo-deny also warns that two licence allowances match nothing, `OpenSSL` and `Unicode-DFS-2016`; that is
  outside this item.
