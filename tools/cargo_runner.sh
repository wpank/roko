#!/bin/sh
# Cargo runs every unix target binary through this script
# (`.cargo/config.toml`, `[target.'cfg(unix)'] runner`): `cargo test` and
# `cargo bench` binaries, and `cargo run`'s.
#
# A test or bench binary (cargo keeps it in `<target-dir>/<profile>/deps/`)
# runs with its git kept off the machine's own setup, as on CI (gap-6017c5):
#
# - no global or system git config: a person's `commit.gpgsign`,
#   `core.hooksPath` (a hook that refuses the commit), `init.defaultBranch` or
#   `diff.noprefix` would otherwise reach the commits and diffs the tests make;
# - none of the repository variables git exports to a hook
#   (`git rev-parse --local-env-vars`), which would point the tests' git at
#   the outer repository when `cargo test` runs from one;
# - no credential prompt to wait on.
#
# A test that needs a git config of its own names it on its command
# (`GIT_CONFIG_GLOBAL=<file>`), which wins over this. Every other binary,
# `cargo run`'s `<target-dir>/<profile>/<bin>` among them, runs as it is, so
# roko run through cargo keeps the person's git config.
case "${1%/*}" in
*/deps)
	GIT_CONFIG_GLOBAL=/dev/null
	GIT_CONFIG_NOSYSTEM=1
	GIT_TERMINAL_PROMPT=0
	export GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM GIT_TERMINAL_PROMPT
	unset GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_CONFIG GIT_CONFIG_PARAMETERS \
		GIT_CONFIG_COUNT GIT_OBJECT_DIRECTORY GIT_DIR GIT_WORK_TREE \
		GIT_IMPLICIT_WORK_TREE GIT_GRAFT_FILE GIT_INDEX_FILE \
		GIT_NO_REPLACE_OBJECTS GIT_REPLACE_REF_BASE GIT_PREFIX \
		GIT_INTERNAL_SUPER_PREFIX GIT_SHALLOW_FILE GIT_COMMON_DIR
	;;
esac
exec "$@"
