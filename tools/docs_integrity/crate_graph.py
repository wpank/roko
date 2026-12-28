#!/usr/bin/env python3
"""Write the crate data the docs site's crate drawings read, and the page section drawn from it; with --check, check both.

The docs site (docs/v3) draws roko's crates twice: the 2D Architecture Explorer
(.vitepress/components/ArchitectureExplorer.vue, on explorer/architecture.md) and the 3D crate
graph (.vitepress/components/CrateGraph3D.vue). Both import one file,
docs/v3/.vitepress/data/crates.json, which this tool writes from two sources:

- docs/v3/.vitepress/data/crates.toml, written by hand: the tiers the drawings group crates into
  and, for each crate drawn, its tier, its docs page and a one-line description;
- each workspace member's Cargo.toml: its layer (`[package.metadata.roko] layer`, what the Layer
  Check enforces) and its normal dependencies on other members, from `[dependencies]` and every
  `[target.<cfg>.dependencies]`. An optional dependency is listed too, under `optional` with the
  features that turn it on. Dev- and build-dependencies are not edges of the graph.

It also writes the section of explorer/architecture.md between the `crate-graph` markers
(SECTION_START, SECTION_END): the same graph as a static Mermaid diagram, for viewers that do not
run the interactive drawing (GitHub's Markdown view renders Mermaid but no Vue component), and a
table per tier of each crate's layer and description. The diagram leaves out an edge that a longer
path implies (`_edges`), as explorer/crate-map.md does, so it stays readable.

The drawings and the page used to carry crate tables and dependency lists of their own, with line,
test and route counts, that went stale (gap-b57fd6, gap-6918e1). Now no count is written anywhere
and every edge is a manifest's.

With --check it writes nothing and exits 1 when crates.json or the page section is not what it
would write, when the page has no section, when a member that declares a layer has no entry in
crates.toml, or when an entry names a crate that is not a member, a field it does not know, a tier
crates.toml does not define, or a docs page that does not exist. It reads only TOML, JSON, Markdown
and file names, so it needs no cargo and runs in Docs Lint.
"""

from __future__ import annotations

import argparse
import json
import sys
import tomllib
from pathlib import Path

try:
    from tools.docs_integrity.check_member_readmes import _members
except ImportError:  # run as a script: this file's directory is on sys.path, the repository root is not
    from check_member_readmes import _members


REPO_ROOT = Path(__file__).resolve().parent.parent.parent
SITE = "docs/v3"
EDITORIAL = f"{SITE}/.vitepress/data/crates.toml"
OUTPUT = f"{SITE}/.vitepress/data/crates.json"
PAGE = f"{SITE}/explorer/architecture.md"
SECTION_START = (
    "<!-- crate-graph: written by tools/docs_integrity/crate_graph.py from .vitepress/data/crates.toml "
    "and the workspace manifests -->"
)
SECTION_END = "<!-- /crate-graph -->"
ENTRY_FIELDS = ("tier", "page", "description")
GENERATED = (
    f"Written by tools/docs_integrity/crate_graph.py from {EDITORIAL} and the workspace manifests. "
    "Do not edit: change those and run the tool."
)


def _load(path: Path) -> dict:
    return tomllib.loads(path.read_text(encoding="utf-8"))


def _layer(manifest: dict) -> int | None:
    return manifest.get("package", {}).get("metadata", {}).get("roko", {}).get("layer")


def _package_of(key: str, spec: object, workspace_deps: dict) -> str:
    """The package a dependency entry names: its own `package` rename, the workspace entry's, or its key."""
    if isinstance(spec, dict):
        if "package" in spec:
            return spec["package"]
        if spec.get("workspace"):
            inherited = workspace_deps.get(key)
            if isinstance(inherited, dict) and "package" in inherited:
                return inherited["package"]
    return key


def _enabling_features(manifest: dict, key: str) -> set[str]:
    """The features that turn on the optional dependency `key`.

    A feature turns it on by naming `dep:<key>`, `<key>` or `<key>/<feature>` (`<key>?/<feature>` does
    not). While no feature names `dep:<key>`, cargo also gives the dependency an implicit feature named
    `<key>`.
    """
    features = manifest.get("features", {})
    enabling = {
        name
        for name, entries in features.items()
        if any(entry in (f"dep:{key}", key) or entry.startswith(f"{key}/") for entry in entries)
    }
    if not any(f"dep:{key}" in entries for entries in features.values()):
        enabling.add(key)
    return enabling


