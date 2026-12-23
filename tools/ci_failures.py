#!/usr/bin/env python3
"""CI failure ledger: every test that failed in CI, kept after GitHub drops the logs, and the flakes among them.

A CI test failure that passes on the next run leaves no trace once GitHub drops its job log, about 90 days later:
bug-118d35 first failed CI on 2026-11-19 (run 44574043691) and was diagnosed from nothing a month later (gap-ba49ce).
This tool keeps the record, and names the tests that failed and then passed. The rule for contributors is in
CONTRIBUTING.md ("CI"): run it after a red CI run, and file an item the same day for a test that failed and then
passed.

What it does:
1. Lists the runs of the test workflows (`TEST_WORKFLOWS`) through `gh api`, read-only; gh is the only network it uses.
   It lists from 90 days back (GitHub's log retention), or from `--since` when that is earlier.
2. For each run attempt that is complete and not yet in the ledger, it reads the jobs, and for each failed or cancelled
   job its check-run annotations and its log, and extracts the failing tests:
     libtest   `test <name> ... FAILED`, with `panicked at <file>:<line>` and the message from the test's stdout section
     doctest   `test <file> - <item> (line N) ... FAILED`
     unittest  `FAIL: ` and `ERROR: ` blocks, located at the traceback's last frame in the checkout
     pytest    `FAILED <nodeid> - <message>` summary lines
     vitest    ` FAIL  <file> > <suite> > <test>`, and ` FAIL  <file> [ <file> ]` for a file that failed to load
     check     `FAIL <check>` lines of the plans/*/_harness/lib.sh harness (the portal browser check)
3. Appends what it found to the ledger and prints a report: the failures in runs since `--since` (default: the last
   14 days), the jobs that failed for another reason, and the flake candidates.

Why a job failed (`class`): `tests` (it named failing tests), `timeout` (it hit its `timeout-minutes`: the annotation
"The job has exceeded the maximum execution time", which the log itself never says), `cancelled` (cancelled before its
limit, by a newer run or a person), `build` (a compile error), `other` (another step; see `step` and `error`), or
`unknown` (its log is gone and the annotations do not say). In a job cancelled at its time limit, the last "has been
running for over 60 seconds" line names whatever test happened to be running when the clock ran out. It is not
evidence of a hang, and no test is recorded from it.

Flake candidates. A test is one when it failed in a job and then passed in a later run of the same job (same workflow
and job name; later means a run created later, or a later attempt of the same run) with no change to it: the same
commit, or a commit whose copy of the file it failed in (the panic location, traceback frame, vitest location or harness
script) is the same blob. A pass is the whole job succeeding or, in a later job that failed for other reasons, the
test's own pass line (`test <name> ... ok`, a vitest file's ✓ line, a harness `PASS`). Test + Clippy rarely succeeds as
a whole, so a failed job records in `passed` the tests it saw pass that had failed in that job before and not passed
since. The file check is a proxy for "no change": a fix made only in the code under test leaves the test's file as it
was, so a candidate is a lead to read, not a verdict; the report says how many other files differ between the two
commits. Each candidate names the open items that mention the test, the items that cite its failing run, and the
closed items that mention it. It "needs an item" unless an open item names the test or an item both cites the run and
names the test: a run can fail several tests, and an item about one of them does not track the others. Blobs are read
with `git cat-file` from this clone, or through gh's contents API for a commit the clone lacks.

The ledger, work/ci-failures.jsonl (schema roko.ci_failures/1): append-only JSON lines of three kinds.
  run      one per run attempt the tool has finished: run_id, attempt, workflow, path, sha, branch, event, date (the
           run's creation, UTC), conclusion (GitHub's for the latest attempt, the worst job's for an earlier one) and
           jobs {name: conclusion}, green jobs included
  job      one per failed or cancelled job: the run's fields, job_id, job, conclusion, class, step (the first step that
           failed or was cancelled), logs ("ok", "expired" once GitHub has dropped them (HTTP 410), or "missing"),
           time_limit, error (the first informative error line), failures (how many) and passed ([binary, test] pairs)
  failure  one per failing test: the job's run_id, attempt, job_id, workflow, job, sha, branch and date, then framework,
           binary ("<stem> <source>" for libtest, "<crate> doc", "unittest", "pytest", "vitest <root>", or the harness
           script), test, subtest, target (cargo's rerun form, "-p roko-cli --lib"), location ("path:line", relative
           to the repository when the file is in the checkout) and message (the panic's first lines)
A line is written once and never rewritten. A run's record comes after its jobs' records, so an interrupted update
fetches the run again and writes no line twice. On a merge conflict in the ledger keep both sides' lines: the reader
drops duplicate records (by run attempt, job id, and job id plus test). It lives in work/ beside the items that cite
it, not in work/telemetry/: that folder records how the backlog gets done and is kept from the agents that do the work,
while this ledger is for them.

Usage:
  ci_failures.py [--since YYYY-MM-DD] [--offline] [--dry-run] [--log-dir DIR] [--repo OWNER/NAME]
                 [--workflow FILE …] [--ledger PATH] [--jobs N]
"""
from __future__ import annotations

import argparse
import contextlib
import datetime as dt
import json
import os
import re
import subprocess
import sys
import urllib.parse
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import work  # noqa: E402

REPO = Path(os.environ.get("WORK_REPO") or Path(__file__).resolve().parents[1])
SCHEMA = "roko.ci_failures/1"
LEDGER = Path("work") / "ci-failures.jsonl"
GH_REPO = "wpank/roko"
# The workflows that run tests or build the workspace (CONTRIBUTING.md, "CI"). Docs Lint, Plan Validate, cargo-deny and
# the deploy workflows run no tests.
TEST_WORKFLOWS = ("ci.yml", "coverage.yml", "msrv.yml", "viabilitybench-ci.yml", "release.yml")
LOG_DAYS = 90
REPORT_DAYS = 14
FAILED = ("failure", "cancelled", "timed_out")
MESSAGE_CHARS = 300
SHOWN_PER_JOB = 12

