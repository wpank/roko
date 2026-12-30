#!/usr/bin/env python3
"""Tests for tools/work.py: verify-command parsing and lint, picking non-conflicting work, claims, drift, sync and the
event log.

Run: python3 tools/test_work.py
"""

import contextlib
import datetime as dt
import fcntl
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from collections import Counter
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).parent))
import work  # noqa: E402

ORIGINAL_REPO = work.REPO


def item(iid, title, *, severity="p2", goal="core", anchors=(), verify=(), extra="", status="open"):
    kind = {"bug": "bug", "gap": "gap"}[iid.split("-")[0]]
    lines = [
        "+++", f'id = "{iid}"', f'kind = "{kind}"', f'title = "{title}"', f'status = "{status}"', 'triage = "verified"',
        f'severity = "{severity}"', f'goal = "{goal}"', 'subsystem = ["x"]', "created = 2026-09-01", "updated = 2026-09-01",
        "last_verified = 2026-09-01", 'source = "test"', "anchors = [" + ", ".join(f'"{a}"' for a in anchors) + "]",
        'links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }',
    ]
    if extra:
        lines.append(extra)
    for v in verify:
        lines += ["", "[[verify]]", f"command = {work.tomlstr(v)}"]
    return "\n".join(lines) + "\n+++\n\n## Problem\n\nSomething.\n"


class TestVerifyCommands(unittest.TestCase):
    def test_split_and_respects_quotes(self):
        self.assertEqual(work.split_and("grep -q 'a && b' f && cargo test -p x t"), ["grep -q 'a && b' f", "cargo test -p x t"])

    def test_static_prefix_stops_at_cargo_and_cd(self):
        self.assertEqual(work.static_prefix("grep -q x f && ! grep -q y g && cargo test -p c t"), "grep -q x f && ! grep -q y g")
        self.assertEqual(work.static_prefix("cd apps/portal && npx vitest run a.test.ts"), "")
        self.assertEqual(work.static_prefix("cargo test -p c t"), "")

    def test_static_prefix_stops_at_a_heavy_command_anywhere_in_a_part(self):
        for cmd in ("for i in $(seq 1 20); do cargo test -p roko-cli --lib x; done",
                    "CARGO_TARGET_DIR=t cargo test -p c t",
                    "bash -c 'cargo build -p c' && grep -q x f",
                    'test -n "$(cargo --version)" && grep -q x f',
                    # bug-2f0b39: a runner's options, image builds, deploy scripts, the built binary named in the env.
                    "env -i HOME=x cargo test -p c t",
                    'env -i HOME="$(mktemp -d)" PATH="$HOME/.cargo/bin:/usr/bin" cargo test -p c t',
                    "env -u RUSTFLAGS --ignore-environment cargo build -p c",
                    "nice -n 10 cargo build -p c",
                    "timeout -k 5 600 cargo test -p c t",
                    "ls crates | xargs -n 1 cargo test -p",
                    "docker build --target t -t t:verify .",
                    "podman build -t t .",
                    "make -C docs html",
                    "deploy/showcase/preflight.sh --local",
                    "VB_REQUIRE_REAL_ROKO=1 .venv/bin/python -m pytest driver/test_shakedown.py -q",
                    "ROKO_BIN=target/debug/roko python3 drive.py"):
            self.assertEqual(work.static_prefix(cmd), "", cmd)
        self.assertEqual(work.static_prefix("grep -q x f && ! grep -q s g || (grep -q z h && cargo test -p c t)"), "grep -q x f")
        self.assertEqual(work.static_prefix("grep -q x f && (cd apps/portal && npx vitest run)"), "grep -q x f")
        self.assertEqual(work.static_prefix("grep -q x f && docker build -t t ."), "grep -q x f")
        self.assertEqual(work.static_prefix("test -x deploy/a.sh && bash -n deploy/a.sh && deploy/a.sh https://x.dev"),
                         "test -x deploy/a.sh && bash -n deploy/a.sh")
        # A heavy word in a quoted pattern or a path is not a command.
        quoted = "grep -q 'cargo test' f && grep -rq \"roko serve\" crates/roko-cli/src"
        self.assertEqual(work.static_prefix(quoted), quoted)
        paths = ("grep -q 'docker build' Dockerfile && test -f docker/RAILWAY.md && test -x target/debug/roko && "
                 "command -v cargo && grep -q 'VB_REQUIRE_REAL_ROKO=1' t.py && timeout 5 grep -q x f")
        self.assertEqual(work.static_prefix(paths), paths)

    def test_lint_flags_head_pipeline_and_whole_suite(self):
        self.assertTrue(any("head" in w for w in work.lint_verify("grep -n 'x' f | head -5")))
        self.assertTrue(any("whole" in w for w in work.lint_verify("cargo test -p roko-acp")))
        self.assertEqual(work.lint_verify("test -f crates/c/tests/t.rs && cargo test -p c --test t"), [])
        self.assertEqual(work.lint_verify("grep -rqw 'fn t' crates/c/ && cargo test -p c --lib t"), [])

    def test_cargo_test_steps_are_found_wherever_the_shell_runs_them(self):
        # gap-de8fdc: behind VAR=value, with a toolchain, in a loop with a redirection, in a subshell; not in a quoted pattern.
        steps = work.cargo_test_steps(
            "grep -q 'cargo test -p q no' f && TMPDIR=$d cargo +nightly test -p roko-cli --lib -- --exact a::b && "
            "for i in 1 2; do cargo test --package=roko-gate --test t x -- --test-threads 1 >/dev/null 2>&1; done && "
            "( cd x && cargo nextest run -proko-acp y )")
        self.assertEqual([(s["pkgs"], s["lib"], s["tests"], s["filters"], s["exact"]) for s in steps], [
            (["roko-cli"], True, [], ["a::b"], True), (["roko-gate"], False, ["t"], ["x"], False),
            (["roko-acp"], False, [], ["y"], False)])
        self.assertTrue(steps[0]["before"].endswith("&& TMPDIR=$d "))
        no_run, doc = work.cargo_test_steps("cargo test -p c --no-run && cargo test -p c --doc")
        self.assertEqual((no_run["no_run"], doc["doc"]), (True, True))

    def test_each_cargo_test_step_counts_the_tests_its_own_output_reports(self):
        # bug-19ced9: libtest exits 0 when its filter matches nothing; the summaries after a step's marker say what it
        # ran.
        mark, result = "@@m@@", "test result: {}. {} passed; {} failed; 0 ignored; 0 measured; 4 filtered out\n"
        out = (f"   Compiling c\n\n{mark} test -p c --lib a\nrunning 1 test\ntest a ... ok\n\n"
               f"{result.format('ok', 1, 0)}"
               f"\n{mark} build -p c\n"
               f"\n{mark} +nightly test -p c b\nrunning 0 tests\n\n{result.format('ok', 0, 0)}running 0 tests\n\n"
               f"{result.format('ok', 0, 0)}"
               f"\n{mark} test -p c f\nrunning 1 test\ntest f ... FAILED\n\n{result.format('FAILED', 0, 1)}"
               f"\n{mark} test -p c --no-run\n\n{mark} test -p c --doc\nrunning 0 tests\n\n{result.format('ok', 0, 0)}"
               f"\n{mark} test -p c hidden\n"
               f"\n{mark} nextest run -p c d\n     Summary [   0.010s] 2 tests run: 2 passed, 0 skipped\n")
        self.assertEqual(work.tests_run_by_step(out, mark), [
            ("test -p c --lib a", 1), ("+nightly test -p c b", 0), ("test -p c f", 1), ("test -p c hidden", None),
            ("nextest run -p c d", 2)])

    def test_close_keywords(self):
        found = lambda msg: [i for m in work.CLOSE_RE.finditer(msg) for i in work.ID_ANY.findall(m.group(1))]  # noqa: E731
        self.assertEqual(found("fix the thing\n\nCloses: bug-1a2b3c, gap-4d5e6f"), ["bug-1a2b3c", "gap-4d5e6f"])
        self.assertEqual(found("fixes bug-1a2b3c and gap-4d5e6f"), ["bug-1a2b3c", "gap-4d5e6f"])
        self.assertEqual(found("fix(engine): settle verify failures"), [])
        self.assertEqual(found("ci: hold deploys until bug-7eef96 is fixed"), [])

    def test_commit_closes_reads_only_trailers_and_the_subject_start(self):
        closes = work.commit_closes
        self.assertEqual(closes("fix the thing", "Body.\n\nCloses: bug-1a2b3c, gap-4d5e6f\nFixes: q-123abc"),
                         ["bug-1a2b3c", "gap-4d5e6f", "q-123abc"])
        self.assertEqual(closes("close gap-4d5e6f, the review accepts", ""), ["gap-4d5e6f"])
        self.assertEqual(closes("work: close bug-1a2b3c and gap-4d5e6f", ""), ["bug-1a2b3c", "gap-4d5e6f"])
        self.assertEqual(closes("work: close bug-1a2b3c, and file gap-4d5e6f", ""), ["bug-1a2b3c"])
        self.assertEqual(closes("Fixes: bug-1a2b3c", ""), ["bug-1a2b3c"])
        # Prose is not a closure: mid-sentence, at the start of a body line without the colon, mid-subject, negated or
        # possessive (bug-586260; the first two are b91be1473's and c1a537d2e's wording).
        self.assertEqual(closes("work: close bug-1a2b3c", "the docs), fixed spec-ce1484's Tools line, and dropped"),
                         ["bug-1a2b3c"])
        self.assertEqual(closes("docs: a row", "Its other half is still open, so this does not close\ngap-4d5e6f."), [])
        self.assertEqual(closes("work: evidence", "Close gap-4d5e6f with tools/work.py close and evidence."), [])
        self.assertEqual(closes("serve: name a test after gap-5e645b, and close bug-1a2b3c", ""), [])
        self.assertEqual(closes("work: fix gap-4d5e6f's verify", "Closes: q-123abc's part"), [])
        self.assertEqual(closes("fix(engine): settle verify failures", "Work-Item: bug-1a2b3c"), [])

    def test_anchor_parts(self):
        self.assertEqual(work.anchor_parts("crates/x/src/a.rs::Foo::bar"), ("crates/x/src/a.rs", "bar"))
        self.assertEqual(work.anchor_parts("crates/x/src/a.rs:12"), ("crates/x/src/a.rs", None))
        self.assertEqual(work.anchor_parts("roko learn router"), (None, None))

    def test_strip_note_and_cargo_guard(self):
        self.assertEqual(work.strip_note("grep -q x f  (the fix must add a test)"), "grep -q x f")
        self.assertEqual(work.cargo_guard("cargo test -p roko-cli --lib mod::tests::it_works"), "grep -rqw 'fn it_works' crates/roko-cli/")
        self.assertEqual(work.cargo_guard("cargo test -p roko-cli --test parity"), "test -f crates/roko-cli/tests/parity.rs")


