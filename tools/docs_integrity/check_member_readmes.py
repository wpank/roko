#!/usr/bin/env python3
"""Check that every workspace member has a README and that docs/README.md links it.

A crate's README says what the crate is for, its main types, its invariants and
how to test it (docs/README.md, "Where new writing goes"). This check keeps that
true as members come and go:

- every member of the default workspace (`members` in the root Cargo.toml) has a
  README.md beside its Cargo.toml;
- the chain workspace (chain/Cargo.toml) has one README, chain/README.md, that
  names each of its members' directories;
- docs/README.md links each of those READMEs.

It reads only the two manifests and Markdown, so it needs no cargo and runs in
Docs Lint. The link checker (check_markdown_links.py) checks what the READMEs
link to.
"""

from __future__ import annotations

import argparse
import re
import sys
import tomllib
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parent.parent.parent
DOCS_INDEX = "docs/README.md"
CHAIN_MANIFEST = "chain/Cargo.toml"
CHAIN_README = "chain/README.md"
_LINK_RE = re.compile(r"\]\(([^)\s#]+)(?:#[^)\s]*)?\)")


def _members(root: Path, manifest: str) -> list[Path]:
    path = root / manifest
    members = tomllib.loads(path.read_text(encoding="utf-8"))["workspace"]["members"]
    found: list[Path] = []
    for member in members:
        if any(char in member for char in "*?["):
            found.extend(sorted(p for p in path.parent.glob(member) if (p / "Cargo.toml").is_file()))
        else:
            found.append((path.parent / member).resolve())
    return found


def _linked(root: Path, index: Path) -> set[Path]:
    text = index.read_text(encoding="utf-8")
    return {(index.parent / target).resolve() for target in _LINK_RE.findall(text)}


def check(root: Path) -> list[str]:
    """Return one message per problem; an empty list means every README is in place."""
    root = root.resolve()
    problems: list[str] = []
    index = root / DOCS_INDEX
    linked = _linked(root, index) if index.is_file() else set()
    if not index.is_file():
        problems.append(f"{DOCS_INDEX} does not exist")

    wanted: list[Path] = []
    for member in _members(root, "Cargo.toml"):
        readme = member / "README.md"
        if readme.is_file():
            wanted.append(readme)
        else:
            problems.append(f"{readme.relative_to(root).as_posix()}: workspace member has no README")

    if (root / CHAIN_MANIFEST).is_file():
        chain_readme = root / CHAIN_README
        if chain_readme.is_file():
            wanted.append(chain_readme)
            text = chain_readme.read_text(encoding="utf-8")
            for member in _members(root, CHAIN_MANIFEST):
                if not re.search(rf"(?<![\w-]){re.escape(member.name)}(?![\w-])", text):
                    problems.append(f"{CHAIN_README}: does not name chain workspace member {member.name}")
        else:
            problems.append(f"{CHAIN_README}: the chain workspace has no README")

    for readme in wanted:
        if index.is_file() and readme.resolve() not in linked:
            problems.append(f"{DOCS_INDEX}: does not link {readme.relative_to(root).as_posix()}")
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.parse_args(argv)
    problems = check(REPO_ROOT)
    if problems:
        for problem in problems:
            print(problem, file=sys.stderr)
        print(f"Member README check failed with {len(problems)} problem(s).", file=sys.stderr)
        return 1
    print("Every workspace member has a README, and docs/README.md links each one.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
