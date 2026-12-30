#!/usr/bin/env python3
"""Work-graph tool: create, check, close, sync and render work/items (replaced later by `roko work`).

Usage:
  work.py id --kind gap --title "…" --created 2026-09-28 --source "…"   # print a hash ID
  work.py new --kind gap --title "…" --source "…" [--root work|local] [--subsystem a,b] [--severity p2] [--triage verified]
              [--goal G] [--lane L] [--parent spec-…] [--milestone M] [--size S|M|L] [--rank N] [--hold "why"]
              [--discovered-from "…"] [--doc PATH] [--anchor A]... [--verify CMD]... [--depends-on ids] [--related ids]
              [--blocks ids] [--body-file F] [--no-verify-yet] [--dry-run]
                                     # a gap, bug or regression needs an --anchor, and a --verify unless --no-verify-yet
  work.py check [--strict]                                               # validate both roots (+ verify-command lint)
  work.py render                                        # regenerate views (incl. DRIFT.md, EPICS.md) and the telemetry rollup
  work.py list [--goal G] [--lane L] [--kind K] [--status open|all|<status>] [--parent ID] [--json]   # one line per item
  work.py show <id> [--json]                                             # an item with its children, dependents and claim
  work.py status [--json]                                                # open, claimed and done counts by goal, lane and epic
  work.py park <id>… --reason "…"                                        # not planned: move to parked/
  work.py unpark <id>…                                                   # restore status, move back to items/
  work.py tidy                                                           # move each item to its status's folder

Picking up work (work/README.md, "For agents"):
  work.py next [--n 4] [--goal G] [--max-size M] [--json] [--ignore-worktrees]   # top unclaimed items that don't touch
        # the same files as each other, a live claim, or what any other worktree is changing
  work.py next --lane L [--n 2]              # only lane L, within its cap (work/lanes.toml)
  work.py next --mix "rust-hot=1,rust-cold=2,paper=2"   # fill each lane's quota, within lane caps and pools
  work.py claim <id>… --by "<who>" [--branch B] [--worktree PATH] [--session S]   # shared claim in the main tree's .roko/work-claims/
        [--executor claude-agent|claude-session|roko-plan|human] [--via work-batch|work-next|manual|roko-plan] [--size S|M|L]
        # refuses an item whose files overlap a live claim or another worktree's changes, or whose depends_on are open
  work.py claim <id>… --renew --by "<who>"   # the claimant extends its claim: S 8 h, M 24 h, L 72 h from now
  work.py release <id>… [--session S] [--reason verify-fail|blocked|decision-needed|conflict|timeout|session-limit]
  work.py claims [--prune]                   # list live and stale claims; --prune drops the claims of closed items

The development record (work/telemetry/README.md; not for workers): claim and release, run in the main checkout, append
an event to work/telemetry/events/<session>.jsonl (session: --session, else $WORK_SESSION, else --by). The orchestrator
logs what happens after the work:
  work.py event merged|post-verify|escape|intervention <id> [--merge-sha REV] [--conflicts N] [--fixups N] [--rc N] [--caused-by ID]

Keeping the graph current (work/README.md, "Keeping the graph current"):
  work.py close <id> --evidence "…" [--commit REV] [--run-id RUN] [--status done|wontfix|superseded] [--duplicate-of ID]
        [--model M] [--assist EXECUTOR]   # [closed] also gets the claim's executor, via, size and claimed_at
  work.py sync [--dry-run]                   # close items from `Closes: <id>` commit trailers and passed plan tasks with closes=[…]
  work.py drift [--json]                     # open items whose evidence may be out of date
  work.py touched [--rev REV|A..B]           # open items a commit (or range) touched or mentioned
  work.py verify [<id>…] [--closed-since DATE] [--static-only]   # run [[verify]] commands (a retired one prints RETIRED;
        # a cargo test step that names no test, or runs none, fails)
  work.py retire-verify <id> --index N --reason "…" [--by REV|ID] [--static-only]   # a done item's verify that a later
        # change made unrunnable stays as the record, marked superseded; refused unless the item is done and it fails now
  work.py apply-verdicts --snapshot drift.json <verdicts.jsonl>… [--dry-run]   # apply a sweep's agent verdicts
  work.py hook                               # Claude Code PostToolUse adapter (reads the hook payload on stdin)
"""
from __future__ import annotations

import argparse, contextlib, datetime as dt, fcntl, fnmatch, functools, hashlib, json, os, re, subprocess, sys, time, tomllib
from collections import Counter, defaultdict
from pathlib import Path

REPO = Path(os.environ.get("WORK_REPO") or Path(__file__).resolve().parents[1])
ROOTS = {"work": REPO / "work", "local": REPO / ".roko" / "work-local"}
PREFIX = {"gap": "gap", "bug": "bug", "regression": "reg", "finding": "find", "decision": "dec", "spec": "spec", "question": "q"}
STATUSES = {"open", "in_progress", "blocked", "done", "wontfix", "superseded", "parked"}
OPEN = {"open", "in_progress", "blocked"}
# Where an item's file lives, by status: open work in items/, finished work in done/, won't-fix and superseded items in
# closed/, parked items in parked/. `close`, `park`, `unpark` and `apply-verdicts` move the file; `tidy` fixes strays.
ITEM_DIRS = ("items", "done", "closed", "parked")


def home_dir(status) -> str:
    return {"done": "done", "wontfix": "closed", "superseded": "closed", "parked": "parked"}.get(status, "items")

TRIAGE = {"verified", "unverified"}
SEV = ["p0", "p1", "p2", "p3"]
REQUIRED = ["id", "kind", "title", "status", "triage", "severity", "subsystem", "created", "source"]
ID_RE = re.compile(r"^(gap|bug|reg|find|dec|spec|q)-[0-9a-f]{6,8}$")
ID_ANY = re.compile(r"\b(?:gap|bug|reg|find|dec|spec|q)-[0-9a-f]{6,8}\b")
# GitHub-style closing keywords followed by one or more item IDs: "Closes: bug-1a2b3c, gap-4d5e6f". `touched` and
# `drift` report such a phrase anywhere in a commit message; `sync` closes only what `commit_closes` finds.
CLOSE_RE = re.compile(r"\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)\b:?\s+((?:(?:gap|bug|reg|find|dec|spec|q)-[0-9a-f]{6,8}(?:\s*(?:,|and)\s*)?)+)", re.I)
# What `sync` (and so the commit hook) counts as a commit closing an item (bug-586260): a trailer line `Closes: <id>`
# (or `Fixes:` / `Resolves:` and their other forms; the colon is required), or a closing keyword that starts the
# subject, alone or behind a `type:` prefix ("close gap-x, …", "work: close gap-x"). Prose elsewhere in the message,
# such as "fixed spec-ce1484's Tools line", closes nothing, and neither does an id in the possessive.
_CLOSE_WORD = r"(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)"
_CLOSE_IDS = r"((?:(?:gap|bug|reg|find|dec|spec|q)-[0-9a-f]{6,8}\b(?!['’]s\b)(?:\s*,\s*(?:and\s+)?|\s+and\s+)?)+)"
CLOSE_TRAILER_RE = re.compile(rf"^[ \t]*{_CLOSE_WORD}:[ \t]*{_CLOSE_IDS}", re.I | re.M)
CLOSE_SUBJECT_RE = re.compile(rf"^\s*(?:[\w./-]+(?:\([^)]*\))?!?:\s*)?{_CLOSE_WORD}\b:?\s+{_CLOSE_IDS}", re.I)
GEN_NOTE = "<!-- GENERATED by work tooling from work/items — do not edit by hand -->"
GOALS_FILE = ROOTS["work"] / "goals.toml"
LANES_FILE = ROOTS["work"] / "lanes.toml"
STALE_DAYS = 21
# The commands a static check never runs: builds and package managers, the roko binary, network clients, image builds,
# and the deploy scripts, which build an image, start a server or call a live deployment (bug-2f0b39 added docker,
# podman, make and deploy/*.sh).
HEAVY_CMD = (r"(?:cargo|npx|npm|pnpm|node|roko|target/|\./target|curl|gh |docker\b|podman\b|make\b"
             r"|(?:\./)?deploy/\S+\.sh\b)")
HEAVY = re.compile(r"^\s*(?:\(?\s*cd [^&]*&&\s*)?" + HEAVY_CMD)
# A heavy command anywhere a shell runs one: after `;`, `|`, `&`, `(`, `$(`, a backtick or `{`, after a keyword such
# as `do` or `then`, after a command runner and its options (`env -i`, `env -u NAME`, `nice -n 10`, `timeout -k 5 60`;
# bug-2f0b39), or behind `VAR=value` assignments.
_RUNNER_OPTS = r"(?:\s+-\S+(?:\s+(?!-)[^\s;&|]+)?)*"
HEAVY_ANYWHERE = re.compile(r"(?:^|[;&|(`{]|\$\(|\b(?:do|then|else|(?:xargs|time|env|nice|exec)" + _RUNNER_OPTS +
                            r"|timeout" + _RUNNER_OPTS + r"\s+\S+)\s)\s*(?:[A-Za-z_][A-Za-z0-9_]*=\S*\s+)*" + HEAVY_CMD)
# A command whose environment names the built roko binary drives it, as viabilitybench's `VB_REQUIRE_REAL_ROKO=1 …
# pytest` runs do: that is running roko (bug-2f0b39).
HEAVY_ENV = re.compile(r"(?:^|[\s;&|(`{])[A-Za-z_]*(?:REAL_ROKO|ROKO_BIN)[A-Za-z0-9_]*=")
QUOTED = re.compile(r"'[^']*'|\"(?:[^\"\\]|\\.)*\"")
SHELL_C = re.compile(r"\b(?:ba|z)?sh\s+-c\s+('[^']*'|\"(?:[^\"\\]|\\.)*\")")


def set_repo(path) -> None:
    """Point the tool at another checkout (tests; the hook acts on the checkout a commit happened in)."""
    global REPO, ROOTS, GOALS_FILE, LANES_FILE
    REPO = Path(path).resolve()
    ROOTS = {"work": REPO / "work", "local": REPO / ".roko" / "work-local"}
    GOALS_FILE = ROOTS["work"] / "goals.toml"
    LANES_FILE = ROOTS["work"] / "lanes.toml"


def load_goals():
    return tomllib.loads(GOALS_FILE.read_text()).get("goal", []) if GOALS_FILE.exists() else []


def load_lanes() -> dict:
    """work/lanes.toml: {"lane": {key: {"paths", "max", "pool"}}, "pools": {name: cap}, "milestones": [...]}; {} when
    the file is missing, and then lanes and milestones are not checked."""
    return tomllib.loads(LANES_FILE.read_text()) if LANES_FILE.exists() else {}


def item_lane(it) -> str:
    """An item's lane; items without one are in the uncapped lane `none`."""
    return it.get("lane") or "none"


def in_paths(path: str, globs) -> bool:
    """Whether `path` falls under one of `globs`: `dir/**` covers the directory, other globs match by fnmatch."""
    for g in globs or []:
        if g.endswith("/**") and (path == g[:-3] or path.startswith(g[:-3] + "/")):
            return True
        if fnmatch.fnmatch(path, g):
            return True
    return False


def lane_lint(it, lanes: dict) -> list[str]:
    """Path anchors of an item that fall outside its lane's paths (check --lint)."""
    lane = (lanes.get("lane") or {}).get(it.get("lane") or "")
    if not lane or not lane.get("paths"):
        return []
    outside = [p for p, _ in (anchor_parts(a) for a in it.get("anchors") or []) if p and not in_paths(p, lane["paths"])]
    return [f"anchors outside lane {it['lane']}'s paths: {', '.join(outside)}"] if outside else []


def make_id(kind: str, title: str, created: str, source: str, n: int = 6) -> str:
    h = hashlib.sha256(f"{kind}|{title}|{created}|{source}".encode()).hexdigest()
    return f"{PREFIX[kind]}-{h[:n]}"


