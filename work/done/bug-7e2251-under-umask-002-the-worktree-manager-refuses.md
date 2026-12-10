+++
id = "bug-7e2251"
kind = "bug"
title = "Under umask 002 the worktree manager refuses the repository itself: its root and .git directory are group-writable (git clone, git init and mkdir make them 0775), so every worktree creation fails, and with it every plan run that gives tasks worktrees (85 of 110 orchestrator::worktree tests fail under umask 002)"
status = "done"
triage = "verified"
severity = "p1"
goal = "core"
size = "M"
subsystem = ["roko-cli/worktree"]
created = 2026-12-09
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "a3f2cd2fb"
source = "worker W1 while fixing bug-02f151 (refactor round 2026-12-09): roko-cli orchestrator::worktree tests under umask 002 on macOS"
discovered_from = "agent:refactor-2026-12-09 W1 (bug-02f151)"
anchors = ["crates/roko-cli/src/orchestrator/worktree/creation_journal.rs::validate_repository_directory", "crates/roko-cli/src/orchestrator/worktree/creation_journal.rs::acquire_repository_mutation_lock", "crates/roko-cli/src/orchestrator/worktree/repository_access.rs::check_repository_entry"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["bug-02f151"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "umask 002 && cargo test -p roko-cli --lib orchestrator::worktree::"

[[verify]]
command = "grep -qw 'fn worktree_creation_under_umask_002_accepts_only_a_private_group' crates/roko-cli/src/orchestrator/worktree/tests.rs && cargo test -p roko-cli --lib worktree_creation_under_umask_002_accepts_only_a_private_group"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:43:43Z"
commit = "a3f2cd2fb"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "a3f2cd2fb on work/refactor-services. repository_access.rs is the one check for the repository root, its .git entry, the Git common directory and a linked worktree's admin dir and commondir: group write is accepted only through a group private to the user (primary gid, no other member, no other account with it as primary gid, via getpwent); a shared group, world write and another owner are refused with the path and the chmod fix; repository modes are never changed; claim and marker dirs keep 0700. Under umask 002 and 022, cargo test -p roko-cli --lib orchestrator::worktree:: passes 113 of 113 (80 of 105 failed under umask 002 on main); worktree_creation_under_umask_002_accepts_only_a_private_group runs creation in a child process (refused with the fix on macOS, whose staff group is shared; created with a stand-in private group); clippy -p roko-cli clean."
+++

## Problem

The worktree manager refuses a repository whose root directory or `.git` directory its group can write:
`validate_repository_directory` requires "an effective-user-owned directory without group/world write access" for the
configured repository root, the repository `.git` directory and the Git common directory, and
`acquire_repository_mutation_lock` checks them before every worktree is created.

Under umask 002, Ubuntu's default for a user with their own group, `git clone`, `git init` and `mkdir` make those
directories 0775. Every worktree creation then fails, and with it every plan run that gives tasks their own worktrees.

Seen on 2026-12-09 on macOS while fixing bug-02f151: `cargo test -p roko-cli --lib -- orchestrator::worktree` passes
110 of 110 under umask 022 and fails 85 of 110 under umask 002, with "configured repository root must be an
effective-user-owned directory without group/world write access" (62 failures) and "repository .git directory must be
an effective-user-owned directory without group/world write access" (9).

## Why it matters

Goal core. On a common Linux setup plan runs cannot start their attempts. Unlike `.roko` (bug-02f151), these
directories are the user's repository, not roko's, so roko must not change their modes.

## Where

- `crates/roko-cli/src/orchestrator/worktree/creation_journal.rs::validate_repository_directory`.
- `crates/roko-cli/src/orchestrator/worktree/creation_journal.rs::acquire_repository_mutation_lock` and
  `RepositoryMutationLock::verify_binding`, which call it.

## Plan

This needs a decision first: what threat the check guards against for the repository root and `.git`, and what it
should accept. Options:

1. Accept group write when the directory's group is the user's own private group (one member, the user): the umask 002
   setup Ubuntu makes.
2. Check only ownership and symbolic links for the repository directories, keeping the strict 0700 checks for roko's
   own claim and marker directories (`validate_secure_directory`).
3. Keep refusing, but say why and how to fix it (`chmod g-w`), and document that roko needs umask 022 repositories.

Then: a test runs worktree creation under umask 002 in a child process (the umask is process-wide).

Decision (Will, 2026-12-10): option 1. Accept group write only when the directory's group is the user's own
private group; still refuse a shared group, world write, another owner or a symbolic link; never change the modes
of the user's repository; keep the strict 0700 checks for roko's own claim and marker directories. Tell a private
group by: its gid is the user's primary gid, its member list names no one but the user, and no other account has it
as primary gid (an approximation over the accounts the password database enumerates; document it).

## Done when

Worktree creation works under umask 002 (or refuses with a message naming the path and the fix, if that is the
decision), and the `[[verify]]` passes.

## Notes

Found while fixing bug-02f151; not part of it.
