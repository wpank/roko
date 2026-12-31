#!/usr/bin/env python3
"""Write the crate data the docs site's crate drawing reads, and the page section drawn from it; with --check, check both.

The docs site (docs/v3) draws roko's crates in the Architecture Explorer
(.vitepress/components/ArchitectureExplorer.vue, on explorer/architecture.md). It imports
docs/v3/.vitepress/data/crates.json, which this tool writes from two sources:

- docs/v3/.vitepress/data/crates.toml, written by hand: the tiers the drawing groups crates into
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

The site's crate drawings and this page used to carry crate tables and dependency lists of their
own, with line, test and route counts, that went stale (gap-b57fd6, gap-6918e1). No count is
written anywhere, and every edge is a manifest's.

Two other diagrams draw dependency edges by hand, with labels and groupings no tool writes:
explorer/crate-map.md (every crate and app) and 35-ARCHITECTURE.md §4 (the crates the system
overview draws). `check_drawn` checks each page's Mermaid fence that holds DRAWN_MARK on a line of
its own against the manifests of both workspaces. A node is the crate its label names
(`<b>roko-core</b><br/>...` names roko-core). The edges between the crates a diagram draws are the
ones `_edges` gives for those crates alone, as in the generated diagram: each drawn edge must be one
of them, and each normal dependency among them must be drawn; an optional dependency's edge is drawn
where the page wants it. A crate that depends on no other member, the integration tests, is drawn by
its dev-dependencies. An arrow is solid for a dependency the crate's default build has (a normal
one, or an optional one a default feature turns on) and dotted for the rest.

With --check it writes nothing and exits 1 when crates.json or the page section is not what it
would write, when the page has no section, when a member that declares a layer has no entry in
crates.toml, when an entry names a crate that is not a member, a field it does not know, a tier
crates.toml does not define, or a docs page that does not exist, or when a hand-drawn diagram's
edges are not the manifests'. Writing, it reports the hand-drawn diagrams' problems too, since
those are fixed by hand. It reads only TOML, JSON, Markdown and file names, so it needs no cargo and
runs in Docs Lint.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import tomllib
from pathlib import Path

try:
    from tools.docs_integrity.check_member_readmes import _members
    from tools.docs_integrity.check_mermaid import diagrams
except ImportError:  # run as a script: this file's directory is on sys.path, the repository root is not
    from check_member_readmes import _members
    from check_mermaid import diagrams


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
# The pages whose dependency diagram is drawn by hand, and the line that marks it (check_drawn).
DRAWN_PAGES = (f"{SITE}/explorer/crate-map.md", f"{SITE}/35-ARCHITECTURE.md")
DRAWN_MARK = "%% tools/docs_integrity/crate_graph.py --check checks these edges against the manifests"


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


SOLID, DOTTED = "-->", "-.->"
# A node, `id["label"]`, and an edge, `a --> b` or `a -.->|label| b`: the forms a checked diagram uses.
_NODE = re.compile(r'^(?P<id>\w+)\s*\["(?P<label>[^"]*)"\]$')
_EDGE = re.compile(r"^(?P<source>\w+)\s*(?P<arrow>-->|-\.->)\s*(?:\|[^|]*\|\s*)?(?P<target>\w+)$")
# A line that draws neither: a comment, the header, a box, its direction or end, a style or a link.
_NEITHER = re.compile(r"^(?:%%|(?:graph|flowchart|subgraph|direction|style|classDef|class|click|linkStyle)\b|end$)")


def _workspace_manifests(root: Path) -> dict[str, tuple[dict, dict]]:
    """Each member of the default and the chain workspace by package name: its manifest, and its workspace's
    `[workspace.dependencies]`."""
    found: dict[str, tuple[dict, dict]] = {}
    for workspace in ("Cargo.toml", "chain/Cargo.toml"):
        if not (root / workspace).is_file():
            continue
        workspace_deps = _load(root / workspace).get("workspace", {}).get("dependencies", {})
        for member in _members(root, workspace):
            manifest = _load(member / "Cargo.toml")
            found[manifest["package"]["name"]] = (manifest, workspace_deps)
    return found


def _default_features(manifest: dict) -> set[str]:
    """The features a default build turns on: `default` and every feature it names, transitively."""
    features = manifest.get("features", {})
    on: set[str] = set()
    stack = ["default"]
    while stack:
        name = stack.pop()
        if name not in on:
            on.add(name)
            stack += [entry for entry in features.get(name, ()) if "/" not in entry and not entry.startswith("dep:")]
    return on


def _drawn_kinds(drawn: set[str], manifests: dict[str, tuple[dict, dict]]) -> tuple[dict, dict[str, set[str]]]:
    """The edges a diagram of the crates `drawn` may draw, and each drawn crate's dependencies.

    The edges are `_edges` of the drawn crates alone: a path through a crate the diagram leaves out implies
    nothing. Each maps to its kind and the features that turn it on: `required` (a normal dependency),
    `default` and `optional` (an optional one that a default feature turns on, or not), or `dev` (a
    dev-dependency of a crate that depends on no other member).
    """
    members = set(manifests)
    entries, dev, default_features = [], set(), {}
    for name in sorted(drawn):
        manifest, workspace_deps = manifests[name]
        deps, optional = _dependencies(manifest, workspace_deps, members)
        if not deps:
            dev_tables = {
                "dependencies": manifest.get("dev-dependencies", {}),
                "target": {
                    cfg: {"dependencies": target.get("dev-dependencies", {})}
                    for cfg, target in manifest.get("target", {}).items()
                },
            }
            deps, optional = _dependencies(dev_tables, workspace_deps, members)
            if deps:
                dev.add(name)
        entries.append({"name": name, "deps": deps, "optional": optional})
        default_features[name] = _default_features(manifest)
    kinds = {}
    for name, dep, features in _edges(entries):
        if name in dev:
            kind = "dev"
        elif features is None:
            kind = "required"
        else:
            kind = "default" if default_features[name] & set(features) else "optional"
        kinds[(name, dep)] = (kind, features)
    return kinds, {entry["name"]: set(entry["deps"]) for entry in entries}


def _describe(kind: str, features: list[str] | None) -> str:
    if kind == "required":
        return "a normal dependency"
    if kind == "dev":
        return "a dev-dependency"
    which = "a default feature turns on" if kind == "default" else "no default feature turns on"
    return f"an optional dependency {which} ({', '.join(features or ())})"


def _crate_named(label: str) -> str:
    """The crate a node's label names: its first line, without markup."""
    first = re.split(r"<br\s*/?>", label, maxsplit=1, flags=re.IGNORECASE)[0]
    return re.sub(r"<[^>]*>", "", first).strip()