def slug(title: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", title.lower()).strip("-")
    return "-".join(s.split("-")[:7])[:60] or "item"


def parse(path: Path):
    text = path.read_text()
    m = re.match(r"\+\+\+\n(.*?)\n\+\+\+\n?(.*)", text, re.S)
    if not m:
        raise ValueError("missing +++ TOML front matter")
    meta = tomllib.loads(m.group(1))
    return meta, m.group(2)


# The top-level `status = "…"` line work.py writes. `load(open_only=True)` trusts it when it is the front matter's one
# line that sets a `status` key; any other front matter is parsed and judged by its TOML.
STATUS_KEY = re.compile(r"""^\s*["']?status["']?\s*=.*$""", re.M)
STATUS_LINE = re.compile(r'status = "([a-z_]+)"')


def may_be_open(text: str) -> bool:
    """False only for an item file whose front matter's one `status` line names a status that is not open."""
    m = re.match(r"\+\+\+\n(.*?)\n\+\+\+", text, re.S)
    keys = STATUS_KEY.findall(m.group(1)) if m else []
    s = STATUS_LINE.fullmatch(keys[0]) if len(keys) == 1 else None
    return not s or s.group(1) in OPEN


def load(root_key: str, open_only: bool = False):
    """(the items of a root, the files that do not parse). `open_only` returns only the open items, wherever they
    lie, and leaves the TOML of every file `may_be_open` rules out unparsed: claim and next need nothing else, and
    parsing all ~3,000 item files cost them most of a second (PERF-03)."""
    items, errors = [], []
    for sub in ITEM_DIRS:
        d = ROOTS[root_key] / sub
        if not d.exists():
            continue
        for p in sorted(d.glob("*.md")):
            if p.name.startswith("_"):
                continue
            try:
                if open_only and not may_be_open(p.read_text()):
                    continue
                meta, body = parse(p)
            except Exception as e:  # noqa: BLE001
                errors.append(f"{p.relative_to(REPO)}: {e}")
                continue
            if open_only and str(meta.get("status")) not in OPEN:
                continue
            meta["_path"] = p
            meta["_body"] = body
            meta["_root"] = root_key
            meta["_dir"] = sub
            items.append(meta)
    return items, errors


def validate(items):
    errs, seen = [], {}
    goal_keys = {g["key"] for g in load_goals()}
    lanes = load_lanes()
    lane_keys, milestones = set((lanes.get("lane") or {})), lanes.get("milestones")
    kinds = {i.get("id"): i.get("kind") for i in items}
    for it in items:
        rel = it["_path"].relative_to(REPO)
        if lanes and "lane" in it and it["lane"] not in lane_keys:
            errs.append(f"{rel}: lane {it['lane']!r} is not in work/lanes.toml")
        if "milestone" in it and milestones is not None and it["milestone"] not in milestones:
            errs.append(f"{rel}: milestone {it['milestone']!r} is not one of work/lanes.toml's milestones")
        if "parent" in it:
            kind = kinds.get(it["parent"]) if it["parent"] in kinds else index().get(it["parent"], {}).get("kind")
            if kind != "spec":
                errs.append(f"{rel}: parent {it['parent']!r} is not a spec item")
        if "goal" in it and it["goal"] not in goal_keys:
            errs.append(f"{it['_path'].relative_to(REPO)}: goal {it['goal']!r} is not in work/goals.toml")
        if "hold" in it and not (isinstance(it["hold"], str) and it["hold"].strip()):
            errs.append(f"{it['_path'].relative_to(REPO)}: hold must be a non-empty reason string")
        if "size" in it and it["size"] not in SIZES:
            errs.append(f"{it['_path'].relative_to(REPO)}: size must be one of {SIZES}")
        if "rank" in it and not isinstance(it["rank"], int):
            errs.append(f"{it['_path'].relative_to(REPO)}: rank must be an integer")
        p = it["_path"].relative_to(REPO)
        for k in REQUIRED:
            if k not in it or it[k] in ("", None):
                errs.append(f"{p}: missing {k}")
        if not ID_RE.match(str(it.get("id", ""))):
            errs.append(f"{p}: bad id {it.get('id')!r}")
        elif not it["_path"].name.startswith(it["id"] + "-"):
            errs.append(f"{p}: file name must start with id {it['id']}-")
        if it.get("id") in seen:
            errs.append(f"{p}: duplicate id {it['id']} (also {seen[it['id']]})")
        seen[it.get("id")] = p
        if it.get("kind") not in PREFIX:
            errs.append(f"{p}: bad kind {it.get('kind')!r}")
        elif ID_RE.match(str(it.get("id", ""))) and not it["id"].startswith(PREFIX[it["kind"]] + "-"):
            errs.append(f"{p}: id prefix does not match kind {it['kind']}")
        if it.get("status") not in STATUSES:
            errs.append(f"{p}: bad status {it.get('status')!r}")
        if it.get("triage") not in TRIAGE:
            errs.append(f"{p}: bad triage {it.get('triage')!r}")
        if it.get("severity") not in SEV:
            errs.append(f"{p}: bad severity {it.get('severity')!r}")
        if not isinstance(it.get("subsystem"), list) or not it.get("subsystem"):
            errs.append(f"{p}: subsystem must be a non-empty list")
        if it.get("status") == "done":
            closed = it.get("closed") or {}
            if not (closed.get("evidence") or closed.get("run_id") or closed.get("commit")):
                errs.append(f"{p}: status=done needs [closed] evidence/run_id/commit")
        if it.get("status") in ("wontfix", "superseded") and not (it.get("closed") or {}).get("evidence"):
            errs.append(f"{p}: status={it.get('status')} needs [closed].evidence")
        errs += [f"{p}: {e}" for e in check_closed(it.get("closed") or {})]
        if it.get("triage") == "verified" and not it.get("last_verified"):
            errs.append(f"{p}: triage=verified needs last_verified")
        if it.get("_dir") != home_dir(it.get("status")):
            errs.append(f"{p}: a {it.get('status')} item lives in {home_dir(it.get('status'))}/ "
                        "(open items in items/, done in done/, won't-fix and superseded in closed/, parked in parked/); "
                        "run `work.py tidy`")
        if it.get("status") == "parked" and not ((it.get("parked") or {}).get("at") and (it.get("parked") or {}).get("reason")):
            errs.append(f"{p}: status=parked needs [parked] at and reason")
    ids = {it.get("id") for it in items}
    for it in items:
        links = it.get("links") or {}
        for key in ("depends_on", "blocks", "supersedes"):
            for ref in links.get(key, []) or []:
                if ID_RE.match(ref) and ref not in ids:
                    errs.append(f"{it['_path'].relative_to(REPO)}: links.{key} → unknown {ref}")
        for n, v in enumerate(it.get("verify") or [], 1):
            errs += [f"{it['_path'].relative_to(REPO)}: [[verify]] {n}: {e}" for e in check_retired(it, v, ids)]
    return errs


# ---------------------------------------------------------------- verify commands

def split_and(cmd: str) -> list[str]:
    """Split a shell command on top-level `&&` (outside quotes and parentheses)."""
    parts, cur, q, depth, i = [], "", None, 0, 0
    while i < len(cmd):
        c = cmd[i]
        if q:
            cur += c
            if c == q:
                q = None
        elif c in "'\"":
            q = c
            cur += c
        elif c == "(":
            depth += 1
            cur += c
        elif c == ")":
            depth -= 1
            cur += c
        elif cmd.startswith("&&", i) and depth == 0:
            parts.append(cur.strip())
            cur, i = "", i + 2
            continue
        else:
            cur += c
        i += 1
    parts.append(cur.strip())
    return [p for p in parts if p]


def is_heavy(part: str) -> bool:
    """Whether a verify part runs a cargo/npm/network command anywhere, not just at its start: in a loop, a subshell, a
    command substitution or `sh -c '…'` (bug-1440cd), behind `env -i`, or with the roko binary named in its environment
    (bug-2f0b39). Quoted text, such as a grep pattern, does not count."""
    unquoted = QUOTED.sub("Q", part)
    if HEAVY.match(part) or HEAVY_ANYWHERE.search(unquoted) or HEAVY_ENV.search(unquoted):
        return True
    double_quoted = (q.group(0)[1:-1] for q in QUOTED.finditer(part) if q.group(0)[0] == '"')
    if any(("$(" in q or "`" in q) and is_heavy(q) for q in double_quoted):
        return True
    return any(is_heavy(m.group(1)[1:-1]) for m in SHELL_C.finditer(part))


def static_prefix(cmd: str) -> str:
    """The part of a verify command before its first cargo/npm/network step: cheap to run at any time."""
    out = []
    for part in split_and(cmd):
        if is_heavy(part) or re.match(r"^\(?\s*cd\s", part):
            break
        out.append(part)
    return " && ".join(out)


def run_shell(cmd: str, timeout: int = 120) -> int:
    try:
        return subprocess.run(cmd, shell=True, cwd=REPO, capture_output=True, text=True, timeout=timeout).returncode
    except subprocess.TimeoutExpired:
        return 124


# libtest exits 0 when its filter matches no test, so a `cargo test` step whose test was renamed, deleted, moved to
# another target, put behind a feature or a platform, or `#[ignore]`d passes without checking anything (bug-19ced9). A
# whole verify run therefore puts this `cargo` first on PATH. It prints a marker line before each cargo invocation the
# verify itself makes, on the stdout the test binaries write their summaries to, so a redirection or pipe that hides
# one hides the other; the cargo it runs marks nothing, and neither does one whose environment was cleared (no
# WORK_VERIFY_MARK). It is written for each run and deleted after it: CI refuses a tracked file named `cargo`.
CARGO_SHIM = """#!/bin/sh
if [ -n "${WORK_VERIFY_MARK:-}" ] && [ -z "${WORK_VERIFY_NESTED:-}" ]; then
  printf '\\n%s %s\\n' "$WORK_VERIFY_MARK" "$*"
fi
WORK_VERIFY_NESTED=1
export WORK_VERIFY_NESTED
exec @REAL_CARGO@ "$@"
"""
LIBTEST_RESULT = re.compile(r"^test result: \w+\. (\d+) passed; (\d+) failed", re.M)
NEXTEST_SUMMARY = re.compile(r"\bSummary \[[^\]\n]*\]\s+(\d+) tests? run\b")
# What a test step is exempt for: `--no-run` builds the tests without running them and `--doc` runs doc tests, which a
# crate may have none of, both on purpose; `--list` and `--help` run no test either.
NOT_A_TEST_RUN = {"--no-run", "--doc", "--list", "--help", "-h"}


def counted_test_step(args: str) -> bool:
    """Whether a cargo invocation, given by its arguments, is a test run that must run at least one test: `cargo test`
    or `cargo nextest run`, without `--no-run`, `--doc`, `--list` or `--help`."""
    words = args.split()
    sub, i = [], 0
    while i < len(words) and len(sub) < 2:
        w = words[i]
        if w in ("-Z", "-C", "--config", "--color"):  # cargo's own options that take a value, before the subcommand
            i += 2
            continue
        if not w.startswith(("-", "+")):
            sub.append(w)
        i += 1
    if not sub or not (sub[0] in ("test", "t") or sub[:2] in (["nextest", "run"], ["nextest", "r"])):
        return False
    return not NOT_A_TEST_RUN & set(words)


def tests_run_by_step(output: str, mark: str) -> list[tuple[str, int | None]]:
    """(arguments, tests run) for each counted cargo test step whose output reached the verify's, in order. A step
    runs passed + failed tests by its libtest summaries (or its nextest summary); None when no summary reached the
    output (a pipe or redirection took it, or the target has its own harness)."""
    steps = []
    for seg in output.split(mark)[1:]:
        args, _, rest = seg.partition("\n")
        if counted_test_step(args):
            ran = [int(p) + int(f) for p, f in LIBTEST_RESULT.findall(rest)]
            ran += [int(n) for n in NEXTEST_SUMMARY.findall(rest)]
            steps.append((args.strip(), sum(ran) if ran else None))
    return steps


def run_verify(cmd: str, timeout: int = 3600) -> tuple[int, str]:
    """Run a whole verify command: (its exit code, ""), or (1, why) when it exits 0 although one of its cargo test steps
    ran no test, which a filter that matches nothing does."""
    import shlex, shutil, tempfile
    real = shutil.which("cargo")
    if not real:
        return run_shell(cmd, timeout), ""
    mark = f"@@work-verify-cargo-{os.getpid()}-{time.monotonic_ns()}@@"
    with tempfile.TemporaryDirectory(prefix="work-verify-") as d:
        fd = os.open(Path(d) / "cargo", os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o755)
        with os.fdopen(fd, "w") as f:
            f.write(CARGO_SHIM.replace("@REAL_CARGO@", shlex.quote(real)))
        env = {k: v for k, v in os.environ.items() if k != "WORK_VERIFY_NESTED"}
        env.update(PATH=f"{d}{os.pathsep}{env.get('PATH', '')}", WORK_VERIFY_MARK=mark)
        try:
            p = subprocess.run(cmd, shell=True, cwd=REPO, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                               text=True, errors="replace", timeout=timeout)
        except subprocess.TimeoutExpired:
            return 124, f"timed out after {timeout}s"
    if p.returncode != 0:
        return p.returncode, ""
    empty = [args for args, ran in tests_run_by_step(p.stdout, mark) if ran == 0]
    if empty:
        return 1, "a cargo test step ran no test (its filter matches none, or only ignored ones): " + \
            "; ".join(f"cargo {args}" for args in empty)
    return 0, ""


def static_verify_state(it) -> str:
    """'green' if every verify command's static prefix passes, 'red' if any fails, 'none' if there is nothing static."""
    prefixes = [static_prefix(v.get("command", "")) for v in it.get("verify") or []]
    prefixes = [p for p in prefixes if p]
    if not prefixes:
        return "none"
    return "green" if all(run_shell(p, 60) == 0 for p in prefixes) else "red"


# A done item's [[verify]] records what proved the fix when it closed. When a later change deletes or replaces what it
# checks, `retire-verify` marks it superseded instead of deleting it (gap-6ee3c5): `superseded = "<date>: <reason>"`
# and `superseded_by = "<commit or item id>"`. `verify` reports such an entry as RETIRED and does not run it. An open
# item's verify always runs, and `check` refuses a retired one there.
SUPERSEDED_RE = re.compile(r"^(\d{4}-\d{2}-\d{2}): \S")
COMMIT_RE = re.compile(r"^[0-9a-f]{7,40}$")


def is_retired(it, v) -> bool:
    """Whether `verify` skips this [[verify]] entry: it is marked superseded and its item is closed."""
    return isinstance(v, dict) and bool(v.get("superseded")) and it.get("status") in CLOSED


def dated_reason(text) -> bool:
    """Whether `text` reads "<YYYY-MM-DD>: <reason>" with a real date."""
    m = SUPERSEDED_RE.match(text) if isinstance(text, str) else None
    try:
        return bool(m) and bool(dt.date.fromisoformat(m.group(1)))
    except ValueError:
        return False


def check_retired(it, v, ids) -> list[str]:
    """Why a [[verify]] entry's retirement is malformed: a retired entry needs both `superseded` and `superseded_by`
    (an item id among `ids`, or a commit), and only a closed item's verify can be retired."""
    if not isinstance(v, dict) or ("superseded" not in v and "superseded_by" not in v):
        return []
    errs = []
    by = v.get("superseded_by")
    if not dated_reason(v.get("superseded")):
        errs.append('a retired verify needs superseded = "<YYYY-MM-DD>: <reason>"')
    if not (isinstance(by, str) and (COMMIT_RE.match(by) or ID_RE.match(by))):
        errs.append('a retired verify needs superseded_by = "<commit or item id>"')
    elif ID_RE.match(by) and by not in ids:
        errs.append(f"superseded_by → unknown {by}")
    if it.get("status") not in CLOSED:
        errs.append(f"is retired, but the item is {it.get('status')}: only a closed item's verify can be retired; "
                    "an open item's must run")
    return errs


def verify_fails_now(cmd: str, static_only: bool = False) -> bool | None:
    """Whether a verify command fails now. A failing static part settles it without running the cargo/npm/network
    steps after it, and so does a cargo test step that names no test (`stale_cargo_steps`); otherwise the whole command
    runs, and a cargo test step in it that runs no test fails it, or with `static_only` the answer is None."""
    static = static_prefix(cmd)
    if static and run_shell(static) != 0:
        return True
    if stale_cargo_steps(cmd):
        return True
    if len(split_and(static)) == len(split_and(cmd)):  # nothing but static parts, and they passed
        return False
    if static_only:
        return None
    return run_verify(cmd)[0] != 0


# ---------------------------------------------------------------- the tests a verify names, read statically

# A verify's cargo test steps are checked against the tests the source declares, without building anything: the
# packages of the repository's cargo workspaces (Cargo.toml and chain/Cargo.toml) and, in each package's .rs files,
# the names of the fns with a test attribute (#[test], #[tokio::test], #[rstest], …) and of the modules. The reading is
# lenient on purpose, because `check` and `close` refuse a step that matches nothing: a filter matches if each of its
# `::` segments names part of a test or a module of the package, wherever they are. `lint_verify` reads targets too.
TEST_FN_RE = re.compile(r"#\[\s*(?:\w+::)*(?:test|rstest|test_case)\b(?:[^\[\]]|\[[^\]]*\])*\]"
                        r"(?:\s*(?://[^\n]*|#\[(?:[^\[\]]|\[[^\]]*\])*\]))*"
                        r"\s*(?:pub(?:\([^)]*\))?\s+)?(?:(?:const|async|unsafe)\s+)*fn\s+(\w+)")
MOD_RE = re.compile(r"mod\s+(?:r#)?(\w+)")  # no \b: it would cost the scan its literal prefix; rust_files checks it
CARGO_TEST_RE = re.compile(r"(?<![\w./-])cargo(?:\s+\+\S+)?\s+(?:test|nextest\s+run)(?![\w-])")
# The options that take a value: cargo's, before `--`, and the test binary's, after it.
CARGO_TAKES = {"-p", "--package", "--bin", "--test", "--example", "--bench", "-F", "--features", "--manifest-path",
               "--profile", "-j", "--jobs", "--target-dir", "--target", "--color", "--message-format", "-Z", "--config",
               "--exclude", "-E"}
LIBTEST_TAKES = {"--test-threads", "--skip", "--format", "--logfile", "--color", "-Z", "--shuffle-seed"}


@functools.lru_cache(maxsize=None)
def _packages(repo: str) -> dict:
    out = {}
    for manifest in ("Cargo.toml", "chain/Cargo.toml"):
        path = Path(repo) / manifest
        try:
            members = tomllib.loads(path.read_text()).get("workspace", {}).get("members", [])
        except (OSError, tomllib.TOMLDecodeError):
            continue
        for member in members:
            for d in (sorted(path.parent.glob(member)) if any(c in member for c in "*?[") else [path.parent / member]):
                try:
                    out.setdefault(tomllib.loads((d / "Cargo.toml").read_text())["package"]["name"], d.resolve())
                except (OSError, KeyError, tomllib.TOMLDecodeError):
                    continue
    return out


def packages() -> dict:
    """{package name: directory} for the members of the repository's cargo workspaces."""
    return _packages(str(REPO))


@functools.lru_cache(maxsize=None)
def rust_files(pkg_dir: str) -> dict:
    """{path: (test fn names, module names)} for the .rs files under a package directory."""
    out = {}
    for root, dirs, files in os.walk(pkg_dir):
        dirs[:] = [d for d in dirs if d != "target" and not d.startswith(".")]
        for f in files:
            if f.endswith(".rs"):
                path = os.path.join(root, f)
                with open(path, errors="replace") as fh:
                    text = fh.read()
                mods = (m.group(1) for m in MOD_RE.finditer(text) if not text[m.start() - 1:m.start()].isidentifier())
                out[path] = (frozenset(TEST_FN_RE.findall(text)), frozenset(mods))
    return out


def names_in(files) -> tuple:
    """(test fn names, module names, both joined by newlines) of some of a package's `rust_files` entries."""
    tests = frozenset().union(*(t for t, _ in files))
    mods = frozenset().union(*(m for _, m in files))
    return tests, mods, "\n".join(sorted(tests | mods))


@functools.lru_cache(maxsize=None)
def package_names(pkg_dir: str) -> tuple:
    return names_in(rust_files(pkg_dir).values())


def filter_matches(pkg_dir, filt: str, exact: bool = False, names=None) -> bool:
    """Whether a cargo test filter can match a test of the package in `pkg_dir` (or of `names`, from `names_in`).
    libtest matches a test's path (`module::…::name`) by substring, or whole with --exact: so the filter's first
    segment may end a name and its last begin one, and the segments between are whole module names."""
    tests, mods, joined = names or package_names(str(pkg_dir))
    segs = filt.split("::")
    if exact:
        return segs[-1] in tests and all(s in mods for s in segs[:-1])
    if len(segs) == 1:
        return filt in joined
    return segs[0] in joined and all(s in mods for s in segs[1:-1]) and segs[-1] in joined


def parse_cargo_test(words: list[str]) -> dict:
    """A `cargo test` (or `cargo nextest run`) invocation's words → its packages, targets, filters and flags."""
    a = {"pkgs": [], "lib": False, "bins": [], "tests": [], "workspace": False, "no_run": False, "doc": False,
         "manifest": None, "filters": [], "exact": False}
    i, post = 1, False
    while i < len(words) and (words[i].startswith("+") or words[i] in ("test", "nextest", "run")):
        i += 1
    while i < len(words):
        w, i = words[i], i + 1
        if re.match(r"(?:\d|&)?[<>]", w):  # a redirection: the arguments end here
            break
        if w == "--" and not post:
            post = True
            continue
        name, eq, value = w.partition("=") if w.startswith("--") else (w, "", "")
        if not eq and name in (LIBTEST_TAKES if post else CARGO_TAKES):
            value, i = (words[i] if i < len(words) else ""), i + 1
        if not name.startswith("-"):
            a["filters"].append(w)
        elif post:
            a["exact"] = a["exact"] or name == "--exact"
        elif name in ("-p", "--package") or (name.startswith("-p") and not name.startswith("--")):
            a["pkgs"].append((value or name[2:]).split("@")[0])
        elif name == "--bin":
            a["bins"].append(value)
        elif name == "--test":
            a["tests"].append(value)
        elif name == "--manifest-path":
            a["manifest"] = value
        elif name in ("--lib", "--workspace", "--no-run", "--doc"):
            a[name[2:].replace("-", "_")] = True
        elif name == "--all":
            a["workspace"] = True
    return a


def cargo_test_steps(cmd: str) -> list[dict]:
    """The `cargo test` and `cargo nextest run` invocations of a verify command wherever its shell runs them (behind
    `VAR=value` or `env`, in a subshell or a loop; not inside a quoted string), each parsed by `parse_cargo_test`, with
    its own text and `before`, the command's text in front of it (where its guards are)."""
    import shlex
    masked = QUOTED.sub(lambda m: "Q" * len(m.group(0)), cmd)
    steps = []
    for m in CARGO_TEST_RE.finditer(masked):
        end = re.search(r"&&|\|\||[;|)\n]", masked[m.end():])
        text = cmd[m.start():m.end() + end.start() if end else len(cmd)].strip()
        try:
            words = shlex.split(text)
        except ValueError:
            words = text.split()
        steps.append({**parse_cargo_test(words), "text": text, "before": cmd[:m.start()]})
    return steps


def test_target_exists(pkg_dir, name: str) -> bool:
    """Whether a package has the integration test target `name`: tests/<name>.rs, tests/<name>/main.rs, or a [[test]]."""
    d = Path(pkg_dir)
    if (d / "tests" / f"{name}.rs").is_file() or (d / "tests" / name / "main.rs").is_file():
        return True
    try:
        return any(t.get("name") == name for t in tomllib.loads((d / "Cargo.toml").read_text()).get("test", []))
    except (OSError, tomllib.TOMLDecodeError):
        return False


def stale_cargo_steps(cmd: str) -> list[str]:
    """Why a verify command's cargo test steps check nothing that they name, read statically: a package or `--test`
    target that does not exist, or a filter that matches no test of its packages. A step that only builds (`--no-run`)
    or runs doc tests (`--doc`) names no test, and one whose packages cannot be told (no -p) is not judged."""
    pkgs, probs = packages(), []
    for s in cargo_test_steps(cmd):
        if s["no_run"] or s["doc"] or s["manifest"] not in (None, "Cargo.toml", "chain/Cargo.toml"):
            continue
        dirs = list(pkgs.values()) if s["workspace"] and not s["pkgs"] else []
        for p in s["pkgs"]:
            if p in pkgs:
                dirs.append(pkgs[p])
            else:
                probs.append(f"`{s['text'][:100]}` names package {p}, which does not exist")
        for t in s["tests"]:
            if dirs and not any(test_target_exists(d, t) for d in dirs):
                probs.append(f"`{s['text'][:100]}` names test target {t}, which does not exist")
        for f in s["filters"]:
            if dirs and not any(filter_matches(d, f, s["exact"]) for d in dirs):
                probs.append(f"`{s['text'][:100]}` names `{f}`, which matches no test")
    return probs


def stale_done_verifies(items) -> list[str]:
    """`check`: the live [[verify]] entries of done items whose cargo test steps check nothing now, because the test,
    test target or package they name is gone (bug-19ced9). Retiring the entry, and naming the test that covers the fix
    now if one does, is the fix: the regression sweep would otherwise pass it, or fail it as if the fix had broken."""
    probs = []
    for it in (i for i in items if i.get("status") == "done"):
        for n, v in enumerate(it.get("verify") or [], 1):
            if is_retired(it, v):
                continue
            probs += [f"{it['_path'].relative_to(REPO)}: [[verify]] {n} checks nothing now: {p}; if the test was renamed "
                      f"or moved, add a [[verify]] that names it, and retire this one: work.py retire-verify {it['id']} "
                      f"--index {n} --reason \"…\" --by <the commit that removed it>"
                      for p in stale_cargo_steps(v.get("command", ""))]
    return probs


MOD_DECL_RE = re.compile(r"mod\s+(?:r#)?(\w+)\s*;")
INCLUDE_RE = re.compile(r'include!\s*\((?:\s*concat!\s*\(\s*env!\s*\(\s*"CARGO_MANIFEST_DIR"\s*\)\s*,)?\s*"([^"]+)"')
OS_CFG_RE = re.compile(r'#!?\[cfg\(\s*target_os\s*=\s*"(\w+)"\s*\)\]')
THIS_OS = {"darwin": "macos", "win32": "windows"}.get(sys.platform, sys.platform)


@functools.lru_cache(maxsize=None)
def crate_targets(pkg_dir: str) -> dict:
    """{target ("lib", "bin:<name>", "test:<name>"): {file: the only OS it is built for, or None}}, by walking each
    target's modules from its root file: `mod x;` (or its `#[path]`, or inside an inline `mod a { … }`) and `include!`,
    with a plain `#[cfg(target_os = …)]` on a declaration or at the top of a file."""
    d = Path(pkg_dir)
    try:
        manifest = tomllib.loads((d / "Cargo.toml").read_text())
    except (OSError, tomllib.TOMLDecodeError):
        return {}
    name, roots = manifest.get("package", {}).get("name", d.name), {}
    if (d / manifest.get("lib", {}).get("path", "src/lib.rs")).is_file():
        roots["lib"] = d / manifest.get("lib", {}).get("path", "src/lib.rs")
    for b in manifest.get("bin", []):
        roots[f"bin:{b['name']}"] = d / b.get("path", "src/main.rs" if b["name"] == name else f"src/bin/{b['name']}.rs")
    if (d / "src" / "main.rs").is_file() and d / "src" / "main.rs" not in roots.values():
        roots[f"bin:{name}"] = d / "src" / "main.rs"
    for p in sorted((d / "src" / "bin").glob("*.rs")):
        roots.setdefault(f"bin:{p.stem}", p)
    for t in manifest.get("test", []):
        roots[f"test:{t['name']}"] = d / t.get("path", f"tests/{t['name']}.rs")
    for p in sorted((d / "tests").glob("*.rs")) + sorted((d / "tests").glob("*/main.rs")):
        roots.setdefault(f"test:{p.parent.name if p.name == 'main.rs' else p.stem}", p)
    out = {}
    for target, root in roots.items():
        files, todo = out.setdefault(target, {}), [(os.path.normpath(root), True, None)]
        while todo:
            path, is_root, only = todo.pop()
            if path in files or not os.path.isfile(path):
                continue
            file_os, children = module_children(pkg_dir, path, is_root)
            files[path] = only = only or file_os
            todo += [(child, child_is_root, only or child_os) for child, child_is_root, child_os in children]
    return out


@functools.lru_cache(maxsize=None)
def module_children(pkg_dir: str, path: str, is_root: bool) -> tuple:
    """(the OS a file's own `#![cfg(target_os = …)]` limits it to, or None; [(file, whether it is a module root, the OS
    its declaration limits it to)] for the files it declares with `mod x;` or splices in with `include!`)."""
    import bisect
    text = Path(path).read_text(errors="replace")
    lines, starts, pos = text.split("\n"), [], 0
    for line in lines:
        starts.append(pos)
        pos += len(line) + 1
    here = os.path.dirname(path)
    base = here if is_root or path.endswith("/mod.rs") else os.path.splitext(path)[0]
    children = []
    for m in MOD_DECL_RE.finditer(text):
        if text[m.start() - 1:m.start()].isidentifier():
            continue
        n = bisect.bisect_right(starts, m.start()) - 1
        own = text[starts[n]:m.start()]  # the declaration's line up to `mod`
        attrs, indent, inline = [own], len(own) - len(own.lstrip()), []
        for k in range(n - 1, -1, -1):  # the attribute and comment lines right above it
            if not lines[k].lstrip().startswith(("#[", "//")):
                break
            attrs.append(lines[k])
        for k in range(n - 1, -1, -1):  # the inline `mod a {` blocks around it, by rustfmt's indentation
            if indent == 0:
                break
            if lines[k].strip() and len(lines[k]) - len(lines[k].lstrip()) < indent:
                indent = len(lines[k]) - len(lines[k].lstrip())
                im = re.match(r"\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(?:r#)?(\w+)\s*\{", lines[k])
                inline = [im.group(1)] + inline if im else inline
        attrs, mod, where = "\n".join(attrs), m.group(1), os.path.join(base, *inline)
        at = re.search(r'#\[path\s*=\s*"([^"]+)"\]', attrs)
        child = os.path.join(here, *inline, at.group(1)) if at else next(
            (c for c in (os.path.join(where, f"{mod}.rs"), os.path.join(where, mod, "mod.rs")) if os.path.isfile(c)), "")
        os_cfg = OS_CFG_RE.search(attrs)
        children.append((os.path.normpath(child), False, os_cfg.group(1) if os_cfg else None))
    for m in INCLUDE_RE.finditer(text):
        rel = m.group(1)
        children.append((os.path.normpath(os.path.join(pkg_dir, rel.lstrip("/")) if "CARGO_MANIFEST_DIR" in m.group(0)
                                          else os.path.join(here, rel)), True, None))
    inner = re.search(r'^#!\[cfg\(\s*target_os\s*=\s*"(\w+)"\s*\)\]', text, re.M)
    return inner.group(1) if inner else None, children


def simple_commands(cmd: str) -> list[tuple[list[str], bool]]:
    """The simple commands of a shell command line, split at `&&`, `||`, `;`, `|`, newlines, parentheses and command
    substitutions outside quotes, each as (its words after any `VAR=value`, whether `!` negates it). The commands after
    a `cd` are left out: their paths are relative to another directory."""
    import shlex
    masked = QUOTED.sub(lambda m: "Q" * len(m.group(0)), cmd)
    out, start = [], 0
    for a, b in [m.span() for m in re.finditer(r"&&|\|\||\$\(|[;|\n()`]", masked)] + [(len(cmd), len(cmd))]:
        chunk, start = cmd[start:a].strip(), b
        try:
            words = shlex.split(chunk.removeprefix("!"))
        except ValueError:
            continue
        while words and (re.match(r"[A-Za-z_]\w*=", words[0]) or words[0] in ("{", "}")):
            words = words[1:]
        if words and words[0] == "cd":
            break
        if words:
            out.append((words, chunk.startswith("!")))
    return out


GREP_TAKES = {"--regexp", "--file", "--max-count", "--after-context", "--before-context", "--context", "--directories",
              "--devices", "--include", "--exclude", "--exclude-dir", "--label"}


def grep_args(words: list[str]) -> tuple[bool, list[str], list[str]]:
    """A grep command's words → (whether it recurses, its patterns, the paths it reads)."""
    recursive, patterns, given, positional, i = False, [], False, [], 1
    while i < len(words):
        w, i = words[i], i + 1
        if w == "--":
            positional += words[i:]
            break
        if w.startswith("--"):
            name, eq, value = w.partition("=")
            if name in GREP_TAKES and not eq:
                value, i = (words[i] if i < len(words) else ""), i + 1
            recursive |= name in ("--recursive", "--dereference-recursive")
            recursive |= (name, value) == ("--directories", "recurse")
            if name in ("--regexp", "--file"):
                given = True
                patterns.append(value)
        elif w.startswith("-") and len(w) > 1:
            for k, c in enumerate(w[1:], 2):
                recursive |= c in "rR"
                if c in "efmABCdD":  # takes a value: the rest of the word, or the next one
                    value, i = (w[k:], i) if w[k:] else ((words[i] if i < len(words) else ""), i + 1)
                    recursive |= (c, value) == ("d", "recurse")
                    if c in "ef":
                        given = True
                        patterns.append(value)
                    break
        else:
            positional.append(w)
    if not given and positional:
        patterns.append(positional.pop(0))
    return recursive, patterns, positional


def lint_paths(words: list[str], negated: bool) -> list[str]:
    """gap-de8fdc: grep over a directory without -r exits 2, so it can never pass; `! grep` over a missing path exits 2,
    which `!` turns into success, and `! test -e` of a missing path passes already, so neither can fail."""
    import glob

    def missing(p):
        return not (glob.glob(str(REPO / p)) if any(c in p for c in "*?[") else (REPO / p).exists())

    def judged(p):  # a path in the checkout: one with a variable, or outside it, depends on where it runs
        return "$" not in p and not os.path.isabs(p) and not os.path.normpath(p).startswith("..")

    prog, warns = os.path.basename(words[0]), []
    if prog in ("grep", "egrep", "fgrep"):
        recursive, _, paths = grep_args(words)
        for p in filter(judged, paths):
            if not recursive and (REPO / p).is_dir():
                warns.append(f"greps the directory {p} without -r, which exits 2, so it can never pass")
            elif negated and missing(p):
                warns.append(f"runs `! grep` over {p}, which does not exist: grep exits 2 on it and `!` turns that into "
                             f"success, so it checks nothing in {p}")
    elif prog in ("test", "["):
        args = [w for w in words[1:] if w != "]"]
        inner = args[:1] == ["!"]
        op, path = args[inner:] if len(args) == 2 + inner else ("", "")
        if negated != inner and op in ("-e", "-f", "-d", "-s", "-L") and judged(path) and missing(path):
            warns.append(f"`{'! ' if negated else ''}{' '.join(words)}` passes already: {path} does not exist")
    return warns


def lint_cargo_step(s: dict) -> list[str]:
    """gap-de8fdc: what makes one cargo test step check nothing: no filter; a filter that matches no test, with no guard
    that names it (a guard whose name starts with a prefix filter counts); --exact with a bare name; a test, or the place
    its guard greps, that the targets it selects (--lib, --bin, --test) do not compile; a test built only on another OS;
    and a `--test` target that does not exist, which makes cargo fail whatever is fixed."""
    if s["no_run"] or s["doc"] or s["manifest"] not in (None, "Cargo.toml", "chain/Cargo.toml"):
        return []
    step, pkgs, warns = f"`{s['text'][:90]}`", packages(), []
    if not s["filters"] and not (s["bins"] or s["tests"]):
        return [f"{step} runs the whole {', '.join(s['pkgs']) or 'workspace'} test suite, which passes while the bug "
                "is present"]
    dirs = [pkgs[p] for p in s["pkgs"] if p in pkgs] or (list(pkgs.values()) if s["workspace"] else [])
    guards = []  # (the test names a grep before the step waits for, the paths it greps)
    for words, negated in simple_commands(s["before"]):
        if not negated and os.path.basename(words[0]) in ("grep", "egrep", "fgrep"):
            _, patterns, paths = grep_args(words)
            guards.append(([n for p in patterns for n in re.findall(r"\bfn\s+(\w+)", p)], paths))
    for t in s["tests"]:
        guarded = re.search(rf"\btest -f \S*tests/{re.escape(t)}(?:\.rs|/main\.rs)", s["before"])
        if not guarded and not any(test_target_exists(d, t) for d in dirs):
            warns.append(f"{step} names test target {t}, which does not exist, so cargo fails; if the fix adds it, "
                         f"guard it with `test -f <crate>/tests/{t}.rs &&`")
    targets = (["lib"] if s["lib"] else []) + [f"bin:{b}" for b in s["bins"]] + [f"test:{t}" for t in s["tests"]]
    root = os.path.realpath(REPO)
    for f in s["filters"]:
        name = f.split("::")[-1]
        mine = [paths for names, paths in guards if any(n == name or n.startswith(name) for n in names)]
        exists = any(filter_matches(d, f, s["exact"]) for d in dirs)
        if not exists and not mine:
            warns.append(f"{step} names test `{f}`, which does not exist yet, and a cargo test filter that matches no "
                         f"test exits 0; guard it with `grep -rqw 'fn {name}' <crate>/ &&`")
        if s["exact"] and "::" not in f and not s["tests"]:
            warns.append(f"{step} runs `--exact {f}`, a bare name: --exact matches a test's whole path "
                         f"(`module::tests::{name}`), so it matches only a test at the root of an integration test target")
        for d in dirs:
            ct, files = crate_targets(str(d)), rust_files(str(d))
            sel = {fp: only for t in (targets or ct) for fp, only in ct.get(t, {}).items()}

            def matches_in(fs):
                return filter_matches(d, f, s["exact"], names_in([files[fp] for fp in fs if fp in files]))

            def elsewhere(fps):  # files all built only on another OS
                return fps and all(sel[fp] not in (None, THIS_OS) for fp in fps)

            for gp in {p for paths in mine for p in paths if "$" not in p}:
                full = os.path.normpath(os.path.join(root, gp))
                inside = [fp for fp in sel if fp == full or fp.startswith(full + os.sep)]
                if os.path.exists(full) and not inside:
                    warns.append(f"{step}: its guard greps {gp}, which {', '.join(targets) or d.name} does not compile, "
                                 "so the test it waits for would not run")
                elif elsewhere(inside):
                    warns.append(f"{step}: its guard greps {gp}, which is built only on {sel[inside[0]]}, so on "
                                 f"{THIS_OS} the step runs no test")
            if exists and targets and not matches_in(sel):
                where = ", ".join(t for t, fs in ct.items() if matches_in(fs)) or "no target"
                warns.append(f"{step} names `{f}`, whose test is compiled into {where}, not {', '.join(targets)}, so it "
                             "runs no test")
            having = [fp for fp in sel if any(name == t or (not s["exact"] and name in t) for t in files.get(fp, ((), ()))[0])]
            if elsewhere(having):
                warns.append(f"{step} names `{f}`, whose test is built only on {sel[having[0]]}, so on {THIS_OS} it "
                             "runs no test")
    return warns


def lint_verify(cmd: str) -> list[str]:
    """Patterns that make a verify command pass while the problem still exists, or never pass at all (work/README.md,
    "Verify commands"; gap-de8fdc)."""
    masked = QUOTED.sub(lambda m: "Q" * len(m.group(0)), cmd)
    warns = []
    if re.search(r"[(){}`<>'\"]|\b(?:if|then|fi|for|do|done|while|until|case|esac)\b", masked) and \
            subprocess.run(["bash", "-n", "-c", cmd], capture_output=True).returncode != 0:
        warns.append("is not valid shell (`bash -n` refuses it), so it can never pass")
    for part in split_and(cmd):
        if re.search(r"\|\s*head\b", part) and not re.search(r"\|\s*grep -q", part.split("| head")[-1]):
            warns.append("pipes into `head`, so it exits 0 whatever grep finds")
    if re.search(r"paperlint\.py\b[^|&;\n]*\s--report\b(?![^&;\n]*\|)", masked):
        warns.append("runs paperlint with --report, which exits 0 whatever it finds")
    warns += [w for words, negated in simple_commands(cmd) for w in lint_paths(words, negated)]
    for s in cargo_test_steps(cmd):
        warns += lint_cargo_step(s)
    return warns


# ---------------------------------------------------------------- git + drift

def git(*args: str) -> str:
    p = subprocess.run(["git", *args], cwd=REPO, capture_output=True, text=True)
    return p.stdout if p.returncode == 0 else ""


def git_ok(*args: str) -> bool:
    return subprocess.run(["git", *args], cwd=REPO, capture_output=True, text=True).returncode == 0


def head_rev() -> str:
    return git("rev-parse", "--short=9", "HEAD").strip()


def anchor_parts(a: str):
    """'path::symbol', 'path:line' or 'path' → (path, symbol); (None, None) for non-path anchors."""
    a = a.strip()
    m = re.match(r"^([A-Za-z0-9_.@/\-]+?)(?:::(.+)|:(\d+(?:-\d+)?))?$", a)
    if not m:
        return None, None
    path = m.group(1)
    if "/" not in path and not (REPO / path).exists():
        return None, None
    sym = m.group(2).split("::")[-1].split("(")[0].strip() if m.group(2) else None
    return path.rstrip("/") if path.endswith("/") else path, sym


def commit_log(since: str | None = None, names: bool = True):
    """[(sha, date, subject, body, [files])] newest first; one pass over git log (merges excluded: their
    commits appear individually)."""
    args = ["log", "--no-merges", "--date=short", "--format=%x1e%h%x1f%cd%x1f%s%x1f%b%x1f"] + (["--name-only"] if names else [])
    if since:
        args.append(f"--since={since}")
    out = []
    for rec in git(*args).split("\x1e")[1:]:
        f = rec.split("\x1f")
        if len(f) < 5:
            continue
        files = [x for x in f[4].splitlines() if x.strip()]
        out.append((f[0], f[1], f[2], f[3], files))
    return out


def _item_since(it) -> str:
    return str(it.get("last_verified") or it.get("created") or "1970-01-01")


def plan_closes():
    """{item id: [(plan path, task id, verdict or None, run_id or None)]} from plans/**/tasks.toml + Graph checkpoints."""
    out = defaultdict(list)
    plans = REPO / "plans"
    if not plans.exists():
        return out
    for tf in plans.rglob("tasks.toml"):
        if any(part.startswith(".") or part == "node_modules" for part in tf.parts):
            continue
        try:
            data = tomllib.loads(tf.read_text())
        except Exception:  # noqa: BLE001
            continue
        tasks = data.get("task") or data.get("tasks") or []
        if not any(t.get("closes") for t in tasks if isinstance(t, dict)):
            continue
        plan_id = (data.get("meta") or {}).get("plan") or tf.parent.name
        cp_file = REPO / ".roko" / "state" / "graph" / plan_id / "checkpoint.json"
        verdicts, run_id = {}, None
        if cp_file.exists():
            try:
                cp = json.loads(cp_file.read_text())
                run_id = cp.get("run_id")
                verdicts = ((cp.get("extensions") or {}).get("roko.gate.verdict@1") or {}).get("value", {}).get("verdicts", {})
            except Exception:  # noqa: BLE001
                pass
        for t in tasks:
            if not isinstance(t, dict):
                continue
            for iid in t.get("closes") or []:
                out[iid].append((str(tf.parent.relative_to(REPO)), t.get("id"), verdicts.get(t.get("id")), run_id))
    return out


def compute_drift(items, stale_days: int = STALE_DAYS, today: dt.date | None = None):
    """Per open item: why its recorded state may be out of date. Git and file reads only; runs no commands."""
    today = today or dt.date.today()
    opened = [i for i in items if i.get("status") in OPEN]
    if not opened:
        return {}
    horizon = min(str(i.get("created") or "1970-01-01") for i in opened)
    log = commit_log(since=horizon)
    by_file = defaultdict(list)
    for c in log:
        for f in c[4]:
            by_file[f].append(c)
    rev_sets = {}
    closes = plan_closes()
    text_cache = {}
    patch_cache = {}

    def patch_mentions(sha, path, symbols):
        """Does commit `sha`'s diff of `path` change a line (or hunk) that names one of `symbols`?"""
        if (sha, path) not in patch_cache:
            patch_cache[(sha, path)] = git("show", "--format=", "-U3", sha, "--", path)
        changed = [ln for ln in patch_cache[(sha, path)].splitlines()
                   if (ln[:1] in "+-" and not ln.startswith(("+++", "---"))) or ln.startswith("@@")]
        return any(re.search(r"\b" + re.escape(sym) + r"\b", ln) for ln in changed for sym in symbols)

    out = {}
    for it in opened:
        since = _item_since(it)
        rev = it.get("last_verified_rev")
        if rev and rev not in rev_sets:
            ok = git_ok("merge-base", "--is-ancestor", rev, "HEAD")
            rev_sets[rev] = {s[:7] for s in git("rev-list", f"{rev}..HEAD").split()} if ok else None

        def after_check(c):
            s = rev_sets.get(rev) if rev else None
            return (c[0][:7] in s) if s is not None else c[1] > since

        d = {"gone": [], "touched": [], "claimed": [], "mentioned": [], "plan_passed": [], "plan_other": [], "stale": False}
        # Per file: the symbols the item names there. A file anchored only by path or line is watched as a whole;
        # a file anchored by symbol counts as changed only when a commit's diff touches one of those symbols.
        symbols, whole = defaultdict(set), set()
        for a in it.get("anchors") or []:
            path, sym = anchor_parts(a)
            if path:
                (symbols[path].add(sym) if sym else whole.add(path))
        own = str(it["_path"].relative_to(REPO))
        for a in it.get("anchors") or []:
            path, sym = anchor_parts(a)
            if not path:
                continue
            p = REPO / path
            if not p.exists():
                d["gone"].append(a)
                continue
            if sym and p.is_file():
                if path not in text_cache:
                    try:
                        text_cache[path] = p.read_text(errors="replace")
                    except Exception:  # noqa: BLE001
                        text_cache[path] = ""
                if not re.search(r"\b" + re.escape(sym) + r"\b", text_cache[path]):
                    d["gone"].append(a)
            hits = by_file.get(path, []) if p.is_file() else [c for f, cs in by_file.items() if f.startswith(path + "/") for c in cs]
            for c in hits:
                if not after_check(c) or own in c[4] or (c[0], c[2]) in {(t[0], t[2]) for t in d["touched"]}:
                    continue
                if path not in whole and symbols.get(path) and not patch_mentions(c[0], path, symbols[path]):
                    continue
                d["touched"].append((c[0], c[1], c[2], path))
        created = str(it.get("created") or "1970-01-01")
        for c in log:
            msg = c[2] + "\n" + c[3]
            if it["id"] not in msg:
                continue
            closing = any(it["id"] in m.group(1) for m in CLOSE_RE.finditer(msg))
            if closing and c[1] >= created:
                d["claimed"].append((c[0], c[1], c[2]))
            elif after_check(c) and own not in c[4]:  # a commit that also edits the item already accounted for it
                d["mentioned"].append((c[0], c[1], c[2]))
        for plan, task, verdict, run_id in closes.get(it["id"], []):
            (d["plan_passed"] if verdict == "passed" else d["plan_other"]).append((plan, task, verdict, run_id))
        try:
            d["stale"] = (today - dt.date.fromisoformat(since)).days > stale_days
        except ValueError:
            d["stale"] = True
        d["touched"].sort(key=lambda t: t[1], reverse=True)
        if d["gone"] or d["touched"] or d["claimed"] or d["mentioned"] or d["plan_passed"] or d["stale"]:
            out[it["id"]] = d
    return out


def render_drift(root: Path, items, drift, head: str) -> list[str]:
    by_id = {i["id"]: i for i in items}
    link = lambda it: f"[{it['id']}]({it['_path'].relative_to(root)})"  # noqa: E731
    groups = {"likely": [], "gone": [], "touched": [], "mentioned": [], "stale": []}
    for iid, d in drift.items():
        if d["claimed"] or d["plan_passed"]:
            groups["likely"].append(iid)
        elif d["gone"]:
            groups["gone"].append(iid)
        elif d["touched"]:
            groups["touched"].append(iid)
        elif d["mentioned"]:
            groups["mentioned"].append(iid)
        elif d["stale"]:
            groups["stale"].append(iid)
    key = lambda iid: sev_key(by_id[iid])  # noqa: E731
    out = ["# Drift: open items to re-check", "", GEN_NOTE, "",
           f"At HEAD `{head}`: open items whose recorded state may be out of date. Re-check each one against the code, "
           "then close it (`tools/work.py close`) or refresh `last_verified`. `tools/work.py sync` closes the \"likely done\" "
           "ones whose closure is declared by a commit trailer or a passed plan task. Procedure: `work/README.md`, "
           "\"Keeping the graph current\".", ""]
    titles = [("likely", "Likely done: a commit or a passed plan task says it closes them"),
              ("gone", "Anchor gone: the code it points at no longer exists"),
              ("touched", "Code changed since the last check"),
              ("mentioned", "Mentioned in a commit since the last check"),
              ("stale", f"Not checked for more than {STALE_DAYS} days")]
    for g, title in titles:
        ids = sorted(groups[g], key=key)
        out += [f"## {title} ({len(ids)})", ""]
        for iid in ids:
            it, d = by_id[iid], drift[iid]
            why = []
            why += [f"{c[0]} says it closes it" for c in d["claimed"][:2]]
            why += [f"plan task `{p}#{t}` passed" for p, t, _, _ in d["plan_passed"][:2]]
            why += [f"`{a}` not found" for a in d["gone"][:2]]
            if d["touched"] and g in ("touched", "gone", "likely"):
                shas = []
                for t in d["touched"]:
                    if t[0] not in shas:
                        shas.append(t[0])
                why.append(f"{len(shas)} commit(s) touched its anchors since {it.get('last_verified_rev') or it.get('last_verified')}"
                           f" (latest {d['touched'][0][0]} {d['touched'][0][2][:60]!r})")
            if d["mentioned"] and g == "mentioned":
                why.append(f"mentioned in {', '.join(c[0] for c in d['mentioned'][:3])}")
            if g == "stale":
                why.append(f"last checked {it.get('last_verified') or 'never'}")
            out.append(f"- **{it['severity'].upper()}** {link(it)} {it['title']} — {'; '.join(why)}")
        out += ["- none", ""] if not ids else [""]
    return out


def drift_summary(drift) -> str:
    c = Counter()
    for d in drift.values():
        if d["claimed"] or d["plan_passed"]:
            c["likely done"] += 1
        elif d["gone"]:
            c["anchor gone"] += 1
        elif d["touched"]:
            c["changed since checked"] += 1
        elif d["mentioned"]:
            c["mentioned in commits"] += 1
        elif d["stale"]:
            c["stale"] += 1
    order = ["likely done", "anchor gone", "changed since checked", "mentioned in commits", "stale"]
    return " · ".join(f"{c[k]} {k}" for k in order if c[k])


# ---------------------------------------------------------------- claims + picking work

CLAIM_TTL_HOURS = 24  # an unsized claim's TTL
SIZE_TTL_HOURS = {"S": 8, "M": 24, "L": 72}
SIZES = ["S", "M", "L"]


def main_root() -> Path:
    """The main worktree (claims are shared by every worktree of the repo, so they live there)."""
    common = subprocess.run(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=REPO,
                            capture_output=True, text=True).stdout.strip()
    return Path(common).parent if common else REPO


def claims_dir() -> Path:
    return main_root() / ".roko" / "work-claims"


def claim_ttl_hours(c) -> int:
    """How long a claim lives after it was made or last renewed: by the size it was claimed at (gap-823dce)."""
    return SIZE_TTL_HOURS.get(c.get("size"), CLAIM_TTL_HOURS)


def load_claims(ttl_hours: int | None = None):
    """{id: claim dict with 'age_h', 'ttl_h' and 'stale'} from .roko/work-claims/*.json. Age counts from the last
    renewal (`renewed_at`, else `at`). A claim is stale once older than its size's TTL, or than `ttl_hours` when
    given. Claim files written before sizes and renewals existed load as unsized, unrenewed claims."""
    out = {}
    d = claims_dir()
    for f in sorted(d.glob("*.json")) if d.exists() else []:
        try:
            c = json.loads(f.read_text())
            since = c.get("renewed_at") or c["at"]
            age = (time.time() - dt.datetime.fromisoformat(since).timestamp()) / 3600
        except Exception:  # noqa: BLE001
            continue
        c["age_h"] = round(age, 1)
        c["ttl_h"] = ttl_hours if ttl_hours is not None else claim_ttl_hours(c)
        c["stale"] = age > c["ttl_h"]
        out[c["id"]] = c
    return out


@contextlib.contextmanager
def claims_lock():
    """Hold the exclusive lock on the claims directory (.roko/work-claims/.lock): claim, release and close take it,
    so two sessions cannot claim overlapping items in the same moment."""
    d = claims_dir()
    d.mkdir(parents=True, exist_ok=True)
    with open(d / ".lock", "a") as fh:
        fcntl.flock(fh, fcntl.LOCK_EX)
        try:
            yield
        finally:
            fcntl.flock(fh, fcntl.LOCK_UN)


# ---------------------------------------------------------------- writing files (DUR-08)
# Several sessions change one checkout's item files at once: a worker's close, the commit hook's sync, a sweep's
# apply-verdicts. Every command that changes items or the views holds the checkout's item lock across its reads and
# writes (`items_lock`), so neither overwrites the other's change, and every file is replaced whole
# (`atomic_write_text`), so a reader in another session, or a kill mid-write, sees the old file or the new one. A
# move rewrites the item in place and then renames it into its new folder, so the item is always in one folder.

# Depth of the item locks this process holds, by lock file: the lock is re-entrant (sync closes through close_item,
# which takes it too), and the commit hook's sync takes the lock of the checkout the commit happened in.
_ITEMS_LOCKS: dict[Path, int] = {}


@contextlib.contextmanager
def items_lock():
    """Hold this checkout's item lock (.roko/work.lock) for one read-modify-write of its items and views. It is taken
    before the claims lock, never while holding it."""
    path = REPO / ".roko" / "work.lock"
    if _ITEMS_LOCKS.get(path):
        _ITEMS_LOCKS[path] += 1
        try:
            yield
        finally:
            _ITEMS_LOCKS[path] -= 1
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "a") as fh:
        fcntl.flock(fh, fcntl.LOCK_EX)
        _ITEMS_LOCKS[path] = 1
        try:
            yield
        finally:
            _ITEMS_LOCKS.pop(path, None)
            fcntl.flock(fh, fcntl.LOCK_UN)