# --------------------------------------------------------------------------------------------- reading a job log

STAMP = re.compile(r"^\ufeff?\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z ?")
ANSI = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]")
CHECKOUT = re.compile(r"^/home/runner/work/[^/]+/[^/]+/")
STEP = re.compile(r"^##\[group\]Run (.+)$")
# libtest and cargo
RUNNING = re.compile(r"^\s*Running (?:unittests )?(\S+) \((\S+)\)$")
DOCTESTS = re.compile(r"^\s*Doc-tests (\S+)$")
TEST_RESULT_LINE = re.compile(r"^test (.+) \.\.\. (ok|FAILED)$")
SECTION = re.compile(r"^---- (.+) stdout ----$")
PANIC = re.compile(r"^thread '([^']*)'(?: \(\d+\))? panicked at (.+?):(\d+):\d+:$")
PANIC_OLD = re.compile(r"^thread '([^']*)'(?: \(\d+\))? panicked at '(.*)', (.+?):(\d+):\d+$")
RERUN = re.compile(r"to rerun pass `(-p \S+ [^`]+)`")
TARGETS_FAILED = re.compile(r"^error: \d+ targets? failed:$")
TARGET_ITEM = re.compile(r"^\s+`(-p \S+ [^`]+)`$")
DOCTEST_NAME = re.compile(r"^(\S+) - .* \(line (\d+)\)$")
BINARY_HASH = re.compile(r"-[0-9a-f]{16}$")
# Python
PY_HEADER = re.compile(r"^(FAIL|ERROR): (\S+) \(([\w.]+)\)(?: (.+))?$")
PY_FRAME = re.compile(r'^\s*File "([^"]+)", line (\d+), in ')
PY_END = re.compile(r"^(?:={20,}|Ran \d+ tests? in )")
PYTEST = re.compile(r"^(?:FAILED|ERROR) (\S+::\S+)(?: - (.*))?$")
# vitest
VITEST_RUN = re.compile(r"^\s*RUN\s+v\d\S*\s+(/\S+)\s*$")
VITEST_FAIL = re.compile(r"^\s*FAIL\s+(\S+)(?: > (.+)|\s+\[ \S+ \])\s*$")
VITEST_AT = re.compile(r"^\s*❯ (\S+?):(\d+):\d+\s*$")
VITEST_FILE_OK = re.compile(r"^\s*✓ (\S+) \(\d+ tests?\)")
# The check harness of plans/*/_harness/lib.sh: `PASS <name>` / `FAIL <name>`, then `<NAME>: FAIL (n of m checks …`.
CHECK = re.compile(r"^(PASS|FAIL) (.+)$")
CHECK_SUMMARY = re.compile(r"^([A-Z][A-Z0-9_-]*): (?:PASS|FAIL) \(\d+ ")
BROWSER_CHECK = re.compile(r"^((?:[\w-]+: )?browser [^:]+): (.+)$")
SCRIPT = re.compile(r"\b(?:bash|sh)\s+(\S+\.sh)\b")
# Errors worth a line when a job failed without naming a test
COMPILE_ERROR = re.compile(r"^(error: could not compile .*|error\[E\d+\]: .*)$")
ERROR_MARK = re.compile(r"^##\[error\](.+)$")
GENERIC_ERROR = re.compile(r"^(?:Process completed with exit code \d+\.|The operation was canceled\.)$")
TIME_LIMIT = re.compile(r"exceeded the maximum execution time of (\S+?)\.?$")
STEP_TIMEOUT = re.compile(r"has timed out after (\d+ minutes?)")


@dataclass
class Failure:
    framework: str
    binary: str
    test: str
    subtest: str | None = None
    target: str | None = None
    location: str | None = None
    message: str | None = None


@dataclass
class LogFacts:
    """What one job log says: the failing tests, the tests seen passing, and the first informative errors."""
    failures: list[Failure] = field(default_factory=list)
    passed: set[tuple[str, str]] = field(default_factory=set)
    passed_files: set[tuple[str, str]] = field(default_factory=set)
    errors: list[str] = field(default_factory=list)
    compile_error: bool = False


def clean_lines(text: str) -> list[str]:
    """The log's lines without the runner's timestamps, ANSI colours or carriage returns."""
    return [ANSI.sub("", STAMP.sub("", raw)).rstrip("\r") for raw in text.lstrip("\ufeff").splitlines()]


def in_checkout(path: str) -> str:
    """A runner path made relative to the checkout (/home/runner/work/<repo>/<repo>/), other paths as they are."""
    return CHECKOUT.sub("", path)


def clip(text: str) -> str:
    text = " ".join(text.split())
    return text if len(text) <= MESSAGE_CHARS else text[:MESSAGE_CHARS - 1] + "…"


def _message_after(lines: list[str], i: int, limit: int = 3) -> str | None:
    """Up to `limit` lines after line i, stopping at a blank line, a `note:` or a backtrace."""
    out = []
    for line in lines[i + 1:i + 1 + 12]:
        if not line.strip() or line.startswith(("note: ", "stack backtrace:")):
            break
        out.append(line.strip())
        if len(out) == limit:
            break
    return clip(" | ".join(out)) if out else None


def binary_of(src: str, path: str) -> str:
    stem = BINARY_HASH.sub("", path.rsplit("/", 1)[-1])
    return f"{stem} {src}"