class RepoTest(unittest.TestCase):
    """A throwaway git repo with a work/ tree."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.email", "t@example.com")
        self.git("config", "user.name", "t")
        (self.root / "work" / "items").mkdir(parents=True)
        (self.root / "work" / "goals.toml").write_text('[[goal]]\nkey = "core"\ntitle = "Core"\nnow = 3\n')
        (self.root / "src").mkdir()
        for f in ("a.rs", "c.rs"):
            (self.root / "src" / f).write_text("fn foo() {}\n")
        self.write("bug-aaaaaa", item("bug-aaaaaa", "A", severity="p1", anchors=["src/a.rs::foo"]))
        self.write("bug-bbbbbb", item("bug-bbbbbb", "B", severity="p2", anchors=["src/a.rs"]))
        self.write("gap-cccccc", item("gap-cccccc", "C", severity="p3", anchors=["src/c.rs"]))
        self.commit("initial")
        work.set_repo(self.root)

    def tearDown(self):
        work.set_repo(ORIGINAL_REPO)
        self.tmp.cleanup()

    def git(self, *args):
        return subprocess.run(["git", *args], cwd=self.root, check=True, capture_output=True, text=True).stdout

    def write(self, iid, text):
        (self.root / "work" / "items" / f"{iid}-x.md").write_text(text)

    def commit(self, msg):
        self.git("add", "-A")
        self.git("commit", "-q", "-m", msg)

    def items(self):
        items, errs = work.load("work")
        self.assertEqual(errs, [])
        return items

    def run_work(self, *args, check=True):
        """Run tools/work.py in the repo as a separate process, the way the skills do."""
        env = {k: v for k, v in os.environ.items() if k != "WORK_SESSION"}
        return subprocess.run([sys.executable, str(Path(work.__file__)), *args], cwd=self.root,
                              env={**env, "WORK_REPO": str(self.root)}, check=check, capture_output=True, text=True)

    def events(self, session):
        f = self.root / "work" / "telemetry" / "events" / f"{session}.jsonl"
        return [json.loads(ln) for ln in f.read_text().splitlines()]

    def add_worktree(self, branch):
        """A linked worktree of the repo on a new branch, removed after the test."""
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        path = Path(tmp.name) / "wt"
        self.git("worktree", "add", "-q", "-b", branch, str(path))
        return path


class TestPicking(RepoTest):
    def test_next_skips_items_that_touch_the_same_files(self):
        picked, skipped = work.pick_next(self.items(), n=3, claims={})
        self.assertEqual([i["id"] for i in picked], ["bug-aaaaaa", "gap-cccccc"])
        self.assertEqual(sum(skipped.values()), 1)

    def test_claimed_items_and_their_files_are_avoided(self):
        subprocess.run([sys.executable, str(Path(work.__file__)), "claim", "bug-aaaaaa", "--by", "t"], cwd=self.root,
                       env={**os.environ, "WORK_REPO": str(self.root)}, check=True, capture_output=True)
        self.assertIn("bug-aaaaaa", work.load_claims())
        picked, _ = work.pick_next(self.items(), n=3)
        self.assertEqual([i["id"] for i in picked], ["gap-cccccc"])

    def test_hold_keeps_an_item_out_of_next(self):
        self.write("bug-aaaaaa", item("bug-aaaaaa", "A", severity="p1", anchors=["src/a.rs::foo"], extra='hold = "not now"'))
        picked, _ = work.pick_next(self.items(), n=3, claims={})
        self.assertNotIn("bug-aaaaaa", [i["id"] for i in picked])
        self.assertEqual(work.validate(self.items()), [])


class TestDriftAndSync(RepoTest):
    def test_drift_sees_changed_and_missing_anchors(self):
        (self.root / "src" / "c.rs").write_text("fn bar() {}\n")
        self.commit("change c")
        (self.root / "src" / "a.rs").write_text("fn renamed() {}\n")
        self.commit("rename foo")
        drift = work.compute_drift(self.items())
        self.assertTrue(drift["gap-cccccc"]["touched"])
        self.assertEqual(drift["bug-aaaaaa"]["gone"], ["src/a.rs::foo"])

    def test_sync_closes_items_named_by_a_commit_trailer(self):
        (self.root / "src" / "c.rs").write_text("fn fixed() {}\n")
        self.commit("make c work\n\nCloses: gap-cccccc")
        closed, conflicts = work.cmd_sync(type("A", (), {"dry_run": False})(), quiet=True)
        self.assertEqual(len(closed), 1)
        self.assertEqual(conflicts, [])
        c = {i["id"]: i for i in self.items()}["gap-cccccc"]
        self.assertEqual(c["status"], "done")
        self.assertTrue(c["closed"]["commit"])
        self.assertIn("## Problem", c["_body"])
        self.assertEqual(work.validate(self.items()), [])

    def test_sync_ignores_a_fix_mention_in_prose(self):
        # bug-586260: b91be1473's body said "fixed spec-ce1484's Tools line", and sync closed that epic. c1a537d2e's said
        # "so this does not close\ngap-fd9dfb". Only the trailer closes an item.
        (self.root / "src" / "c.rs").write_text("fn fixed() {}\n")
        self.commit("work: close bug-aaaaaa, retire tools/status_matrix.py\n\n"
                    "Updated the docs that name the retired module literally), fixed gap-cccccc's Tools line, and\n"
                    "dropped the stale rows. Its other half is still open, so this does not close\nbug-bbbbbb.\n\n"
                    "Work-Item: bug-aaaaaa\nCloses: bug-aaaaaa")
        sync = lambda: work.cmd_sync(type("A", (), {"dry_run": False})(), quiet=True)  # noqa: E731
        closed, conflicts = sync()
        self.assertEqual(([c.split(":")[0] for c in closed], conflicts), (["bug-aaaaaa"], []))
        status = lambda: {i["id"]: i["status"] for i in self.items()}  # noqa: E731
        self.assertEqual(status(), {"bug-aaaaaa": "done", "bug-bbbbbb": "open", "gap-cccccc": "open"})
        # `touched` still reports the mentions; a `Closes:` trailer still closes.
        self.assertIn("closes gap-cccccc (open): C", work.touched_report("HEAD", self.items()))
        self.commit("make c work\n\nWork-Item: gap-cccccc\nCloses: gap-cccccc")
        self.assertEqual([c.split(":")[0] for c in sync()[0]], ["gap-cccccc"])
        self.assertEqual(status(), {"bug-aaaaaa": "done", "bug-bbbbbb": "open", "gap-cccccc": "done"})

    def test_sync_refuses_when_the_verify_command_fails(self):
        self.write("gap-cccccc", item("gap-cccccc", "C", severity="p3", anchors=["src/c.rs"], verify=["grep -q fixed src/c.rs"]))
        self.commit("add verify")
        self.commit_empty = self.git("commit", "-q", "--allow-empty", "-m", "claims too much\n\nCloses: gap-cccccc")
        closed, conflicts = work.cmd_sync(type("A", (), {"dry_run": False})(), quiet=True)
        self.assertEqual(closed, [])
        self.assertEqual(len(conflicts), 1)

    def test_sync_refuses_a_verify_that_names_no_test(self):
        # bug-0b7201 closed from its trailer on a filter that its own closing commit had renamed.
        (self.root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/c"]\n')
        (self.root / "crates" / "c" / "src").mkdir(parents=True)
        (self.root / "crates" / "c" / "Cargo.toml").write_text('[package]\nname = "c"\nversion = "0.1.0"\n')
        (self.root / "crates" / "c" / "src" / "lib.rs").write_text("#[test]\nfn the_new_name() {}\n")
        self.write("gap-cccccc", item("gap-cccccc", "C", severity="p3", anchors=["src/c.rs"],
                                      verify=["cargo test -p c --lib the_old_name"]))
        self.commit("rename the test\n\nCloses: gap-cccccc")
        closed, conflicts = work.cmd_sync(type("A", (), {"dry_run": False})(), quiet=True)
        self.assertEqual(closed, [])
        self.assertEqual(len(conflicts), 1)
        self.assertIn("its [[verify]] checks nothing: `cargo test -p c --lib the_old_name` names `the_old_name`, which "
                      "matches no test", conflicts[0])

    def test_closing_in_the_main_checkout_prunes_the_claim(self):
        d = work.claims_dir()
        d.mkdir(parents=True)
        (d / "gap-cccccc.json").write_text('{"id": "gap-cccccc", "by": "t", "at": "2026-09-29T10:00:00+02:00"}')
        it = {i["id"]: i for i in self.items()}["gap-cccccc"]
        work.close_item(it, evidence="done in test", commit="abc1234")
        self.assertFalse((d / "gap-cccccc.json").exists())


class TestWorktreeBusy(RepoTest):
    def test_next_treats_files_changed_in_other_worktrees_as_busy(self):
        # One worktree has committed a change to src/c.rs; another has an uncommitted edit to src/a.rs; a third is
        # clean and fully merged, with only an item file edited, and adds nothing.
        one = self.add_worktree("work/one")
        (one / "src" / "c.rs").write_text("fn changed() {}\n")
        subprocess.run(["git", "commit", "-qam", "change c"], cwd=one, check=True, capture_output=True)
        two = self.add_worktree("work/two")
        (two / "src" / "a.rs").write_text("fn edited() {}\n")
        three = self.add_worktree("work/three")
        (three / "work" / "items" / "gap-cccccc-x.md").write_text("edited during a sweep\n")
        busy = work.worktree_changes()
        self.assertEqual(busy, {"src/c.rs": "wt (work/one)", "src/a.rs": "wt (work/two)"})
        details = []
        picked, skipped = work.pick_next(self.items(), n=3, claims={}, details=details)
        self.assertEqual(picked, [])
        self.assertEqual(skipped["touches files changed in worktree wt (work/one)"], 1)
        self.assertEqual(skipped["touches files changed in worktree wt (work/two)"], 2)
        self.assertEqual({d["id"]: (d["worktree"], d["branch"], d["file"]) for d in details},
                         {"bug-aaaaaa": ("wt", "work/two", "src/a.rs"), "bug-bbbbbb": ("wt", "work/two", "src/a.rs"),
                          "gap-cccccc": ("wt", "work/one", "src/c.rs")})
        # The CLI says which worktree holds an item back, and --ignore-worktrees turns the scan off.
        self.assertIn("touches files changed in worktree wt (work/one)", self.run_work("next", "--n", "3").stdout)
        picked = self.run_work("next", "--n", "3", "--ignore-worktrees", "--json").stdout
        self.assertEqual([r["id"] for r in json.loads(picked)], ["bug-aaaaaa", "gap-cccccc"])

    def test_a_worker_sees_the_main_checkouts_uncommitted_edits(self):
        (self.root / "src" / "c.rs").write_text("fn dirty() {}\n")
        work.set_repo(self.add_worktree("work/worker"))
        self.assertEqual(work.worktree_changes(), {"src/c.rs": f"{self.root.name} (main)"})

    ABOVE = {"gap-d00001": "newdir/missing.rs", "gap-d00002": "newdir/x.rs", "gap-d00003": "src/newsub/other.rs",
             "gap-d00004": "lib/new.rs", "gap-d00005": "lib/old.rs", "gap-d00006": "docs/new.md",
             "gap-d00007": "assets/a.png", "gap-d00008": "src/free.rs", "gap-d00009": "../outside/x.rs",
             "gap-d0000a": "ignored/y.rs"}

    def worktrees_with_entries_above_paths(self):
        """Worktrees whose git status names an entry above an anchored path, which `overlaps()` reads as covering it:
        an untracked directory (newdir/, src/newsub/; ignored/ is ignored), a directory whose files the index no longer
        has (lib/, `git rm -r --cached`), a file where the trunk has a directory (docs), and a HEAD file there with a
        directory staged in its place (assets, on a branch from when it was a file). Items anchored in each, plus one
        free path and one outside the repo (ABOVE). Returns {branch: worktree path}."""
        (self.root / ".gitignore").write_text("ignored/\n")
        (self.root / "assets").write_text("a file before it was a directory\n")
        self.commit("assets is a file")
        file_era = self.git("rev-parse", "HEAD").strip()
        (self.root / "assets").unlink()
        for f in ("assets/a.png", "docs/a.md", "lib/old.rs"):
            (self.root / f).parent.mkdir(parents=True, exist_ok=True)
            (self.root / f).write_text("x\n")
        for iid, anchor in self.ABOVE.items():
            self.write(iid, item(iid, anchor, severity="p1", anchors=[anchor]))
        self.commit("assets becomes a directory; docs, lib and items anchored under them")
        sh = lambda cwd, *cmd: subprocess.run(cmd, cwd=cwd, check=True, capture_output=True)  # noqa: E731
        two = self.add_worktree("work/two")
        for f in ("newdir/x.rs", "newdir/deep/y.rs", "src/newsub/z.rs", "ignored/z.rs"):
            (two / f).parent.mkdir(parents=True, exist_ok=True)
            (two / f).write_text("new\n")
        three = self.add_worktree("work/three")
        sh(three, "git", "rm", "-r", "-q", "--cached", "lib")
        four = self.add_worktree("work/four")
        shutil.rmtree(four / "docs")
        (four / "docs").write_text("a file now\n")
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        five = Path(tmp.name) / "wt"
        self.git("worktree", "add", "-q", "-b", "work/five", str(five), file_era)
        sh(five, "git", "rm", "-q", "--cached", "assets")
        (five / "assets").unlink()
        (five / "assets").mkdir()
        (five / "assets" / "b.png").write_text("b\n")
        sh(five, "git", "add", "assets/b.png")
        return {"work/two": two, "work/three": three, "work/four": four, "work/five": five}

    def test_an_entry_above_an_anchored_path_holds_its_item_back(self):
        # git status names such a directory or file as one entry above the anchored path; next and claim hold the item
        # back, naming that entry, even when the path itself does not exist in the worktree (PERF-01 keeps this).
        self.worktrees_with_entries_above_paths()
        details = []
        picked, skipped = work.pick_next(self.items(), n=20, claims={}, details=details)
        self.assertEqual([i["id"] for i in picked], ["gap-d00009", "bug-aaaaaa", "gap-d0000a", "gap-d00008", "gap-cccccc"])
        self.assertEqual({d["id"]: (d["branch"], d["file"]) for d in details},
                         {"gap-d00001": ("work/two", "newdir"), "gap-d00002": ("work/two", "newdir"),
                          "gap-d00003": ("work/two", "src/newsub"), "gap-d00004": ("work/three", "lib"),
                          "gap-d00005": ("work/three", "lib"), "gap-d00006": ("work/four", "docs"),
                          "gap-d00007": ("work/five", "assets")})
        self.assertEqual(skipped["touches files of a claimed or already-picked item"], 1)
        # claim refuses the same items, naming the same entry.
        refused = self.run_work("claim", "gap-d00001", "gap-d00005", "gap-d00007", "--by", "t", check=False)
        self.assertEqual(refused.stderr.splitlines(), [
            "gap-d00001: not claimed: newdir is being changed in worktree wt (work/two) (use --force to claim it anyway)",
            "gap-d00005: not claimed: lib is being changed in worktree wt (work/three) (use --force to claim it anyway)",
            "gap-d00007: not claimed: assets is being changed in worktree wt (work/five) (use --force to claim it "
            "anyway)"])
        self.assertIn("claimed gap-d00008", self.run_work("claim", "gap-d00008", "--by", "t").stdout)

    def test_a_scan_scoped_to_paths_names_what_a_full_scan_names_near_them(self):
        # PERF-01: asked about some paths, the scan names what the full one names at, under and above each of them,
        # with the same labels in the same order, whether asked about one path or about all of them at once.
        self.worktrees_with_entries_above_paths()
        one = self.add_worktree("work/one")  # an unmerged branch, with a change committed and one not
        (one / "src" / "c.rs").write_text("fn changed() {}\n")
        subprocess.run(["git", "commit", "-qam", "change c"], cwd=one, check=True, capture_output=True)
        (one / "src" / "a.rs").write_text("fn edited() {}\n")
        full = work.worktree_changes()
        self.assertLessEqual({"newdir", "src/newsub", "lib", "lib/old.rs", "docs", "docs/a.md", "assets", "assets/b.png",
                              "src/a.rs", "src/c.rs"}, set(full))
        paths = [*self.ABOVE.values(), "src", "src/a.rs", "src/c.rs", "newdir", "newdir/deep", "lib", "docs", "docs/a.md",
                 "assets", "ignored", "Cargo.toml", "src/../src/a.rs", "lib/../lib/new.rs", "newdir/./x.rs",
                 "/abs/src/a.rs", "work/items"]
        near = lambda busy, p: [(f, w) for f, w in busy.items() if work.overlaps({p}, {f})]  # noqa: E731
        together = work.worktree_changes(paths=paths)
        for p in paths:
            self.assertEqual(near(work.worktree_changes(paths=[p]), p), near(full, p), p)
            self.assertEqual(near(together, p), near(full, p), p)
        self.assertEqual(work.worktree_changes(paths=[]), {})

    def test_next_asks_the_worktrees_only_about_the_candidates_it_reaches(self):
        # PERF-01: next asks each worktree about the files of the candidates it is about to test, a batch at a time,
        # and about the next batch only when it gets past the first; its answer is the full scan's.
        wts = self.worktrees_with_entries_above_paths()
        # Six items held back by a worktree, then a free one (src/free.rs), in the order next tests them.
        these = {k: v for k, v in self.ABOVE.items() if k not in ("gap-d00009", "gap-d0000a", "gap-d00003")}
        expected = work.pick_next(self.items(), n=1, claims={}, worktrees=work.worktree_changes(), among=set(these))
        asked, scan_git = [], work.scan_git

        def recording(path, *args, **kw):
            if "status" in args:
                asked.append((Path(path).resolve(), args[args.index("--") + 1:] if "--" in args else None))
            return scan_git(path, *args, **kw)

        with mock.patch.object(work, "scan_git", recording), mock.patch.object(work, "SCAN_AHEAD", 2):
            self.assertEqual(work.pick_next(self.items(), n=1, claims={}, among=set(these)), expected)
        self.assertEqual([i["id"] for i in expected[0]], ["gap-d00008"])
        # Two rounds of four candidates (4 x n), one git status per worktree in each, asked only about the candidates'
        # paths or the directories above them; a full status only where the first round's answer held a staged
        # deletion (the index dropped lib/, and assets/ replaced a file), as a directory's files dropped would show.
        scoped = [path for path, spec in asked if spec]
        self.assertEqual(sorted(Counter(scoped).values()), [2, 2, 2, 2])
        near = {d for p in these.values() for d in [p, *work.path_dirs(p)[0]]}
        self.assertTrue(all(set(spec) <= near for _, spec in asked if spec), asked)
        self.assertEqual(sorted(path for path, spec in asked if spec is None),
                         sorted(wts[b].resolve() for b in ("work/three", "work/five")))

    def test_a_worktree_whose_git_status_hangs_is_checked_as_unknown(self):
        # bug-54880c: a worktree whose git status blocks (a stale fsmonitor socket after a reboot) costs at most the
        # timeout, still counts its commits, and is reported unknown, not clean; a claim says it couldn't check it.
        one = self.add_worktree("work/one")
        (one / "src" / "c.rs").write_text("fn changed() {}\n")
        subprocess.run(["git", "commit", "-qam", "change c"], cwd=one, check=True, capture_output=True)
        (one / "src" / "a.rs").write_text("fn edited() {}\n")  # uncommitted, so only git status would see it
        bindir = tempfile.TemporaryDirectory()
        self.addCleanup(bindir.cleanup)
        fake = Path(bindir.name) / "git"
        fake.write_text("#!/bin/sh\nfor arg in \"$@\"; do [ \"$arg\" = status ] && exec sleep 30; done\n"
                        f"exec {shutil.which('git')} \"$@\"\n")
        fake.chmod(0o755)
        path, timeout = os.environ["PATH"], work.WORKTREE_STATUS_TIMEOUT_S
        os.environ["PATH"] = f"{bindir.name}{os.pathsep}{path}"
        work.WORKTREE_STATUS_TIMEOUT_S = 0.5
        try:
            unknown, err = [], io.StringIO()
            start = time.monotonic()
            with contextlib.redirect_stderr(err):
                busy = work.worktree_changes(unknown)
            self.assertLess(time.monotonic() - start, 10)
            self.assertEqual(busy, {"src/c.rs": "wt (work/one)"})
            self.assertEqual(unknown, ["wt (work/one)"])
            self.assertIn("wt (work/one)", err.getvalue())
            self.assertIn("unknown (git status timed out after 0.5s)", err.getvalue())
            os.environ["WORK_GIT_STATUS_TIMEOUT_S"] = "0.5"
            claimed = self.run_work("claim", "bug-aaaaaa", "--by", "t", "--branch", "work/x")
        finally:
            os.environ["PATH"] = path
            os.environ.pop("WORK_GIT_STATUS_TIMEOUT_S", None)
            work.WORKTREE_STATUS_TIMEOUT_S = timeout
        self.assertIn("claimed bug-aaaaaa", claimed.stdout)
        self.assertIn("bug-aaaaaa: its files were not checked against 1 worktree(s) whose git status timed out: "
                      "wt (work/one)", claimed.stderr)


LANES = """milestones = ["MS0", "MS1"]