def holds_items_lock(fn):
    """Run `fn` under `items_lock`."""
    @functools.wraps(fn)
    def locked(*args, **kwargs):
        with items_lock():
            return fn(*args, **kwargs)
    return locked


def sync_fd(fd: int) -> None:
    """Flush `fd`'s data to the disk: F_FULLFSYNC where the platform has it (macOS, where a plain fsync leaves the
    data in the drive's cache), else fsync."""
    if hasattr(fcntl, "F_FULLFSYNC"):
        try:
            fcntl.fcntl(fd, fcntl.F_FULLFSYNC)
            return
        except OSError:
            pass
    os.fsync(fd)


def sync_dir(directory: Path) -> None:
    """Sync `directory`, so the files created and renamed in it survive a power loss."""
    fd = os.open(directory, os.O_RDONLY)
    try:
        sync_fd(fd)
    finally:
        os.close(fd)


def atomic_write_text(path: Path, text: str) -> None:
    """Replace `path` with `text` whole: a unique staging file beside it, written and synced, renamed over it, then
    the directory synced. The file keeps its mode; a new one gets the mode a plain write would give it."""
    path = Path(path)
    for n in range(64):
        staging = path.with_name(f".{path.name}.tmp.{os.getpid()}.{n}")
        try:
            fd = os.open(staging, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o666)
            break
        except FileExistsError:
            continue
    else:
        raise FileExistsError(f"no free staging name beside {path}")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(text)
            fh.flush()
            sync_fd(fh.fileno())
        with contextlib.suppress(FileNotFoundError):
            os.chmod(staging, path.stat().st_mode & 0o7777)
        os.replace(staging, path)
    except BaseException:
        with contextlib.suppress(FileNotFoundError):
            os.unlink(staging)
        raise
    sync_dir(path.parent)


