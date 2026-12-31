# Contributing to roko

This guide is for anyone who changes roko, people and agents alike. It covers how to build and check roko, how
the repository is laid out, how work is tracked and committed, how tests stay away from real providers and your
own files, where to add a provider, a gate, a command or a route, how to write docs, and which interfaces other
programs depend on. The last section says what each CI job proves.

Three other documents sit beside this one:

- [`README.md`](README.md) says what roko is and how to use it.
- [`CLAUDE.md`](CLAUDE.md) is the component map (what each subsystem is and where it lives) and the rules agents
  read first. This guide does not repeat its tables.
- [`docs/README.md`](docs/README.md) lists the other documents and how current each one is, including
  `docs/ARCHITECTURE.md`, the code-level guide to how a run works.

## Ground rules

1. **Search before you write.** roko grew through parallel work and has duplicate implementations, so what you
   need may already exist: `rg -n 'TypeName|fn_name' crates/ apps/ --glob '*.rs'`.
2. **Connect existing code before you build new code.** A lot of roko was built and never called. Check whether
   existing code only needs to be called from the runtime.
3. **Check the real path.** A passing unit test doesn't prove a feature works. Run it through the CLI
   (`cargo run -p roko-cli -- <command>`) or the HTTP route it serves.
4. **Track the work.** A change that fixes or adds something has a work item, and the commit that finishes it
   closes the item (see [Tracking work](#tracking-work)).
5. **Delete rather than add.** When you replace a mechanism, delete the old one in the same change, along with
   its tests, config keys and docs.

## Prerequisites

- **macOS or Linux, with `git`.** The work tool locks files with `fcntl`, and many integration tests run on Unix
  only.
- **rustup.** The toolchain comes from [`rust-toolchain.toml`](rust-toolchain.toml): a pinned stable release
  with `rustfmt` and `clippy`. rustup installs it the first time you run `cargo` in the repository, and
  `rustup update` leaves it alone: to change the toolchain, change that file.
- **Nightly rustfmt**, because CI checks formatting with nightly:
  `rustup toolchain install nightly --profile minimal --component rustfmt`.
- **Rust 1.91**, if you want to run the MSRV check yourself. 1.91 is the minimum supported version
  (`rust-version` in [`Cargo.toml`](Cargo.toml)): `rustup toolchain install 1.91`, then
  `cargo +1.91 check --workspace`. This minimum is a decision. If code needs a newer compiler, change the code
  rather than raise the minimum.
- **Node 22** (22.6 or later) for the portal (`apps/portal`), the demo app (`demo/demo-app`) and the TypeScript
  checks in the golden-path acceptance test. That test skips those checks on an older Node and says so.
- **Python 3.11 or later** for `tools/`. `tools/work.py` reads TOML with `tomllib`.
- **Optional:** [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) to run the supply-chain audit
  (`cargo deny check`), and `cargo-insta` to review snapshot changes (`cargo insta review`).

You don't need a model provider or an API key to build roko or to run its tests.

## Building

```bash
cargo build                            # the default members: roko-cli (the `roko` binary) and the MCP servers
cargo build --workspace                # every member of the default workspace
cargo run -p roko-cli -- --help        # run the CLI from source
cargo install --path crates/roko-cli   # put a release build at ~/.cargo/bin/roko
```

`default-members` in `Cargo.toml` lists what a bare `cargo build` builds. The debug binary is
`target/debug/roko`, and `roko --version` names the commit it was built from.

**The chain workspace.** The chain-only binaries, `roko-demo` (`crates/roko-demo`), `mirage-rs` (`apps/mirage-rs`)
and `roko-chain-watcher` (`apps/roko-chain-watcher`), compile alloy's "full" feature set and revm, so they are not
members of the default workspace: they form their own, `chain/Cargo.toml`, and no `--workspace` command builds
them. Build or test them with `--manifest-path`; `--target-dir target` reuses the default workspace's build of their
shared dependencies:

```bash
cargo test --manifest-path chain/Cargo.toml --target-dir target --workspace --all-features
cargo build --manifest-path chain/Cargo.toml --target-dir target --release -p mirage-rs --features binary,roko
```

CI's "Lean CLI + Alloy opt-in" job runs that test command, and the Docker images build `mirage-rs` and
`roko-demo` the same way.

**Parked features.** Code the plan path never uses sits behind cargo features that are off by default
(decision 9201): `chain`, `alloy-backend`, `groups`, `relay`, `cognitive-clock`, `cross-cut-functors`, `spc`,
`active-inference`, `knowledge-decay` and `channels`. CLAUDE.md's "Parked" table says what each one brings back
and which crates have it. To build one, run `cargo build -p roko-cli --features <feature>`, or use `-p <crate>`
for a feature that belongs to one crate. Don't delete parked code, and keep it compiling: CI checks every
feature.

**Embedded web UIs.** `roko serve` embeds two web UIs: the portal export (`apps/portal/out`, served at `/`) and
the demo app (`demo/demo-app/dist`, served at `/demo`). `crates/roko-serve/build.rs` decides what goes in:

- No Cargo build runs npm. Build each UI first: `npm ci && npm run build:export` in `apps/portal`, and
  `npm ci && npm run build` in `demo/demo-app`; release automation builds both before `cargo build`. A UI that
  was not built is replaced by the placeholder page in `crates/roko-serve/assets/frontend-fallback/` (a release
  build warns that it did so). If roko-serve was already built without a UI, run
  `touch crates/roko-serve/build.rs` once so it rebuilds.
- With `ROKO_REQUIRE_EMBEDDED_UI=1`, a build that would embed a placeholder fails instead. The release workflow
  and the Dockerfiles set it.

**The `dev-fast` profile.** `[profile.dev-fast]` in `Cargo.toml` trades debug information for compile speed. It
is opt-in (`--profile dev-fast`), and the FAST lane uses it to build simple cargo verify commands.

## Checks

Run these three before every commit. CI rejects a change that fails any of them.

```bash
cargo +nightly fmt --all                            # format
cargo clippy --workspace --no-deps -- -D warnings   # lint
cargo test --workspace                              # every test of every member
```

| Check | What it proves | What it leaves out |
|---|---|---|
| `cargo +nightly fmt --all` | The code is formatted the way CI's Formatting job (`cargo +nightly fmt --all --check`) expects. There is no `rustfmt.toml`, so this means rustfmt's nightly defaults. | Nothing |
| `cargo clippy --workspace --no-deps -- -D warnings` | Every library and binary target compiles and passes the workspace lints, with every warning treated as an error. The lints are set under `[workspace.lints]` in `Cargo.toml`: clippy's pedantic and nursery groups, `unwrap_used` and `unsafe_code` denied, and `missing_docs`. | Test code: CI runs clippy without `--all-targets`, so tests are not linted. Code compiled only on another OS. |
| `cargo test --workspace` | The unit, integration and doc tests of every workspace member pass. | Tests marked `#[ignore]`, usually the ones that call a live provider |

A change that passes all three on your machine can still fail CI in three ways:

- **A warning in test code.** CI's main workflow sets `RUSTFLAGS="-D warnings"`, so a warning in a test (an
  unused import, say) fails the build there, even though clippy never looked at that file. To reproduce, run
  `RUSTFLAGS="-D warnings" cargo test --workspace`. Changing `RUSTFLAGS` makes cargo rebuild everything once.
- **A lint that only fires on Linux.** CI runs on Linux. Code under `#[cfg(target_os = "macos")]`, and types
  whose size differs by platform, can raise lints macOS never shows. find-8cc7ac recorded two: an unused variable
  and a `large_enum_variant`.
- **Something on your machine.** A test that reads your `HOME`, finds a real `claude` CLI on your `PATH` or
  picks up a provider key can pass for you and fail on CI's empty machine, or the other way round. The next
  section shows how to run the suite the way CI does.

While you iterate, you can test one crate (`cargo test -p roko-gate`), one test file
(`cargo test -p roko-cli --test golden_path_acceptance`) or a name filter (`cargo test -p roko-core config::`).
A filter that matches nothing still passes, with "0 passed", so read the count (`tools/work.py verify` reads it for a
work item's verify, and fails a step that ran no test). `./dev.sh check` runs all three
checks in one go. It uses `cargo-nextest` when that is installed, and nextest skips doctests.

If you change a tool in `tools/`, run its tests. `python3 -m unittest discover -s tools -p 'test_*.py'` runs every
suite, as CI's Repository checks job does, and `python3 tools/test_work.py` runs one.

**Fuzz targets.** `fuzz/` holds cargo-fuzz targets that feed arbitrary bytes to roko's parsers (signal and
episode JSONL, `roko.toml`, gate requests, test and verify-chain output) and fail on a panic. The crate is a
workspace of its own, so no `--workspace` command and no CI job builds it. Running the targets needs nightly and
[cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) (`cargo install cargo-fuzz`). From the repository root:

```bash
cargo +nightly fuzz list     # the targets
cargo +nightly fuzz build    # build them all
cargo +nightly fuzz run fuzz_config_toml_parse "$(mktemp -d)" fuzz/corpus/fuzz_config_toml_parse -- -max_total_time=60
```

The first directory after the target collects the inputs the run finds, which keeps them out of the seeds in
`fuzz/corpus/`. A crashing input is saved under `fuzz/artifacts/<target>/`, and
`cargo +nightly fuzz run <target> <that file>` runs it again.

### Run the suite the way CI does

CI's machine has no `~/.roko`, no provider keys and no model CLIs, and your test run should see the same. Run
cargo with a scratch `HOME` and with a `TMPDIR` that is outside every git repository and outside your home
directory. Keep `USER`, and point `RUSTUP_HOME` and `CARGO_HOME` at your real toolchain:

```bash
scratch=$(mktemp -d /tmp/roko-check.XXXXXX)
mkdir -p "$scratch/home" "$scratch/tmp"
env -i USER="$USER" LOGNAME="$USER" LANG=en_US.UTF-8 CI=true \
  RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" \
  HOME="$scratch/home" TMPDIR="$scratch/tmp" \
  PATH="${CARGO_HOME:-$HOME/.cargo}/bin:/usr/bin:/bin:/usr/sbin:/sbin" \
  cargo test --workspace
```

Each part has a reason:

- **The scratch `HOME`.** roko reads `~/.roko/config.toml` and `~/.roko/.env`. With your real `HOME`, a test
  that starts `roko` can pick up your providers and keys and send a fixture's task to a paid model (bug-eed697).
- **`TMPDIR` outside every repository.** Tests create temporary workspaces, and roko looks for its files by
  walking up from them. Inside a checkout, that walk finds the checkout's `roko.toml`, its `.gitignore` and its
  git repository, and unrelated tests fail.
- **`TMPDIR` outside your home directory.** The same walk would find your `~/.roko`.
- **A `PATH` without your model CLIs.** A test that passes only because your machine has `claude` on its `PATH`
  fails on CI (bug-c63cca). The tests put a mock agent first on `PATH`, but a clean `PATH` is the honest check.
- **`USER` kept.** roko records it as the person behind an approval or a secret rotation, and `env -i` would
  drop it.

## Repository layout

| Path | What it holds |
|---|---|
| `crates/` | The Rust crates: the kernel (`roko-core`), the Graph engine (`roko-graph`), the CLI (`roko-cli`, which builds the `roko` binary), the HTTP control plane (`roko-serve`) and the rest. CLAUDE.md's component table says what each subsystem is and where it lives. |
| `apps/` | `apps/portal` (the Next.js web portal `roko serve` embeds), and the Rust apps `agent-relay`, `mirage-rs` and `roko-chain-watcher` (the last two belong to the chain workspace) |
| `chain/` | The chain workspace's manifest and lockfile (see [Building](#building)) |
| `tests/` | The `roko-tests` crate: end-to-end tests across the workspace |
| `demo/` | `demo/demo-app` (the dashboard `roko serve` embeds at `/demo`), `demo/speed-test` (a workspace member), and what demo plans write |
| `plans/` | Plans, each a `tasks.toml` and a `plan.md`: roko's own work, `plans/demos/` (examples) and `plans/archive/` (finished plans, which broad runs don't load) |
| `work/` | The work tracker ([`work/README.md`](work/README.md)), and the CI failure ledger `work/ci-failures.jsonl` (see [CI](#ci)) |
| `tools/` | Python tooling (`work.py`, `http_route_inventory.py`, `docs_integrity/`, `paperlint.py`, `ci_failures.py`) and its tests (`test_*.py`) |
| `scripts/` | Helper scripts |
| `docs/` | Design documents and the whitepaper; [`docs/README.md`](docs/README.md) describes each one |
| `examples/` | Sample provider configs (`roko-*.toml`), graph definitions (`examples/graphs/`) and walkthroughs |
| `benchmarks/` | ViabilityBench and other benchmark harnesses |
| `config/` | The model price snapshot (`config/prices/`) |
| `docker/`, `deploy/`, `Dockerfile`, `fly.toml`, `railway.toml` | Container and deployment configuration |
| `contracts/` | Solidity contracts for the parked chain features |
| `fuzz/` | cargo-fuzz targets for roko's parsers, a workspace of their own that CI doesn't build (see [Checks](#checks)) |
| `dev.sh` | The developer toolkit: `./dev.sh check`, `./dev.sh fast plans/<dir>` (see CLAUDE.md, "Opt-in FAST self-development") and `./dev.sh help` for the rest |

### Crate layers

Each crate declares a layer in its `Cargo.toml`:

```toml
[package.metadata.roko]
layer = 2
```

A crate may depend only on crates in its own layer or a lower one:

- layer 0: `roko-primitives`
- layer 1: the kernel, `roko-core` and `roko-runtime`
- layer 2: most library crates (agents, prompt composition, the Graph engine, learning, knowledge, the file
  substrate)
- layer 3: the services built on those (`roko-gate`, `roko-execution`, `roko-conductor`)
- layer 4: the surfaces (`roko-cli`, `roko-serve`, `roko-acp`, `roko-agent-server`)

`rg -n -A1 '^\[package.metadata.roko\]' crates/*/Cargo.toml apps/*/Cargo.toml` lists every crate's layer. If a
crate needs something from a higher layer, move that code down. For example, `roko_core::roko_dir` lives in
roko-core because roko-runtime needs it and sits below roko-fs (`6c0113045`).

The checker is the `roko-layer-check` crate; the module docs of `crates/roko-layer-check/src/lib.rs` list its
rules. Run it with `cargo run -p roko-layer-check`, as CI's Layer Check job does; that builds only the checker.
The checker ignores dev- and build-dependencies, and crates that declare no layer, itself included. It
also fails on a few code patterns:

- spawning a model CLI directly (`Command::new("claude")` or `Command::new("codex")`, version probes aside)
  instead of going through `ModelCallService`
- redefining one of roko-core's foundation traits in another crate
- a gate in `crates/roko-gate/src/` that returns `passed: true` next to stub or no-op wording
- debug formatting in the runtime event log
- empty placeholder fields in roko-runtime's events

A module that roko-cli and roko-serve both include with `#[path]` gets a warning, which doesn't fail the check.

## Tracking work

Open work is one Markdown file per item in `work/items/`, and `python3 tools/work.py` manages them (`--help`
lists every command). [`work/README.md`](work/README.md) has the whole procedure and the item format. In short:

1. **Find something to do.** `work/NOW.md` lists the top items of each goal in `work/goals.toml`.
   `python3 tools/work.py next` picks the highest-priority unclaimed item whose files nobody else is changing,
   and `python3 tools/work.py show <id>` prints an item.
2. **Claim it:** `python3 tools/work.py claim <id> --by "<your name>" --branch work/<id>`.
3. **Work in your own worktree and branch:** `git worktree add ../roko-work-<id> -b work/<id>`. Give the
   worktree its own `target/`, and never share a `CARGO_TARGET_DIR` between checkouts: cargo can then reuse a
   build from another checkout and pass code that doesn't compile (bug-be2a53).
4. **Read the item fully, and keep to it.** If you find another problem, file it as a new item instead of
   fixing it on the side:
   `python3 tools/work.py new --kind bug --title "…" --source "…" --anchor <path> --verify "<command>"`.
5. **You are done when the item's `[[verify]]` command passes.** A verify command fails while the problem exists
   and passes once it is fixed. work/README.md ("Verify commands") lists the mistakes that make one pass too
   early.
6. **Commit with `Closes: <id>`, then record the closure:**
   `python3 tools/work.py close <id> --commit HEAD --evidence "what changed, where, and which check proves it"`.
   Commit the moved item file too. Don't run `tools/work.py render`, and don't commit the generated views
   (`work/NOW.md`, `work/STATUS.md` and the others) on a branch: every branch would conflict on them.

Decisions, questions (`kind = "decision"` or `"question"`) and items with a `hold = "…"` line belong to the
maintainer; `next` skips them. Statements about roko's status go in work items, not in README.md or CLAUDE.md.

In Claude Code, agents can run these steps with the `/work-next`, `/work-batch` and `/work-sweep` skills. Their
sources stay in the maintainer's checkout, and `tools/install_work_skills.sh` installs them; see
[`tools/work_skills.md`](tools/work_skills.md).

## Branches and commits

- **Never push to `main`, and don't commit on it.** Work on a branch: `work/<id>` for a tracked item. The
  maintainer merges finished branches into the main checkout's working branch (local `main` today) with
  `git merge --no-ff`. Local `main` reaches GitHub through a release branch (`release/<date>`) and a pull
  request titled "Integrate local main through <sha>" (#89 is one). If you contribute from a fork, open a pull
  request from your branch.
- **Stage explicit paths** with `git add -- <paths>`, never `git add -A`, so that generated state and other
  untracked files stay out of your commit.
- **Write the subject as `<area>: <what is true now, in one sentence>`.** The area is the crate, module or
  subsystem you changed (`acp:`, `immune:`, `docs:`, `examples:`, `work:`). Describe the result, not the
  activity. Two subjects from the log: "acp: a prompt's efficiency row and router observation are written
  before handle_session_prompt returns", and "roko_dir: one place creates .roko private and tightens one that
  others can write, so under umask 002 a run's events reach serve's run routes".
- **In the body, say what was wrong, what changed and why, and how you checked it.** Describe the symptom and how
  to see it. Name the test that failed before your change and passes after it ("red first"), and the suites you
  ran, with their counts.
- **End with trailers.** Use `Closes: <id>` when the commit finishes a work item and `Work-Item: <id>` when it is
  part of one. Add `Executor:` with who did the work: `human`, `claude-agent`, `claude-session` or `roko-plan`.
  Only a trailer, or a subject that starts with `close <id>`, closes an item. A mention anywhere else in the
  message doesn't (bug-586260).

## Writing tests

### No real providers, no personal files

A test never calls a real model provider, and never reads or writes the person's `~/.roko`, `~/.hermes` or
anything else in their home directory. That keeps the suite free, repeatable and safe to run anywhere. Use one of
these stand-ins:

- **For a test that starts `roko`** (the integration tests in `crates/roko-cli/tests/`): build the command with
  `assert_cmd` and call `.isolated()`, from the `Isolated` trait in `crates/roko-cli/tests/common/mod.rs`. It sets
  a scratch `HOME` and a test `USER`, removes provider keys and `ROKO_*` variables, and turns audits off
  (`AUDITS_OFF`). `.with_mock_agents()` also puts a mock `claude`, `codex` and `gemini` first on `PATH`. Every
  test that starts `roko` goes through this trait (bug-eed697).
- **For a whole plan run:** `crates/roko-cli/tests/common/scripted_provider.rs` writes a fake `claude` CLI that
  plays a script of turns for each task: edits, output and exit status. The golden-path canaries and
  `golden_path_acceptance.rs` run whole plans on it, ladder climbs included.
- **For provider adapters:** tier 1 of `crates/roko-agent/tests/provider_proof_matrix.rs` runs each provider kind
  against a local mock server. A test that needs a live provider is marked `#[ignore]` with its reason
  (`#[ignore = "gap-…: needs ANTHROPIC_API_KEY"]`), and skips when its key isn't set.
- **For an agent inside the test process:** `MockAgent` (`crates/roko-agent/src/mock.rs`).

### Temporary directories

- Create every directory a test needs with `tempfile::tempdir()` (a workspace dependency), and pass its path to
  the code under test. Never use a literal `/tmp/...` path, and never use the temp directory itself as a
  workspace. A `/tmp/.roko` is found by every temporary workspace below it, and it broke unrelated tests
  (bug-234204). The immune store refuses the temp directory as a workspace root.
- Keep the `TempDir` value alive until the code under test has finished writing. Work that roko runs in the
  background, such as learning writes, can recreate a deleted directory and leave it behind (bug-0e081d,
  bug-6f70e8).
- Don't write into the crate directory or anywhere else in the repository. A test runs in its crate's directory,
  and a `.roko` left there is state the next run inherits. Code that falls back to the current directory when it
  is given no workspace, such as an agent's immune root, a tool loop's worktree or the sidecar's log, gets a temp
  directory from the test. CI's Test job fails when the suite leaves anything in a `.roko` of the checkout that
  git does not track (bug-5971dc).

### The environment, waits and the clock

libtest runs a crate's tests on several threads of one process, and CI runs at any hour on a loaded runner.

- **Don't change the process environment.** `set_var` reaches every test running beside yours: a `PATH` that is
  empty for a moment fails whatever test spawns `sh` or `cargo` then. Give the code under test its environment
  instead: a command's own variables (`GatePayload::with_env`), or a function that takes the variables
  (`global_config_path_with` in roko-core's config loader). A test that must set one holds its module's lock
  (`TEST_ENV_LOCK`), and so does every test that reads it: a lock orders only the tests that take it. roko-core's
  config tests load with `isolated_load_options()`, without `~/.roko/config.toml` and the `ROKO_*` variables.
- **A process of its own.** A test that needs state only a whole process has (a variable no lock orders, a umask,
  a resource limit, signal handlers) runs a child test in a process of its own: `test_child::run(<path>, …)`
  (`crates/roko-core/src/test_child.rs`, which each crate's tests include by `#[path]`) runs the test binary again
  with `--exact <path>`, and fails unless that one test ran and passed: a path that names no test runs nothing and
  exits 0 (bug-d62cf8). The child test does nothing outside that process.
- **Waits.** A wait for something that must happen polls under a long deadline (30 s): it ends as soon as the
  thing happens, so the deadline costs nothing on an idle machine and holds on a loaded one. A wait that must run
  out (a timeout under test, a check that something did not happen) stays short, and what it races runs far
  longer (`sleep 10` against a 100 ms timeout). Nothing scales with `CI`: a busy developer machine needs the
  margin as much as a runner. Don't sleep and then assert that background work happened: wait for a sign of it,
  such as a file it writes. To hold work at a point while the test checks something, have it report that it got
  there and wait to be let go (mirage-rs's `UpstreamRpc::hold_mock_reads`), rather than sleeping and hoping.
- **Ports.** Never probe for a free port, release it and pass the number on: any socket can take it in between.
  Bind `127.0.0.1:0` and hand the listener to the server (`roko_serve::run_server_with_state` takes one), or
  start the server on port 0 and read the port it reports: `roko serve --port 0` records it in `serve.json`,
  `roko agent serve --bind 127.0.0.1:0` in `agents.json` (`spawn_roko_serve_on_random_port` in roko-cli's test
  helpers). A URL that must not answer names port 0, where nothing can listen. A test about a configured port,
  whose number is in the config before the serve starts, claims one of 6800–6849, below every system's ephemeral
  ports, so that no other copy of the suite takes it (`ClaimedPort` in roko-cli's `tests/serve_lifecycle.rs`).
- **Git.** On unix, cargo starts every test binary through `tools/cargo_runner.sh` (the runner in
  `.cargo/config.toml`). It runs the tests with no global or system git config and none of the repository
  variables a git hook exports, as on CI, so a person's `core.hooksPath` or `commit.gpgsign` never reaches the
  tests' commits; `cargo run` is left as it is. A test that needs a global git config names it on its command
  (`GIT_CONFIG_GLOBAL=<file>`). A test binary started by hand, not through cargo, gets none of this.
- **The clock.** A test that stamps records with the time and code that asks the clock for "today" read two days
  when the test runs across midnight UTC. Stamp a fixed date and pass the day in (`CostsLog::spend_on`,
  `DailyCeiling::with_today`). Where the path under test reads the clock itself (a chat turn, an ACP prompt), stamp
  each cost row for today and for tomorrow, so the day it reads holds the spend whichever day that is. For a file
  older than its rewrite, date it an hour back with `File::set_modified`
  (`crates/roko-gate/tests/compile_real_project.rs`) rather than sleeping: some file systems keep coarse
  timestamps.

### Running a plan with no API key

To try a change end to end without a provider, point a scratch workspace's `claude_cli` provider at the fake
agent the portal checks use, `plans/portal-programme/_harness/fake-claude`. It answers at once and costs nothing:
it writes each file that a task's prompt names after `ARTIFACT`, and gives a `.rs` file a hello-world program.
This recipe runs the `demo-hello-world` demo plan with it. Run it from the root of your checkout after
`cargo build`:

```bash
repo=$PWD
scratch=$(mktemp -d /tmp/roko-fake.XXXXXX)
mkdir -p "$scratch/home" "$scratch/ws" && cd "$scratch/ws"
cp "$repo/plans/portal-programme/_harness/fake-claude" .
mkdir -p plans && cp -R "$repo/plans/demos/parallel-plans/demo-hello-world" plans/
cat > roko.toml <<EOF
config_version = 2

[agent]
default_model = "claude-sonnet-4-6"

[providers.claude_cli]
kind = "claude_cli"
command = "$scratch/ws/fake-claude"

[models.claude-sonnet-4-6]
provider = "claude_cli"
slug = "claude-sonnet-4-6"

[gates]
max_review_cycles = 0
EOF
printf '.roko/\n' > .gitignore
git init -q -b main
git config user.name "roko fake run" && git config user.email fake-run@example.invalid
git add -A && git commit -qm "fixture"
RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" HOME="$scratch/home" \
  "$repo/target/debug/roko" plan run plans/demo-hello-world --no-serve
```

The run ends `✓ Done` and leaves its work on the branch `roko/work/demo-hello-world`. Each part has a reason:

- The scratch `HOME` keeps your own providers out of the run.
- `RUSTUP_HOME` and `CARGO_HOME` keep `rustc` working for the plan's check after `HOME` changes.
- The repository-local git identity lets roko commit the run's work, because the scratch `HOME` has no
  `~/.gitconfig`.
- `--no-serve` stops roko from starting a background `roko serve`.

The demos README ("Run in the portal", in [`plans/demos/README.md`](plans/demos/README.md)) says which demos pass
with the fake agent. The header comment of `fake-claude` lists the knobs the fake agent reads (`SLOW`,
`EXIT_EARLY`, the live mode).

### When you change what a command prints

- Search `crates/*/tests` for the old strings, and run every test file that has them.
- roko-cli's insta snapshots live in `snapshots/` directories. Review a deliberate change with
  `cargo insta review`, and read the snapshot diff like code.
- Commands that print for people follow one style, set in `crates/roko-cli/src/term_style.rs`: a `◆ roko` header,
  labelled lines and one `Next` command at the end.

## Adding things

### A provider

If the provider speaks the OpenAI chat-completions API, you don't need code: add a `[providers.<name>]` entry
with `kind = "openai_compat"` to `roko.toml`, and models that point at it. See
[`examples/adding-a-provider.md`](examples/adding-a-provider.md) and the `examples/roko-*.toml` configs.

A provider with its own protocol needs code.
[`examples/adding-a-custom-protocol.md`](examples/adding-a-custom-protocol.md) walks through it, and the module
docs of `crates/roko-agent/src/provider/mod.rs` ("Adding a new provider") describe the shape:

1. Add a variant to `ProviderKind` in `crates/roko-core/src/agent.rs`, with its `label()`. The compiler then
   names every exhaustive match you must extend; `rg -n 'ProviderKind::CodexCli' crates` lists the other places
   a kind is handled.
2. Implement `ProviderAdapter` for it in `crates/roko-agent/src/provider/`, and register the adapter in
   `adapter_for_kind`.
3. Add its API key variable to `PROVIDER_KEY_VARS` (`crates/roko-core/src/child_env.rs`), or give it an entry in
   the provider catalog (`crates/roko-core/src/provider_catalog.rs`). That way the key is removed from the
   environment of child processes, and the test helpers drop it.
4. Record its capabilities in `crates/roko-agent/src/parity_matrix.rs`.
5. Test it: extend `adapter_for_kind_returns_expected_adapter` in `provider/mod.rs`, and add a tier-1 case
   against the mock server in `crates/roko-agent/tests/provider_proof_matrix.rs`. A live test goes behind
   `#[ignore]`.

### A gate

Most checks need no code. A check for every task is a `[[gates.rungs]]` entry in `roko.toml` (`name`,
`command`, `timeout_secs`, `required`). A check for one task is a `[[task.verify]]` step in its plan. A Graph
run checks each try with the task's verify steps first and then the workspace's rungs
(`crates/roko-cli/src/graph_task_dispatch/verification.rs`). The rungs `roko init` writes for each kind of
project are in `crates/roko-cli/src/init.rs`.

A new kind of gate is Rust code in `crates/roko-gate/src/`:

1. Implement `roko_core::Verify`, which requires `roko_core::Cell`, and export the gate from
   `crates/roko-gate/src/lib.rs`.
2. To put it on a rung of the seven-rung pipeline, which `roko plan run --rich-topology` runs, map it in
   `crates/roko-gate/src/rung_dispatch.rs`.
3. A gate runs a real check or returns an explicit error. It never reports a pass it didn't earn; the layer
   check rejects `passed: true` next to stub wording in roko-gate's sources.
4. Test it with unit tests in the gate's module, and in `crates/roko-gate/tests/` (`rungs.rs` and
   `gate_truth.rs` show the shape).

### A CLI command

1. Add a variant to `enum Command` in `crates/roko-cli/src/main.rs`. Its doc comment becomes the help text, and
   an `after_help` block gives examples. A command with options carries them in a `#[derive(clap::Args)]` struct
   in its module (`Status(commands::status::StatusArgs)`, `Run(RunArgs)`); a command with subcommands names
   their enum (`Plan { cmd: PlanCmd }`, in `crates/roko-cli/src/commands/plan.rs`). A new top-level command also
   goes in one group of `COMMAND_GROUPS` in `main.rs`, which `roko --help` lists;
   `command_groups_cover_the_visible_commands` fails for a visible command that is in no group.
2. Add the arm to `dispatch_subcommand` in `main.rs`, one line that hands the arguments to your handler, and put
   the handler in `crates/roko-cli/src/commands/<name>.rs`, declared in `commands/mod.rs`.
3. Test the logic with unit tests in the module. Test the command itself with an integration test in
   `crates/roko-cli/tests/` that starts the binary through `Isolated` (see
   [Writing tests](#writing-tests)).
4. Document it in CLAUDE.md's CLI tables, `docs/v3/28-CLI.md` and `crates/roko-cli/README.md`.

### A file under `.roko/`

Build its path with an accessor of `RokoLayout` (`crates/roko-core/src/layout.rs`), roko's one catalog of
workspace paths; for a new file, add an accessor named for it, with a doc line saying who writes it and who reads
it. `crates/roko-core/tests/layout_ratchet.rs` counts the `.roko` paths each crate builds by hand and fails when a
crate has more than its entry allows. A file another binary reads is an external contract (see below).

### A serve route

1. Write the handler in a module under `crates/roko-serve/src/routes/` that exports
   `pub fn routes() -> Router<Arc<AppState>>`, and merge it in `build_router` (`routes/mod.rs`).
2. Give it a row in `ROUTE_GUARDS` (`routes/route_guard.rs`): the scope and RBAC permission a request needs. Every
   route needs one, since an unlisted route falls to `UNCLASSIFIED` and its tests fail on that. Refresh the route
   inventory (`python3 tools/http_route_inventory.py --refresh`) and `routes/route_guard.snapshot` (the test
   `route_guard_snapshot_lists_every_route` writes the new one to a temporary directory) and review both diffs.
3. Document it in `crates/roko-serve/src/openapi.rs`. The test `openapi_documents_every_registered_route` fails
   for a route that isn't documented; `openapi_undocumented.txt` is the exception list.
4. Add a row to `matrix()` in `crates/roko-serve/tests/route_coverage_matrix.rs`. That test checks that every
   row reaches a handler, but it doesn't notice a route without a row, so adding the row is up to you.
5. Refresh the route snapshot with `python3 tools/http_route_inventory.py --refresh`; CI's route-inventory job
   fails until you do.
6. Test through the router, with `tower::ServiceExt::oneshot`, not only the handler: a new field can be computed
   and still never reach the response (bug-35c1f3).
7. Document it in `docs/v3/26-HTTP-API.md`.

## Writing docs

- **A module doc (`//!`) says what the module is for, its invariants, and why it is shaped the way it is.**
  Public items need doc comments too: `missing_docs` is a workspace lint, so a missing one fails CI.
- **A crate's README** says what the crate is and who depends on it, its main types, its invariants and `.roko/`
  files, its features, how to test it, and why it looks the way it does
  ([`docs/README.md`](docs/README.md#crate-readmes) lists them). Change it with the code it describes.
- **Describe the code as it is.** No changelog-style comments ("added in", "now", "fixed", "new"). History belongs
  in commit messages and work items.
- **Every "why" names its source:** a work item (`bug-623001`), a decision (`decision 9201`) or a commit
  (`6b5da8616`).
- **Code markers carry ids:** `TODO(gap-…)`, `#[ignore = "gap-…: reason"]`.
- **No counts that go stale** (crates, lines, routes, tests). Name the file or command that gives the number
  instead: `cargo metadata --no-deps`, `python3 tools/http_route_inventory.py`.
- **Status claims go in work items** (`work/`), not in README.md or CLAUDE.md.
- [`docs/README.md`](docs/README.md) says where each kind of document lives and which docs CI checks.

## External contracts

Other programs depend on these interfaces. Keep them compatible, or change them together with the programs that
use them:

- **The Hermes plugin's MCP tools.** [hermes-plugin-roko](https://github.com/wpank/hermes-plugin-roko) calls
  `POST /mcp` (`crates/roko-serve/src/routes/mcp.rs`). The tools are `run_status`, `recall`, `run_prompt`,
  `plan_run`, `plan_generate`, `run_cancel`, `confirm_pending`, `confirm_answer`, `effects_pending` and
  `effect_decide`. Their names, argument schemas and result shapes are the contract, and
  `docs/v3/26-HTTP-API.md` documents them.
- **The REST routes the plugin reads:** `GET /api/runs/{run_id}/diff` (`routes/runs.rs`) and the
  `GET /api/events` stream (`routes/sse.rs`).
- **`roko serve`'s lifecycle commands:** `roko serve --detach`, `roko serve status`, `stop`, `restart` and
  `link`, with their flags and `--json` output. Also the records a serve writes, `.roko/runtime/serve.json` and
  `~/.roko/runtime/serves/`. Hermes starts and finds each project's serve through them.
- **`roko --version`**, whose output ends with `git <sha>` (`long_version` in `crates/roko-cli/src/main.rs`).
- **Files under `.roko/`.** Older and newer `roko` binaries read the same workspace, so a change to a file's
  format keeps a reader for the old shape. New fields get `#[serde(default)]`, and a renamed file is still read
  as a fallback, the way `.roko/engrams.jsonl` is read when `.roko/signals.jsonl` is missing.

Two more things stay as they are unless the maintainer decides otherwise. Parked features stay buildable.
Recorded decisions (`decision NNNN`, `dec-*` items) also stay: if your change would reverse one, say so before
you make it.

## CI

The workflows live in [`.github/workflows/`](.github/workflows/). CI runs on Linux.

| Workflow | Job | Runs on | Time limit | What it proves |
|---|---|---|---|---|
| CI (`ci.yml`) | Test + Clippy | every pull request, every push to `main` | 120 min | `cargo clippy --workspace --no-deps -- -D warnings`, then `cargo test --workspace --no-fail-fast`, so one run shows every failing test binary (bug-eeadbb). The limit is large because a cancelled job saves no cache, which would leave every later run cold (bug-623001). |
| | Golden-path canaries (C1-C8) | same | 45 min | The canary test targets in `crates/roko-cli/tests/` (C3 and C4 share one), then `golden_path_acceptance`: a whole plan on the scripted provider. `golden_path_suite.rs` keeps this job's list in step with the canaries. Last, `scripts/test_run_evidence_graph.py` runs the `roko` they built on the fake agent: the evidence bundles `scripts/run_evidence.py` collects from plan runs validate and hold no model output. |
| | Formatting | same | 10 min | `cargo +nightly fmt --all --check`, for the default workspace and with `--manifest-path chain/Cargo.toml` for the chain workspace |
| | Layer Check | same | 10 min | The crate layers and code patterns in [Crate layers](#crate-layers), with `cargo run -p roko-layer-check`, which builds only the checker |
| | Lean CLI + Alloy opt-in | same | 45 min | The default `roko-cli` pulls in no alloy provider crates and no roko-chain; `--features alloy-backend,acp` builds; roko-serve builds without chain; every parked feature still compiles; the chain workspace (`chain/Cargo.toml`) builds with all features on and its tests pass. |
| | Portal (types, tests, export) | same | 15 min | `npm ci`, the type check, the lint (`npm run lint`: ESLint with Next's core web vitals and TypeScript rules, no warnings allowed), the tests, no unreachable source files (`scripts/orphans.mjs`), and a static export that is the portal |
| | Portal browser check (fake agent) | same | 45 min | The portal's two-action flow in a real browser against `roko serve` and the fake agent (`plans/portal-programme/09-acceptance/portal-check.sh`). It runs on ubuntu-24.04 because the demo app's Playwright has no Chromium for newer Ubuntu (bug-044a2d), and a failure fails the run (gap-9ef2f1). |
| | HTTP route inventory | same | 5 min | The route scanner's own tests, then a check that roko-serve's routes match `tools/http_route_inventory.snapshot.json` |
| | Repository checks | same | 10 min | Every `tools/test_*.py` suite (`python -m unittest discover -s tools -p 'test_*.py'`): the work tool, paperlint and the route scanner. Then no agent-run debris is tracked: no empty file at the repository root, no root `src/`, and no file named `cargo`. |
| MSRV (`msrv.yml`) | Minimum Supported Rust Version | same | 30 min | `cargo +1.91 check --workspace` |
| cargo-deny (`deny.yml`) | Supply-chain audit | same | 15 min | `cargo deny check` against `deny.toml`, for the default workspace and for the chain workspace: advisories (each ignored one has a written reason), licences, bans and sources. It can fail when RustSec publishes a new advisory, whatever your change. |
| coverage (`coverage.yml`) | coverage | pushes to `main`, manual runs | 60 min | For information only: `cargo llvm-cov` on the pinned toolchain, uploaded as the `coverage-html` and `coverage-summary` artifacts |
| Docs Lint (`docs-lint.yml`) | Reject stale operator documentation | changes to `README.md`, `CLAUDE.md`, `CONTRIBUTING.md`, `docs/README.md`, `docs/ARCHITECTURE.md`, `docs/v2`, `docs/v3`, `docs/archive/v1`, `docker/README.md`, a crate or workspace README, `examples/`, `Cargo.toml`, `chain/Cargo.toml`, `crates/*/Cargo.toml`, `apps/*/Cargo.toml`, `tests/Cargo.toml` or `tools/docs_integrity/` | 10 min | Local links and anchors in those Markdown files except the archive (`check_markdown_links.py`'s default inputs); every workspace member has a README that `docs/README.md` links (`check_member_readmes.py`); the docs site's crate data, the architecture explorer page's crate section and the dependency edges the crate map and the Architecture Guide draw by hand match the manifests (`crate_graph.py --check`); every Mermaid diagram in those Markdown files parses, with the Mermaid `docs/v3`'s lock file installs, and holds no `\n` that Mermaid prints as text (`check_mermaid.py`, after `npm ci` in `docs/v3`); a list of stale phrases over the same files; the citation errata in `docs/v3` and `docs/archive/v1` |
| Plan Validate (`plan-validate.yml`) | Validate plan files | changes to any `tasks.toml`, `plans/INDEX.md` or the plan-validation sources | 30 min | `roko plan validate` on every tracked plan outside `fixtures/` and `plans/archive/`, then `roko plan index --check` |
| ViabilityBench verifier CI (`viabilitybench-ci.yml`) | three jobs | changes under `benchmarks/viabilitybench/` | 20 min each | The benchmark's verifiers judge known solutions correctly, offline |
| Release (`release.yml`) | Test + Clippy, then the builds | `v*` tags, manual | 120 min for the check | Builds and publishes release binaries. No release has been published: publishing waits for the maintainer (gap-8636f8). |
| Docker Publish, Deploy to Fly.io | | pushes to `main` (plus tags or manual runs) | 90 min, 60 min | Skipped unless the repository variable `ALLOW_PUBLIC_DEPLOY` is `true`. It stays unset until the maintainer approves publishing (gap-8636f8). |

**After a red run.** Run `python3 tools/ci_failures.py` (it reads the runs through a signed-in `gh`). It appends
each failing test of the test workflows to `work/ci-failures.jsonl`, with its run id, commit, date and panic
location, so the record outlives GitHub's logs (about 90 days). It then prints the last two weeks' failures and the
flake candidates: tests that failed and then passed in a later run of the same job, with the file they failed in
unchanged. A test that fails in CI and then passes with no change to it gets a `bug-` item the same day, naming the
test and citing the run id, even when the next run is green. bug-118d35 first failed CI on 2026-11-19 (run
44574043691), passed on the following runs, and was diagnosed from nothing a month later. Commit the ledger's new
lines; on a merge conflict in it, keep both sides' lines. In a job cancelled at its time limit, the last "has been
running for over 60 seconds" line names whatever test was running when the clock ran out, not a hang.

**Required checks.** `main` has no branch protection and no required checks yet. find-8cc7ac recommends
requiring the jobs that always run, and never the path-filtered ones: a required check that never starts would
block a pull request forever. The maintainer decides.

**Generated files CI compares.** After you add or remove a serve route, run
`python3 tools/http_route_inventory.py --refresh`. `plans/INDEX.md` is generated too: `roko plan index` rebuilds
it, `roko plan index --check` checks it without writing, and Plan Validate rejects drift. The views in `work/`
are regenerated by the maintainer after merging; don't commit them from a branch.

**What Docs CI doesn't see.** The link check proves a linked file exists, not that prose is true. The crate
READMEs name source files and types in code spans, which no check reads: when you rename or delete one, search the
READMEs for it (`rg -n '<name>' --glob '*README.md'`). A new workspace member needs a README in the same six
sections as the others, linked from [`docs/README.md`](docs/README.md#crate-readmes); Docs Lint fails until it has
one.

**Evidence.** The portal browser check uploads its evidence (`tmp/portal-audit/evidence/portal-check/`) as the
`portal-check-evidence` artifact, even when it fails. To download it, run
`gh run download <run-id> -n portal-check-evidence`.