[pools]
p = 2

[lane.x]
paths = ["src/**"]
max = 2

[lane.y]
paths = ["src/**"]
max = 1
pool = "p"

[lane.z]
paths = ["src/**"]
max = 3
pool = "p"
"""


class TestLanes(RepoTest):
    def lane_items(self, specs):
        """One item per (id, lane, milestone), each on its own file."""
        for iid, lane, ms in specs:
            (self.root / "src" / f"{iid}.rs").write_text("fn x() {}\n")
            extra = f'lane = "{lane}"' + (f'\nmilestone = "{ms}"' if ms else "")
            self.write(iid, item(iid, iid, anchors=[f"src/{iid}.rs"], extra=extra))
        (self.root / "work" / "lanes.toml").write_text(LANES)
        self.commit("lane items")

    def test_check_rejects_unknown_lane_and_parent(self):
        self.write("spec-eeeeee", item("bug-eeeeee", "Epic: E").replace("bug-eeeeee", "spec-eeeeee").replace(
            'kind = "bug"', 'kind = "spec"'))
        self.lane_items([("gap-111111", "x", "MS0")])
        self.write("gap-222222", item("gap-222222", "unknown lane", extra='lane = "nowhere"\nparent = "spec-eeeeee"'))
        self.write("gap-333333", item("gap-333333", "parent is a bug", extra='lane = "x"\nparent = "bug-aaaaaa"'))
        self.write("gap-444444", item("gap-444444", "no such parent", extra='parent = "spec-999999"'))
        self.write("gap-555555", item("gap-555555", "unknown milestone", extra='lane = "y"\nmilestone = "MS9"'))
        errs = work.validate(self.items())
        self.assertEqual(sorted(e.removeprefix("work/items/") for e in errs), sorted([
            "gap-222222-x.md: lane 'nowhere' is not in work/lanes.toml",
            "gap-333333-x.md: parent 'bug-aaaaaa' is not a spec item",
            "gap-444444-x.md: parent 'spec-999999' is not a spec item",
            "gap-555555-x.md: milestone 'MS9' is not one of work/lanes.toml's milestones",
        ]))
        # Without lanes.toml, lanes and milestones are not checked; parents still are.
        (self.root / "work" / "lanes.toml").unlink()
        self.assertEqual(len(work.validate(self.items())), 2)

    def test_next_mix_respects_lane_caps(self):
        self.lane_items([("gap-a00001", "x", None), ("gap-a00002", "x", None), ("gap-a00003", "x", None),
                         ("gap-b00001", "y", None), ("gap-b00002", "y", None),
                         ("gap-c00001", "z", None), ("gap-c00002", "z", None), ("gap-c00003", "z", None)])
        # A live claim fills lane y, and also takes one of pool p's two places.
        claims = {"gap-b00001": {"id": "gap-b00001", "by": "t", "stale": False}}
        picked, skipped = work.pick_next(self.items(), claims=claims, worktrees={}, mix={"x": 3, "y": 1, "z": 3})
        lanes = Counter(work.item_lane(i) for i in picked)
        self.assertEqual(lanes, Counter({"x": 2, "z": 1}))
        self.assertEqual(skipped["lane x is at its cap of 2"], 1)
        self.assertEqual(skipped["lane y is at its cap of 1"], 1)
        self.assertEqual(skipped["pool p is at its cap of 2"], 2)
        # --lane picks one lane only, within its cap.
        picked, _ = work.pick_next(self.items(), n=5, claims={}, worktrees={}, lane="z")
        self.assertEqual([i["id"] for i in picked], ["gap-c00001", "gap-c00002"])  # pool p caps z at 2

    def test_next_sorts_by_milestone_within_a_goal(self):
        self.lane_items([("gap-d00001", "x", "MS1"), ("gap-d00002", "x", "MS0")])
        picked, _ = work.pick_next([i for i in self.items() if i["id"].startswith("gap-d")], n=2, claims={}, worktrees={})
        self.assertEqual([i["id"] for i in picked], ["gap-d00002", "gap-d00001"])
        # The CLI takes the same mix and says so in --json.
        out = json.loads(self.run_work("next", "--mix", "x=1", "--ignore-worktrees", "--json").stdout)
        self.assertEqual([(r["id"], r["lane"]) for r in out], [("gap-d00002", "x")])


class TestEpicsAndViews(RepoTest):
    """An epic with three children, one of them closed, in lanes x and y."""

    def setUp(self):
        super().setUp()
        epic = item("bug-eeeeee", "Epic: E").replace("bug-eeeeee", "spec-eeeeee").replace('kind = "bug"', 'kind = "spec"')
        self.write("spec-eeeeee", epic.replace("depends_on = []", 'depends_on = ["gap-333333"]'))
        self.write("gap-111111", item("gap-111111", "One", status="done", anchors=["src/one.rs"], extra=(
            'lane = "x"\nparent = "spec-eeeeee"\n\n[closed]\nat = 2026-09-02\nevidence = "done"')))
        self.write("gap-222222", item("gap-222222", "Two", anchors=["src/two.rs"], extra='lane = "x"\nparent = "spec-eeeeee"'))
        self.write("gap-333333", item("gap-333333", "Three", anchors=["src/three.rs"], extra='lane = "y"'))  # via depends_on
        self.write("gap-444444", item("gap-444444", "Four", anchors=["src/four.rs"]).replace(
            "depends_on = []", 'depends_on = ["gap-222222"]'))
        self.commit("an epic")

    def test_epics_view_counts_children(self):
        work.render_root("work", self.items())
        text = (self.root / "work" / "EPICS.md").read_text()
        self.assertIn("## [spec-eeeeee](items/spec-eeeeee-x.md) E", text)
        self.assertIn("- **1/3 closed** · goal `core` · severity p2", text)
        self.assertIn("- open by lane: x 1, y 1", text)
        self.assertIn("- next: [gap-333333](items/gap-333333-x.md) Three", text)  # p2 items by title: Three < Two
        self.assertIn("| x | 1 | 2 | 1 (1) |", text)
        self.assertIn("| y | 0 | 1 | 1 (1) |", text)

    def test_show_lists_children_and_dependents(self):
        self.run_work("claim", "gap-222222", "--by", "t", "--branch", "work/two", "--session", "s1")
        epic = json.loads(self.run_work("show", "spec-eeeeee", "--json").stdout)
        self.assertEqual(sorted(c["id"] for c in epic["children"]), ["gap-111111", "gap-222222", "gap-333333"])
        two = json.loads(self.run_work("show", "gap-222222", "--json").stdout)
        self.assertEqual([d["id"] for d in two["dependents"]], ["gap-444444"])
        self.assertEqual((two["claim"]["by"], two["claim"]["branch"]), ("t", "work/two"))
        text = self.run_work("show", "gap-222222").stdout
        self.assertIn("claim: t · work/two", text)
        self.assertIn("gap-444444  open  Four", text)
        # list filters by lane, parent and status.
        self.assertEqual([r["id"] for r in json.loads(self.run_work("list", "--lane", "x", "--json").stdout)], ["gap-222222"])
        rows = json.loads(self.run_work("list", "--parent", "spec-eeeeee", "--status", "all", "--json").stdout)
        self.assertEqual(sorted(r["id"] for r in rows), ["gap-111111", "gap-222222"])
        status = json.loads(self.run_work("status", "--json").stdout)
        self.assertEqual(status["epic"]["spec-eeeeee"], {"title": "Epic: E", "open": 2, "claimed": 1, "done": 1})
        self.assertEqual(status["lane"]["x"], {"open": 1, "claimed": 1, "done": 1})


class TestTelemetryRollup(RepoTest):
    def test_render_refreshes_the_rollup(self):
        """gap-8d1463: nothing ran `work_telemetry.py rollup` on its own, so it went stale; render now carries
        it along, picking up events logged since the last stale copy was written."""
        telemetry = self.root / "work" / "telemetry"
        telemetry.mkdir()
        (telemetry / "ROLLUP.md").write_text(
            "# Development record: rollup\n\nDEFINITIONS.md sha256 `x` · report date 2026-10-01 · HEAD `deadbeef0` · "
            "prices `prices-2026-09-28`.\n")
        self.run_work("claim", "gap-cccccc", "--by", "t", "--session", "s1", "--branch", "work/gap-cccccc")
        self.run_work("render")
        today = dt.datetime.now(dt.timezone.utc).date().isoformat()
        text = (telemetry / "ROLLUP.md").read_text()
        self.assertNotIn("report date 2026-10-01", text)
        self.assertIn(f"report date {today}", text)
        rollup = json.loads((telemetry / "rollup.json").read_text())
        self.assertEqual(rollup["date"], today)
        self.assertEqual(rollup["inputs"]["live_events"], 1)  # the claim just logged


class TestClaims(RepoTest):
    def claim_file(self, iid, **fields):
        d = work.claims_dir()
        d.mkdir(parents=True, exist_ok=True)
        (d / f"{iid}.json").write_text(json.dumps({"id": iid, "by": "t", **fields}))

    def test_claim_refuses_an_overlapping_footprint(self):
        self.run_work("claim", "bug-aaaaaa", "--by", "t1", "--branch", "work/a")
        # bug-bbbbbb is anchored on the same file, so another worker may not claim it...
        refused = self.run_work("claim", "bug-bbbbbb", "--by", "t2", "--branch", "work/b", check=False)
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("its files overlap bug-aaaaaa, claimed by t1", refused.stderr)
        self.assertNotIn("bug-bbbbbb", work.load_claims())
        # ...but the worker holding bug-aaaaaa may take it on the same branch,
        self.run_work("claim", "bug-bbbbbb", "--by", "t1", "--branch", "work/a")
        self.run_work("release", "bug-bbbbbb")
        # and --force overrides, saying what it overrode.
        forced = self.run_work("claim", "bug-bbbbbb", "--by", "t2", "--branch", "work/b", "--force")
        self.assertIn("--force overrides: its files overlap bug-aaaaaa", forced.stderr)
        self.assertEqual(work.load_claims()["bug-bbbbbb"]["by"], "t2")

    def test_claims_scan_the_worktrees_before_they_take_the_claims_lock(self):
        # PERF-02: two claimers scan the worktrees while a third session holds the claims lock, so neither waits for
        # the other's scan; they claim overlapping items, and under the lock only one of them gets its claim.
        self.add_worktree("work/other")
        bindir = tempfile.TemporaryDirectory()
        self.addCleanup(bindir.cleanup)
        log, fake = Path(bindir.name) / "git.log", Path(bindir.name) / "git"
        fake.write_text(f"#!/bin/sh\necho \"$*\" >> {log}\nexec {shutil.which('git')} \"$@\"\n")
        fake.chmod(0o755)
        env = {k: v for k, v in os.environ.items() if k != "WORK_SESSION"}
        env.update(WORK_REPO=str(self.root), PATH=f"{bindir.name}{os.pathsep}{os.environ['PATH']}")

        def statuses():  # the git status calls the claimers have made
            return sum(" status " in ln for ln in log.read_text().splitlines()) if log.exists() else 0

        lock = work.claims_dir() / ".lock"
        lock.parent.mkdir(parents=True, exist_ok=True)
        with open(lock, "a") as fh:
            fcntl.flock(fh, fcntl.LOCK_EX)
            claimers = [subprocess.Popen([sys.executable, str(Path(work.__file__)), "claim", iid, "--by", by],
                                         cwd=self.root, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                         text=True)
                        for iid, by in (("bug-aaaaaa", "t1"), ("bug-bbbbbb", "t2"))]
            self.addCleanup(lambda: [c.kill() or c.communicate() for c in claimers if c.poll() is None])
            deadline = time.monotonic() + 20
            while statuses() < 2 and time.monotonic() < deadline:
                time.sleep(0.05)
            self.assertEqual((statuses(), [c.poll() for c in claimers]), (2, [None, None]),
                             "both scanned while the lock was held, and wait for it")
        out = [c.communicate(timeout=30) for c in claimers]
        self.assertEqual(sorted(c.returncode for c in claimers), [0, 1], out)
        self.assertRegex("".join(err for _, err in out), r"bug-(aaaaaa|bbbbbb): not claimed: its files overlap")
        self.assertEqual(len(work.load_claims()), 1)

    def test_claim_refuses_an_item_whose_dependency_is_open(self):
        self.write("gap-dddddd", item("gap-dddddd", "D", anchors=["src/d.rs"]).replace(
            "depends_on = []", 'depends_on = ["gap-cccccc"]'))
        self.commit("D waits on C")
        refused = self.run_work("claim", "gap-dddddd", "bug-aaaaaa", "--by", "t", check=False)
        self.assertIn("it depends on gap-cccccc, which is still open", refused.stderr)
        # The other item of the same command is claimed all the same, and the command fails.
        self.assertNotEqual(refused.returncode, 0)
        self.assertEqual(sorted(work.load_claims()), ["bug-aaaaaa"])
        self.run_work("release", "bug-aaaaaa")
        # One worker may take both on one branch and do them in turn.
        self.run_work("claim", "gap-cccccc", "gap-dddddd", "--by", "t", "--branch", "work/cd")
        self.assertEqual(sorted(work.load_claims()), ["gap-cccccc", "gap-dddddd"])

    def test_claim_renew_extends_the_ttl_by_size(self):
        now = dt.datetime.now().astimezone()
        ago = lambda h: (now - dt.timedelta(hours=h)).isoformat(timespec="seconds")  # noqa: E731
        self.claim_file("gap-cccccc", at=ago(30), size="M", branch="work/c")
        self.claim_file("bug-aaaaaa", at=ago(9), size="S")
        self.claim_file("bug-bbbbbb", at=ago(7), size="S")
        claims = work.load_claims()
        self.assertEqual({k: (c["ttl_h"], c["stale"]) for k, c in claims.items()},
                         {"gap-cccccc": (24, True), "bug-aaaaaa": (8, True), "bug-bbbbbb": (8, False)})
        # Only the claimant renews; the renewed M claim, made 30 h ago, is live again.
        other = self.run_work("claim", "gap-cccccc", "--renew", "--by", "someone-else", check=False)
        self.assertIn("only the claimant renews a claim", other.stderr)
        self.run_work("claim", "gap-cccccc", "--renew", "--by", "t", "--session", "s1")
        c = work.load_claims()["gap-cccccc"]
        self.assertEqual((c["stale"], c["at"]), (False, ago(30)))
        self.assertRegex(c["renewed_at"], work.TS_RE)
        (renewal,) = self.events("s1")
        self.assertEqual((renewal["event"], renewal["renew"], renewal["branch"]), ("claim", True, "work/c"))

    def test_next_and_claims_delete_nothing(self):
        self.write("gap-cccccc", item("gap-cccccc", "C", status="done",
                                      extra='\n[closed]\nat = 2026-09-02\nevidence = "done"'))
        self.write("gap-eeeeee", item("gap-eeeeee", "E", anchors=["src/c.rs"]))
        self.commit("close C; E touches the same file")
        self.claim_file("gap-cccccc", at=dt.datetime.now().astimezone().isoformat(timespec="seconds"))
        self.run_work("next", "--n", "3")
        self.run_work("claims")
        self.assertIn("gap-cccccc", work.load_claims())
        # Meanwhile a claim on a closed item holds no file back.
        self.assertIn("gap-eeeeee", [i["id"] for i in work.pick_next(self.items(), n=3, worktrees={})[0]])
        self.assertIn("pruned gap-cccccc (closed)", self.run_work("claims", "--prune").stdout)
        self.assertNotIn("gap-cccccc", work.load_claims())


class TestEvents(RepoTest):
    def test_claim_and_release_append_events_to_the_session_file(self):
        self.run_work("claim", "gap-cccccc", "--by", "t", "--session", "s1", "--branch", "work/gap-cccccc")
        self.run_work("release", "gap-cccccc", "--session", "s1")
        rows = self.events("s1")
        self.assertEqual([r["event"] for r in rows], ["claim", "release"])
        for r in rows:
            self.assertEqual(work.check_event(r), [])
            self.assertEqual((r["item"], r["session"], r["branch"], r["source"]), ("gap-cccccc", "s1", "work/gap-cccccc", "live"))
        # The release is logged while its claim is still live, and then the claim is gone.
        self.assertEqual([r["concurrency"] for r in rows], [1, 1])
        self.assertFalse((work.claims_dir() / "gap-cccccc.json").exists())

    def test_the_session_defaults_to_the_claimant(self):
        self.run_work("claim", "gap-cccccc", "--by", "Batch Orchestrator")
        self.run_work("release", "gap-cccccc")
        self.assertEqual([r["event"] for r in self.events("batch-orchestrator")], ["claim", "release"])

    def test_event_merged_appends_a_row_with_the_merge_sha(self):
        self.run_work("claim", "gap-cccccc", "--by", "t", "--session", "s1", "--branch", "work/gap-cccccc")
        sha = self.git("rev-parse", "HEAD").strip()
        self.run_work("event", "merged", "gap-cccccc", "--merge-sha", sha, "--conflicts", "2", "--session", "s1")
        self.run_work("event", "post-verify", "gap-cccccc", "--rc", "0", "--session", "s1")
        merged, verify = self.events("s1")[1:]
        for r in (merged, verify):
            self.assertEqual(work.check_event(r), [])
        self.assertEqual((merged["event"], merged["conflicts"], merged["branch"]), ("merged", 2, "work/gap-cccccc"))
        self.assertTrue(sha.startswith(merged["merge_sha"]))
        self.assertEqual((verify["event"], verify["rc"]), ("post-verify", 0))

    def test_a_worker_in_a_linked_worktree_logs_no_events(self):
        work.set_repo(self.add_worktree("work/gap-cccccc"))
        self.assertIsNone(work.log_event("claim", "gap-cccccc", session="s1"))
        self.assertFalse((self.root / "work" / "telemetry").exists())


class TestExecutorFields(RepoTest):
    def test_close_copies_claim_fields_into_closed(self):
        self.run_work("claim", "gap-cccccc", "--by", "t", "--session", "s1", "--branch", "work/gap-cccccc",
                      "--executor", "claude-agent", "--via", "work-batch", "--size", "S")
        claim = work.item_claim("gap-cccccc")
        self.assertEqual((claim["executor"], claim["via"], claim["size"]), ("claude-agent", "work-batch", "S"))
        self.assertRegex(claim["claimed_at"], work.TS_RE)
        # A worker closes the item in its own worktree: the claim is read from the main checkout.
        wt = self.add_worktree("work/gap-cccccc")
        env = {k: v for k, v in os.environ.items() if k != "WORK_SESSION"}
        subprocess.run([sys.executable, str(Path(work.__file__)), "close", "gap-cccccc", "--evidence", "done in test",
                        "--commit", "HEAD", "--model", "claude-opus-5-5"], cwd=wt, env={**env, "WORK_REPO": str(wt)},
                       check=True, capture_output=True, text=True)
        work.set_repo(wt)
        closed = {i["id"]: i for i in self.items()}["gap-cccccc"]["closed"]
        self.assertEqual({k: closed.get(k) for k in ("executor", "via", "size", "claimed_at", "model", "forced")},
                         {"executor": "claude-agent", "via": "work-batch", "size": "S", "claimed_at": claim["claimed_at"],
                          "model": "claude-opus-5-5", "forced": False})
        self.assertRegex(closed["at_ts"], work.TS_RE)
        self.assertEqual(work.validate(self.items()), [])
        # The worker's close leaves the claim for the merge, and logs nothing.
        self.assertTrue((self.root / ".roko" / "work-claims" / "gap-cccccc.json").exists())
        self.assertEqual([r["event"] for r in self.events("s1")], ["claim"])

    def test_release_records_its_reason(self):
        self.run_work("claim", "gap-cccccc", "--by", "t", "--session", "s1", "--executor", "claude-agent",
                      "--via", "work-next")
        self.run_work("release", "gap-cccccc", "--reason", "blocked")
        claim, release = self.events("s1")
        self.assertEqual(work.check_event(release), [])
        self.assertEqual((release["event"], release["reason"], release["executor"], release["via"]),
                         ("release", "blocked", "claude-agent", "work-next"))
        self.assertNotIn("size", release)  # the item has no size, and a field nobody gave is left out
        self.assertEqual(release["claimed_at"], claim["claimed_at"])

    def test_the_claim_size_defaults_to_the_items(self):
        self.write("gap-cccccc", item("gap-cccccc", "C", severity="p3", anchors=["src/c.rs"], extra='size = "M"'))
        self.commit("size C")
        self.run_work("claim", "gap-cccccc", "--by", "t", "--session", "s1")
        self.assertEqual(self.events("s1")[0]["size"], "M")

    def test_sync_records_who_closed_an_item(self):
        # A commit trailer closes C, which nobody claimed; a passed plan task closes B.
        (self.root / "src" / "c.rs").write_text("fn fixed() {}\n")
        self.commit("make c work\n\nCloses: gap-cccccc")
        plan = self.root / "plans" / "p1"
        plan.mkdir(parents=True)
        (plan / "tasks.toml").write_text('[meta]\nplan = "p1"\n\n[[task]]\nid = "T1"\ncloses = ["bug-bbbbbb"]\n')
        cp = self.root / ".roko" / "state" / "graph" / "p1"
        cp.mkdir(parents=True)
        (cp / "checkpoint.json").write_text(json.dumps(
            {"run_id": "r1", "extensions": {"roko.gate.verdict@1": {"value": {"verdicts": {"T1": "passed"}}}}}))
        closed, conflicts = work.cmd_sync(type("A", (), {"dry_run": False})(), quiet=True)
        self.assertEqual((len(closed), conflicts), (2, []))
        by_id = {i["id"]: i for i in self.items()}
        self.assertEqual({k: by_id["gap-cccccc"]["closed"].get(k) for k in ("executor", "forced")},
                         {"executor": "unknown", "forced": False})
        self.assertEqual({k: by_id["bug-bbbbbb"]["closed"].get(k) for k in ("executor", "via", "run_id")},
                         {"executor": "roko-plan", "via": "roko-plan", "run_id": "r1"})
        rows = self.events("sync")
        self.assertEqual(sorted((r["item"], r["event"], r["source"], r["executor"]) for r in rows),
                         [("bug-bbbbbb", "closed", "reconciled", "roko-plan"), ("gap-cccccc", "closed", "reconciled", "unknown")])
        self.assertEqual([e for r in rows for e in work.check_event(r)], [])


class TestFolders(RepoTest):
    """Open items live in items/, done ones in done/, won't-fix and superseded ones in closed/, parked ones in parked/."""

    def test_close_moves_the_item_to_done(self):
        it = {i["id"]: i for i in self.items()}["gap-cccccc"]
        work.close_item(it, evidence="done in test", commit="abc1234")
        self.assertFalse((self.root / "work" / "items" / "gap-cccccc-x.md").exists())
        self.assertTrue((self.root / "work" / "done" / "gap-cccccc-x.md").exists())
        moved = {i["id"]: i for i in self.items()}["gap-cccccc"]
        self.assertEqual((moved["status"], moved["_dir"]), ("done", "done"))
        self.assertEqual(work.validate(self.items()), [])

    def test_a_superseded_item_moves_to_closed(self):
        self.run_work("close", "bug-bbbbbb", "--status", "superseded", "--evidence", "covered by bug-aaaaaa")
        self.assertTrue((self.root / "work" / "closed" / "bug-bbbbbb-x.md").exists())
        self.assertEqual(work.validate(self.items()), [])

    def test_check_flags_and_tidy_moves_a_closed_item_left_in_items(self):
        # An older work.py (or a branch merged from before the folders existed) closes an item in place.
        self.write("gap-cccccc", item("gap-cccccc", "C", status="done",
                                      extra='\n[closed]\nat = 2026-09-30\nevidence = "done elsewhere"'))
        errs = work.validate(self.items())
        self.assertTrue(any("run `work.py tidy`" in e for e in errs), errs)
        out = self.run_work("tidy").stdout
        self.assertIn("gap-cccccc → work/done/", out)
        self.assertTrue((self.root / "work" / "done" / "gap-cccccc-x.md").exists())
        self.assertEqual(work.validate(self.items()), [])
        self.assertIn("tidy: moved 0", self.run_work("tidy").stdout)

    def test_claim_and_next_read_only_the_open_items_wherever_they_lie(self):
        # PERF-03: claim and next parse only the files whose `status` line may say open, so a closed item's TOML is
        # not read, but an open item left in done/ still counts, and a status written another way is parsed.
        for sub in ("done", "parked"):
            (self.root / "work" / sub).mkdir()
        (self.root / "work" / "done" / "gap-dddddd-x.md").write_text(item("gap-dddddd", "D", anchors=["src/d.rs"]))
        (self.root / "work" / "done" / "gap-eeeeee-x.md").write_text(
            item("gap-eeeeee", "E", status="done").replace('title = "E"', 'title = "E'))  # does not parse
        (self.root / "work" / "parked" / "gap-ffffff-x.md").write_text(
            item("gap-ffffff", "F", status="parked").replace('"parked"', "'parked'").replace('title = "F"', 'title = "F'))
        self.write("gap-cccccc", item("gap-cccccc", "C", status="done", extra='\n[closed]\nat = 2026-09-30\nevidence = "x"'))
        bad = lambda errs: sorted(Path(e.split(": ")[0]).name for e in errs)  # noqa: E731
        items, errs = work.load("work", open_only=True)
        self.assertEqual(([i["id"] for i in items], bad(errs)),
                         (["bug-aaaaaa", "bug-bbbbbb", "gap-dddddd"], ["gap-ffffff-x.md"]))
        self.assertEqual(bad(work.load("work")[1]), ["gap-eeeeee-x.md", "gap-ffffff-x.md"])
        picked = json.loads(self.run_work("next", "--n", "5", "--json").stdout)
        self.assertEqual([r["id"] for r in picked], ["bug-aaaaaa", "gap-dddddd"])
        self.assertIn("claimed gap-dddddd", self.run_work("claim", "gap-dddddd", "--by", "t").stdout)
        refused = self.run_work("claim", "gap-cccccc", "--by", "t", check=False)
        self.assertIn("gap-cccccc: not found or not open", refused.stderr)

    def test_unpark_returns_an_item_to_items(self):
        self.run_work("park", "gap-cccccc", "--reason", "not planned")
        self.assertTrue((self.root / "work" / "parked" / "gap-cccccc-x.md").exists())
        self.run_work("unpark", "gap-cccccc")
        self.assertTrue((self.root / "work" / "items" / "gap-cccccc-x.md").exists())
        self.assertEqual(work.validate(self.items()), [])