def write_claim(path: Path, rec: dict) -> None:
    atomic_write_text(path, json.dumps(rec, indent=1) + "\n")


def claim_conflicts(it, items_by_id, live, branch, worktrees) -> list[str]:
    """Why `it` cannot be claimed now: its files overlap a live claim or a file another worktree is changing, or a
    dependency is still open. A claim on the same branch is no conflict (one worker does them in turn), and neither
    is that branch's own worktree or a dependency claimed on it."""
    why = []
    fp = footprint(it)
    for iid, c in sorted(live.items()):
        other = items_by_id.get(iid)
        if (iid != it["id"] and other and other.get("status") in OPEN and not (branch and c.get("branch") == branch)
                and fp and overlaps(fp, footprint(other))):
            why.append(f"its files overlap {iid}, claimed by {c.get('by')}")
    for f, label in sorted(worktrees.items()):
        if fp and overlaps(fp, {f}) and not (branch and label.endswith(f"({branch})")):
            why.append(f"{f} is being changed in worktree {label}")
            break
    for dep in (it.get("links") or {}).get("depends_on", []) or []:
        d = items_by_id.get(dep)
        if d and d.get("status") in OPEN and not (branch and live.get(dep, {}).get("branch") == branch):
            why.append(f"it depends on {dep}, which is still open")
    return why


def prune_claims():
    """Drop claims whose item is no longer open in the main checkout (it was merged closed, or parked)."""
    d = claims_dir()
    if not d.exists():
        return []
    main = main_root()
    gone = []
    for f in d.glob("*.json"):
        iid = f.stem
        hits = [p for root in ("work", ".roko/work-local") for sub in ITEM_DIRS for p in (main / root / sub).glob(f"{iid}-*.md")]
        try:
            status = tomllib.loads(re.match(r"\+\+\+\n(.*?)\n\+\+\+", hits[0].read_text(), re.S).group(1)).get("status") if hits else None
        except Exception:  # noqa: BLE001
            continue
        if status not in OPEN:
            f.unlink()
            gone.append(iid)
    return gone


def footprint(it) -> set[str]:
    """Files (or directories) an item's anchors point at: two items with overlapping footprints conflict."""
    return {p for p, _ in (anchor_parts(a) for a in it.get("anchors") or []) if p}


def overlaps(a: set[str], b: set[str]) -> bool:
    return any(x == y or x.startswith(y + "/") or y.startswith(x + "/") for x in a for y in b)


def goal_order():
    return {g["key"]: n for n, g in enumerate(load_goals())}


def pick_key(it, order, milestones=()):
    """Goal, then milestone (in work/lanes.toml's order; none last), then rank and severity."""
    ms = it.get("milestone")
    return (order.get(it.get("goal"), len(order)), milestones.index(ms) if ms in milestones else len(milestones)) + now_key(it)


def parse_mix(text: str) -> dict[str, int]:
    """"rust-hot=1,rust-cold=2" → {"rust-hot": 1, "rust-cold": 2}."""
    mix = {}
    for part in filter(None, (p.strip() for p in text.split(","))):
        lane, _, n = part.partition("=")
        if not n.strip().isdigit():
            raise ValueError(f"bad --mix entry {part!r}: use lane=count")
        mix[lane.strip()] = int(n)
    return mix


WORKTREE_SKIP = re.compile(r"^work/|(?:^|/)(?:target|node_modules)(?:/|$)")

# How long one worktree's `git status` may take (bug-54880c): after the 2026-10-26 reboot, git blocked for minutes on
# a stale fsmonitor socket in other sessions' worktrees, and every `next` and `claim` waited for it.
WORKTREE_STATUS_TIMEOUT_S = float(os.environ.get("WORK_GIT_STATUS_TIMEOUT_S") or 10)
# `next` asks the worktrees about the files of this many candidates at a time, or of 4 × --n when that is more
# (PERF-01): each path in a pathspec slows every worktree's git status down (all ~400 candidate paths at once cost more
# than no pathspec), and each further round costs a git call per worktree again.
SCAN_AHEAD = 16


def scan_git(path: Path, *args: str, timeout: float | None = None, **kw) -> subprocess.CompletedProcess:
    """Run git in the worktree at `path`, read-only: it takes none of its optional locks, so it writes no index, and
    asks no fsmonitor daemon, and it reads every pathspec as a literal path. A stuck git is killed after `timeout`
    seconds (default WORKTREE_STATUS_TIMEOUT_S), raising TimeoutExpired."""
    return subprocess.run(["git", "--no-optional-locks", "-c", "core.fsmonitor=false", "-C", str(path), *args],
                          env={**os.environ, "GIT_LITERAL_PATHSPECS": "1"}, text=True,
                          timeout=WORKTREE_STATUS_TIMEOUT_S if timeout is None else timeout, **kw)


def worktree_status(path: Path, timeout: float | None = None, pathspec: list | None = None) -> list[str] | None:
    """The changed and untracked files of the worktree at `path` (those `pathspec` matches, when given) as `git
    status --porcelain` writes them, "XY path" with X the index's letter, or None when git does not answer in time."""
    if pathspec is not None and not pathspec:
        return []  # git would take no pathspec for every file
    try:
        status = scan_git(path, "status", "--porcelain", "-z", "--no-renames", *(["--", *pathspec] if pathspec else []),
                          timeout=timeout, capture_output=True).stdout
    except subprocess.TimeoutExpired:
        return None
    return [e for e in status.split("\0") if len(e) > 3]


def path_dirs(path: str) -> tuple[list[str], bool]:
    """The directories above `path` that git can be asked about, shallowest first, and whether `path` itself can be.
    Git names only paths inside the repo with no empty, `.` or `..` part, so for `../x` or `a/../b` only the
    directories before such a part can be an entry that `overlaps()` matches, and git refuses `../x` outright."""
    parts = path.split("/")
    ok = next((i for i, part in enumerate(parts) if part in ("", ".", "..")), len(parts))
    return ["/".join(parts[:k]) for k in range(1, min(ok, len(parts) - 1) + 1)], ok == len(parts)


def dir_or_absent(path: Path) -> bool:
    """Whether a directory, or nothing, is at `path` (not following a symlink: git reads one as a file)."""
    return not os.path.lexists(path) or (os.path.isdir(path) and not os.path.islink(path))


def scan_pathspec(paths, plain, head) -> list[str]:
    """The pathspec with which a worktree's `git status` names, at, under and above each of `paths`, what a full
    status names there. A plain directory (`plain`) is never an entry, and git walks through it alike with a pathspec
    or without. Any other directory above a path can be an entry itself (`newdir/` for an untracked directory) or
    change the walk: given a path below an untracked directory, git looks inside and names only what matches, so a
    path not created yet would look free. So the shallowest such directory takes the path's place, whole. A path git
    cannot be asked about (`path_dirs`) is asked about through the deepest directory above it that git can, and an
    item the worktree's HEAD has nothing at (`head`) gives way to its directory, so that each item holds a file from
    HEAD for worktree_files to see deleted. An item inside another is left out."""
    spec = set()
    for p in paths:
        dirs, whole = path_dirs(p)
        top = next((d for d in dirs if d not in plain), p if whole else (dirs[-1] if dirs else None))
        if top and top not in head and "/" in top:
            top = top.rsplit("/", 1)[0]
        if top:
            spec.add(top)
    return sorted(s for s in spec if not any(s.startswith(o + "/") for o in spec))


def worktree_files(path: Path, paths=None, head=None) -> list[str] | None:
    """What a full `git status` of the worktree at `path` names at, under or above one of `paths` (everything when
    `paths` is None), or None when git does not answer in time. `head` holds the type, in the worktree's HEAD, of each
    of `paths` and the directories above them (head_paths). A directory is plain where HEAD has a tree and the disk a
    directory or nothing, unless the index has dropped every file in it, and then each HEAD file under it is a staged
    deletion: so a staged deletion in the answer sends the worktree a full status, slower but never different."""
    if paths is None:
        entries = worktree_status(path)
    else:
        head = head or {}
        dirs = {d for p in paths for d in path_dirs(p)[0]}
        plain = {d for d in dirs if head.get(d) == "tree" and dir_or_absent(path / d)}
        entries = worktree_status(path, pathspec=scan_pathspec(paths, plain, head))
        if entries and any(e.startswith("D") for e in entries):
            entries = worktree_status(path)
    return None if entries is None else [e[3:].rstrip("/") for e in entries]


def head_paths(commits, paths) -> dict[str, dict[str, str]]:
    """{commit: {path: "tree", "blob" or "commit"}} for those of `paths` in each commit, from one `git cat-file
    --batch-check` in this checkout (the worktrees share its object store). A path git does not answer about counts
    as absent, which only widens a pathspec."""
    pairs = [(c, p) for c in sorted(commits) for p in paths]
    out = subprocess.run(["git", "cat-file", "--batch-check=%(objecttype)", "--buffer"], cwd=REPO, capture_output=True,
                         text=True, input="".join(f"{c}:{p}\n" for c, p in pairs)).stdout.splitlines()
    found = defaultdict(dict)
    for (c, p), kind in zip(pairs, out):
        if kind in ("tree", "blob", "commit"):
            found[c][p] = kind
    return found


class WorktreeScan:
    """The files the repo's other worktrees are changing (gap-d1f787), as {path: "<worktree> (<branch>)"}: each
    worktree's commits since its merge-base with this checkout's HEAD, plus its uncommitted and untracked files. The
    main checkout's commits are the trunk, so only its uncommitted files count. Files under work/ (items and views)
    and build output are left out. Read-only: git diff and cat-file here, git status in each worktree, several
    worktrees at a time.

    A full status of every worktree cost 11 of a claim's 12 s (PERF-01), so `changes(paths)` asks each worktree only
    about the paths its caller will test, and keeps what it found; the caller may ask about more later (`covers`).
    For every path asked about, the files at, under or above it are the full scan's (`changes()`), with the same
    labels in the same order, which is all `overlaps()` and the callers read (worktree_files).

    A worktree whose git does not answer within WORKTREE_STATUS_TIMEOUT_S (bug-54880c) still counts its commits, but
    its uncommitted files are unknown, not clean: it is named on stderr, its label is appended to `unknown`, and it is
    not asked again."""

    def __init__(self, unknown: list | None = None):
        me, main, self.head = REPO.resolve(), main_root().resolve(), git("rev-parse", "HEAD").strip()
        # One call finds the branches with commits this checkout lacks; only their worktrees need a diff.
        unmerged = set(git("for-each-ref", f"--no-merged={self.head}", "--format=%(refname)",
                           "refs/heads").split()) if self.head else set()
        self.worktrees = []  # (path, label, HEAD, whether its commits since the merge-base count)
        for block in git("worktree", "list", "--porcelain").strip().split("\n\n"):
            w = dict(ln.partition(" ")[::2] for ln in block.splitlines())
            path = Path(w.get("worktree") or "")
            if not w.get("worktree") or not path.is_dir() or path.resolve() == me:
                continue
            label = f"{path.name} ({w.get('branch', '').removeprefix('refs/heads/') or 'detached'})"
            ahead = bool(path.resolve() != main and self.head and w.get("HEAD")
                         and (w.get("branch") in unmerged or "detached" in w))
            self.worktrees.append((path, label, w.get("HEAD"), ahead))
        self.unknown, self.found, self.lost = unknown, [set() for _ in self.worktrees], set()
        self.asked, self.everything, self.busy = set(), False, None

    def covers(self, paths) -> bool:
        """Whether every worktree has been asked about all of `paths`."""
        return self.everything or set(paths) <= self.asked

    def changes(self, paths=None) -> dict[str, str]:
        """Ask each worktree about those of `paths` it has not been asked about (about everything when None; the first
        call also reads the branches' commits), and return every file found so far."""
        from concurrent.futures import ThreadPoolExecutor

        if self.busy is not None and (self.everything or (paths is not None and self.covers(paths))):
            return self.busy
        new = None if paths is None else sorted(set(paths) - self.asked)
        first = self.busy is None
        # What each worktree's HEAD has at the new paths and the directories above them (what git can be asked about).
        known = set()
        for p in new or ():
            dirs, whole = path_dirs(p)
            known.update(dirs, [p] if whole else [])
        heads = head_paths({h for _, _, h, _ in self.worktrees if h}, sorted(known)) if known else {}

        def scan(k):
            path, _, head, ahead = self.worktrees[k]
            # Its commits since the merge-base, read once.
            files = git("diff", "--name-only", f"{self.head}...{head}").splitlines() if first and ahead else []
            return files, [] if k in self.lost else worktree_files(path, new, heads.get(head, {}))

        with ThreadPoolExecutor(max_workers=16) as pool:
            scanned = list(pool.map(scan, range(len(self.worktrees))))
        for k, (files, status) in enumerate(scanned):
            path, label, _, _ = self.worktrees[k]
            if status is None:
                self.lost.add(k)
                print(f"worktree {label} at {path}: unknown (git status timed out after "
                      f"{WORKTREE_STATUS_TIMEOUT_S:g}s); its uncommitted files are not checked", file=sys.stderr)
                if self.unknown is not None:
                    self.unknown.append(label)
            self.found[k].update(f for f in [*files, *(status or ())] if f and not WORKTREE_SKIP.search(f))
        self.everything = self.everything or paths is None
        self.asked.update(new or ())
        self.busy = {}
        for (_, label, _, _), files in zip(self.worktrees, self.found):
            for f in sorted(files):
                self.busy.setdefault(f, label)
        return self.busy