def _dependencies(manifest: dict, workspace_deps: dict, members: set[str]) -> tuple[list[str], dict]:
    """The members `manifest` depends on, sorted, and the optional ones among them with their features."""
    tables = [manifest.get("dependencies", {})]
    tables += [target.get("dependencies", {}) for target in manifest.get("target", {}).values()]
    required: set[str] = set()
    optional: dict[str, set[str]] = {}
    for table in tables:
        for key, spec in table.items():
            package = _package_of(key, spec, workspace_deps)
            if package not in members:
                continue
            if isinstance(spec, dict) and spec.get("optional"):
                optional.setdefault(package, set()).update(_enabling_features(manifest, key))
            else:
                required.add(package)
    deps = sorted(required | optional.keys())
    return deps, {name: sorted(optional[name]) for name in deps if name not in required}


def _page_exists(root: Path, page: str) -> bool:
    """Whether a site path such as `/05-AGENT` or `/depth/x/y#part` names a Markdown page of the site."""
    path = page.split("#", 1)[0]
    if not path.startswith("/"):
        return False
    relative = path.strip("/")
    site = root / SITE
    if path.endswith("/") or not relative:
        return (site / relative / "index.md").is_file()
    return (site / f"{relative}.md").is_file()


def build(root: Path) -> tuple[dict, list[str]]:
    """The crates.json document for the repository at `root`, and one message per problem found."""
    root = root.resolve()
    workspace_deps = _load(root / "Cargo.toml").get("workspace", {}).get("dependencies", {})
    manifests: dict[str, dict] = {}
    for member in _members(root, "Cargo.toml"):
        manifest = _load(member / "Cargo.toml")
        manifests[manifest["package"]["name"]] = manifest
    editorial = _load(root / EDITORIAL)
    tiers = editorial.get("tiers", [])
    tier_ids = {tier.get("id") for tier in tiers}
    entries = editorial.get("crates", {})

    problems: list[str] = []
    for tier in tiers:
        if set(tier) != {"id", "label"}:
            problems.append(f"{EDITORIAL}: a tier needs exactly an id and a label: {tier}")
    for name, manifest in manifests.items():
        if _layer(manifest) is not None and name not in entries:
            problems.append(f"{EDITORIAL}: no entry for {name}, a workspace member that declares a layer")

    crates = []
    for name, entry in entries.items():
        if name not in manifests:
            problems.append(f"{EDITORIAL}: {name} is not a workspace member")
            continue
        unknown = sorted(set(entry) - set(ENTRY_FIELDS))
        if unknown:
            problems.append(
                f"{EDITORIAL}: {name}: unknown field {', '.join(unknown)} "
                "(a crate's layer and dependencies come from its Cargo.toml)"
            )
        missing = [field for field in ENTRY_FIELDS if not entry.get(field)]
        if missing:
            problems.append(f"{EDITORIAL}: {name} has no {', '.join(missing)}")
            continue
        if entry["tier"] not in tier_ids:
            problems.append(f"{EDITORIAL}: {name}: tier {entry['tier']!r} is not one of its tiers")
        if not _page_exists(root, entry["page"]):
            problems.append(f"{EDITORIAL}: {name}: docs page {entry['page']} is not a page under {SITE}")
        deps, optional = _dependencies(manifests[name], workspace_deps, set(manifests))
        crates.append(
            {
                "name": name,
                "tier": entry["tier"],
                "layer": _layer(manifests[name]),
                "page": entry["page"],
                "description": entry["description"],
                "deps": deps,
                "optional": optional,
            }
        )
    return {"generated": GENERATED, "tiers": tiers, "crates": crates}, problems


def render(document: dict) -> str:
    return json.dumps(document, indent=2, ensure_ascii=False) + "\n"


def _edges(crates: list[dict]) -> list[tuple[str, str, list[str] | None]]:
    """The static diagram's edges: (crate, dependency, the features that turn it on, or None when it is required).

    An edge is left out when a path through the crate's other required dependencies reaches the same
    dependency. A path through an optional dependency implies nothing, since a build without that
    feature lacks it.
    """
    drawn = {crate["name"] for crate in crates}
    required = {crate["name"]: [dep for dep in crate["deps"] if dep not in crate["optional"]] for crate in crates}

    def reachable(starts: list[str]) -> set[str]:
        seen: set[str] = set()
        stack = list(starts)
        while stack:
            name = stack.pop()
            if name not in seen:
                seen.add(name)
                stack.extend(required.get(name, ()))
        return seen

    edges = []
    for crate in crates:
        name = crate["name"]
        for dep in crate["deps"]:
            others = [other for other in required[name] if other != dep]
            if dep in drawn and dep not in reachable(others):
                edges.append((name, dep, crate["optional"].get(dep)))
    return edges


def _node(name: str) -> str:
    """A crate's Mermaid node id: a hyphen in an id can read as part of an arrow."""
    return name.replace("-", "_")