class TestItemWrites(RepoTest):
    """DUR-08: item files change under one lock per checkout, and every write replaces a file whole."""

    def copies(self, name):
        return [d for d in work.ITEM_DIRS if (self.root / "work" / d / name).exists()]

    def test_a_close_waits_for_the_checkouts_item_lock(self):
        lock = self.root / ".roko" / "work.lock"
        lock.parent.mkdir(parents=True, exist_ok=True)
        with open(lock, "a") as fh:
            fcntl.flock(fh, fcntl.LOCK_EX)
            with self.assertRaises(subprocess.TimeoutExpired, msg="the close did not wait for the lock"):
                subprocess.run([sys.executable, str(Path(work.__file__)), "close", "gap-cccccc", "--evidence", "x"],
                               cwd=self.root, env={**os.environ, "WORK_REPO": str(self.root)}, capture_output=True,
                               timeout=3)
            self.assertEqual(self.copies("gap-cccccc-x.md"), ["items"])
            self.assertEqual({i["id"]: i for i in self.items()}["gap-cccccc"]["status"], "open")
        self.run_work("close", "gap-cccccc", "--evidence", "x")
        self.assertEqual(self.copies("gap-cccccc-x.md"), ["done"])

    def test_a_kill_while_an_item_moves_leaves_it_in_one_folder(self):
        it = {i["id"]: i for i in self.items()}["gap-cccccc"]
        real_replace, real_unlink = os.replace, Path.unlink

        def killed_replace(src, dst):
            if Path(src).parent != Path(dst).parent:
                raise KeyboardInterrupt("killed while moving")
            return real_replace(src, dst)

        def killed_unlink(path, *args, **kwargs):
            if path.suffix == ".md":
                raise KeyboardInterrupt("killed while moving")
            return real_unlink(path, *args, **kwargs)

        with mock.patch.object(os, "replace", killed_replace), mock.patch.object(Path, "unlink", killed_unlink):
            with self.assertRaises(KeyboardInterrupt):
                work.close_item(it, evidence="done in test", commit="abc1234")
        self.assertEqual(len(self.copies("gap-cccccc-x.md")), 1, self.copies("gap-cccccc-x.md"))
        self.assertIn("tidy: moved 1", self.run_work("tidy").stdout)
        self.assertEqual(self.copies("gap-cccccc-x.md"), ["done"])
        self.assertEqual(work.validate(self.items()), [])

    def test_writes_replace_files_whole(self):
        in_place = [n for n, line in enumerate(Path(work.__file__).read_text().splitlines(), 1) if ".write_text(" in line]
        self.assertEqual(in_place, [], "files written in place, at these lines of work.py")
        path = self.root / "work" / "items" / "gap-cccccc-x.md"
        mode = path.stat().st_mode & 0o777
        work.atomic_write_text(path, "replaced\n")
        self.assertEqual(path.read_text(), "replaced\n")
        self.assertEqual(path.stat().st_mode & 0o777, mode, "the file's mode changed")
        self.assertEqual(sorted(p.name for p in path.parent.iterdir()),
                         ["bug-aaaaaa-x.md", "bug-bbbbbb-x.md", "gap-cccccc-x.md"])