def target_for(binary: str, hints: list[str]) -> str | None:
    """Cargo's rerun form (`-p roko-cli --lib`) of a test binary, from the job's `to rerun pass` or `targets failed`
    lines: a lib's stem is its package with `_` for `-`, an integration test's stem is its target name."""
    stem, _, src = binary.partition(" ")
    for hint in hints:
        parts = hint.split()
        pkg = parts[1] if len(parts) > 1 else ""
        rest = parts[2:]
        if src == "src/lib.rs" and rest == ["--lib"] and pkg.replace("-", "_") == stem:
            return hint
        if src == "doc" and rest == ["--doc"] and pkg.replace("-", "_") == stem:
            return hint
        if src.startswith("tests/") and rest == ["--test", stem]:
            return hint
        if (src == "src/main.rs" or src.startswith("src/bin/")) and rest == ["--bin", stem]:
            return hint
    return None


def parse_log(text: str) -> LogFacts:
    """Extract the failing tests, and the tests seen passing, from one job log (see the module docstring)."""
    lines = clean_lines(text)
    facts = LogFacts()
    seen: set[tuple[str, str, str | None]] = set()

    def add(f: Failure) -> Failure:
        key = (f.binary, f.test, f.subtest)
        if key not in seen:
            seen.add(key)
            facts.failures.append(f)
        return f

    binary = ""
    section: str | None = None
    section_done = False
    hints: list[str] = []
    in_targets = False
    script: str | None = None
    vitest_root: str | None = None
    checks: list[tuple[str, str, str | None]] = []
    check_summary: str | None = None
    by_test: dict[tuple[str, str], Failure] = {}

    def panic_at(i: int, line: str) -> bool:
        """Attribute a panic line to its failed test: the stdout section it is in, else its thread's name."""
        nonlocal section_done
        if m := PANIC.match(line):
            thread, path, lineno, message = m.group(1), m.group(2), m.group(3), _message_after(lines, i)
        elif m := PANIC_OLD.match(line):
            thread, message, path, lineno = m.group(1), clip(m.group(2)), m.group(3), m.group(4)
        else:
            return False
        name = section if section is not None and not section_done else thread
        f = by_test.get((binary, name))
        if f is not None and f.location is None:
            f.location, f.message = f"{in_checkout(path)}:{lineno}", message
            section_done = section is not None
        return True

    def failures_list(i: int) -> bool:
        """Whether line i is libtest's closing `failures:` list of this binary (and not captured output)."""
        nxt = next((ln.strip() for ln in lines[i + 1:i + 4] if ln.strip()), "")
        return (binary, nxt) in by_test

    i = 0
    while i < len(lines):
        line = lines[i]
        if section is not None:
            # A failed test's captured output: only its panic and the section's end count, so that a nested cargo
            # run's own `Running` or `test … FAILED` lines in it are not read as the job's.
            if m := SECTION.match(line):
                section, section_done = m.group(1), False
            elif line == "failures:" and failures_list(i):
                section = None
            else:
                panic_at(i, line)
            i += 1
            continue
        if m := STEP.match(line):
            script = (s.group(1) if (s := SCRIPT.search(m.group(1))) else None)
        if TARGETS_FAILED.match(line):
            in_targets = True
        elif in_targets and (m := TARGET_ITEM.match(line)):
            hints.append(m.group(1))
        else:
            in_targets = False
        if m := RERUN.search(line):
            hints.append(m.group(1))
        if (m := COMPILE_ERROR.match(line)) and not facts.compile_error:
            facts.compile_error = True
            facts.errors.append(clip(m.group(1)))
        elif (m := ERROR_MARK.match(line)) and not GENERIC_ERROR.match(m.group(1).strip()):
            facts.errors.append(clip(m.group(1)))

        # libtest
        if m := RUNNING.match(line):
            binary, section = binary_of(m.group(1), m.group(2)), None
        elif m := DOCTESTS.match(line):
            binary, section = f"{m.group(1)} doc", None
        elif m := TEST_RESULT_LINE.match(line):
            name = m.group(1).removesuffix(" - should panic")
            if m.group(2) == "ok":
                facts.passed.add((binary, name))
            else:
                doc = binary.endswith(" doc") and DOCTEST_NAME.match(name)
                f = add(Failure("doctest" if doc else "libtest", binary, name))
                if doc:
                    f.location = f"{in_checkout(doc.group(1))}:{doc.group(2)}"
                by_test[(binary, name)] = f
        elif m := SECTION.match(line):
            section, section_done = m.group(1), False
        elif panic_at(i, line):
            pass

        # unittest
        elif m := PY_HEADER.match(line):
            kind, method, qualified, sub = m.groups()
            name = qualified if qualified.endswith("." + method) else f"{qualified}.{method}"
            block = []
            j = i + 1
            while j < len(lines) and not PY_END.match(lines[j]):
                block.append(lines[j])
                j += 1
            frames = [(k, fm) for k, b in enumerate(block) if (fm := PY_FRAME.match(b))]
            location = message = None
            if frames:
                inside = [fm for _, fm in frames if CHECKOUT.match(fm.group(1))]
                fm = (inside or [frames[-1][1]])[-1]
                location = f"{in_checkout(fm.group(1))}:{fm.group(2)}"
                tail = block[frames[-1][0] + 1:]
                message = next((t.strip() for t in tail
                                if t.strip() and not t.startswith((" ", "\t")) and not t.startswith("-----")), None)
            add(Failure("unittest", "unittest", name, subtest=sub, location=location,
                        message=clip(f"{kind}: {message}") if message else kind))
            i = j
            continue
        elif m := PYTEST.match(line):
            nodeid = m.group(1)
            add(Failure("pytest", "pytest", nodeid, location=nodeid.split("::", 1)[0],
                        message=clip(m.group(2)) if m.group(2) else None))

        # vitest
        if m := VITEST_RUN.match(line):
            vitest_root = in_checkout(m.group(1)).strip("/")
        elif vitest_root is not None and (m := VITEST_FILE_OK.match(line)):
            facts.passed_files.add((f"vitest {vitest_root}", m.group(1)))
        elif vitest_root is not None and (m := VITEST_FAIL.match(line)):
            file, title = m.group(1), m.group(2)
            f = add(Failure("vitest", f"vitest {vitest_root}", f"{file} > {title}" if title else file))
            for later in lines[i + 1:i + 30]:
                if f.message is None and later.strip():
                    f.message = clip(later.strip())
                if at := VITEST_AT.match(later):
                    if at.group(1) == file:
                        f.location = f"{vitest_root}/{file}:{at.group(2)}".lstrip("/")
                        break
                if VITEST_FAIL.match(later):
                    break

        # check harness
        if m := CHECK_SUMMARY.match(line):
            check_summary = m.group(1)
        elif m := CHECK.match(line):
            checks.append((m.group(1), m.group(2), script))
        i += 1

    if check_summary is not None:
        for verdict, text, where in checks:
            bm = BROWSER_CHECK.match(text)
            name, detail = (bm.group(1), bm.group(2)) if bm else (text, None)
            binary_name = where or check_summary
            if verdict == "PASS":
                facts.passed.add((binary_name, name))
            else:
                add(Failure("check", binary_name, name, location=where, message=clip(detail) if detail else None))

    for f in facts.failures:
        if f.framework in ("libtest", "doctest"):
            f.target = target_for(f.binary, hints)
    return facts


