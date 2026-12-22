+++
id = "gap-d6fd3c"
kind = "gap"
title = "Install the work skills at user level so sessions in worktrees get them"
status = "open"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = [".claude/skills"]
created = 2026-09-29
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "tmp/cybernetic-harness/workstreams/PLAN.md#e14"
discovered_from = "work/items dec-b75b96 (decided 2026-09-29: option 1)"
anchors = [".claude/skills/work-next/SKILL.md", ".claude/skills/work-batch/SKILL.md", ".claude/skills/work-sweep/SKILL.md"]
lane = "tracker"
parent = "spec-1e1b45"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -L ~/.claude/skills/work-next && test -L ~/.claude/skills/work-batch && test -L ~/.claude/skills/work-sweep && ! grep -rq '/Users/will/dev/nunchi/roko/roko' .claude/skills/work-next .claude/skills/work-batch .claude/skills/work-sweep"
+++

## Problem

The `work-batch`, `work-next` and `work-sweep` skills live in the main checkout's `.claude/skills/`, which git
excludes (`.git/info/exclude:7`). A git worktree holds only tracked files, so a Claude session started inside a
worktree has none of these skills. The skill files also hard-code the path `/Users/will/dev/nunchi/roko/roko`.

## Why it matters

Will chose on 2026-09-29 to install the skills at user level (dec-b75b96, option 1). Lane sessions that live in their
own worktrees need the tracker's procedure: claim, branch, verify, close. This item is part of epic spec-1e1b45.

## Where

- `.claude/skills/work-{batch,next,sweep}/SKILL.md` in the main checkout.
- The target is `~/.claude/skills/`.

## Current state

At HEAD the skills exist only in the main checkout, and nothing is installed at user level.

## Plan

1. **Find the main checkout at run time.** Replace the hard-coded path with a lookup: `git rev-parse
   --git-common-dir` gives the main checkout's `.git`, and its parent is the checkout.
2. **Symlink** the three skill directories into `~/.claude/skills/`.
3. **Stop cleanly elsewhere.** In a repo without `work/items/`, each skill stops with a one-line message.
4. **Leave settings alone.** `.claude/settings.json` (the hook and the permission allow-list) stays project-level;
   it is out of scope here.

## Done when

- [ ] The three skills resolve from `~/.claude/skills/`.
- [ ] No skill file contains `/Users/will/dev/nunchi/roko/roko`.
- [ ] A session started inside a worktree lists `/work-next`. Check this once by hand and note it in the evidence.
- [ ] The `[[verify]]` command passes.

## Notes

- This user-level change was approved by Will (dec-b75b96, 2026-09-29).
- Do not track `.claude/` in git.
- 2026-10-01 (wk-filer4): partial. The three SKILL.md files in the main checkout's .claude/skills/ (untracked, edited in place; backups in the session scratchpad) now find the main checkout with `git rev-parse --git-common-dir` (`$MAIN`), stop with a one-line message where there is no work/items/, and no longer name /Users/will/dev/nunchi/roko/roko. Added tools/install_work_skills.sh (symlinks the skills into ~/.claude/skills, or $CLAUDE_SKILLS_DIR; --check and --uninstall; never replaces anything that isn't its own link; tested against a scratch CLAUDE_SKILLS_DIR) and tools/work_skills.md. Left for Will: run `tools/install_work_skills.sh`, then `tools/install_work_skills.sh --check`, in the main checkout; start a session inside a worktree and confirm /work-next is listed; then close this item (its verify needs the user-level links).

Checked 2026-10-27: 2026-10-26 sweep: still open, unchanged since the 2026-10-01 partial note. Running tools/install_work_skills.sh (then --check) in the main checkout is the only step left, per the item's own Notes.

2026-12-22 sweep: still open at 0fce7fe60. ~/.claude/skills/ has no work-next, work-batch or work-sweep link; the skill files carry no hard-coded checkout path and tools/install_work_skills.sh is in place, so running it (then --check) and the worktree check by hand is all that remains.