class TestNew(RepoTest):
    """`work.py new` with lanes, milestones and an epic to point at."""

    def setUp(self):
        super().setUp()
        (self.root / "work" / "lanes.toml").write_text('milestones = ["MS1"]\n\n[lane.x]\npaths = ["src/**"]\n')
        epic = item("bug-eeeeee", "Epic: E").replace("bug-eeeeee", "spec-eeeeee").replace('kind = "bug"', 'kind = "spec"')
        self.write("spec-eeeeee", epic)
        self.commit("lanes and an epic")

    def item_files(self):
        return sorted(p.name for p in (self.root / "work" / "items").iterdir())

    def test_new_writes_every_field_from_flags(self):
        body = self.root / "body.md"
        body.write_text("## Problem\n\nA written body.\n")
        verify = "grep -rqw 'fn foo' src/ && cargo test -p x --lib foo"
        args = ["new", "--kind", "gap", "--title", "Every field", "--source", "test", "--created", "2026-10-01",
                "--subsystem", "a,b", "--severity", "p1", "--goal", "core", "--lane", "x", "--parent", "spec-eeeeee",
                "--milestone", "MS1", "--size", "M", "--rank", "2", "--hold", "waiting for x", "--discovered-from", "W1 §1",
                "--doc", "docs/x.md", "--anchor", "src/a.rs::foo", "--anchor", "src/c.rs", "--verify", verify,
                "--depends-on", "bug-aaaaaa", "--related", "bug-bbbbbb, gap-cccccc", "--blocks", "bug-bbbbbb",
                "--body-file", str(body)]
        before = self.item_files()
        dry = self.run_work(*args, "--dry-run").stdout
        self.assertTrue(dry.startswith("+++\n") and "A written body." in dry)
        self.assertEqual(self.item_files(), before, "--dry-run writes nothing")
        path = self.root / self.run_work(*args).stdout.strip()
        self.assertEqual(path.read_text(), dry)
        it = next(i for i in self.items() if i["_path"].name == path.name)
        want = {"kind": "gap", "title": "Every field", "severity": "p1", "goal": "core", "lane": "x", "parent": "spec-eeeeee",
                "milestone": "MS1", "size": "M", "rank": 2, "hold": "waiting for x", "discovered_from": "W1 §1",
                "doc": "docs/x.md", "subsystem": ["a", "b"], "anchors": ["src/a.rs::foo", "src/c.rs"], "source": "test",
                "created": dt.date(2026, 10, 1), "verify": [{"command": verify}]}
        self.assertEqual({k: it.get(k) for k in want}, want)
        links = it["links"]
        self.assertEqual((links["depends_on"], links["related"], links["blocks"]),
                         (["bug-aaaaaa"], ["bug-bbbbbb", "gap-cccccc"], ["bug-bbbbbb"]))
        self.assertIn("A written body.", it["_body"])
        self.assertEqual(work.validate(self.items()), [])
        self.assertEqual(self.run_work("check").returncode, 0)

    def test_new_refuses_an_unguarded_verify(self):
        before = self.item_files()
        new = lambda *extra: self.run_work("new", "--kind", "bug", "--title", "T", "--source", "test", *extra, check=False)  # noqa: E731
        unguarded = new("--anchor", "src/a.rs", "--verify", "cargo test -p roko-cli no_such_test")
        self.assertNotEqual(unguarded.returncode, 0)
        self.assertIn("does not exist yet", unguarded.stderr)
        for extra, why in [(("--verify", "grep -q foo src/a.rs"), "needs at least one --anchor"),
                           (("--anchor", "src/a.rs"), "needs a --verify"),
                           (("--anchor", "src/missing.rs", "--no-verify-yet"), "does not exist"),
                           (("--anchor", "src/a.rs", "--no-verify-yet", "--goal", "nope"), "not in work/goals.toml"),
                           (("--anchor", "src/a.rs", "--no-verify-yet", "--parent", "bug-aaaaaa"), "not a spec item"),
                           (("--anchor", "src/a.rs", "--no-verify-yet", "--depends-on", "gap-ffffff"), "not a known item")]:
            refused = new(*extra)
            self.assertNotEqual(refused.returncode, 0, extra)
            self.assertIn(why, refused.stderr, extra)
        self.assertEqual(self.item_files(), before, "a refused item is never written")
        self.assertEqual(new("--anchor", "src/a.rs", "--no-verify-yet").returncode, 0)