def classify(job: dict, annotations: list[dict], facts: LogFacts | None) -> dict:
    """Why a failed or cancelled job failed: class, step, time_limit and error (see the module docstring)."""
    messages = [a.get("message", "") for a in annotations if a.get("annotation_level") == "failure"]
    limit = None
    for msg in messages:
        if m := TIME_LIMIT.search(msg):
            limit = m.group(1)
        elif m := STEP_TIMEOUT.search(msg):
            limit = limit or f"{m.group(1)} (step)"
    step = next((s["name"] for s in job.get("steps") or [] if s.get("conclusion") in FAILED), None)
    informative = [clip(msg) for msg in messages
                   if not GENERIC_ERROR.match(msg.strip()) and not TIME_LIMIT.search(msg)]
    error = (facts.errors[0] if facts and facts.errors else None) or (informative[0] if informative else None)
    if facts and facts.failures:
        cls = "tests"
    elif limit:
        cls = "timeout"
    elif job.get("conclusion") == "cancelled":
        cls = "cancelled"
    elif facts is None:
        cls = "unknown"
    elif facts.compile_error:
        cls = "build"
    else:
        cls = "other"
    return {"class": cls, "step": step, "time_limit": limit, "error": error}


# --------------------------------------------------------------------------------------------- talking to GitHub


class GhError(Exception):
    def __init__(self, status: int | None, message: str):
        super().__init__(message)
        self.status = status


def _json_values(raw: bytes) -> list:
    """The JSON values `gh api --paginate` printed one after another (one per page)."""
    text, out, pos = raw.decode("utf-8", errors="replace"), [], 0
    decoder = json.JSONDecoder()
    while True:
        while pos < len(text) and text[pos].isspace():
            pos += 1
        if pos >= len(text):
            return out
        value, pos = decoder.raw_decode(text, pos)
        out.append(value)


class Gh:
    """Read-only GitHub calls through the `gh` CLI (its authentication; the only network the tool uses)."""

    def __init__(self, repo: str, exe: str = "gh"):
        self.repo, self.exe = repo, exe

    def _api(self, *args: str) -> bytes:
        try:
            p = subprocess.run([self.exe, "api", *args], capture_output=True)
        except OSError as e:
            raise GhError(None, f"cannot run {self.exe} ({e}); install the GitHub CLI or pass --offline") from e
        if p.returncode != 0:
            err = p.stderr.decode("utf-8", errors="replace").strip()
            m = re.search(r"\(HTTP (\d{3})\)", err)
            raise GhError(int(m.group(1)) if m else None, err or f"gh exited {p.returncode}")
        return p.stdout

    def _pages(self, path: str, key: str | None) -> list:
        out = []
        try:
            for page in _json_values(self._api("--paginate", path)):
                out.extend(page[key] if key else page)
        except (json.JSONDecodeError, KeyError, TypeError) as e:
            raise GhError(None, f"unexpected answer to {path}: {e}") from e
        return out

    def runs(self, since: str) -> list[dict]:
        created = urllib.parse.quote(f">={since}")
        return self._pages(f"repos/{self.repo}/actions/runs?per_page=100&created={created}", "workflow_runs")

    def jobs(self, run_id: int) -> list[dict]:
        return self._pages(f"repos/{self.repo}/actions/runs/{run_id}/jobs?filter=all&per_page=100", "jobs")

    def annotations(self, job_id: int) -> list[dict]:
        return self._pages(f"repos/{self.repo}/check-runs/{job_id}/annotations?per_page=100", None)

    def log(self, job_id: int) -> tuple[str, str | None]:
        """("ok", text), or ("expired", None) when GitHub has dropped the log (410), or ("missing", None) on 404."""
        try:
            return "ok", self._api(f"repos/{self.repo}/actions/jobs/{job_id}/logs").decode("utf-8", errors="replace")
        except GhError as e:
            if e.status == 410:
                return "expired", None
            if e.status == 404:
                return "missing", None
            raise

    def blob(self, sha: str, path: str) -> str | None:
        """The blob id of path at sha, or None when the path is not in that commit."""
        try:
            raw = self._api(f"repos/{self.repo}/contents/{urllib.parse.quote(path)}?ref={sha}")
        except GhError as e:
            if e.status == 404:
                return None
            raise
        try:
            value = json.loads(raw)
        except json.JSONDecodeError as e:
            raise GhError(None, f"unexpected answer for {path} at {sha}: {e}") from e
        return value.get("sha") if isinstance(value, dict) else None