def worktree_changes(unknown: list | None = None, paths=None) -> dict[str, str]:
    """WorktreeScan(unknown).changes(paths): every file the other worktrees are changing, or, when `paths` is given,
    at least those at, under or above one of them ({} without asking git when `paths` is empty)."""
    return WorktreeScan(unknown).changes(paths) if paths is None or paths else {}


def pick_next(items, n: int = 1, goal: str | None = None, max_size: str | None = None, claims=None, worktrees=None,
              details: list | None = None, lane: str | None = None, mix: dict | None = None, among=None):
    """Top-priority open items that a worker can start now, pairwise free of file conflicts.

    Skips: claimed items (live claims), items on hold, unverified items, decisions/questions (they need a human), items whose
    depends_on are still open, items larger than max_size, items whose footprint overlaps a claimed item or an
    item already picked, and items anchored on a file another worktree is changing (`worktrees`, as from
    worktree_changes(); {} turns it off, and when it is None a WorktreeScan asks the worktrees about the candidates'
    files as the loop reaches them, a batch at a time: SCAN_AHEAD). Returns (picked, skipped_reasons); `details`,
    when given, receives one dict per item skipped for a worktree.

    `lane` picks only that lane, and `mix` ({lane: quota}) fills each lane's quota in priority order. In both, a lane
    takes no more than its `max` in work/lanes.toml, nor its pool more than the pool's cap, counting live claims.
    `among` (a set of ids) limits the candidates; dependencies are still judged on all of `items`."""
    claims = load_claims() if claims is None else claims
    scan, worktrees = (WorktreeScan(), {}) if worktrees is None else (None, worktrees)
    by_id = {i["id"]: i for i in items}
    # A claim on an item that has since closed holds nothing back (next no longer prunes it; `claims --prune` does).
    live = {k: c for k, c in claims.items() if not c["stale"] and by_id.get(k, {}).get("status") in OPEN}
    busy = set().union(*(footprint(by_id[k]) for k in live if k in by_id)) if live else set()
    order = goal_order()
    lanes = load_lanes()
    quota = mix or ({lane: n} if lane else None)
    if quota:
        n = sum(quota.values())
        conf, pools = lanes.get("lane") or {}, lanes.get("pools") or {}
        pool_of = lambda key: (conf.get(key) or {}).get("pool")  # noqa: E731
        taken = Counter(item_lane(by_id[k]) for k in live if k in by_id)  # live claims count against the caps
        taken_pool = Counter(pool_of(item_lane(by_id[k])) for k in live if k in by_id)
    cands = [i for i in items if i.get("status") == "open" and i.get("triage") == "verified" and not i.get("hold")
             and i.get("kind") not in ("decision", "question") and i["id"] not in live
             and (goal is None or i.get("goal") == goal) and (quota is None or item_lane(i) in quota)
             and (among is None or i["id"] in among)]
    picked, skipped = [], Counter()
    ranked = sorted(cands, key=lambda i: pick_key(i, order, tuple(lanes.get("milestones") or ())))
    for pos, it in enumerate(ranked):
        if len(picked) >= n:
            break
        if quota:
            key = item_lane(it)
            cap, pool = (conf.get(key) or {}).get("max"), pool_of(key)
            if sum(1 for p in picked if item_lane(p) == key) >= quota[key]:
                continue  # this lane's quota is filled; keep looking for the others
            if cap is not None and taken[key] >= cap:
                skipped[f"lane {key} is at its cap of {cap}"] += 1
                continue
            if pool and taken_pool[pool] >= pools.get(pool, 10**6):
                skipped[f"pool {pool} is at its cap of {pools.get(pool)}"] += 1
                continue
        deps = [d for d in (it.get("links") or {}).get("depends_on", []) or [] if by_id.get(d, {}).get("status") in OPEN]
        if deps:
            skipped["waits on an open dependency"] += 1
            continue
        if max_size and it.get("size") in SIZES and SIZES.index(it["size"]) > SIZES.index(max_size):
            skipped[f"larger than {max_size}"] += 1
            continue
        fp = footprint(it)
        if fp and overlaps(fp, busy):
            skipped["touches files of a claimed or already-picked item"] += 1
            continue
        if scan and fp and not scan.covers(fp):
            worktrees = scan.changes(set().union(*map(footprint, ranked[pos:pos + max(SCAN_AHEAD, 4 * n)])))
        hit = next((f for f in worktrees if overlaps(fp, {f})), None) if fp else None
        if hit:
            skipped[f"touches files changed in worktree {worktrees[hit]}"] += 1
            if details is not None:
                wt, _, branch = worktrees[hit].partition(" (")
                details.append({"id": it["id"], "file": hit, "worktree": wt, "branch": branch.rstrip(")")})
            continue
        picked.append(it)
        busy |= fp
        if quota:
            taken[item_lane(it)] += 1
            taken_pool[pool_of(item_lane(it))] += 1
    return picked, skipped


def cmd_next(a):
    items = load("work", open_only=True)[0]  # read-only: `claims --prune` is the one place that drops claims
    details = []
    try:
        mix = parse_mix(a.mix) if a.mix else None
    except ValueError as e:
        sys.exit(str(e))
    picked, skipped = pick_next(items, a.n, a.goal, a.max_size, worktrees={} if a.ignore_worktrees else None,
                                details=details, lane=a.lane, mix=mix)
    if a.json:
        rows = [{"id": i["id"], "title": i["title"], "goal": i.get("goal"), "lane": i.get("lane"), "severity": i["severity"], "size": i.get("size"),
                 "path": str(i["_path"].relative_to(REPO)), "anchors": i.get("anchors") or [],
                 "verify": [v.get("command") for v in i.get("verify") or []]} for i in picked]
        json.dump(rows, sys.stdout, indent=1)
        print()
        if details:  # stdout stays the list of picks; why items were held back goes to stderr
            print(json.dumps({"skipped_for_worktrees": details}), file=sys.stderr)
        return
    goals = {g["key"]: g["title"] for g in load_goals()}
    for i in picked:
        fp = footprint(i)
        print(f"{i['id']}  [{i['severity']}{'/' + i['size'] if i.get('size') else ''}] {i['title']}")
        print(f"    goal: {goals.get(i.get('goal'), 'later (no goal)')} · file: {i['_path'].relative_to(REPO)}"
              + ("" if fp else " · footprint unknown (no path anchors): check for conflicts by hand"))
    if not picked:
        print("nothing available")
    if skipped:
        print("skipped: " + ", ".join(f"{v} {k}" for k, v in skipped.items()))


def cmd_claim(a):
    idx = index(open_only=True)  # only an open item can be claimed, conflict or be waited on
    d = claims_dir()
    session = session_name(a.session, a.by)
    # The worktree scan runs before the claims lock, which every claim, renewal and release waits for (PERF-02). The
    # lock never kept the scan's answer current: a worktree may start changing a file the moment its git status ends.
    # What the lock guards, that no two live claims overlap, is checked under it against the claims as they are then.
    unchecked = []  # worktrees whose git status timed out (bug-54880c): their uncommitted files are unknown
    worktrees = {} if a.renew or a.ignore_worktrees else worktree_changes(
        unchecked, set().union(*(footprint(idx[i]) for i in a.ids if i in idx)))
    with claims_lock():
        claims = load_claims()
        if a.renew:
            renew_claims(a, claims, session)
            return
        live = {k: c for k, c in claims.items() if not c["stale"]}
        refused = []  # every claimable item is claimed; the refused ones are listed at the end
        for iid in a.ids:
            it = idx.get(iid)
            if it is None or it.get("status") not in OPEN:
                refused.append(f"{iid}: not found or not open")
                continue
            if iid in live and not a.force:
                c = live[iid]
                refused.append(f"{iid}: already claimed by {c.get('by')} {c['age_h']}h ago (use --force to take over a claim you know is dead)")
                continue
            why = claim_conflicts(it, idx, live, a.branch, worktrees)
            if why and not a.force:
                refused.append(f"{iid}: not claimed: {'; '.join(why)} (use --force to claim it anyway)")
                continue
            overrode = why + ([f"the live claim of {live[iid].get('by')}"] if iid in live else [])
            if overrode:
                print(f"{iid}: --force overrides: {'; '.join(overrode)}", file=sys.stderr)
            now = dt.datetime.now().astimezone()
            size = a.size or it.get("size")
            rec = {"id": iid, "by": a.by, "at": now.isoformat(timespec="seconds"), "claimed_at": utc_ts(now),
                   "branch": a.branch, "worktree": a.worktree, "title": it["title"], "session": session,
                   "executor": a.executor, "via": a.via, "size": size}
            f = d / f"{iid}.json"
            try:
                fd = os.open(f, os.O_WRONLY | os.O_CREAT | (0 if a.force else os.O_EXCL), 0o644)
            except FileExistsError:
                refused.append(f"{iid}: claimed by someone else a moment ago")
                continue
            with os.fdopen(fd, "w") as fh:
                fh.write(json.dumps(rec, indent=1) + "\n")
            live[iid] = rec  # the rest of this command's items see it
            log_event("claim", iid, session=session, executor=a.executor, via=a.via, branch=a.branch, by=a.by,
                      size=size, claimed_at=rec["claimed_at"], force=True if a.force else None)
            print(f"claimed {iid} for {a.by} ({size or 'unsized'}: live for {claim_ttl_hours(rec)} h unless renewed)")
            if unchecked:
                print(f"{iid}: its files were not checked against {len(unchecked)} worktree(s) whose git status timed "
                      f"out: {', '.join(unchecked)}", file=sys.stderr)
    if refused:
        sys.exit("\n".join(refused))


def renew_claims(a, claims, session):
    """`claim --renew`: the claimant restarts its claims' clocks. A renewal is not a new attempt."""
    for iid in a.ids:
        c = claims.get(iid)
        if c is None:
            sys.exit(f"{iid}: no claim to renew")
        if c.get("by") != a.by:
            sys.exit(f"{iid}: claimed by {c.get('by')}; only the claimant renews a claim")
        rec = {k: v for k, v in c.items() if k not in ("age_h", "ttl_h", "stale")}
        rec["renewed_at"] = utc_ts()
        write_claim(claims_dir() / f"{iid}.json", rec)
        log_event("claim", iid, session=session, executor=c.get("executor"), via=c.get("via"), branch=c.get("branch"),
                  by=a.by, size=c.get("size"), claimed_at=c.get("claimed_at"), renew=True)
        print(f"renewed {iid}: live for {claim_ttl_hours(rec)} h")


def cmd_release(a):
    with claims_lock():
        claims = load_claims()
        for iid in a.ids:
            f = claims_dir() / f"{iid}.json"
            if f.exists():
                c = claims.get(iid) or {}
                # Logged before the claim goes: the event keeps what the claim knew.
                log_event("release", iid, session=session_name(a.session, c.get("session"), c.get("by")),
                          executor=c.get("executor"), via=c.get("via"), branch=c.get("branch"), by=c.get("by"),
                          reason=a.reason, size=c.get("size"), claimed_at=c.get("claimed_at"))
                f.unlink()
                print(f"released {iid}")
            else:
                print(f"{iid}: no claim")


def cmd_claims(a):
    if a.prune:
        with claims_lock():
            for iid in prune_claims():
                print(f"pruned {iid} (closed)")
    claims = load_claims()
    if not claims:
        print("no claims")
    for iid, c in sorted(claims.items(), key=lambda kv: kv[1]["at"]):
        where = " · ".join(x for x in (c.get("branch"), c.get("worktree")) if x)
        clock = f"{c['age_h']}h since {'renewed' if c.get('renewed_at') else 'claimed'}"
        left = c["ttl_h"] - c["age_h"]
        life = f"expired {-left:.1f}h ago" if c["stale"] else f"{left:.1f}h left"
        print(f"{'STALE ' if c['stale'] else ''}{iid} by {c.get('by')} · {c.get('size') or 'unsized'}, {clock}, {life}"
              f"{(' · ' + where) if where else ''} — {c.get('title', '')}")


# ---------------------------------------------------------------- event log (work/telemetry/; not for workers)
#
# One append-only file per session, work/telemetry/events/<session>.jsonl in the main checkout, one
# roko.work_event/1 object per line. Only that session writes its file, so sessions never conflict. A worker in a
# linked worktree logs nothing (W12: workers never write events or see metrics), and no view reads the log.

EVENT_SCHEMA = "roko.work_event/1"
EVENTS = ("claim", "release", "closed", "merged", "post-verify", "escape", "intervention", "lane-start")
EVENT_SOURCES = ("live", "harvest", "reconciled", "backfill")
EVENT_FIELDS = ("schema", "ts", "event", "item", "executor", "via", "session", "branch", "concurrency", "source")
EXECUTORS = ("claude-agent", "claude-session", "roko-plan", "human")
VIAS = ("work-batch", "work-next", "manual", "roko-plan")
RELEASE_REASONS = ("verify-fail", "blocked", "decision-needed", "conflict", "timeout", "session-limit")
# Closures that sync reconciles from a commit with no claim have no known executor; a backfilled sweep or triage
# closure checked an item rather than implementing it.
CLOSED_EXECUTORS = EXECUTORS + ("unknown", "verification-only")
TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")