OTHER_OS = "windows" if work.THIS_OS != "windows" else "linux"
# A cargo workspace of one package, c: its lib (with a module declared inside an inline one, and one built only on
# another OS), its bin, and an integration test target.
WORKSPACE = {
    "Cargo.toml": '[workspace]\nmembers = ["crates/c"]\n',
    "crates/c/Cargo.toml": '[package]\nname = "c"\nversion = "0.1.0"\n',
    "crates/c/src/lib.rs": textwrap.dedent(f"""\
        pub fn apply_tool_env() {{}}
        mod plan;
        pub mod commands {{
            pub mod status;
        }}
        #[cfg(target_os = "{OTHER_OS}")]
        mod jail;
        """),
    "crates/c/src/plan.rs": textwrap.dedent("""\
        #[cfg(test)]
        mod tests {
            #[test]
            fn plan_reads_its_tasks() {}

            #[tokio::test(flavor = "multi_thread")]
            #[ignore = "slow [needs a model]"]
            async fn plan_waits_for_a_model() {}
        }
        """),
    "crates/c/src/commands/status.rs": "#[test]\nfn status_lists_runs() {}\n",
    "crates/c/src/jail.rs": "#[test]\nfn jail_flags_are_read_only() {}\n",
    "crates/c/src/main.rs": "mod cli;\nfn main() {}\n",
    "crates/c/src/cli.rs": "#[test]\nfn cli_parses_flags() {}\n",
    "crates/c/tests/flows.rs": "#[test]\nfn a_flow_runs() {}\n",
}
# A stand-in cargo: it logs its arguments and prints what libtest would for the test each filter selects.
FAKE_CARGO = """#!/bin/sh
echo "$*" >> "$FAKE_CARGO_LOG"
case "$*" in
  *--no-run*) echo "  Executable unittests src/lib.rs (target/debug/deps/c-0)" >&2 ;;
  *--doc*|*plan_waits_for_a_model*) printf '\\nrunning 0 tests\\n\\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 3 filtered out\\n\\n' ;;
  *) printf '\\nrunning 1 test\\ntest x ... ok\\n\\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out\\n\\n' ;;
esac
"""