UNKNOWN = object()
# Variables a git hook exports that would point `git -C <dir>` at another repository.
GIT_LOCATION_VARS = ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_COMMON_DIR")


class Blobs:
    """Which version of a file a commit has: `git cat-file --batch-check` on this clone, else gh's contents API."""

    def __init__(self, repo_dir: Path, gh: Gh | None):
        self.repo_dir, self.gh, self.cache, self.proc = repo_dir, gh, {}, None
        self.env = {k: v for k, v in os.environ.items() if k not in GIT_LOCATION_VARS}

    def _check(self, spec: str) -> str | None:
        if self.proc is None:
            try:
                self.proc = subprocess.Popen(["git", "-C", str(self.repo_dir), "cat-file", "--batch-check"],
                                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                             text=True, env=self.env)
            except OSError:
                self.proc = False
        if not self.proc:
            return None
        try:
            self.proc.stdin.write(spec + "\n")
            self.proc.stdin.flush()
            out = self.proc.stdout.readline().rstrip("\n")
        except OSError:  # git exited: not a repository
            self.proc = False
            return None
        if not out or out.endswith((" missing", " ambiguous")):
            return None
        return out.split(" ", 1)[0]

    def get(self, sha: str, path: str):
        """The blob id, None when the file is not in that commit, or UNKNOWN when neither git nor gh can tell."""
        key = (sha, path)
        if key not in self.cache:
            if self._check(f"{sha}^{{commit}}"):
                self.cache[key] = self._check(f"{sha}:{path}")
            elif self.gh is not None:
                try:
                    self.cache[key] = self.gh.blob(sha, path)
                except GhError:
                    self.cache[key] = UNKNOWN
            else:
                self.cache[key] = UNKNOWN
        return self.cache[key]

    def changed(self, a: str, b: str) -> int | None:
        """How many files differ between two commits of this clone, or None when the clone lacks one of them."""
        if not (self._check(f"{a}^{{commit}}") and self._check(f"{b}^{{commit}}")):
            return None
        p = subprocess.run(["git", "-C", str(self.repo_dir), "diff", "--name-only", "--no-renames", a, b],
                           capture_output=True, text=True, env=self.env)
        return len(p.stdout.splitlines()) if p.returncode == 0 else None

    def close(self):
        if self.proc:
            with contextlib.suppress(OSError):
                self.proc.stdin.close()
            self.proc.wait()


# --------------------------------------------------------------------------------------------- the ledger


def order(rec: dict) -> tuple:
    """Chronological order of records: the run's creation, then the run id and attempt."""
    return rec.get("date") or "", rec.get("run_id") or 0, rec.get("attempt") or 0, rec.get("job_id") or 0


def record_key(rec: dict):
    kind = rec.get("kind")
    if kind == "run":
        return "run", rec.get("run_id"), rec.get("attempt")
    if kind == "job":
        return "job", rec.get("job_id")
    if kind == "failure":
        return "failure", rec.get("job_id"), rec.get("binary"), rec.get("test"), rec.get("subtest")
    return None


def read_ledger(path: Path) -> list[dict]:
    """The ledger's records, each once. A line that is not a record (a merge-conflict marker, a torn last line) is
    skipped with a warning. Of two records of one job, the one whose log was read wins."""
    if not path.exists():
        return []
    out: dict = {}
    for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not line.strip():
            continue
        try:
            rec = json.loads(line)
        except json.JSONDecodeError:
            print(f"{path}:{n}: not a JSON record, skipped: {line[:80]}", file=sys.stderr)
            continue
        key = record_key(rec) if isinstance(rec, dict) else None
        if key is None:
            print(f"{path}:{n}: not a ledger record, skipped", file=sys.stderr)
            continue
        if key not in out or (key[0] == "job" and out[key].get("logs") != "ok" and rec.get("logs") == "ok"):
            out[key] = rec
    return list(out.values())


def append_ledger(path: Path, records: list[dict]) -> None:
    if not records:
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    lead = ""
    if path.exists() and path.stat().st_size:
        with path.open("rb") as fh:
            fh.seek(-1, os.SEEK_END)
            lead = "" if fh.read(1) == b"\n" else "\n"
    with path.open("a", encoding="utf-8") as fh:
        fh.write(lead + "".join(json.dumps(r, ensure_ascii=False) + "\n" for r in records))


# --------------------------------------------------------------------------------------------- updating


@dataclass
class Fetched:
    run: dict
    jobs: list[dict] = field(default_factory=list)
    details: dict = field(default_factory=dict)  # job id -> (annotations, logs status, log text)
    error: str | None = None


def attempts_missing(run: dict, have_runs: set) -> list[int]:
    return [a for a in range(1, (run.get("run_attempt") or 1) + 1) if (run["id"], a) not in have_runs]


def fetch_run(gh: Gh, run: dict, have_runs: set, have_jobs: set, log_dir: Path | None) -> Fetched:
    """Network only: the run's jobs, and the annotations and log of each failed job not yet recorded."""
    got = Fetched(run)
    try:
        missing = set(attempts_missing(run, have_runs))
        got.jobs = gh.jobs(run["id"])
        for job in got.jobs:
            if job.get("run_attempt") not in missing or job.get("conclusion") not in FAILED or job["id"] in have_jobs:
                continue
            annotations = gh.annotations(job["id"])
            kept = log_dir / f"{job['id']}.log" if log_dir else None
            if kept and kept.exists():
                status, text = "ok", kept.read_text(encoding="utf-8", errors="replace")
            else:
                status, text = gh.log(job["id"])
                if kept and text is not None:
                    kept.write_text(text, encoding="utf-8")
            got.details[job["id"]] = (annotations, status, text)
    except GhError as e:
        got.error = str(e)
    return got