def _check_fence(page: str, opening: int, text: str, manifests: dict[str, tuple[dict, dict]]) -> list[str]:
    """One message per problem in one hand-drawn diagram; `opening` is its fence's line in `page`."""
    problems: list[str] = []
    crate_of: dict[str, str] = {}  # node id -> crate
    node_of: dict[str, str] = {}  # crate -> node id
    edges: list[tuple[int, str, str, str]] = []  # (line, source id, arrow, target id)
    for line, row in enumerate(text.splitlines(), start=opening + 1):
        stripped = row.strip()
        if not stripped or _NEITHER.match(stripped):
            continue
        node, edge = _NODE.match(stripped), _EDGE.match(stripped)
        if node:
            crate = _crate_named(node["label"])
            if crate not in manifests:
                problems.append(
                    f"{page}:{line}: node {node['id']} is labelled {crate!r}, which is no workspace member's package"
                )
            elif node_of.get(crate, node["id"]) != node["id"]:
                problems.append(f"{page}:{line}: nodes {node_of[crate]} and {node['id']} both draw {crate}")
            else:
                crate_of[node["id"]], node_of[crate] = crate, node["id"]
        elif edge:
            edges.append((line, edge["source"], edge["arrow"], edge["target"]))
        else:
            problems.append(
                f'{page}:{line}: this check reads nodes as id["label"] and edges as a --> b or a -.->|label| b, '
                f"not: {stripped}"
            )
    kinds, deps = _drawn_kinds(set(node_of), manifests)
    seen: set[tuple[str, str]] = set()
    for line, source, arrow, target in edges:
        undefined = [node for node in (source, target) if node not in crate_of]
        if undefined:
            problems.append(f"{page}:{line}: {source} -> {target}: {' and '.join(undefined)} draws no crate")
            continue
        a, b = crate_of[source], crate_of[target]
        seen.add((a, b))
        if (a, b) not in kinds:
            if b in deps[a]:
                problems.append(f"{page}:{line}: {a} -> {b}: a longer path of required dependencies implies it")
            else:
                problems.append(f"{page}:{line}: {a} -> {b}: {a} has no such dependency in its Cargo.toml")
            continue
        kind, features = kinds[(a, b)]
        want = SOLID if kind in ("required", "default") else DOTTED
        if arrow != want:
            problems.append(f"{page}:{line}: {a} -> {b} is {_describe(kind, features)}: draw it {want}")
    for (a, b), (kind, features) in kinds.items():
        if kind in ("required", "dev") and (a, b) not in seen:
            arrow = SOLID if kind == "required" else f"{DOTTED}|dev|"
            problems.append(
                f"{page}:{opening}: the diagram leaves out {a} -> {b}, {_describe(kind, features)} that no longer "
                f"path implies: draw {node_of[a]} {arrow} {node_of[b]}"
            )
    return problems


def check_drawn(root: Path) -> list[str]:
    """One message per problem in the dependency diagrams drawn by hand (DRAWN_PAGES; see the module doc)."""
    root = root.resolve()
    manifests = _workspace_manifests(root)
    problems: list[str] = []
    for page in DRAWN_PAGES:
        path = root / page
        fenced = diagrams(path.read_text(encoding="utf-8"))[0] if path.is_file() else []
        marked = [(line, text) for line, text in fenced if DRAWN_MARK in (row.strip() for row in text.splitlines())]
        if not marked:
            problems.append(
                f"{page} has no Mermaid diagram with the line {DRAWN_MARK!r}, so no diagram of it is checked"
            )
        for opening, text in marked:
            problems += _check_fence(page, opening, text, manifests)
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument(
        "--check",
        action="store_true",
        help="write nothing; exit 1 when crates.json or the page section is out of date, crates.toml has a problem, "
        "or a hand-drawn diagram's edges are not the manifests'",
    )
    args = parser.parse_args(argv)
    if args.check:
        problems = check(REPO_ROOT)
    else:
        document, problems = write(REPO_ROOT)
        if not problems:
            print(f"Wrote {OUTPUT} ({len(document['crates'])} crates) and {PAGE}'s crate-graph section.")
    problems += check_drawn(REPO_ROOT)
    if problems:
        for problem in problems:
            print(problem, file=sys.stderr)
        print(f"Crate data check failed with {len(problems)} problem(s).", file=sys.stderr)
        return 1
    if args.check:
        print(
            f"{OUTPUT}, {PAGE}'s crate-graph section and the hand-drawn dependency diagrams match {EDITORIAL} and "
            "the workspace manifests."
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