class TestVerifyNamesTests(RepoTest):
    """bug-19ced9, gap-de8fdc: a cargo test step that runs no test passes, so the tool reads the tests a verify names
    (statically, for the lint, `close` and `check`) and counts the tests each step runs (for `verify`)."""

    CLOSED = '\n[closed]\nat = 2026-10-01\nevidence = "done in test"'

    def setUp(self):
        super().setUp()
        for rel, text in WORKSPACE.items():
            (self.root / rel).parent.mkdir(parents=True, exist_ok=True)
            (self.root / rel).write_text(text)
        (self.root / "work" / "done").mkdir()
        bindir = tempfile.TemporaryDirectory()
        self.addCleanup(bindir.cleanup)
        (Path(bindir.name) / "cargo").write_text(FAKE_CARGO)
        (Path(bindir.name) / "cargo").chmod(0o755)
        self.cargo_log = Path(bindir.name) / "log"
        env = {"PATH": f"{bindir.name}{os.pathsep}{os.environ['PATH']}", "FAKE_CARGO_LOG": str(self.cargo_log)}
        patcher = mock.patch.dict(os.environ, env)
        patcher.start()
        self.addCleanup(patcher.stop)

    def done(self, iid, *verify):
        (self.root / "work" / "done" / f"{iid}-x.md").write_text(
            item(iid, iid, status="done", anchors=["src/a.rs"], verify=verify, extra=self.CLOSED))

    def cargo_runs(self):
        return self.cargo_log.read_text().splitlines() if self.cargo_log.exists() else []

    def test_lint_flags_unpassable_and_vacuous_verifies(self):
        flagged = {
            # gap-de8fdc: commands that can never pass,
            "grep -q x crates/c/src/lib.rs (the fix must add a test)": "is not valid shell",
            "grep -q x crates/c/src": "greps the directory crates/c/src without -r",
            "cargo test -p c --test gone": "names test target gone, which does not exist",
            # and commands that can never fail.
            "! grep -q x crates/c/src/gone.rs": "checks nothing in crates/c/src/gone.rs",
            "! test -f crates/c/src/gone.rs": "passes already: crates/c/src/gone.rs does not exist",
            "python3 tools/paperlint.py --report docs/x.md": "runs paperlint with --report",
            # a guard for another name (gap-ebd5e0's), a step behind VAR=value, a test in another target, a
            # bare name under --exact, a guard on a file the target does not compile, a test built only on another OS.
            "grep -rqw 'fn apply_tool_env' crates/c/src/lib.rs && cargo test -p c apply_tool_env_strips_github_env":
                "names test `apply_tool_env_strips_github_env`, which does not exist yet",
            "d=$(mktemp -d) && TMPDIR=$d cargo test -p c --lib not_written_yet": "`not_written_yet`, which does not exist",
            "cargo test -p c --bin c plan_reads_its_tasks": "whose test is compiled into lib, not bin:c",
            "cargo test -p c --lib -- --exact plan_reads_its_tasks": "runs `--exact plan_reads_its_tasks`, a bare name",
            "grep -qw 'fn new_check' crates/c/src/cli.rs && cargo test -p c --lib new_check":
                "its guard greps crates/c/src/cli.rs, which lib does not compile",
            "cargo test -p c --lib jail_flags_are_read_only": f"whose test is built only on {OTHER_OS}",
        }
        for cmd, why in flagged.items():
            warns = work.lint_verify(cmd)
            self.assertTrue(any(why in w for w in warns), f"{cmd}\n{warns}")
        for cmd in ("grep -rqw 'fn plan_writes_its_report' crates/c/ && cargo test -p c --lib plan_writes_its_report",
                    "grep -rqw 'fn plan_writes_a_report' crates/c/src/ && cargo test -p c --lib plan_writes_",  # a prefix
                    "cargo test -p c --lib -- --exact plan::tests::plan_reads_its_tasks",
                    "cargo test -p c --lib commands::status::status_lists_runs",
                    "cargo test -p c --test flows -- --exact a_flow_runs",
                    "test -f crates/c/tests/new_flow.rs && cargo test -p c --test new_flow",
                    "cargo test -p c --bin c cli_parses_flags",
                    "! grep -rq 'old name' crates/c/src/ && grep -q 'mod plan;' crates/c/src/lib.rs"):
            self.assertEqual(work.lint_verify(cmd), [], cmd)

    def test_a_cargo_test_step_that_runs_no_test_fails_the_verify(self):
        ran, waits = "cargo test -p c --lib plan_reads_its_tasks", "cargo test -p c --lib plan_waits_for_a_model"
        self.assertEqual(work.run_verify(ran), (0, ""))
        rc, why = work.run_verify(f"{ran} && {waits}")
        self.assertEqual(rc, 1)
        self.assertIn("a cargo test step ran no test", why)
        self.assertIn("cargo test -p c --lib plan_waits_for_a_model", why)
        self.assertNotIn("plan_reads_its_tasks", why)
        # A compile check and doc tests are exempt; a step whose output goes elsewhere cannot be counted; the
        # command's own failure comes first.
        for cmd, want in ((f"cargo test -p c --lib --no-run && cargo test -p c --doc", (0, "")),
                          (f"{waits} | tail -1", (0, "")), (f"{waits} >/dev/null", (0, "")),
                          (f"{ran} && false", (1, ""))):
            self.assertEqual(work.run_verify(cmd), want, cmd)
        # Through the CLI: the step that runs no test fails, and a step that names a test the source no longer has
        # fails without running cargo.
        self.done("gap-dddddd", waits)
        self.done("gap-eeeeee", "cargo test -p c --lib plan_reads_its_old_tasks")
        self.commit("done items")
        before = len(self.cargo_runs())
        out = self.run_work("verify", "gap-dddddd", "gap-eeeeee", check=False)
        self.assertEqual(out.returncode, 1, out.stdout)
        self.assertIn(f"FAIL gap-dddddd (done): {waits}\n    a cargo test step ran no test", out.stdout)
        self.assertIn("FAIL gap-eeeeee (done): cargo test -p c --lib plan_reads_its_old_tasks\n    "
                      "`cargo test -p c --lib plan_reads_its_old_tasks` names `plan_reads_its_old_tasks`, which matches "
                      "no test", out.stdout)
        self.assertEqual(self.cargo_runs()[before:], ["test -p c --lib plan_waits_for_a_model"])

    def test_close_and_check_refuse_a_verify_whose_test_is_gone(self):
        # A done item's verify names a test a later change deleted: check names it and the fix.
        self.done("gap-eeeeee", "grep -q 'mod plan;' crates/c/src/lib.rs && cargo test -p c --lib plan_reads_its_old_tasks",
                  "cargo test -p c --lib plan_reads_its_tasks")
        self.commit("a done item")
        bad = self.run_work("check", check=False)
        self.assertEqual(bad.returncode, 1, bad.stdout)
        self.assertIn("work/done/gap-eeeeee-x.md: [[verify]] 1 checks nothing now: `cargo test -p c --lib "
                      "plan_reads_its_old_tasks` names `plan_reads_its_old_tasks`, which matches no test", bad.stdout)
        self.assertIn("work.py retire-verify gap-eeeeee --index 1 --reason", bad.stdout)
        self.assertNotIn("[[verify]] 2", bad.stdout)
        # retire-verify settles it from the source alone, so --static-only runs no cargo; then check passes.
        self.run_work("retire-verify", "gap-eeeeee", "--index", "1", "--reason", "the test was deleted", "--static-only")
        self.assertEqual(self.run_work("check").returncode, 0)
        self.assertEqual(self.cargo_runs(), [])
        # close refuses an open item whose verify names no test, unless forced; an unwritten test behind a guard is
        # an open item's normal state, so check does not count it.
        self.write("gap-cccccc", item("gap-cccccc", "C", anchors=["src/c.rs"],
                                      verify=["cargo test -p c --lib plan_reads_its_new_tasks"]))
        self.write("bug-bbbbbb", item("bug-bbbbbb", "B", anchors=["src/a.rs"], verify=[
            "grep -rqw 'fn plan_reads_its_new_tasks' crates/c/ && cargo test -p c --lib plan_reads_its_new_tasks"]))
        self.commit("open items")
        self.assertEqual(self.run_work("check").returncode, 0)
        refused = self.run_work("close", "gap-cccccc", "--evidence", "x", check=False)
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("gap-cccccc: its [[verify]] checks nothing", refused.stderr)
        self.assertIn("names `plan_reads_its_new_tasks`, which matches no test", refused.stderr)
        self.run_work("close", "gap-cccccc", "--evidence", "x", "--force")