def base_fields(kind: str, run: dict, attempt: int) -> dict:
    return {"schema": SCHEMA, "kind": kind, "run_id": run["id"], "attempt": attempt, "workflow": run.get("name"),
            "sha": run.get("head_sha"), "branch": run.get("head_branch"), "event": run.get("event"),
            "date": run.get("created_at")}


def attempt_conclusion(run: dict, attempt: int, jobs: list[dict]) -> str | None:
    """GitHub's conclusion for the run's latest attempt; for an earlier one, which the run listing does not describe,
    the worst of its jobs' conclusions."""
    conclusions = {j.get("conclusion") for j in jobs}
    if attempt == (run.get("run_attempt") or 1) or not jobs:
        return run.get("conclusion")
    if conclusions & {"failure", "timed_out", "startup_failure"}:
        return "failure"
    if "cancelled" in conclusions:
        return "cancelled"
    return "success" if conclusions <= {"success", "skipped", "neutral"} else run.get("conclusion")


def replay_pending(records: list[dict]) -> dict:
    """{(workflow, job): {(binary, test)}}: the tests that failed in that job and have not been seen passing since."""
    pending: dict = defaultdict(set)
    failures_of = defaultdict(list)
    for r in records:
        if r["kind"] == "failure":
            failures_of[r["job_id"]].append((r.get("binary") or "", r["test"]))
    for r in sorted((r for r in records if r["kind"] in ("run", "job")), key=order):
        if r["kind"] == "run":
            for name, conclusion in (r.get("jobs") or {}).items():
                if conclusion == "success":
                    pending[(r["workflow"], name)].clear()
        else:
            key = (r["workflow"], r["job"])
            pending[key] -= {tuple(p) for p in r.get("passed") or []}
            pending[key] |= set(failures_of[r["job_id"]])
    return pending


def seen_passing(pending: set, facts: LogFacts) -> list[list[str]]:
    out = []
    for binary, test in sorted(pending):
        if (binary, test) in facts.passed or any(
                b == binary and (test == f or test.startswith(f + " > ")) for b, f in facts.passed_files):
            out.append([binary, test])
    return out


def records_for(got: Fetched, attempt: int, pending: dict, have_jobs: set) -> list[dict]:
    """The job, failure and run records of one run attempt, in that order; updates `pending`."""
    run, out = got.run, []
    jobs = sorted((j for j in got.jobs if (j.get("run_attempt") or 1) == attempt), key=lambda j: j["id"])
    for job in jobs:
        key = (run.get("name"), job["name"])
        if job.get("conclusion") == "success":
            pending[key].clear()
            continue
        if job.get("conclusion") not in FAILED or job["id"] in have_jobs or job["id"] not in got.details:
            continue
        annotations, status, text = got.details[job["id"]]
        facts = parse_log(text) if text is not None else None
        passed = seen_passing(pending[key], facts) if facts else []
        rec = base_fields("job", run, attempt) | {"job_id": job["id"], "job": job["name"],
                                                  "conclusion": job.get("conclusion")}
        rec |= classify(job, annotations, facts)
        rec |= {"logs": status, "failures": len(facts.failures) if facts else 0, "passed": passed or None}
        out.append({k: v for k, v in rec.items() if v is not None})
        for f in facts.failures if facts else []:
            frec = base_fields("failure", run, attempt) | {"job_id": job["id"], "job": job["name"]}
            frec |= {k: v for k, v in vars(f).items() if v is not None}
            out.append(frec)
        pending[key] -= {tuple(p) for p in passed}
        pending[key] |= {(f.binary, f.test) for f in (facts.failures if facts else [])}
        have_jobs.add(job["id"])
    out.append(base_fields("run", run, attempt) | {
        "path": run.get("path"), "conclusion": attempt_conclusion(run, attempt, jobs),
        "jobs": {j["name"]: j.get("conclusion") for j in jobs}})
    return out


def update(gh: Gh, records: list[dict], since: str, workflows: set, log_dir: Path | None, workers: int,
           write) -> tuple[list[dict], list[str]]:
    """Fetch the runs since `since` that the ledger lacks; `write(records)` is called once per run, in date order."""
    have_runs = {(r["run_id"], r["attempt"]) for r in records if r["kind"] == "run"}
    have_jobs = {r["job_id"] for r in records if r["kind"] == "job"}
    pending = replay_pending(records)
    listed = [r for r in gh.runs(since) if r.get("path") in workflows]
    todo = sorted((r for r in listed if r.get("status") == "completed" and attempts_missing(r, have_runs)),
                  key=lambda r: (r.get("created_at") or "", r["id"]))
    added, errors = [], []
    if todo:
        print(f"fetching {len(todo)} run(s) the ledger lacks …", file=sys.stderr)
    if log_dir:
        log_dir.mkdir(parents=True, exist_ok=True)
    with ThreadPoolExecutor(max_workers=max(1, workers)) as pool:
        for start in range(0, len(todo), 4 * max(1, workers)):
            chunk = todo[start:start + 4 * max(1, workers)]
            for got in pool.map(lambda r: fetch_run(gh, r, have_runs, have_jobs, log_dir), chunk):
                if got.error:
                    errors.append(f"run {got.run['id']}: {got.error}")
                    continue
                new = []
                for attempt in attempts_missing(got.run, have_runs):
                    new += records_for(got, attempt, pending, have_jobs)
                    have_runs.add((got.run["id"], attempt))
                write(new)
                added += new
    return added, errors


# --------------------------------------------------------------------------------------------- the report


def file_of(location: str | None) -> str | None:
    """The repository file of a location ("path:line"), or None when it is outside the checkout (std, a registry)."""
    if not location:
        return None
    path = re.sub(r":\d+$", "", location)
    return None if path.startswith(("/", "~")) or ".cargo/registry" in path else path