def utc_ts(when: dt.datetime | None = None) -> str:
    """An ISO 8601 UTC timestamp to the second, such as 2026-09-30T08:15:00Z."""
    when = when or dt.datetime.now(dt.timezone.utc)
    return when.astimezone(dt.timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z")


def events_dir() -> Path:
    return main_root() / "work" / "telemetry" / "events"


def in_main_checkout() -> bool:
    return REPO.resolve() == main_root().resolve()


def session_name(explicit=None, *fallbacks) -> str:
    """The session a command logs under: --session, else $WORK_SESSION, else the first fallback given (such as
    --by), as a slug. It names the session's events file."""
    raw = explicit or os.environ.get("WORK_SESSION") or next((f for f in fallbacks if f), None) or "unnamed"
    return re.sub(r"[^a-z0-9]+", "-", str(raw).lower()).strip("-")[:60] or "unnamed"


def event_row(event: str, item, *, session: str, ts=None, executor=None, via=None, branch=None, concurrency=None,
              source="live", **fields) -> dict:
    """One roko.work_event/1 row: the common fields, always present (null when unknown), then the event's own."""
    row = {"schema": EVENT_SCHEMA, "ts": ts or utc_ts(), "event": event, "item": item, "executor": executor,
           "via": via, "session": session, "branch": branch, "concurrency": concurrency, "source": source}
    row.update({k: v for k, v in fields.items() if v is not None})
    return row


def check_event(row) -> list[str]:
    """Why `row` is not a valid roko.work_event/1 event; empty when it is."""
    errs = [f"missing {k}" for k in EVENT_FIELDS if k not in row]
    if row.get("schema") != EVENT_SCHEMA:
        errs.append(f"schema is not {EVENT_SCHEMA}")
    if row.get("event") not in EVENTS:
        errs.append(f"unknown event {row.get('event')!r}")
    if row.get("source") not in EVENT_SOURCES:
        errs.append(f"unknown source {row.get('source')!r}")
    if row.get("executor") is not None and row["executor"] not in CLOSED_EXECUTORS:
        errs.append(f"unknown executor {row.get('executor')!r}")
    if row.get("via") is not None and row["via"] not in VIAS:
        errs.append(f"unknown via {row.get('via')!r}")
    if not TS_RE.match(str(row.get("ts"))):
        errs.append(f"ts {row.get('ts')!r} is not a UTC timestamp")
    if row.get("item") is not None and not ID_RE.match(str(row["item"])):
        errs.append(f"bad item {row.get('item')!r}")
    if row.get("item") is None and row.get("event") != "lane-start":
        errs.append("no item")
    if not (isinstance(row.get("session"), str) and row["session"]):
        errs.append("no session")
    c = row.get("concurrency")
    if c is not None and not (isinstance(c, int) and not isinstance(c, bool) and c >= 0):
        errs.append(f"bad concurrency {c!r}")
    return errs


def log_event(event: str, item, **kw) -> dict | None:
    """Append one event to the session's file in the main checkout. Records how many claims are live as
    `concurrency`. Returns the row, or None in a linked worktree, where nothing is logged."""
    if not in_main_checkout():
        return None
    live = sum(1 for c in load_claims().values() if not c["stale"])
    row = event_row(event, item, concurrency=live, **kw)
    d = events_dir()
    d.mkdir(parents=True, exist_ok=True)
    with open(d / f"{row['session']}.jsonl", "a") as fh:
        fh.write(json.dumps(row) + "\n")
    return row


def item_claim(iid: str) -> dict:
    """The claim on `iid` in the main checkout's claims directory, live or stale; {} when there is none."""
    try:
        return json.loads((claims_dir() / f"{iid}.json").read_text())
    except Exception:  # noqa: BLE001
        return {}


def check_closed(closed: dict) -> list[str]:
    """Why a [closed] block's executor fields (gap-0b9056) are malformed; every one of them is optional."""
    errs = []
    if closed.get("executor") is not None and closed["executor"] not in CLOSED_EXECUTORS:
        errs.append(f"[closed].executor must be one of {CLOSED_EXECUTORS}")
    if closed.get("via") is not None and closed["via"] not in VIAS:
        errs.append(f"[closed].via must be one of {VIAS}")
    if closed.get("size") is not None and closed["size"] not in SIZES:
        errs.append(f"[closed].size must be one of {SIZES}")
    if closed.get("forced") is not None and not isinstance(closed["forced"], bool):
        errs.append("[closed].forced must be true or false")
    for k in ("at_ts", "claimed_at"):
        if closed.get(k) is not None and not TS_RE.match(str(closed[k])):
            errs.append(f"[closed].{k} must be a UTC timestamp such as 2026-09-30T08:15:00Z")
    return errs


def cmd_event(a):
    """Log what happened to an item after its work: its merge, the post-merge verify, an escape, an intervention."""
    if not ID_RE.match(a.id):
        sys.exit(f"{a.id}: not an item id")
    if a.caused_by and not ID_RE.match(a.caused_by):
        sys.exit(f"{a.caused_by}: not an item id")
    if a.kind == "merged" and not a.merge_sha:
        sys.exit("event merged needs --merge-sha")
    if a.kind == "post-verify" and a.rc is None:
        sys.exit("event post-verify needs --rc")
    c = load_claims().get(a.id) or {}
    fields = {"merged": {"merge_sha": resolve_rev(a.merge_sha), "conflicts": a.conflicts, "fixups": a.fixups},
              "post-verify": {"rc": a.rc}, "escape": {"caused_by": a.caused_by}, "intervention": {}}[a.kind]
    session = session_name(a.session, a.by, c.get("session"), c.get("by"))
    row = log_event(a.kind, a.id, session=session, executor=c.get("executor"), via=c.get("via"),
                    branch=a.branch or c.get("branch"), **fields)
    if row is None:
        print("not logged: a worker in a linked worktree logs no events")
    else:
        print(f"logged {a.kind} {a.id} to work/telemetry/events/{session}.jsonl")


# ---------------------------------------------------------------- views

def sev_key(it):
    return (SEV.index(it.get("severity", "p3")) if it.get("severity") in SEV else 9, it.get("title", ""))


def line(it, root_rel: Path):
    rel = it["_path"].relative_to(root_rel)
    lv = it.get("last_verified")
    tag = f" · verified {lv}" if lv else ""
    kind = "" if it["kind"] == "gap" else f" [{it['kind']}]"
    size = f" · size {it['size']}" if it.get("size") else ""
    hold = f" · **on hold:** {it['hold']}" if it.get("hold") else ""
    return f"- **{it['severity'].upper()}** [{it['id']}]({rel}) {it['title']}{kind}{size}{tag}{hold}"


def render_root(root_key: str, items):
    root = ROOTS[root_key]
    today = max((str(i.get("updated") or i.get("created") or "") for i in items), default="")  # deterministic: newest item date
    opened = [i for i in items if i.get("status") in OPEN]
    verified = [i for i in opened if i.get("triage") == "verified"]
    unverified = [i for i in opened if i.get("triage") != "verified"]
    parked = [i for i in items if i.get("status") == "parked"]
    closed = [i for i in items if i.get("status") not in OPEN and i.get("status") != "parked"]
    by_sub = defaultdict(list)
    for it in verified:
        by_sub[it["subsystem"][0]].append(it)
    out = [f"# roko work status{' (local)' if root_key == 'local' else ''}", "", GEN_NOTE, "",
           f"As of {today} (newest item update), from `{root.relative_to(REPO)}/` (open items in `items/`, done in "
           "`done/`, won't-fix and superseded in `closed/`). "
           f"{len(opened)} open ({len(verified)} verified, {len(unverified)} unverified imports) · {len(closed)} closed · "
           f"{len(parked)} parked (not planned; in `parked/`, revive with `work.py unpark <id>`). "
           "Format and rules: `work/README.md`.", "",
           "Kinds: " + ", ".join(f"{k} {v}" for k, v in sorted(Counter(i['kind'] for i in opened).items())), ""]
    out += ["## Open — verified", ""]
    for sub in sorted(by_sub, key=lambda s: (min(sev_key(i) for i in by_sub[s]), s)):
        out.append(f"### {sub}")
        out += [line(i, root) for i in sorted(by_sub[sub], key=sev_key)]
        out.append("")
    by_sub_u = defaultdict(list)
    for it in unverified:
        by_sub_u[it["subsystem"][0]].append(it)
    if unverified:
        sev_counts = Counter(i.get("severity") for i in unverified)
        out += ["## Open — unverified imports", "",
                f"{len(unverified)} imported items have not been checked against current code yet "
                f"({', '.join(f'{s} {sev_counts[s]}' for s in SEV if sev_counts[s])}). "
                "They are listed in `TRIAGE.md`; verify one, then set `triage = \"verified\"` or close it with evidence.", "",
                "| Subsystem | Unverified |", "|---|---|"]
        out += [f"| {sub} | {len(by_sub_u[sub])} |" for sub in sorted(by_sub_u, key=lambda s: -len(by_sub_u[s]))]
        out.append("")
    tr = [f"# Triage queue{' (local)' if root_key == 'local' else ''}", "", GEN_NOTE, "",
          f"{len(unverified)} open items imported without verification, highest severity first within each subsystem.", ""]
    for sub in sorted(by_sub_u, key=lambda s: (min(sev_key(i) for i in by_sub_u[s]), s)):
        tr.append(f"### {sub} ({len(by_sub_u[sub])})")
        tr += [line(i, root) for i in sorted(by_sub_u[sub], key=sev_key)]
        tr.append("")
    atomic_write_text(root / "TRIAGE.md", "\n".join(tr) + "\n")
    out += ["## Recently closed", ""]
    recent = sorted(closed, key=lambda i: str((i.get("closed") or {}).get("at") or i.get("updated") or ""), reverse=True)[:30]
    out += [f"- [{i['id']}]({i['_path'].relative_to(root)}) {i['title']} — {i['status']}" for i in recent] or ["- none"]
    atomic_write_text(root / "STATUS.md", "\n".join(out) + "\n")

    top = [i for i in verified if i.get("kind") != "decision" and i.get("severity") in ("p0", "p1")]
    top = sorted(top, key=sev_key)[:40]
    cl = ["# Open now (p0/p1, verified)", "", GEN_NOTE, "",
          f"{len(top)} of {len(verified)} verified open items. Full list: `STATUS.md`. Add items per `work/README.md`.", ""]
    cl += [line(i, root) for i in top] or ["- none"]
    atomic_write_text(root / "CLAUDE-OPEN.md", "\n".join(cl) + "\n")

    decs = sorted([i for i in opened if i.get("kind") in ("decision", "question")], key=sev_key)
    dl = ["# Open decisions", "", GEN_NOTE, "", f"{len(decs)} open.", ""]
    dl += [line(i, root) for i in decs] or ["- none"]
    atomic_write_text(root / "DECISIONS.md", "\n".join(dl) + "\n")

    drift = compute_drift(items)
    atomic_write_text(root / "DRIFT.md", "\n".join(render_drift(root, items, drift, head_rev())) + "\n")
    if root_key == "work":
        render_now(root, opened, drift)
        render_epics(root, items)
        # The development record (work/telemetry/) drifts stale unless something regenerates it on the same
        # cadence as the views: render already runs after every batch of item changes, so it carries the
        # rollup along instead of relying on a schedule nobody wired up (gap-8d1463).
        import work_telemetry  # local: work_telemetry imports this module, so keep the cycle load-time-free
        work_telemetry.cmd_rollup(argparse.Namespace(today=None))
    return len(opened), len(verified), len(unverified), len(closed), len(parked)


# ---------------------------------------------------------------- epics, list, show, status (read-only)

CLOSED = {"done", "wontfix", "superseded"}


def epics(items) -> list:
    """The epics: spec items titled "Epic: …" (work/README.md, PLAN.md section 2)."""
    return [i for i in items if i.get("kind") == "spec" and str(i.get("title", "")).startswith("Epic:")]


def children(it, items) -> list:
    """An item's children: the items whose `parent` is it, plus (for an epic) its depends_on; parked items excluded."""
    by_id = {i["id"]: i for i in items}
    ids = [i["id"] for i in items if i.get("parent") == it["id"]]
    ids += [d for d in (it.get("links") or {}).get("depends_on", []) or [] if d in by_id and d not in ids]
    return [by_id[i] for i in ids if i != it["id"] and by_id[i].get("status") != "parked"]


def dependents(it, items) -> list:
    """The items whose depends_on names `it`."""
    return [i for i in items if it["id"] in ((i.get("links") or {}).get("depends_on", []) or [])]


def lane_counts(items) -> str:
    c = Counter(item_lane(i) for i in items)
    return ", ".join(f"{k} {v}" for k, v in sorted(c.items(), key=lambda kv: (-kv[1], kv[0]))) or "none"


def render_epics(root: Path, items):
    """EPICS.md: per epic, its children closed out of total, its open children by lane, and the child to take next;
    then the same counts per lane. It reads only the items (no claims), so the view changes only when they do."""
    order = goal_order()
    out = ["# Epics", "", GEN_NOTE, "",
           "Progress per epic: its children (items whose `parent` is the epic, plus its `depends_on`) closed out of total, "
           "its open children by lane, and the child `next` takes first when nothing is claimed. Then per lane. A closed "
           "child is done, won't-fix or superseded; parked children are left out. Lanes: `lanes.toml`.", ""]
    rows = sorted(epics(items), key=lambda e: (e.get("status") not in OPEN, order.get(e.get("goal"), len(order)), sev_key(e)))
    for e in rows:
        kids = children(e, items)
        closed = [k for k in kids if k.get("status") in CLOSED]
        open_kids = [k for k in kids if k.get("status") in OPEN]
        state = "" if e.get("status") in OPEN else f" ({e['status']})"
        out += [f"## [{e['id']}]({e['_path'].relative_to(root)}) {e['title'].removeprefix('Epic: ')}{state}", "",
                f"- **{len(closed)}/{len(kids)} closed** · goal `{e.get('goal') or 'none'}` · severity {e.get('severity')}"]
        if open_kids:
            out.append(f"- open by lane: {lane_counts(open_kids)}")
            first, _ = pick_next(items, n=1, claims={}, worktrees={}, among={k["id"] for k in kids})
            if first:
                out.append(f"- next: [{first[0]['id']}]({first[0]['_path'].relative_to(root)}) {first[0]['title']}")
            else:
                waiting = Counter("unverified" if k.get("triage") != "verified" else "on hold" if k.get("hold")
                                  else "waiting on a dependency" for k in open_kids)
                out.append("- next: none ready (" + ", ".join(f"{v} {k}" for k, v in sorted(waiting.items())) + ")")
        out.append("")
    if not rows:
        out += ["No epics yet.", ""]
    laned = [i for i in items if i.get("status") != "parked"]
    out += ["## Lanes", "", "| Lane | Closed | Total | Open (verified) |", "|---|---|---|---|"]
    for lane in sorted({item_lane(i) for i in laned}):
        mine = [i for i in laned if item_lane(i) == lane]
        opened = [i for i in mine if i.get("status") in OPEN]
        out.append(f"| {lane} | {sum(i.get('status') in CLOSED for i in mine)} | {len(mine)} | "
                   f"{len(opened)} ({sum(i.get('triage') == 'verified' for i in opened)}) |")
    atomic_write_text(root / "EPICS.md", "\n".join(out) + "\n")


def item_row(it) -> dict:
    return {"id": it["id"], "kind": it.get("kind"), "status": it.get("status"), "triage": it.get("triage"),
            "severity": it.get("severity"), "size": it.get("size"), "goal": it.get("goal"), "lane": it.get("lane"),
            "parent": it.get("parent"), "title": it.get("title"), "path": str(it["_path"].relative_to(REPO))}


def cmd_list(a):
    items = [i for k in ROOTS for i in load(k)[0]]
    want = OPEN if a.status == "open" else None if a.status == "all" else {a.status}
    rows = [i for i in items if (want is None or i.get("status") in want) and (a.goal is None or i.get("goal") == a.goal)
            and (a.lane is None or item_lane(i) == a.lane) and (a.kind is None or i.get("kind") == a.kind)
            and (a.parent is None or i.get("parent") == a.parent)]
    rows.sort(key=lambda i: (sev_key(i), i["id"]))
    if a.json:
        json.dump([item_row(i) for i in rows], sys.stdout, indent=1)
        print()
        return
    for i in rows:
        size = f"/{i['size']}" if i.get("size") else ""
        print(f"{i['id']}  {i.get('status')} {i.get('severity')}{size} {item_lane(i)}  {i.get('title')}")
    print(f"{len(rows)} items")


def cmd_show(a):
    items = [i for k in ROOTS for i in load(k)[0]]
    it = next((i for i in items if i["id"] == a.id), None)
    if it is None:
        sys.exit(f"{a.id}: no such item")
    kids, deps = children(it, items), dependents(it, items)
    claim = load_claims().get(a.id)
    if a.json:
        out = {**item_row(it), "anchors": it.get("anchors") or [], "links": it.get("links") or {},
               "milestone": it.get("milestone"), "closed": it.get("closed"),
               "verify": [v.get("command") for v in it.get("verify") or []],
               "verify_retired": [{"index": n, "superseded": v.get("superseded"), "superseded_by": v.get("superseded_by")}
                                  for n, v in enumerate(it.get("verify") or [], 1) if v.get("superseded")],
               "children": [item_row(k) for k in kids], "dependents": [item_row(d) for d in deps],
               "claim": {k: v for k, v in claim.items() if k != "title"} if claim else None}
        json.dump(out, sys.stdout, indent=1, default=str)
        print()
        return
    print(f"{it['id']}  {it.get('title')}")
    for k in ("kind", "status", "triage", "severity", "size", "goal", "lane", "parent", "milestone", "created", "updated",
              "last_verified"):
        if it.get(k) is not None:
            print(f"  {k}: {it[k]}")
    print(f"  file: {it['_path'].relative_to(REPO)}")
    for a_ in it.get("anchors") or []:
        print(f"  anchor: {a_}")
    if claim:
        life = f"stale {claim['age_h']}h" if claim["stale"] else f"{claim['ttl_h'] - claim['age_h']:.1f}h left"
        print(f"  claim: {claim.get('by')} · {claim.get('branch') or 'no branch'} · {life}")
    for n, v in enumerate(it.get("verify") or [], 1):
        retired = f" (retired {v['superseded']}; superseded by {v.get('superseded_by')})" if v.get("superseded") else ""
        print(f"  verify {n}{retired}: {v.get('command')}")
    if it.get("closed"):
        print(f"  closed: {json.dumps(it['closed'], default=str)}")
    print(f"children ({len(kids)}):" if kids else "children: none")
    for k in kids:
        print(f"  {k['id']}  {k.get('status')} {item_lane(k)}  {k.get('title')}")
    print(f"dependents ({len(deps)}):" if deps else "dependents: none")
    for d in deps:
        print(f"  {d['id']}  {d.get('status')}  {d.get('title')}")


def cmd_status(a):
    items = load("work")[0]
    claims = load_claims()
    live = {k for k, c in claims.items() if not c["stale"]}

    def counts(group):
        return {"open": sum(i.get("status") in OPEN for i in group),
                "claimed": sum(i.get("status") in OPEN and i["id"] in live for i in group),
                "done": sum(i.get("status") == "done" for i in group)}

    by_goal, by_lane = defaultdict(list), defaultdict(list)
    for i in items:
        by_goal[i.get("goal") or "none"].append(i)
        by_lane[item_lane(i)].append(i)
    out = {"all": counts(items),
           "goal": {g: counts(v) for g, v in sorted(by_goal.items(), key=lambda kv: goal_order().get(kv[0], 10**6))},
           "lane": {l_: counts(v) for l_, v in sorted(by_lane.items())},
           "epic": {e["id"]: {"title": e["title"], **counts(children(e, items))} for e in epics(items)}}
    if a.json:
        json.dump(out, sys.stdout, indent=1)
        print()
        return
    print(f"{out['all']['open']} open ({out['all']['claimed']} claimed) · {out['all']['done']} done")
    for section in ("goal", "lane"):
        print(f"by {section}:")
        for k, c in out[section].items():
            print(f"  {k}: {c['open']} open ({c['claimed']} claimed), {c['done']} done")
    print("by epic:")
    for k, c in out["epic"].items():
        print(f"  {k}: {c['open']} open ({c['claimed']} claimed), {c['done']} done — {c['title']}")


def now_key(it):
    rank = it.get("rank")
    return (rank if isinstance(rank, int) else 10**6,) + sev_key(it)


def render_now(root: Path, opened, drift=None):
    goals = load_goals()
    out = ["# Now", "", GEN_NOTE, "",
           "What to work on next: the top checked, open items of each goal, highest-priority goal first. "
           "Reorder or change goals in `goals.toml`; pin an item higher with `rank = 1` (lower first).", ""]
    summary = drift_summary(drift or {})
    if summary:
        out += [f"**Drift:** {summary}. Re-check them before relying on this list: `DRIFT.md`.", ""]
    for n, g in enumerate(goals, 1):
        mine = [i for i in opened if i.get("goal") == g["key"]]
        active = sorted((i for i in mine if i.get("status") == "in_progress"), key=now_key)
        blocked = [i for i in mine if i.get("status") == "blocked"]
        waiting = [i for i in mine if i.get("status") == "open"]
        held = [i for i in waiting if i.get("hold")]
        ready = sorted((i for i in waiting if i.get("triage") == "verified" and not i.get("hold")), key=now_key)
        top = ready[: int(g.get("now", 3))]
        unchecked = len([i for i in waiting if i.get("triage") != "verified" and not i.get("hold")])
        out += [f"## {n}. {g['title']}", ""]
        out += [line(i, root) for i in top] or ["- nothing checked and open"]
        rest = [f"{len(ready) - len(top)} more open"]
        rest += [f"in progress: {', '.join(i['id'] for i in active)}"] if active else []
        rest += [f"{len(blocked)} blocked"] if blocked else []
        rest += [f"on hold: {', '.join(i['id'] for i in held)}"] if held else []
        rest += [f"{unchecked} unchecked (`TRIAGE.md`)"] if unchecked else []
        out += ["", f"_{' · '.join(rest)} · `goal = \"{g['key']}\"`_", ""]
    later = [i for i in opened if not i.get("goal")]
    out += [f"{len(later)} open items have no goal (later); they are listed in `STATUS.md`."]
    atomic_write_text(root / "NOW.md", "\n".join(out) + "\n")


# ---------------------------------------------------------------- editing items

def tomlstr(s: str) -> str:
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"').replace("\n", " ") + '"'


def index(open_only: bool = False):
    return {it["id"]: it for key in ROOTS for it in load(key, open_only)[0]}


def edit_front(path: Path, fn) -> str:
    m = re.match(r"(\+\+\+\n)(.*?)(\n\+\+\+\n?)(.*)", path.read_text(), re.S)
    return m.group(1) + fn(m.group(2)) + m.group(3) + m.group(4)


def move(it, text: str, sub: str):
    """Write `text` as the item's file and move it to folder `sub`: the text replaces the file in place, then one
    rename moves it, so a kill at any point leaves the item in one folder (`tidy` moves one left misplaced)."""
    src = it["_path"]
    dest = ROOTS[it["_root"]] / sub / src.name
    dest.parent.mkdir(parents=True, exist_ok=True)
    atomic_write_text(src, text)
    if dest != src:
        os.replace(src, dest)
        sync_dir(dest.parent)
        sync_dir(src.parent)
    it["_path"], it["_dir"] = dest, sub


def split_front(fm: str):
    """(top-level lines, [table blocks]); each block is a list of lines starting with its [header]."""
    top, blocks, cur, inq = [], [], None, None
    for ln in fm.split("\n"):
        if inq is None and re.match(r"^\[\[?[a-z_.]+\]\]?\s*$", ln):
            cur = [ln]
            blocks.append(cur)
            continue
        (cur if cur is not None else top).append(ln)
        for q in ('"""', "'''"):
            if ln.count(q) % 2 == 1:
                inq = None if inq == q else (q if inq is None else inq)
    return top, blocks


def join_front(top, blocks) -> str:
    top = list(top)
    while top and not top[-1].strip():
        top.pop()
    parts = ["\n".join(top)]
    for b in blocks:
        b = list(b)
        while b and not b[-1].strip():
            b.pop()
        parts.append("\n".join(b))
    return "\n\n".join(parts)


def set_key(top, key: str, value: str, after: str | None = None):
    """Replace `key = …` (single- or multi-line array) in the top-level lines, or insert it after `after`."""
    for i, ln in enumerate(top):
        if ln.startswith(f"{key} = "):
            j = i
            if ln.count("[") > ln.count("]"):
                while j + 1 < len(top) and not top[j].rstrip().endswith("]"):
                    j += 1
                    if top[j].strip().startswith("]"):
                        break
            top[i:j + 1] = [f"{key} = {value}"]
            return
    idx = next((k + 1 for k, ln in enumerate(top) if after and ln.startswith(f"{after} = ")), len(top))
    top.insert(idx, f"{key} = {value}")


def closed_value(key: str, v) -> str:
    """A [closed] value in TOML: `at` is a date, `forced` a boolean, everything else a string."""
    if key == "at":
        return str(v)
    if isinstance(v, bool):
        return "true" if v else "false"
    return tomlstr(str(v))


def rewrite_item(it, *, status=None, closed=None, verify=None, anchors=None, duplicate_of=None,
                 verified=False, rev=None, note=None, today=None):
    """Apply field changes to one item file; validates the result parses. Returns the new text."""
    today = today or dt.date.today().isoformat()
    m = re.match(r"(\+\+\+\n)(.*?)(\n\+\+\+\n?)(.*)", it["_path"].read_text(), re.S)
    top, blocks = split_front(m.group(2))
    body = m.group(4)
    if status:
        set_key(top, "status", f'"{status}"')
    set_key(top, "updated", today)
    if verified:
        set_key(top, "triage", '"verified"')
        set_key(top, "last_verified", today, after="updated")
        if rev:
            set_key(top, "last_verified_rev", f'"{rev}"', after="last_verified")
    if anchors is not None:
        set_key(top, "anchors", "[" + ", ".join(tomlstr(a) for a in anchors) + "]")
    if duplicate_of:
        for i, ln in enumerate(top):
            if ln.startswith("links = "):
                top[i] = re.sub(r'duplicate_of = "[^"]*"', f'duplicate_of = "{duplicate_of}"', ln)
    if verify is not None:
        rest = [b for b in blocks if b[0].strip() != "[[verify]]"]
        repro = [b for b in rest if b[0].strip() == "[[repro]]"]
        other = [b for b in rest if b[0].strip() != "[[repro]]"]
        blocks = repro + [["[[verify]]", f"command = {tomlstr(c)}"] for c in verify] + other
    if closed:
        top = [ln for ln in top if not ln.startswith("hold = ")]  # a closed item is no longer on hold
        blocks = [b for b in blocks if b[0].strip() != "[closed]"]
        blocks.append(["[closed]"] + [f"{k} = {closed_value(k, v)}" for k, v in closed.items() if v is not None and v != ""])
    if note:
        body = body.rstrip("\n") + "\n\n" + note.strip() + "\n"
    fm = join_front(top, blocks)
    tomllib.loads(fm)  # raise before writing anything broken
    return m.group(1) + fm + m.group(3) + body


@holds_items_lock
def close_item(it, *, status="done", evidence="", commit=None, run_id=None, by=None, duplicate_of=None, note=None,
               executor=None, via=None, model=None, assist=None, forced=None, source="live", session=None):
    """Close `it`. [closed] gets the claim's executor, via, size and claimed_at (read from the main checkout, so this
    works in a worktree too); an `executor` or `via` given here wins over the claim's. In the main checkout the
    closure is logged as a `closed` event and the claim is deleted."""
    today = dt.date.today().isoformat()
    claim = item_claim(it["id"])
    executor, via = executor or claim.get("executor"), via or claim.get("via")
    closed = {"at": today, "at_ts": utc_ts(), "commit": commit, "run_id": run_id, "by": by, "executor": executor,
              "via": via, "size": claim.get("size"), "claimed_at": claim.get("claimed_at"), "model": model,
              "assist": assist, "forced": forced, "evidence": evidence}
    text = rewrite_item(it, status=status, closed=closed, duplicate_of=duplicate_of, verified=True,
                        rev=head_rev() or None, note=note, today=today)
    move(it, text, home_dir(status))
    log_event("closed", it["id"], session=session or session_name(None, claim.get("session"), claim.get("by")),
              executor=executor, via=via, branch=claim.get("branch"), source=source, status=status, commit=commit,
              run_id=run_id, forced=forced)
    f = claims_dir() / f"{it['id']}.json"
    if f.exists() and in_main_checkout():
        with claims_lock():
            f.unlink(missing_ok=True)


def resolve_rev(rev: str | None) -> str | None:
    if not rev:
        return None
    return git("rev-parse", "--short=9", rev).strip() or rev


@holds_items_lock
def cmd_close(a):
    idx = index()
    it = idx.get(a.id)
    if it is None or it.get("status") not in OPEN:
        sys.exit(f"{a.id}: not found or not open")
    if a.status == "done" and not a.force:
        state = static_verify_state(it)
        if state == "red":
            sys.exit(f"{a.id}: the static part of its [[verify]] fails; fix it or pass --force with a reason in --evidence")
        stale = [f"[[verify]] {n}: {p}" for n, v in enumerate(it.get("verify") or [], 1)
                 for p in stale_cargo_steps(v.get("command", ""))]
        if stale:
            sys.exit(f"{a.id}: its [[verify]] checks nothing, because a cargo test filter that matches no test passes:\n  "
                     + "\n  ".join(stale) + "\nname the test that proves the fix, or pass --force with a reason in --evidence")
    if a.status == "superseded" and not (a.duplicate_of or a.evidence):
        sys.exit("superseded needs --duplicate-of or --evidence")
    claim = item_claim(a.id)
    close_item(it, status=a.status, evidence=a.evidence, commit=resolve_rev(a.commit), run_id=a.run_id,
               by=a.by, duplicate_of=a.duplicate_of, executor=a.executor, via=a.via, model=a.model, assist=a.assist,
               forced=bool(a.force), session=session_name(a.session, a.by, claim.get("session"), claim.get("by")))
    print(f"{a.id}: {a.status}")


def commit_closes(subject: str, body: str) -> list[str]:
    """The item ids a commit declares closed, in order: those on its trailer lines (`Closes: <id>`, `Fixes:`,
    `Resolves:`) and those after a closing keyword that starts its subject (bug-586260). A mention anywhere else, such
    as "fixed <id>'s Tools line" in the body, is not a closure."""
    m = CLOSE_SUBJECT_RE.match(subject)
    groups = ([m.group(1)] if m else []) + [t.group(1) for t in CLOSE_TRAILER_RE.finditer(body)]
    return list(dict.fromkeys(iid for g in groups for iid in ID_ANY.findall(g)))


def sync_candidates(items):
    """[(item, kind, detail)] for open items that a commit trailer or a passed plan task says are closed."""
    opened = {i["id"]: i for i in items if i.get("status") in OPEN}
    out = []
    for sha, date, subject, body, _ in commit_log(names=False):
        for iid in commit_closes(subject, body):
            it = opened.get(iid)
            if it and date >= str(it.get("created") or ""):
                out.append((it, "commit", (sha, subject)))
    for iid, rows in plan_closes().items():
        it = opened.get(iid)
        for plan, task, verdict, run_id in rows:
            if it and verdict == "passed":
                out.append((it, "plan", (plan, task, run_id)))
    seen, uniq = set(), []
    for c in out:
        if c[0]["id"] not in seen:
            seen.add(c[0]["id"])
            uniq.append(c)
    return uniq


@holds_items_lock
def cmd_sync(a, quiet=False):
    items = [i for k in ROOTS for i in load(k)[0]]
    if not a.dry_run:
        with claims_lock():
            prune_claims()
    # Its closures are logged as `reconciled`, under the syncing session (the commit hook passes its session id).
    session = session_name(getattr(a, "session", None), getattr(a, "hook_session", None), "sync")
    closed, conflicts = [], []
    for it, kind, det in sync_candidates(items):
        state = static_verify_state(it)
        where = f"commit {det[0]} ({det[1][:70]})" if kind == "commit" else f"plan task {det[0]}#{det[1]} (run {det[2]})"
        if state == "red":
            conflicts.append(f"{it['id']}: {where} says it closes it, but the static part of its [[verify]] fails")
            continue
        stale = [p for v in it.get("verify") or [] for p in stale_cargo_steps(v.get("command", ""))]
        if stale:  # a commit can rename the very test its trailer's item names (bug-0b7201)
            conflicts.append(f"{it['id']}: {where} says it closes it, but its [[verify]] checks nothing: {stale[0]}")
            continue
        if not a.dry_run:
            if kind == "commit":
                # A commit closure keeps its claim's executor; without a claim, nobody knows who did the work.
                close_item(it, commit=det[0], by="commit trailer", evidence=f"Closed by {det[0]}: {det[1]}",
                           executor=item_claim(it["id"]).get("executor") or "unknown", forced=False,
                           source="reconciled", session=session)
            else:
                close_item(it, run_id=det[2], by=f"plan:{det[0]}#{det[1]}",
                           evidence=f"Plan task {det[0]}#{det[1]} declares closes = [\"{it['id']}\"] and passed its gates (Graph checkpoint verdict: passed).",
                           executor="roko-plan", via="roko-plan", forced=False, source="reconciled", session=session)
        closed.append(f"{it['id']}: {'would close' if a.dry_run else 'closed'} ({where})")
    if not quiet or closed or conflicts:
        for s in closed + conflicts:
            print(s)
        if not closed and not conflicts:
            print("nothing to sync")
    return closed, conflicts


def cmd_drift(a):
    items = [i for i in load("work")[0]]
    drift = compute_drift(items, stale_days=a.stale_days)
    if a.json:
        by_id = {i["id"]: i for i in items}
        rows = []
        for iid, d in drift.items():
            it = by_id[iid]
            rows.append({"id": iid, "title": it["title"], "status": it["status"], "severity": it["severity"],
                         "goal": it.get("goal"), "path": str(it["_path"].relative_to(REPO)), "head": head_rev(),
                         "since": it.get("last_verified_rev") or _item_since(it), **{k: v for k, v in d.items()}})
        json.dump(rows, sys.stdout, indent=1, default=list)
        print()
        return
    print(drift_summary(drift) or "no drift")
    for iid, d in sorted(drift.items()):
        flags = [k for k in ("claimed", "plan_passed", "gone", "touched", "mentioned") if d[k]] + (["stale"] if d["stale"] else [])
        print(f"  {iid}: {', '.join(flags)}")


def touched_report(rev: str, items) -> list[str]:
    if ".." in rev:
        base, tip = rev.split("..", 1)
        tip = tip or "HEAD"
        msgs = git("log", "--format=%h %s%n%b", f"{base}..{tip}")
    else:
        base, tip = f"{rev}^", rev
        msgs = git("log", "-1", "--format=%h %s%n%b", rev)
    files = set(git("diff", "--name-only", base, tip).split()) if git_ok("rev-parse", "--verify", "-q", base) else \
        set(git("show", "--format=", "--name-only", tip).split())
    opened = [i for i in items if i.get("status") in OPEN]
    edited = {i["id"] for i in items if str(i["_path"].relative_to(REPO)) in files}  # the commit updated the item itself
    hit, lines = [], []
    for it in opened:
        paths = [p for p, _ in (anchor_parts(a) for a in it.get("anchors") or []) if p]
        if it["id"] not in edited and any(f == p or f.startswith(p + "/") for p in paths for f in files):
            hit.append(it)
    claimed = {iid for m in CLOSE_RE.finditer(msgs) for iid in ID_ANY.findall(m.group(1))}
    mentioned = set(ID_ANY.findall(msgs)) - claimed
    by_id = {i["id"]: i for i in items}
    for iid in sorted(claimed):
        it = by_id.get(iid)
        if it:
            lines.append(f"closes {iid} ({it['status']}): {it['title']}")
    for it in sorted(hit, key=sev_key):
        if it["id"] not in claimed:
            lines.append(f"touched {it['id']} [{it['severity']}] {it['title']} — {it['_path'].relative_to(REPO)}")
    for iid in sorted(mentioned - edited):
        it = by_id.get(iid)
        if it and it["id"] not in {h["id"] for h in hit}:
            lines.append(f"mentions {iid} ({it['status']}): {it['title']}")
    return lines


def cmd_touched(a):
    items = [i for k in ROOTS for i in load(k)[0]]
    for ln in touched_report(a.rev, items) or ["no open items touched"]:
        print(ln)


def cmd_verify(a):
    items = [i for k in ROOTS for i in load(k)[0]]
    if a.closed_since:
        sel = [i for i in items if i.get("status") == "done" and str((i.get("closed") or {}).get("at") or "") >= a.closed_since]
    else:
        sel = [i for i in items if i["id"] in set(a.ids)]
    bad, unchecked = 0, []
    for it in sel:
        live = 0
        for n, v in enumerate(it.get("verify") or [], 1):
            if is_retired(it, v):  # a later change made it unrunnable: not run, not a failure (gap-6ee3c5)
                print(f"RETIRED {it['id']} ({it['status']}): [[verify]] {n} superseded {str(v['superseded'])[:140]}"
                      f" [by {v.get('superseded_by')}]")
                continue
            live += 1
            stale = stale_cargo_steps(v["command"])
            cmd = static_prefix(v["command"]) if a.static_only else v["command"]
            if not cmd and not stale:
                continue
            if stale:  # a cargo test step that names no test fails without being run
                rc, why = 1, "; ".join(stale)
            elif a.static_only:
                rc, why = run_shell(cmd, timeout=3600), ""
            else:  # and a whole run fails a cargo test step that ran no test
                rc, why = run_verify(cmd)
            bad += rc != 0
            print(f"{'PASS' if rc == 0 else 'FAIL'} {it['id']} ({it['status']}): {(cmd or v['command'])[:140]}"
                  + (f"\n    {why}" if why else ""))
        if not it.get("verify"):
            print(f"NONE {it['id']} ({it['status']}): no [[verify]] command")
        elif not live:
            unchecked.append(it)
    if unchecked:  # listed apart: retired is not passing, and nothing checks these items any more
        print(f"{len(unchecked)} item(s) have every [[verify]] retired, so nothing checks them now:")
        for it in unchecked:
            print(f"  {it['id']} ({it['status']}): {it.get('title', '')[:120]}")
    sys.exit(1 if bad else 0)


def superseder(ref: str | None, idx) -> str:
    """retire-verify --by: an item id that exists, or a commit of this repository (shortened); HEAD when not given."""
    ref = (ref or "HEAD").strip()
    if ID_RE.match(ref):
        if ref not in idx:
            sys.exit(f"--by {ref}: no such item")
        return ref
    sha = git("rev-parse", "--verify", "-q", "--short=9", f"{ref}^{{commit}}").strip()
    if not sha:
        sys.exit(f"--by {ref}: not an item id or a commit of this repository")
    return sha


def retire_verify_text(it, n: int, superseded: str, by: str, today: str) -> str:
    """The item file's text with its n-th [[verify]] table (the first is 1) marked superseded. Nothing else changes but
    `updated`; raises ValueError if the rewrite would change anything more."""
    m = re.match(r"(\+\+\+\n)(.*?)(\n\+\+\+\n?)(.*)", it["_path"].read_text(), re.S)
    top, blocks = split_front(m.group(2))
    tables = [b for b in blocks if b[0].strip() == "[[verify]]"]
    if len(tables) != len(it.get("verify") or []):
        raise ValueError("its verify entries are not all written as [[verify]] tables")
    table = tables[n - 1]
    table[:] = [ln for ln in table if not ln.startswith(("superseded = ", "superseded_by = "))]
    while table and not table[-1].strip():
        table.pop()
    table += [f"superseded = {tomlstr(superseded)}", f"superseded_by = {tomlstr(by)}"]
    set_key(top, "updated", today)
    fm = join_front(top, blocks)
    want = tomllib.loads(m.group(2))
    want["updated"] = dt.date.fromisoformat(today)
    want["verify"][n - 1].update(superseded=superseded, superseded_by=by)
    if tomllib.loads(fm) != want:
        raise ValueError("rewriting its front matter would change more than that [[verify]]")
    return m.group(1) + fm + m.group(3) + m.group(4)


@holds_items_lock
def cmd_retire_verify(a):
    """Retire a done item's [[verify]] that a later change made unrunnable (gap-6ee3c5): the feature was removed, the
    document rewritten. The entry stays as the record of what proved the fix, marked `superseded` and
    `superseded_by`; `verify` reports it as RETIRED and does not run it. When code only moved, retire the stale verify
    and add a new [[verify]] that checks the new place."""
    idx = index()
    it = idx.get(a.id)
    if it is None:
        sys.exit(f"{a.id}: no such item")
    if it.get("status") != "done":
        sys.exit(f"{a.id}: it is {it.get('status')}; only a done item's verify can be retired (an open item's must run)")
    entries = it.get("verify") or []
    if not 1 <= a.index <= len(entries):
        sys.exit(f"{a.id}: it has no [[verify]] {a.index}: it has {len(entries)}, the first is 1 (`show {a.id}` lists them)")
    v = entries[a.index - 1]
    if v.get("superseded"):
        sys.exit(f"{a.id}: [[verify]] {a.index} is already retired: {v['superseded']}")
    reason = " ".join(a.reason.split())
    if not reason:
        sys.exit("--reason must say why the verify can no longer pass")
    by = superseder(a.by, idx)
    fails = verify_fails_now(v.get("command", ""), static_only=a.static_only)
    if fails is None:
        sys.exit(f"{a.id}: the static part of [[verify]] {a.index} passes and --static-only does not run the rest; "
                 "run without --static-only to run the whole command")
    if not fails:
        sys.exit(f"{a.id}: [[verify]] {a.index} passes now; only a verify that fails can be retired")
    today = dt.date.today().isoformat()
    try:
        text = retire_verify_text(it, a.index, f"{today}: {reason}", by, today)
    except ValueError as e:
        sys.exit(f"{a.id}: not retired: {e}")
    atomic_write_text(it["_path"], text)
    print(f"{a.id}: retired [[verify]] {a.index} (superseded by {by})")


def cmd_hook(a):
    """Claude Code PostToolUse adapter: after a successful `git commit`, sync closures and list touched items."""
    try:
        payload = json.load(sys.stdin)
        cmd = ((payload.get("tool_input") or {}).get("command") or "")
        if not re.search(r"\bgit\b[^|;&]*\bcommit\b", cmd) or "--dry-run" in cmd:
            return
        m = re.search(r"\bcd\s+(\S+)\s*&&", cmd)
        cwd = Path(payload.get("cwd") or REPO)
        if m:
            cwd = (cwd / m.group(1).strip("'\"")).resolve()
        top = subprocess.run(["git", "rev-parse", "--show-toplevel"], cwd=cwd, capture_output=True, text=True).stdout.strip()
        if not top or not (Path(top) / "work" / "items").is_dir():
            return
        set_repo(top)
        resp = payload.get("tool_response")
        out = resp if isinstance(resp, str) else "\n".join(str((resp or {}).get(k) or "") for k in ("stdout", "output", "stderr"))
        made = re.search(r"^\[[^\]\n]*?\s([0-9a-f]{7,40})\]", out, re.M)  # git commit prints "[branch abc1234] subject"
        if made:
            rev = made.group(1)
        elif re.search(r"\s(?:-q|--quiet)\b", cmd) and time.time() - int(git("log", "-1", "--format=%ct").strip() or 0) < 120:
            rev = head_rev()  # a quiet commit prints nothing; accept a HEAD made in the last two minutes
        else:
            return  # no commit was made by this command: say nothing
        import contextlib, io
        with contextlib.redirect_stdout(io.StringIO()):
            closed, conflicts = cmd_sync(argparse.Namespace(dry_run=False, hook_session=payload.get("session_id")),
                                         quiet=True)
        report = touched_report(rev, [i for k in ROOTS for i in load(k)[0]])
        if not (closed or conflicts or report):
            return
        msg = ["Work graph check for this commit (tools/work.py):"]
        msg += [f"- {c}" for c in closed] + [f"- CONFLICT {c}" for c in conflicts]
        msg += [f"- {r}" for r in report[:15]] + ([f"- … {len(report) - 15} more: tools/work.py touched --rev HEAD"] if len(report) > 15 else [])
        msg.append("If this commit fixed an item listed as touched, close it now: tools/work.py close <id> --commit HEAD "
                   "--evidence \"…\" (or add `Closes: <id>` to the next commit message). If it only changed the code an item "
                   "describes, re-check the item. Closures made here are uncommitted edits under work/; commit them with your "
                   "next commit, then run tools/work.py render.")
        msg[0] = f"Work graph check for commit {rev} (tools/work.py):"
        print(json.dumps({"hookSpecificOutput": {"hookEventName": "PostToolUse", "additionalContext": "\n".join(msg)}}))
    except Exception:  # noqa: BLE001 - a hook must never break the session
        return


# ---------------------------------------------------------------- sweep: apply agent verdicts

PROSE = re.compile(r"\((?:the |test |a |or |e\.g|proxy|better|interim|must |see |settled|live |requires|then )|interim static|A named test|; better|must add\)|\bshould\b", re.I)
CT = re.compile(r"^cargo test -p (?P<crate>[a-z0-9_-]+)(?P<flags>(?: --(?:lib|bins?(?: [a-z0-9_-]+)?|test [A-Za-z0-9_-]+|all-features|release))*)(?: (?P<filt>[A-Za-z0-9_:]+))?(?: --.*)?$")


def strip_note(s: str) -> str:
    """Drop a trailing prose note from a suggested command: 'cmd  (the fix must add …)' → 'cmd'."""
    q, depth = None, 0
    for i, c in enumerate(s):
        if q:
            if c == q:
                q = None
            continue
        if c in "'\"":
            q = c
            continue
        if c == "(":
            if depth == 0 and i and s[i - 1] == " " and re.match(r"\((?:[a-z]+ ){1,}|\(e\.g|\(proxy|\(or |\(a ", s[i:]):
                return s[:i].rstrip(" ;,")
            depth += 1
        elif c == ")":
            depth -= 1
        elif depth == 0 and (s.startswith("; ", i) or s.startswith(", plus ", i) or s.startswith(". The current", i)
                             or (s.startswith(". ", i) and s[i + 2:i + 3].isupper())):
            return s[:i].rstrip(" ;,")
    return s


def cargo_guard(seg: str) -> str | None:
    m = CT.match(seg.strip())
    if not m:
        return None
    crate, flags, filt = m.group("crate"), m.group("flags") or "", m.group("filt")
    tm = re.search(r"--test ([A-Za-z0-9_-]+)", flags)
    if not filt:
        return f"test -f crates/{crate}/tests/{tm.group(1)}.rs" if tm else None
    name = filt.split("::")[-1]
    return f"grep -rqE 'fn {name}[A-Za-z0-9_]*' crates/{crate}/" if name.endswith("_") else f"grep -rqw 'fn {name}' crates/{crate}/"


def validate_suggestion(s: str, want_green: bool):
    """A suggested verify command is adopted only if it is a clean command whose static part is red now for an open item
    (green for a done one). A cargo-only command gets a `grep 'fn <test>'` guard so an unwritten test cannot pass vacuously."""
    for cand in (s, strip_note(s)):
        cand = cand.strip()
        if not cand or PROSE.search(cand) or cand[0].isupper():
            continue
        parts = split_and(cand)
        static = static_prefix(cand)
        if not static:
            g = cargo_guard(parts[0]) if parts else None
            if not g:
                continue
            cand, static = f"{g} && {cand}", g
        if (run_shell(static, 60) == 0) == want_green:
            return cand
    return None


def valid_anchor(a: str) -> bool:
    path, sym = anchor_parts(a)
    if not path:
        return True
    p = REPO / path
    if not p.exists():
        return False
    if sym and p.is_file():
        return re.search(r"\b" + re.escape(sym) + r"\b", p.read_text(errors="replace")) is not None
    return True


@holds_items_lock
def cmd_apply_verdicts(a):
    """Apply one JSON object per line: {id, verdict, evidence, commit, duplicate_of, note, anchors, verify_sound, verify_suggestion}.
    Verdicts: done | in_progress | open | partial | superseded | duplicate | unclear (see tools/work_sweep_brief.md)."""
    snap = {r["id"]: r for r in json.load(open(a.snapshot))}
    verdicts = {}
    for f in a.files:
        for ln in open(f):
            if ln.strip():
                o = json.loads(ln)
                verdicts[o["id"]] = o
    idx = index()
    by = a.by or f"work sweep {dt.date.today().isoformat()} (static check)"
    stats = Counter()
    for iid, o in verdicts.items():
        it, seen = idx.get(iid), snap.get(iid, {})
        if it is None:
            print(f"SKIP {iid}: no such item")
            continue
        if seen and it["status"] != seen.get("status"):
            print(f"SKIP {iid}: status changed since the snapshot ({seen.get('status')} → {it['status']})")
            continue
        v = o["verdict"]
        status = {"done": "done", "duplicate": "superseded", "superseded": "superseded", "in_progress": "in_progress"}.get(v)
        if it["status"] == "in_progress" and v in ("open", "partial"):
            status = "open"
        notes = []
        cur = [x.get("command", "") for x in it.get("verify") or []]
        verify = None
        sug = (o.get("verify_suggestion") or "").strip()
        if sug and (o.get("verify_sound") is False or not cur):
            good = validate_suggestion(sug, want_green=v in ("done", "in_progress"))
            if good:
                verify = [good]
            elif o.get("verify_sound") is False:
                notes.append(f"The [[verify]] command is unsound. Proposed replacement, not yet validated: `{sug}`.")
        if verify is None and v in ("open", "partial"):
            passing = [c for c in cur if static_prefix(c) == c and run_shell(c, 60) == 0]
            if passing:
                verify = [c for c in cur if c not in passing]
                notes += [f"Removed [[verify]] `{c}`: it passes while the problem still exists." for c in passing]
        anchors = None
        if o.get("anchors"):
            good = [x for x in o["anchors"] if isinstance(x, str) and valid_anchor(x)]
            if any("/" in x for x in good) and good != it.get("anchors"):
                anchors = good
        closed = None
        if status in ("done", "superseded"):
            ev = o.get("evidence", "")
            if v == "duplicate":
                ev = f"Duplicate of {o.get('duplicate_of')} (the older item; keep that ID). {ev}"
            closed = {"at": dt.date.today().isoformat(), "commit": o.get("commit") if v == "done" else None, "by": by, "evidence": ev}
        note = (o.get("note") or "").strip()
        if note:
            today = dt.date.today().isoformat()
            notes.insert(0, note if today in note[:60] else f"Checked {today}: {note}")
        text = rewrite_item(it, status=status, closed=closed, verify=verify, anchors=anchors,
                            duplicate_of=o.get("duplicate_of") if v == "duplicate" else None,
                            verified=v != "unclear", rev=seen.get("head"), note="\n\n".join(notes) or None)
        stats[v] += 1
        if not a.dry_run:
            move(it, text, home_dir(status or it["status"]))
    print(("would apply " if a.dry_run else "applied ") + json.dumps(stats))


# ---------------------------------------------------------------- new / park

BODY_TEMPLATE = """## Problem

What is wrong or missing, as observed: the symptom, the command or input that shows it, the actual vs expected result.

## Why it matters

Which goal this serves (see work/goals.toml) and what it unblocks or puts at risk. Related items by ID.

## Where

The code involved (explain the anchors above): files, functions, and the entry point that reaches them.

## Current state

What exists today, what is already partly fixed (with commits), and what is known about the cause.

## Plan

The suggested approach, step by step. If there is a real design choice, name the options and the trade-off.

## Done when

Observable acceptance criteria. The [[verify]] command must fail before the fix and pass after it.

## Notes

Constraints (files not to touch, decisions already made, risky areas), and anything a worker should know first.
"""


def comma_list(value) -> list[str]:
    return [x.strip() for x in (value or "").split(",") if x.strip()]


def new_problems(a) -> list[str]:
    """Why `new` must not write the item: a field `check` would refuse, or a verify command that `lint_verify` flags."""
    probs = []
    if a.goal and a.goal not in {g["key"] for g in load_goals()}:
        probs.append(f"goal {a.goal!r} is not in work/goals.toml")
    lanes = load_lanes()
    if a.lane and lanes and a.lane not in (lanes.get("lane") or {}):
        probs.append(f"lane {a.lane!r} is not in work/lanes.toml")
    if a.milestone and lanes.get("milestones") is not None and a.milestone not in lanes["milestones"]:
        probs.append(f"milestone {a.milestone!r} is not one of work/lanes.toml's milestones")
    idx = index() if (a.parent or a.depends_on or a.blocks) else {}
    if a.parent and idx.get(a.parent, {}).get("kind") != "spec":
        probs.append(f"parent {a.parent!r} is not a spec item")
    if a.hold is not None and not a.hold.strip():
        probs.append("--hold needs a reason")
    probs += [f"anchor {x!r} does not exist" for x in a.anchor if not valid_anchor(x)]
    probs += [f"verify {cmd!r} {w}" for cmd in a.verify for w in lint_verify(cmd)]
    for flag, value in (("--depends-on", a.depends_on), ("--blocks", a.blocks)):
        probs += [f"{flag}: {x!r} is not a known item" for x in comma_list(value) if x not in idx]
    probs += [f"--related: {x!r} is not an item id" for x in comma_list(a.related) if not ID_RE.match(x)]
    if a.kind in ("gap", "bug", "regression"):
        if not a.anchor:
            probs.append(f"a {a.kind} needs at least one --anchor")
        if not a.verify and not a.no_verify_yet:
            probs.append(f"a {a.kind} needs a --verify (or --no-verify-yet when none can be written yet)")
    if a.body_file and not Path(a.body_file).is_file():
        probs.append(f"--body-file {a.body_file} is not a file")
    return probs


def new_text(a, iid: str, created: str, body: str) -> str:
    """The item file `new` writes, its fields in the order of work/README.md's example."""
    today = dt.date.today().isoformat()
    lst = lambda xs: "[" + ", ".join(tomlstr(x) for x in xs) + "]"  # noqa: E731
    fm = ["+++", f'id = "{iid}"', f'kind = "{a.kind}"', f"title = {tomlstr(a.title)}", f'status = "{a.status}"',
          f'triage = "{a.triage}"', f'severity = "{a.severity}"']
    fm += [f"goal = {tomlstr(a.goal)}"] if a.goal else []
    fm += [f"milestone = {tomlstr(a.milestone)}"] if a.milestone else []
    fm += [f"rank = {a.rank}"] if a.rank is not None else []
    fm += [f'size = "{a.size}"'] if a.size else []
    fm += [f"hold = {tomlstr(a.hold)}"] if a.hold else []
    fm += [f"subsystem = {lst(comma_list(a.subsystem) or ['unknown'])}", f"created = {created}", f"updated = {today}"]
    fm += [f"last_verified = {today}"] if a.triage == "verified" else []
    fm += [f"source = {tomlstr(a.source)}"]
    fm += [f"discovered_from = {tomlstr(a.discovered_from)}"] if a.discovered_from else []
    fm += [f"anchors = {lst(a.anchor)}"]
    fm += [f"doc = {tomlstr(a.doc)}"] if a.doc else []
    fm += [f"lane = {tomlstr(a.lane)}"] if a.lane else []
    fm += [f"parent = {tomlstr(a.parent)}"] if a.parent else []
    fm += [f"links = {{ depends_on = {lst(comma_list(a.depends_on))}, blocks = {lst(comma_list(a.blocks))}, "
           f'related = {lst(comma_list(a.related))}, supersedes = [], duplicate_of = "" }}']
    for cmd in a.verify:
        fm += ["", "[[verify]]", f"command = {tomlstr(cmd)}"]
    return "\n".join(fm + ["+++", "", body if body.endswith("\n") else body + "\n"])


@holds_items_lock
def cmd_new(a):
    problems = new_problems(a)
    if problems:
        sys.exit("new: refused:\n" + "\n".join(f"  - {p}" for p in problems))
    created = a.created or dt.date.today().isoformat()
    iid = make_id(a.kind, a.title, created, a.source)
    root = ROOTS[a.root] / home_dir(a.status)
    path = root / f"{iid}-{slug(a.title)}.md"
    if path.exists():
        iid = make_id(a.kind, a.title, created, a.source, 8)
        path = root / f"{iid}-{slug(a.title)}.md"
    text = new_text(a, iid, created, Path(a.body_file).read_text() if a.body_file else BODY_TEMPLATE)
    if a.dry_run:
        print(text, end="")
        return
    root.mkdir(parents=True, exist_ok=True)
    atomic_write_text(path, text)
    print(path.relative_to(REPO))


@holds_items_lock
def cmd_park(a):
    today, idx = dt.date.today().isoformat(), index()
    for iid in a.ids:
        it = idx.get(iid)
        if it is None or it.get("status") not in OPEN:
            sys.exit(f"{iid}: not found or not open")
        prev = it["status"]

        def edit(fm):
            fm = re.sub(r'^status = "[a-z_]+"$', 'status = "parked"', fm, count=1, flags=re.M)
            fm = re.sub(r"^updated = .*$", f"updated = {today}", fm, count=1, flags=re.M)
            return fm + f'\n\n[parked]\nat = {today}\nfrom_status = "{prev}"\nreason = {tomlstr(a.reason)}'

        move(it, edit_front(it["_path"], edit), "parked")
    print(f"parked {len(a.ids)}")


@holds_items_lock
def cmd_unpark(a):
    today, idx = dt.date.today().isoformat(), index()
    for iid in a.ids:
        it = idx.get(iid)
        if it is None or it.get("status") != "parked":
            sys.exit(f"{iid}: not found or not parked")
        prev = (it.get("parked") or {}).get("from_status", "open")

        def edit(fm):
            fm = re.sub(r"\n*\[parked\]\n(?:[a-z_]+ = [^\n]*(?:\n|$))*", "\n\n", fm)
            fm = re.sub(r'^status = "parked"$', f'status = "{prev}"', fm, count=1, flags=re.M)
            fm = re.sub(r"^updated = .*$", f"updated = {today}", fm, count=1, flags=re.M)
            return re.sub(r"\n{3,}", "\n\n", fm).rstrip("\n")

        move(it, edit_front(it["_path"], edit), home_dir(prev))
    print(f"unparked {len(a.ids)}")


@holds_items_lock
def cmd_tidy(a):
    """Move every item whose file is not in its status's folder (for example an item closed by an older work.py, or on
    a branch merged from before the folders existed)."""
    moved = []
    for key in ROOTS:
        for it in load(key)[0]:
            home = home_dir(it.get("status"))
            if it["_dir"] != home:
                move(it, it["_path"].read_text(), home)
                moved.append(f"{it['id']} → {key}/{home}/")
    print("\n".join(moved + [f"tidy: moved {len(moved)}"]))


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sp = ap.add_subparsers(dest="cmd", required=True)
    p = sp.add_parser("id"); p.add_argument("--kind", required=True, choices=PREFIX); p.add_argument("--title", required=True)
    p.add_argument("--created", required=True); p.add_argument("--source", required=True)
    p = sp.add_parser("new"); p.add_argument("--kind", required=True, choices=PREFIX); p.add_argument("--title", required=True)
    p.add_argument("--source", required=True); p.add_argument("--created"); p.add_argument("--root", default="work", choices=ROOTS)
    p.add_argument("--subsystem"); p.add_argument("--severity", default="p2", choices=SEV)
    p.add_argument("--status", default="open", choices=sorted(STATUSES - {"parked"})); p.add_argument("--triage", default="unverified", choices=sorted(TRIAGE))
    p.add_argument("--goal"); p.add_argument("--lane"); p.add_argument("--parent"); p.add_argument("--milestone")
    p.add_argument("--size", choices=SIZES); p.add_argument("--rank", type=int); p.add_argument("--hold")
    p.add_argument("--discovered-from"); p.add_argument("--doc")
    p.add_argument("--anchor", action="append", default=[], help="repeatable; path or path::symbol")
    p.add_argument("--verify", action="append", default=[], help="repeatable; checked with lint_verify")
    p.add_argument("--depends-on", help="comma list of ids"); p.add_argument("--related", help="comma list of ids")
    p.add_argument("--blocks", help="comma list of ids"); p.add_argument("--body-file", help="replaces the body template")
    p.add_argument("--no-verify-yet", action="store_true", help="let a gap, bug or regression start without --verify")
    p.add_argument("--dry-run", action="store_true", help="print the file instead of writing it")
    p = sp.add_parser("park"); p.add_argument("ids", nargs="+"); p.add_argument("--reason", required=True)
    p = sp.add_parser("unpark"); p.add_argument("ids", nargs="+")
    sp.add_parser("tidy")
    p = sp.add_parser("close"); p.add_argument("id"); p.add_argument("--evidence", required=True)
    p.add_argument("--status", default="done", choices=["done", "wontfix", "superseded"]); p.add_argument("--commit")
    p.add_argument("--run-id"); p.add_argument("--by"); p.add_argument("--duplicate-of"); p.add_argument("--force", action="store_true")
    p.add_argument("--model", help="the model that did the work"); p.add_argument("--assist", help="a second executor that helped")
    p.add_argument("--executor", choices=EXECUTORS, help="who executed it, when its claim does not say")
    p.add_argument("--via", choices=VIAS, help="how it was picked up, when its claim does not say")
    p.add_argument("--session", help="the events file to log to (default: $WORK_SESSION, else --by)")
    p = sp.add_parser("sync"); p.add_argument("--dry-run", action="store_true")
    p = sp.add_parser("drift"); p.add_argument("--json", action="store_true"); p.add_argument("--stale-days", type=int, default=STALE_DAYS)
    p = sp.add_parser("touched"); p.add_argument("--rev", default="HEAD")
    p = sp.add_parser("verify"); p.add_argument("ids", nargs="*"); p.add_argument("--closed-since"); p.add_argument("--static-only", action="store_true")
    p = sp.add_parser("retire-verify", help="mark a done item's [[verify]] superseded by a later change; verify stops running it")
    p.add_argument("id"); p.add_argument("--index", type=int, required=True, help="which [[verify]] (the first is 1)")
    p.add_argument("--reason", required=True, help='why it can no longer pass; stored as superseded = "<today>: <reason>"')
    p.add_argument("--by", help="the commit or item id that superseded it (default: HEAD)")
    p.add_argument("--static-only", action="store_true", help="judge it by its static part; never run a cargo/npm/network step")
    p = sp.add_parser("apply-verdicts"); p.add_argument("files", nargs="+"); p.add_argument("--snapshot", required=True)
    p.add_argument("--dry-run", action="store_true"); p.add_argument("--by")
    sp.add_parser("hook")
    p = sp.add_parser("next"); p.add_argument("--n", type=int, default=1); p.add_argument("--goal"); p.add_argument("--max-size", choices=SIZES)
    p.add_argument("--json", action="store_true")
    p.add_argument("--ignore-worktrees", action="store_true", help="do not treat files other worktrees are changing as busy")
    p.add_argument("--lane", help="pick only this lane (none: items without a lane), within its cap")
    p.add_argument("--mix", help='quotas per lane, such as "rust-hot=1,rust-cold=2,paper=2", within lane caps and pools')
    p = sp.add_parser("claim"); p.add_argument("ids", nargs="+"); p.add_argument("--by", required=True); p.add_argument("--branch")
    p.add_argument("--worktree"); p.add_argument("--force", action="store_true")
    p.add_argument("--session", help="the events file to log to (default: $WORK_SESSION, else --by)")
    p.add_argument("--executor", choices=EXECUTORS, help="who executes the item")
    p.add_argument("--via", choices=VIAS, help="how it was picked up")
    p.add_argument("--size", choices=SIZES, help="the size judged before work starts (default: the item's size)")
    p.add_argument("--renew", action="store_true", help="restart the clock of a claim you hold (S 8 h, M 24 h, L 72 h)")
    p.add_argument("--ignore-worktrees", action="store_true", help="do not refuse files other worktrees are changing")
    p = sp.add_parser("release"); p.add_argument("ids", nargs="+")
    p.add_argument("--reason", choices=RELEASE_REASONS, help="why the item goes back unfinished")
    p.add_argument("--session", help="the events file to log to (default: $WORK_SESSION, else the claim's session)")
    p = sp.add_parser("claims"); p.add_argument("--prune", action="store_true", help="drop the claims of closed items")
    p = sp.add_parser("event", help="log a merge, post-merge verify, escape or intervention (main checkout only)")
    p.add_argument("kind", choices=["merged", "post-verify", "escape", "intervention"]); p.add_argument("id")
    p.add_argument("--merge-sha"); p.add_argument("--conflicts", type=int); p.add_argument("--fixups", type=int)
    p.add_argument("--rc", type=int); p.add_argument("--caused-by"); p.add_argument("--branch")
    p.add_argument("--session"); p.add_argument("--by")
    p = sp.add_parser("check"); p.add_argument("--strict", action="store_true", help="treat verify-command lint warnings as errors")
    p.add_argument("--lint", action="store_true", help="list verify-command lint warnings")
    sp.add_parser("render")
    p = sp.add_parser("list", help="one line per item (read-only)"); p.add_argument("--goal"); p.add_argument("--lane")
    p.add_argument("--kind", choices=sorted(PREFIX)); p.add_argument("--parent"); p.add_argument("--json", action="store_true")
    p.add_argument("--status", default="open", help="open (the default: open, in_progress or blocked), all, or one status")
    p = sp.add_parser("show", help="an item with its children, dependents and claim (read-only)"); p.add_argument("id")
    p.add_argument("--json", action="store_true")
    p = sp.add_parser("status", help="open, claimed and done counts by goal, lane and epic (read-only)")
    p.add_argument("--json", action="store_true")
    a = ap.parse_args()
    simple = {"new": cmd_new, "park": cmd_park, "unpark": cmd_unpark, "tidy": cmd_tidy, "close": cmd_close, "sync": cmd_sync, "drift": cmd_drift,
              "touched": cmd_touched, "verify": cmd_verify, "retire-verify": cmd_retire_verify,
              "apply-verdicts": cmd_apply_verdicts, "hook": cmd_hook,
              "next": cmd_next, "claim": cmd_claim, "release": cmd_release, "claims": cmd_claims, "event": cmd_event,
              "list": cmd_list, "show": cmd_show, "status": cmd_status}
    if a.cmd == "id":
        print(make_id(a.kind, a.title, a.created, a.source)); return
    if a.cmd in simple:
        simple[a.cmd](a); return
    all_errs, warns, lane_warns, total = [], [], [], 0
    lanes = load_lanes()
    # render writes the views from the items it reads: it holds the item lock across both.
    with items_lock() if a.cmd == "render" else contextlib.nullcontext():
        for key in ROOTS:
            items, errs = load(key)
            errs += validate(items)
            errs += stale_done_verifies(items) if a.cmd == "check" else []
            all_errs += errs
            total += len(items)
            for it in items if a.cmd == "check" and (getattr(a, "lint", False) or getattr(a, "strict", False)) else []:
                if it.get("status") in OPEN:
                    for v in it.get("verify") or []:
                        warns += [f"{it['_path'].relative_to(REPO)}: [[verify]] {w}" for w in lint_verify(v.get("command", ""))]
                    lane_warns += [f"{it['_path'].relative_to(REPO)}: {w}" for w in lane_lint(it, lanes)]
            if a.cmd == "render" and ROOTS[key].exists():
                print(key, "open/verified/unverified/closed/parked =", render_root(key, items))
    if a.cmd == "check" and getattr(a, "strict", False):
        all_errs += warns
    lint = a.cmd == "check" and getattr(a, "lint", False)
    hint = "" if lint or getattr(a, "strict", False) else " (list them: check --lint)"
    print(f"{total} items; {len(all_errs)} problems" + (f"; {len(warns)} verify-command warnings{hint}" if warns and a.cmd == "check" else ""))
    for e in all_errs[:200]:
        print("  ", e)
    if lint:
        for w in warns:
            print("   warning:", w)
        if lane_warns:
            print(f"{len(lane_warns)} items have anchors outside their lane's paths (work/lanes.toml):")
            for w in lane_warns:
                print("   lane:", w)
    sys.exit(1 if all_errs else 0)


if __name__ == "__main__":
    main()
