#!/usr/bin/env python3
"""Check that every Mermaid diagram in the maintained docs parses.

The docs site (docs/v3) draws each ```mermaid fence of its pages in the reader's browser:
vitepress-plugin-mermaid hands the fence's text to mermaid.render. A fence Mermaid cannot parse shows
as an empty box, with the error only in the browser's console, and nothing else fails: building the
site does not parse the diagrams. bug-6a1f05 found three such fences. GitHub draws the Mermaid
fences of README.md and docs/ARCHITECTURE.md the same way, with an error box for one that does not
parse.

This tool collects the Mermaid fences of the Markdown the link check reads (check_markdown_links.py's
default inputs, which include docs/v3), the way markdown-it reads fences, and has Mermaid itself
parse each one: mermaid_parse.mjs, next to this file, loads Mermaid from docs/v3/node_modules, the
version docs/v3's lock file installs and the site draws with (GitHub's own Mermaid may differ). It
exits 1 naming the file and opening line of each diagram that does not parse, with Mermaid's
message, and exits 2 when it cannot run Mermaid: no `node` on PATH, or no docs/v3/node_modules (run
`npm ci` in docs/v3). It parses and does not draw, so a diagram that parses but fails to lay out in a
browser passes.

It also names each line that holds a `\\n` (a backslash and an n) that Mermaid prints as those two
characters (bug-437240). Mermaid breaks the line of a flowchart's or block diagram's plain label at
`\\n`, but every other diagram type, state and sequence diagrams among them, prints it, and so does a
markdown string ("`...`") in any type. `<br/>` breaks the line in all of those but a timeline, which
reads only `<br>`. Mermaid 11.17's drawing, checked in a browser, is the source of these rules.

Docs Lint installs docs/v3's packages and runs it. Given paths (repository-relative Markdown files,
directories or globs), it checks those instead.
"""

from __future__ import annotations

import argparse
import dataclasses
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

try:
    from tools.docs_integrity.check_markdown_links import DEFAULT_INPUTS, DEFAULT_LIMITS, discover_files
except ImportError:  # run as a script: this file's directory is on sys.path, the repository root is not
    from check_markdown_links import DEFAULT_INPUTS, DEFAULT_LIMITS, discover_files


REPO_ROOT = Path(__file__).resolve().parent.parent.parent
SITE = "docs/v3"
PARSER = Path(__file__).resolve().parent / "mermaid_parse.mjs"
# An opening fence: up to three spaces, three or more backticks or tildes, then the info string.
_OPENING = re.compile(r"^(?P<indent> {0,3})(?P<marker>`{3,}|~{3,})(?P<info>.*)$")
# The end of a Mermaid fence's opening line, wherever on the line it starts.
_MERMAID_OPENING = re.compile(r"(?:`{3,}|~{3,})[ \t]*mermaid[ \t]*$")
# The diagram types whose plain labels Mermaid breaks at a `\n`: it draws them through
# nonMarkdownToHTML, which turns `\n` into a line break. The flowchart family and block diagrams.
_BREAKS_AT_BACKSLASH_N = frozenset({"graph", "flowchart", "flowchart-elk", "block", "block-beta"})
# A markdown string label, which prints `\n` in every diagram type.
_MARKDOWN_STRING = re.compile(r'"`.*?`"', re.DOTALL)
_BACKSLASH_N = re.compile(r"\\n")


class MermaidUnavailable(Exception):
    """Mermaid cannot run here: no node, or the site's packages are not installed."""


@dataclasses.dataclass(frozen=True)
class Diagram:
    path: str  # relative to the repository root
    line: int  # its opening fence's line, from 1
    text: str


def diagrams(text: str) -> tuple[list[tuple[int, str]], list[int]]:
    """The Mermaid diagrams of a Markdown text as (opening fence's line, diagram text), and the lines this scan cannot read.

    It reads fences as markdown-it does. A fence is a diagram when its info string, trimmed, is
    `mermaid`: the test vitepress-plugin-mermaid applies. The diagram is the lines up to the closing
    fence (the same character, at least as many, up to three spaces in, nothing after), or to the end
    of the text when there is none, each without up to the opening fence's indentation and each
    ending in a newline. A fence inside another fence is the outer fence's text.

    The second list holds each line outside every fence that ends the way a Mermaid fence's opening
    does but is not one: a fence in a quote, or one in a list item four or more spaces in. markdown-it
    draws those and this scan does not read them, so the check reports them instead of passing them.
    """
    lines = text.replace("\r\n", "\n").replace("\r", "\n").split("\n")
    if lines[-1] == "":  # a final newline ends the last line; it starts no new one
        lines.pop()
    found: list[tuple[int, str]] = []
    unread: list[int] = []
    index = 0
    while index < len(lines):
        opening = _OPENING.match(lines[index])
        if opening is None or (opening["marker"][0] == "`" and "`" in opening["info"]):
            if _MERMAID_OPENING.search(lines[index]):
                unread.append(index + 1)
            index += 1
            continue
        marker, indent = opening["marker"], len(opening["indent"])
        closing = re.compile(rf"^ {{0,3}}{re.escape(marker[0])}{{{len(marker)},}}[ \t]*$")
        end = index + 1
        while end < len(lines) and not closing.match(lines[end]):
            end += 1
        if opening["info"].strip() == "mermaid":
            body = lines[index + 1 : end]
            found.append((index + 1, "".join(_dedent(line, indent) + "\n" for line in body)))
        index = end + 1
    return found, unread


def _dedent(line: str, indent: int) -> str:
    """`line` without up to `indent` leading spaces."""
    return line[min(indent, len(line) - len(line.lstrip(" "))) :]