def short_name(framework: str | None, test: str) -> str:
    """The test's own name, for finding the items that mention it: the last segment of a libtest path, a unittest id,
    a pytest node id or a vitest title path, when that segment is long enough to be distinctive."""
    sep = {"libtest": "::", "pytest": "::", "unittest": ".", "vitest": " > "}.get(framework or "")
    if sep and sep in test:
        last = test.rsplit(sep, 1)[1]
        return last if len(last) >= 8 else test
    return test


def flake_candidates(records: list[dict], since: str, blobs: Blobs) -> list[dict]:
    """Failures since `since` that passed in a later run of the same job with no change to the file they failed in
    (see the module docstring). One entry per test and pass: the failures that pass answers, the pass, and how the
    two commits compare."""
    passes = defaultdict(list)  # (workflow, job) -> [(order, record, passed set or None)]
    for r in records:
        if r["kind"] == "run":
            for name, conclusion in (r.get("jobs") or {}).items():
                if conclusion == "success":
                    passes[(r["workflow"], name)].append((order(r), r, None))
        elif r["kind"] == "job" and r.get("passed"):
            passes[(r["workflow"], r["job"])].append((order(r), r, {tuple(p) for p in r["passed"]}))
    for v in passes.values():
        v.sort(key=lambda e: e[0])
    groups: dict = {}
    for f in sorted((r for r in records if r["kind"] == "failure" and (r.get("date") or "")[:10] >= since), key=order):
        ident = (f.get("binary") or "", f["test"])
        path = file_of(f.get("location"))
        for when, p, passed in passes[(f["workflow"], f["job"])]:
            if when <= order(f) or (passed is not None and ident not in passed):
                continue
            if p["sha"] == f["sha"]:
                same = "the same commit"
            elif path and (a := blobs.get(f["sha"], path)) not in (None, UNKNOWN) and a == blobs.get(p["sha"], path):
                n = blobs.changed(f["sha"], p["sha"])
                same = f"{path} unchanged" + (f"; {n} other file(s) differ" if n else "")
            else:
                continue
            key = (f["workflow"], f["job"]) + ident + (p["run_id"], p["attempt"])
            g = groups.setdefault(key, {"failures": [], "pass": p | {"job": f["job"]}, "same": same})
            g["failures"].append(f)
            break
    return list(groups.values())


def item_index(repo_dir: Path) -> list[tuple[dict, str]]:
    saved = work.REPO
    work.set_repo(repo_dir)
    try:
        items, _ = work.load("work")
    finally:
        work.set_repo(saved)
    return [(it, it["_path"].read_text(encoding="utf-8", errors="replace")) for it in items]


def items_for(candidate: dict, items: list[tuple[dict, str]]) -> dict:
    """The items that bear on a candidate: open ones that name the test, ones that cite a failing run (`cites`), and
    closed ones that name the test (with the day they closed). It is tracked when an open item names the test or an
    item both cites the run and names the test: citing the run alone is not enough, since one run can fail several
    tests (run 44574043691's items are about its other failure)."""
    f = candidate["failures"][0]
    needle = short_name(f.get("framework"), f["test"])
    name = re.compile(r"(?<![\w])" + re.escape(needle) + r"(?![\w])")
    runs = {str(f["run_id"]): re.compile(rf"\b{f['run_id']}\b") for f in candidate["failures"]}
    found = {"open": [], "cites": [], "closed": [], "tracked": []}
    for it, text in items:
        # A substring test first: the regexes' lookarounds make every one a scan of the whole item.
        cites = any(run in text and r.search(text) for run, r in runs.items())
        names = needle in text and bool(name.search(text))
        if cites:
            found["cites"].append(it["id"])
        if names and it.get("status") in work.OPEN:
            found["open"].append(it["id"])
        elif names:
            at = (it.get("closed") or {}).get("at")
            found["closed"].append(f"{it['id']} ({at})" if at else it["id"])
        if names and (cites or it.get("status") in work.OPEN):
            found["tracked"].append(it["id"])
    return found


def job_line(r: dict) -> str:
    attempt = f" attempt {r['attempt']}" if (r.get("attempt") or 1) > 1 else ""
    return (f"{(r.get('date') or '')[:10]}  {r.get('workflow')} / {r.get('job')}  run {r['run_id']}{attempt}  "
            f"{(r.get('sha') or '')[:10]}  {r.get('branch') or ''}")