class TestRetiredVerify(RepoTest):
    """gap-6ee3c5: a done item's [[verify]] that a later change made unrunnable is retired, not deleted or failed."""

    CLOSED = '\n[closed]\nat = 2026-10-01\nevidence = "done in test"'

    def setUp(self):
        super().setUp()
        (self.root / "work" / "done").mkdir()
        (self.root / "src" / "gone.rs").write_text("fn old() {}\n")
        # D's first verify checks a file that a later commit deletes; its second still passes. E's fix regressed. F has
        # one verify, on the deleted file. G's static part passes and a heavy step follows.
        self.write_done("gap-dddddd", item("gap-dddddd", "D", status="done", anchors=["src/a.rs"], extra=self.CLOSED,
                                           verify=["test -f src/gone.rs", "grep -q foo src/a.rs"]))
        self.write_done("gap-eeeeee", item("gap-eeeeee", "E", status="done", anchors=["src/c.rs"], extra=self.CLOSED,
                                           verify=["grep -q bar src/c.rs"]))
        self.write_done("gap-ffffff", item("gap-ffffff", "F", status="done", anchors=["src/a.rs"], extra=self.CLOSED,
                                           verify=["test -f src/gone.rs"]))
        self.write_done("gap-999999", item("gap-999999", "G", status="done", anchors=["src/a.rs"], extra=self.CLOSED,
                                           verify=["grep -q foo src/a.rs && ./target/debug/no-such-binary"]))
        self.commit("done items")
        (self.root / "src" / "gone.rs").unlink()
        self.commit("delete gone.rs")
        self.sha = self.git("rev-parse", "--short=9", "HEAD").strip()
        self.today = dt.date.today().isoformat()

    def write_done(self, iid, text):
        (self.root / "work" / "done" / f"{iid}-x.md").write_text(text)

    def path(self, iid):
        return next((self.root / "work").glob(f"*/{iid}-x.md"))

    def retire(self, iid, index, *extra, check=True):
        return self.run_work("retire-verify", iid, "--index", str(index), "--reason", "src/gone.rs was deleted",
                             *extra, check=check)

    def test_superseded_verify_is_reported_apart(self):
        before = self.path("gap-dddddd").read_text()
        self.assertIn("retired [[verify]] 1", self.retire("gap-dddddd", 1, "--by", self.sha).stdout)
        added = f'\nsuperseded = "{self.today}: src/gone.rs was deleted"\nsuperseded_by = "{self.sha}"'
        after = self.path("gap-dddddd").read_text()
        # The entry stays, with the two fields added to its table; nothing else changes but `updated`.
        self.assertEqual(after.replace(added, "", 1).replace(f"updated = {self.today}", "updated = 2026-09-01"), before)
        d = {i["id"]: i for i in self.items()}["gap-dddddd"]
        self.assertEqual(d["verify"], [{"command": "test -f src/gone.rs", "superseded": f"{self.today}: src/gone.rs was deleted",
                                        "superseded_by": self.sha}, {"command": "grep -q foo src/a.rs"}])
        self.assertEqual(work.validate(self.items()), [])
        # One retired and one passing verify: verify passes, and reports the retired one apart without running it.
        ok = self.run_work("verify", "gap-dddddd", check=False)
        self.assertEqual(ok.returncode, 0, ok.stdout)
        self.assertIn(f"RETIRED gap-dddddd (done): [[verify]] 1 superseded {self.today}: src/gone.rs was deleted "
                      f"[by {self.sha}]", ok.stdout)
        self.assertIn("PASS gap-dddddd (done): grep -q foo src/a.rs", ok.stdout)
        self.assertNotIn("FAIL", ok.stdout)
        # A failing verify that nobody retired still fails, in the regression sweep too.
        for args in (("gap-dddddd", "gap-eeeeee"), ("--closed-since", "2026-09-26")):
            bad = self.run_work("verify", *args, check=False)
            self.assertEqual(bad.returncode, 1, bad.stdout)
            self.assertIn("FAIL gap-eeeeee (done): grep -q bar src/c.rs", bad.stdout)
            self.assertNotIn("FAIL gap-dddddd", bad.stdout)
        # An item whose every verify is retired is listed apart: nothing checks it now.
        self.retire("gap-ffffff", 1, "--by", "gap-dddddd")
        out = self.run_work("verify", "gap-dddddd", "gap-ffffff", "--static-only").stdout
        self.assertIn("RETIRED gap-ffffff (done): [[verify]] 1", out)
        self.assertIn("1 item(s) have every [[verify]] retired, so nothing checks them now:\n  gap-ffffff (done): F", out)
        self.assertNotIn("  gap-dddddd (done)", out)
        shown = json.loads(self.run_work("show", "gap-ffffff", "--json").stdout)
        self.assertEqual((shown["verify"], shown["verify_retired"]), (["test -f src/gone.rs"], [
            {"index": 1, "superseded": f"{self.today}: src/gone.rs was deleted", "superseded_by": "gap-dddddd"}]))
        self.assertIn("verify 1 (retired ", self.run_work("show", "gap-ffffff").stdout)
        self.assertEqual(self.run_work("check").returncode, 0)

    def test_retire_verify_refuses_unless_done_and_failing(self):
        files = {i: self.path(i).read_text() for i in ("gap-dddddd", "gap-999999")}
        for args, why in [(("gap-cccccc", 1), "it is open; only a done item's verify can be retired"),
                          (("gap-dddddd", 2), "[[verify]] 2 passes now"),
                          (("gap-dddddd", 3), "it has no [[verify]] 3: it has 2"),
                          (("gap-dddddd", 1, "--by", "gap-123456"), "--by gap-123456: no such item"),
                          (("gap-dddddd", 1, "--by", "no-such-branch"), "not an item id or a commit"),
                          (("gap-999999", 1, "--static-only"), "--static-only does not run the rest")]:
            refused = self.retire(*args, check=False)
            self.assertNotEqual(refused.returncode, 0, args)
            self.assertIn(why, refused.stderr, args)
        self.assertEqual({i: self.path(i).read_text() for i in files}, files, "a refused retirement writes nothing")
        # Without --static-only the whole command runs (its heavy step fails here), and --by defaults to HEAD.
        self.assertIn(f"superseded by {self.sha}", self.retire("gap-999999", 1).stdout)
        self.retire("gap-dddddd", 1)
        again = self.retire("gap-dddddd", 1, check=False)
        self.assertIn("is already retired", again.stderr)

    def test_check_requires_both_fields_and_a_closed_item(self):
        def with_fields(iid, title, status, fields):
            text = item(iid, title, status=status, verify=["test -f src/gone.rs"],
                        extra=self.CLOSED if status == "done" else "")
            return text.replace('command = "test -f src/gone.rs"', 'command = "test -f src/gone.rs"\n' + fields)
        self.write_done("gap-ffffff", with_fields("gap-ffffff", "F", "done", 'superseded = "2026-10-16: gone"'))
        self.write_done("gap-999999", with_fields("gap-999999", "G", "done", 'superseded_by = "abc1234"'))
        self.write_done("gap-eeeeee", with_fields("gap-eeeeee", "E", "done",
                                                  'superseded = "yesterday: gone"\nsuperseded_by = "gap-123456"'))
        self.write("gap-cccccc", with_fields("gap-cccccc", "C", "open",
                                             'superseded = "2026-10-16: gone"\nsuperseded_by = "abc1234"'))
        errs = sorted(e.split(": ", 1)[1] for e in work.validate(self.items()))
        self.assertEqual(errs, sorted([
            '[[verify]] 1: a retired verify needs superseded = "<YYYY-MM-DD>: <reason>"',  # E
            "[[verify]] 1: superseded_by → unknown gap-123456",  # E
            '[[verify]] 1: a retired verify needs superseded_by = "<commit or item id>"',  # F
            '[[verify]] 1: a retired verify needs superseded = "<YYYY-MM-DD>: <reason>"',  # G
            "[[verify]] 1: is retired, but the item is open: only a closed item's verify can be retired; an open "
            "item's must run",  # C
        ]))
        self.assertNotEqual(self.run_work("check", check=False).returncode, 0)
        # An open item's verify runs as before, even when it is marked retired.
        self.assertIn("FAIL gap-cccccc (open): test -f src/gone.rs", self.run_work("verify", "gap-cccccc", check=False).stdout)


if __name__ == "__main__":
    unittest.main(verbosity=1)