def render_section(document: dict) -> str:
    """The Markdown between the page's crate-graph markers: the static diagram and a crate table per tier."""
    crates = document["crates"]
    tiers = [(tier, [crate for crate in crates if crate["tier"] == tier["id"]]) for tier in document["tiers"]]
    lines = [
        "::: details Static Mermaid fallback (for viewers without the interactive drawing)",
        "",
        "The graph the drawing above shows, as a Mermaid diagram: a box per tier, and an arrow from a crate to",
        "each crate it depends on, dotted when the dependency is optional and labelled with the features that",
        "turn it on. An arrow that a longer path of required dependencies implies is left out.",
        "",
        "```mermaid",
        "graph TB",
    ]
    for tier, members in tiers:
        if members:
            lines.append(f'    subgraph tier_{tier["id"]}["{tier["label"]}"]')
            lines.append("        direction LR")
            lines += [f'        {_node(crate["name"])}["{crate["name"]}"]' for crate in members]
            lines.append("    end")
    lines.append("")
    for name, dep, features in _edges(crates):
        arrow = "-->" if features is None else f'-.->|"{", ".join(features)}"|'
        lines.append(f"    {_node(name)} {arrow} {_node(dep)}")
    lines.append("")
    lines += [f'    click {_node(crate["name"])} "{crate["page"]}"' for crate in crates]
    lines += [
        "```",
        "",
        ":::",
        "",
        "## Component Quick Reference",
        "",
        "The tiers group crates by purpose, as the drawing does. They are not the layers the Layer Check",
        "enforces: a crate's layer is the one its manifest declares (`[package.metadata.roko] layer`), and no",
        "crate may depend on a crate of a higher layer.",
    ]
    for tier, members in tiers:
        if not members:
            continue
        lines += ["", f'### {tier["label"]} {{#tier-{tier["id"]}}}', ""]
        lines += ["| Crate | Layer | What it is |", "|-------|-------|------------|"]
        for crate in members:
            layer = "none" if crate["layer"] is None else crate["layer"]
            description = crate["description"].replace("|", "\\|")
            lines.append(f'| [{crate["name"]}]({crate["page"]}) | {layer} | {description} |')
    return "\n".join(lines)


def _splice(text: str, section: str) -> str | None:
    """`text` with `section` between its crate-graph markers, or None when it has no pair of them."""
    start = text.find(SECTION_START)
    end = text.find(SECTION_END, start + len(SECTION_START)) if start >= 0 else -1
    if end < 0:
        return None
    return f"{text[: start + len(SECTION_START)]}\n\n{section}\n\n{text[end:]}"


RUN = "run python3 tools/docs_integrity/crate_graph.py"
NO_SECTION = f"{PAGE} has no crate-graph section: put {SECTION_START} and {SECTION_END} where it goes"


def write(root: Path) -> tuple[dict, list[str]]:
    """Write crates.json and the page section; return the document, and the problems that kept both unwritten."""
    root = root.resolve()
    document, problems = build(root)
    page = root / PAGE
    spliced = _splice(page.read_text(encoding="utf-8"), render_section(document)) if page.is_file() else None
    if spliced is None:
        problems.append(NO_SECTION)
    if not problems:
        (root / OUTPUT).write_text(render(document), encoding="utf-8")
        page.write_text(spliced, encoding="utf-8")
    return document, problems


def check(root: Path) -> list[str]:
    """Return one message per problem; an empty list means crates.json and the page section are current."""
    root = root.resolve()
    document, problems = build(root)
    output = root / OUTPUT
    current = output.read_text(encoding="utf-8") if output.is_file() else None
    if current != render(document):
        problems.append(f"{OUTPUT} is not what {EDITORIAL} and the manifests give: {RUN}")
    page = root / PAGE
    text = page.read_text(encoding="utf-8") if page.is_file() else ""
    spliced = _splice(text, render_section(document))
    if spliced is None:
        problems.append(NO_SECTION)
    elif spliced != text:
        problems.append(f"{PAGE}'s crate-graph section is not what {EDITORIAL} and the manifests give: {RUN}")
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument(
        "--check",
        action="store_true",
        help="write nothing; exit 1 when crates.json or the page section is out of date, or crates.toml has a problem",
    )
    args = parser.parse_args(argv)
    if args.check:
        problems = check(REPO_ROOT)
    else:
        document, problems = write(REPO_ROOT)
    if problems:
        for problem in problems:
            print(problem, file=sys.stderr)
        print(f"Crate data check failed with {len(problems)} problem(s).", file=sys.stderr)
        return 1
    if args.check:
        print(f"{OUTPUT} and {PAGE}'s crate-graph section match {EDITORIAL} and the workspace manifests.")
        return 0
    print(f"Wrote {OUTPUT} ({len(document['crates'])} crates) and {PAGE}'s crate-graph section.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