def report(records: list[dict], since: str, blobs: Blobs, repo_dir: Path, ledger: str, out=None) -> dict:
    out = out or sys.stdout
    jobs = sorted((r for r in records if r["kind"] == "job" and (r.get("date") or "")[:10] >= since), key=order)
    failures_of = defaultdict(list)
    for r in records:
        if r["kind"] == "failure":
            failures_of[r["job_id"]].append(r)
    n_failures = sum(len(failures_of[j["job_id"]]) for j in jobs)
    print(f"CI failures in runs since {since}: {n_failures} failing test(s) in {len(jobs)} failed or cancelled "
          f"job(s) ({ledger})", file=out)
    for j in jobs:
        print("", file=out)
        print(job_line(j) + f"  (job {j['job_id']})", file=out)
        fails = failures_of[j["job_id"]]
        for f in fails[:SHOWN_PER_JOB]:
            sub = f" {f['subtest']}" if f.get("subtest") else ""
            print(f"  FAILED  {f.get('target') or f.get('binary')}  {f['test']}{sub}", file=out)
            if f.get("location") or f.get("message"):
                at = f"at {f['location']}" if f.get("location") else ""
                print(f"          {at}{': ' if at and f.get('message') else ''}{f.get('message') or ''}", file=out)
        if len(fails) > SHOWN_PER_JOB:
            print(f"  … and {len(fails) - SHOWN_PER_JOB} more (grep the ledger for job_id {j['job_id']})", file=out)
        if j.get("time_limit"):
            print(f"  cancelled at its time limit ({j.get('time_limit')}) in step \"{j.get('step')}\": the last test "
                  "libtest reported running for over 60 seconds is what was running, not evidence of a hang", file=out)
        elif j.get("class") != "tests":
            error = f": {j['error']}" if j.get("error") else ""
            logs = "" if j.get("logs") == "ok" else f" (logs {j.get('logs')})"
            print(f"  {j.get('class')}: step \"{j.get('step')}\"{error}{logs}", file=out)

    candidates = flake_candidates(records, since, blobs)
    items = item_index(repo_dir) if candidates else []
    failed_in = {j["job_id"]: j.get("failures") or 0 for j in records if j["kind"] == "job"}
    need = 0
    print("", file=out)
    print(f"Flake candidates since {since}: {len(candidates)}, each a test that failed and then passed in a later run "
          "of the same job with no change to the file it failed in", file=out)
    for c in sorted(candidates, key=lambda c: order(c["failures"][0])):
        found = items_for(c, items)
        need += not found["tracked"]
        f0 = c["failures"][0]
        verdict = "tracked by " + ", ".join(found["tracked"]) if found["tracked"] else "NEEDS AN ITEM"
        print("", file=out)
        print(f"{verdict}: {f0.get('target') or f0.get('binary')}  {f0['test']}", file=out)
        for f in c["failures"]:
            at = f"  at {f['location']}" if f.get("location") else ""
            n = failed_in.get(f["job_id"], 0)
            many = f"  (one of {n} failures in that job)" if n > 1 else ""
            print(f"  failed  {job_line(f)}{at}{many}", file=out)
        print(f"  passed  {job_line(c['pass'])}  ({c['same']})", file=out)
        listed = {k: ", ".join(found[k]) or "none" for k in ("open", "cites", "closed")}
        print(f"  items   open: {listed['open']}; cite the run: {listed['cites']}; closed, naming the test: "
              f"{listed['closed']}", file=out)
    if need:
        print("", file=out)
        print(f"{need} candidate(s) need an item: file a bug today that names the test and cites the run id "
              "(CONTRIBUTING.md, \"CI\").", file=out)
    return {"failures": n_failures, "jobs": len(jobs), "candidates": len(candidates), "need_item": need}


# --------------------------------------------------------------------------------------------- command line


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n", 1)[0],
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--since", help="report the failures of runs created on or after this date (YYYY-MM-DD; "
                                    f"default {REPORT_DAYS} days ago); fetch from here too when it is earlier than "
                                    f"GitHub's {LOG_DAYS}-day log window")
    ap.add_argument("--offline", action="store_true", help="call no gh: report from the ledger as it is")
    ap.add_argument("--dry-run", action="store_true", help="fetch and report, but append nothing to the ledger")
    ap.add_argument("--log-dir", type=Path, help="keep each job log read as DIR/<job id>.log, and read one from "
                                                 "there instead of downloading it again")
    ap.add_argument("--repo", default=GH_REPO, help=f"GitHub repository (default {GH_REPO})")
    ap.add_argument("--workflow", action="append", help="a workflow file to scan, repeatable (default: "
                                                        + ", ".join(TEST_WORKFLOWS) + ")")
    ap.add_argument("--ledger", type=Path, help=f"the ledger (default {LEDGER})")
    ap.add_argument("--jobs", type=int, default=6, help="gh calls at once (default 6)")
    ap.add_argument("--today", help=argparse.SUPPRESS)
    ap.add_argument("--repo-dir", type=Path, default=REPO, help=argparse.SUPPRESS)
    ap.add_argument("--gh", default="gh", help=argparse.SUPPRESS)
    a = ap.parse_args(argv)

    today = dt.date.fromisoformat(a.today) if a.today else dt.datetime.now(dt.timezone.utc).date()
    since = a.since or (today - dt.timedelta(days=REPORT_DAYS)).isoformat()
    try:
        dt.date.fromisoformat(since)
    except ValueError:
        ap.error(f"--since {since!r} is not a date (YYYY-MM-DD)")
    fetch_since = min(since, (today - dt.timedelta(days=LOG_DAYS)).isoformat())
    ledger = a.ledger or a.repo_dir / LEDGER
    shown = os.path.relpath(ledger, a.repo_dir) if ledger.is_absolute() else str(ledger)
    workflows = {w if "/" in w else f".github/workflows/{w}" for w in (a.workflow or TEST_WORKFLOWS)}
    records = read_ledger(ledger)
    gh = None if a.offline else Gh(a.repo, a.gh)
    errors: list[str] = []
    if gh is not None:
        write = (lambda recs: None) if a.dry_run else (lambda recs: append_ledger(ledger, recs))
        try:
            added, errors = update(gh, records, fetch_since, workflows, a.log_dir, a.jobs, write)
        except GhError as e:
            print(f"ci_failures: gh failed: {e}", file=sys.stderr)
            return 2
        records = read_ledger(ledger) if not a.dry_run else records + added
        verb = "would add" if a.dry_run else "added"
        counts = {k: sum(r["kind"] == k for r in added) for k in ("run", "job", "failure")}
        print(f"{shown}: {verb} {counts['run']} run attempt(s), {counts['job']} failed job(s), "
              f"{counts['failure']} test failure(s)", file=sys.stderr)
    blobs = Blobs(a.repo_dir, gh)
    try:
        report(records, since, blobs, a.repo_dir, shown)
    finally:
        blobs.close()
    for e in errors:
        print(f"ci_failures: not recorded, will be fetched again next time: {e}", file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