def _body_start(lines: list[str]) -> int:
    """The index of a diagram's first line after its front matter (a `---` line, settings, a `---` line)."""
    if lines and lines[0].rstrip() == "---":
        for index in range(1, len(lines)):
            if lines[index].rstrip() == "---":
                return index + 1
    return 0


def diagram_type(text: str) -> str | None:
    """The keyword a diagram opens with (`flowchart`, `stateDiagram-v2`, ...), after its front matter and `%%` lines."""
    lines = text.split("\n")
    for line in lines[_body_start(lines) :]:
        stripped = line.strip()
        if stripped and not stripped.startswith("%%"):
            return stripped.split()[0]
    return None


def printed_newlines(text: str) -> list[int]:
    """The lines of a diagram's text, from 1, that hold a `\\n` Mermaid prints as text (see the module doc).

    A `%%` comment line is not drawn, nor is the front matter.
    """
    lines = text.split("\n")
    start = _body_start(lines)
    body = "\n".join(lines[start:])
    if diagram_type(text) in _BREAKS_AT_BACKSLASH_N:
        spans = [match.span() for match in _MARKDOWN_STRING.finditer(body)]
    else:
        spans = [(0, len(body))]
    found: set[int] = set()
    for begin, end in spans:
        for match in _BACKSLASH_N.finditer(body, begin, end):
            index = start + body.count("\n", 0, match.start())
            if not lines[index].lstrip().startswith("%%"):
                found.add(index + 1)
    return sorted(found)


def collect(root: Path, inputs: list[str]) -> tuple[list[Diagram], list[str]]:
    """The Mermaid diagrams of the Markdown files at `inputs`, and one message per problem.

    `inputs` are what check_markdown_links.py takes: repository-relative files, directories (every
    Markdown file below one, outside node_modules) and globs.
    """
    root = root.resolve()
    files, findings = discover_files(root, inputs, DEFAULT_LIMITS)
    problems = [str(finding) for finding in findings]
    found: list[Diagram] = []
    for file in files:
        display = file.relative_to(root).as_posix()
        fenced, unread = diagrams(file.read_text(encoding="utf-8"))
        found += [Diagram(display, line, text) for line, text in fenced]
        problems += [
            f"{display}:{line}: a Mermaid fence in a quote or a list item, which this check does not read: "
            "put it at the start of a line of its own"
            for line in unread
        ]
    if not found and not problems:
        problems.append(f"no Mermaid diagram in {', '.join(inputs)}: nothing was checked")
    return found, problems


def parse(texts: list[str], site: Path) -> tuple[str, list[str | None]]:
    """Mermaid's version and, for each text, None when Mermaid parses it or else Mermaid's message.

    Mermaid comes from `site`'s node_modules. Raises MermaidUnavailable when it cannot run.
    """
    node = shutil.which("node")
    if node is None:
        raise MermaidUnavailable("no node on PATH: install Node.js 22 or later")
    if not (site / "node_modules" / "mermaid").is_dir():
        raise MermaidUnavailable(f"{site}/node_modules has no mermaid: run npm ci in {site}")
    result = subprocess.run(
        [node, str(PARSER), str(site)],
        input=json.dumps(texts),
        capture_output=True,
        text=True,
        timeout=600,
        check=False,
    )
    if result.returncode != 0:
        raise MermaidUnavailable(f"{PARSER.name} failed: {result.stderr.strip()}")
    output = json.loads(result.stdout)
    if len(output["errors"]) != len(texts):
        raise MermaidUnavailable(f"{PARSER.name} answered for {len(output['errors'])} of {len(texts)} diagrams")
    return output["mermaid"], output["errors"]


def check(root: Path, inputs: list[str], site: Path) -> tuple[list[str], str]:
    """One message per problem in the Mermaid diagrams at `inputs`, and a line saying what was checked."""
    found, problems = collect(root, inputs)
    if not found:
        return problems, "no diagram was parsed"
    version, errors = parse([diagram.text for diagram in found], site)
    for diagram, error in zip(found, errors):
        if error is not None:
            message = "\n".join(f"    {line}" for line in error.strip().splitlines())
            problems.append(f"{diagram.path}:{diagram.line}: this Mermaid diagram does not parse:\n{message}")
        kind = diagram_type(diagram.text)
        label = f"{kind} markdown string" if kind in _BREAKS_AT_BACKSLASH_N else f"{kind} label"
        problems += [
            f"{diagram.path}:{diagram.line + line}: Mermaid prints this {label}'s \\n as text: "
            f"break the line with {'<br>' if kind == 'timeline' else '<br/>'}"
            for line in printed_newlines(diagram.text)
        ]
    files = len({diagram.path for diagram in found})
    return problems, f"{_count(len(found), 'Mermaid diagram')} in {_count(files, 'file')}, parsed with mermaid {version}"


def _count(number: int, noun: str) -> str:
    return f"{number} {noun}" if number == 1 else f"{number} {noun}s"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument(
        "paths",
        nargs="*",
        default=list(DEFAULT_INPUTS),
        help="repository-relative Markdown files, directories or globs (default: the link check's inputs)",
    )
    args = parser.parse_args(argv)
    try:
        problems, checked = check(REPO_ROOT, args.paths, REPO_ROOT / SITE)
    except MermaidUnavailable as error:
        print(f"Cannot run Mermaid: {error}", file=sys.stderr)
        return 2
    if problems:
        for problem in problems:
            print(problem, file=sys.stderr)
        print(f"Mermaid check failed with {len(problems)} problem(s) ({checked}).", file=sys.stderr)
        return 1
    print(f"Every diagram parses, and no label holds a \\n that Mermaid prints: {checked}.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
