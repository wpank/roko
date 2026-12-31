import json
import tempfile
import unittest
from pathlib import Path

from tools.docs_integrity.crate_graph import (
    DRAWN_MARK,
    DRAWN_PAGES,
    EDITORIAL,
    NO_SECTION,
    OUTPUT,
    PAGE,
    REPO_ROOT,
    SECTION_END,
    SECTION_START,
    build,
    check,
    check_drawn,
    render_section,
    write,
)


ROOT_MANIFEST = """\
[workspace]
members = ["crates/a", "crates/b", "crates/c", "crates/d", "crates/tool"]

[workspace.dependencies]
inherited = { package = "roko-d", path = "crates/d" }
"""

MANIFESTS = {
    "crates/a/Cargo.toml": """\
[package]
name = "roko-a"
[package.metadata.roko]
layer = 0
""",
    # A dependency in a target table is an edge; dev- and build-dependencies and crates from
    # outside the workspace are not.
    "crates/b/Cargo.toml": """\
[package]
name = "roko-b"
[package.metadata.roko]
layer = 1
[dependencies]
roko-a = { path = "../a" }
serde = "1"
[target.'cfg(unix)'.dependencies]
roko-c = { path = "../c" }
[dev-dependencies]
roko-d = { path = "../d" }
[build-dependencies]
roko-d = { path = "../d" }
""",
    # Renamed dependencies count under the package they name.
    "crates/c/Cargo.toml": """\
[package]
name = "roko-c"
[package.metadata.roko]
layer = 1
[dependencies]
alias = { package = "roko-a", path = "../a" }
inherited = { workspace = true }
""",
    "crates/d/Cargo.toml": """\
[package]
name = "roko-d"
[package.metadata.roko]
layer = 2
[dependencies]
roko-a = { path = "../a", optional = true }
roko-b = { path = "../b", optional = true }
roko-c = { path = "../c", optional = true }
[features]
default = ["fast"]
fast = ["dep:roko-a"]
extra = ["roko-a/extra"]
weak = ["roko-c?/x"]
with-c = ["dep:roko-c"]
""",
    # A member that declares no layer needs no entry.
    "crates/tool/Cargo.toml": '[package]\nname = "tool"\n',
}

EDITORIAL_TOML = """\
tiers = [
  { id = "low", label = "Low" },
  { id = "high", label = "High" },
]

[crates.roko-a]
tier = "low"
page = "/01-A"
description = "A."

[crates.roko-b]
tier = "low"
page = "/depth/b"
description = "B."

[crates.roko-c]
tier = "high"
page = "/guide/"
description = "C."

[crates.roko-d]
tier = "high"
page = "/01-A#part"
description = "D."
"""

PAGES = {
    "docs/v3/01-A.md": "# A\n",
    "docs/v3/depth/b.md": "# B\n",
    "docs/v3/guide/index.md": "# Guide\n",
    PAGE: f"# Explorer\n\nBefore.\n\n{SECTION_START}\n{SECTION_END}\n\nAfter.\n",
}

STALE_PAGE = f"{PAGE}'s crate-graph section is not what {EDITORIAL} and the manifests give: run "

# For the hand-drawn diagrams: an integration-test crate, which depends on members only for its tests,
# and a member of the chain workspace with an optional dependency that its default feature turns on.
DRAWN_MANIFESTS = {
    "Cargo.toml": ROOT_MANIFEST.replace('"crates/tool"]', '"crates/tool", "crates/t"]'),
    "crates/t/Cargo.toml": """\
[package]
name = "roko-t"
[dev-dependencies]
roko-b = { path = "../b" }
roko-c = { path = "../c" }
""",
    "chain/Cargo.toml": '[workspace]\nmembers = ["../apps/m"]\n',
    "apps/m/Cargo.toml": """\
[package]
name = "m"
[dependencies]
roko-a = { path = "../../crates/a" }
roko-b = { path = "../../crates/b", optional = true }
[features]
default = ["full"]
full = ["with-b"]
with-b = ["dep:roko-b"]
""",
}

# Every crate, as explorer/crate-map.md draws them. roko-b -> roko-a is left out (roko-b -> roko-c -> roko-a
# implies it), and so are roko-d's optional roko-b and roko-t's dev-dependency on roko-c.
DRAWN_FULL = f"""\
# Crate Map

```mermaid
graph TB
    {DRAWN_MARK}
    subgraph low["Low"]
        direction LR
        a["<b>roko-a</b><br/><sub>A.</sub>"]
        b["<b>roko-b</b><br/><sub>B.</sub>"]
    end
    c["<b>roko-c</b>"]
    d["<b>roko-d</b>"]
    t["<b>roko-t</b><br/><sub>Tests.</sub>"]
    m["<b>m</b>"]

    b --> c
    c --> a
    c --> d
    d --> a
    d -.->|with-c| c
    t -.->|dev| b
    m --> a
    m --> b

    style low fill:#fce4ec
    click a "/01-A"
```
"""

# Some of the crates, as 35-ARCHITECTURE.md §4 draws them: roko-b -> roko-a is drawn, since the path
# that implies it runs through roko-c, which this diagram leaves out.
DRAWN_PART = f"""\
# Architecture Guide

```mermaid
graph TB
    {DRAWN_MARK}
    A["roko-a<br/><i>A.</i>"]
    B["roko-b<br/><i>B.</i>"]
    D["roko-d<br/><i>D.</i>"]
    B --> A
    D --> A
```
"""


def _line(text: str, row: str) -> int:
    """The line of `text`, from 1, that is `row`."""
    return text.splitlines().index(row) + 1


class CrateGraphTests(unittest.TestCase):
    def fixture(self, files: dict[str, str]) -> Path:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        for relative, content in files.items():
            path = root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content, encoding="utf-8")
        return root

    def complete(self) -> dict[str, str]:
        return {"Cargo.toml": ROOT_MANIFEST, **MANIFESTS, EDITORIAL: EDITORIAL_TOML, **PAGES}

    def test_dependencies_and_layers_come_from_the_manifests(self) -> None:
        document, problems = build(self.fixture(self.complete()))
        self.assertEqual(problems, [])
        self.assertEqual(document["tiers"], [{"id": "low", "label": "Low"}, {"id": "high", "label": "High"}])
        crates = {crate["name"]: crate for crate in document["crates"]}
        # The order is crates.toml's: it lays out each tier's row.
        self.assertEqual(list(crates), ["roko-a", "roko-b", "roko-c", "roko-d"])
        self.assertEqual(
            crates["roko-b"],
            {
                "name": "roko-b",
                "tier": "low",
                "layer": 1,
                "page": "/depth/b",
                "description": "B.",
                "deps": ["roko-a", "roko-c"],
                "optional": {},
            },
        )
        self.assertEqual(crates["roko-a"]["deps"], [])
        self.assertEqual(crates["roko-c"]["deps"], ["roko-a", "roko-d"])
        # An optional dependency is an edge too, with the features that turn it on: `dep:`, a
        # `<dep>/<feature>` entry, or the implicit feature of a dependency no `dep:` names.
        self.assertEqual(crates["roko-d"]["deps"], ["roko-a", "roko-b", "roko-c"])
        self.assertEqual(
            crates["roko-d"]["optional"],
            {"roko-a": ["extra", "fast"], "roko-b": ["roko-b"], "roko-c": ["with-c"]},
        )

    def test_written_data_passes_the_check_until_a_manifest_changes(self) -> None:
        files = self.complete()
        root = self.fixture(files)
        stale = f"{OUTPUT} is not what {EDITORIAL} and the manifests give: run "
        tool = "python3 tools/docs_integrity/crate_graph.py"
        self.assertEqual(check(root), [stale + tool, STALE_PAGE + tool])
        self.assertEqual(write(root)[1], [])
        self.assertEqual(check(root), [])

        manifest = root / "crates/a/Cargo.toml"
        manifest.write_text(MANIFESTS["crates/a/Cargo.toml"] + '[dependencies]\nroko-c = { path = "../c" }\n')
        # A new dependency changes both the data and the page's diagram.
        self.assertEqual(check(root), [stale + tool, STALE_PAGE + tool])
        self.assertEqual(write(root)[1], [])
        self.assertEqual(check(root), [])
        written = json.loads((root / OUTPUT).read_text(encoding="utf-8"))
        self.assertEqual(written["crates"][0]["deps"], ["roko-c"])
        self.assertIn("    roko_a --> roko_c\n", (root / PAGE).read_text(encoding="utf-8"))

    def test_the_page_section_draws_each_edge_no_longer_path_implies(self) -> None:
        files = self.complete()
        # An optional dependency that the required path roko-b -> roko-c -> roko-d already implies.
        files["crates/b/Cargo.toml"] = MANIFESTS["crates/b/Cargo.toml"].replace(
            'serde = "1"\n', 'serde = "1"\nroko-d = { path = "../d", optional = true }\n'
        )
        document, problems = build(self.fixture(files))
        self.assertEqual(problems, [])
        section = render_section(document)
        diagram = section[section.index("```mermaid\n") : section.index("\n```\n")]
        self.assertEqual(
            [line.strip() for line in diagram.splitlines() if "->" in line],
            [
                # roko-b -> roko-a is left out: roko-b -> roko-c -> roko-a implies it. So is roko-b's
                # optional roko-d, which roko-b -> roko-c -> roko-d implies.
                "roko_b --> roko_c",
                # Kept: the only longer path, roko-c -> roko-d -.-> roko-a, needs one of roko-d's features.
                "roko_c --> roko_a",
                "roko_c --> roko_d",
                'roko_d -.->|"extra, fast"| roko_a',
                'roko_d -.->|"roko-b"| roko_b',
                'roko_d -.->|"with-c"| roko_c',
            ],
        )
        # A box per tier, holding its crates in crates.toml's order; each crate links to its page.
        self.assertIn(
            '    subgraph tier_low["Low"]\n        direction LR\n        roko_a["roko-a"]\n        roko_b["roko-b"]\n    end\n',
            diagram,
        )
        self.assertIn('    click roko_d "/01-A#part"', diagram)
        # A table per tier of each crate's layer and description, and no count of anything.
        self.assertIn(
            "### High {#tier-high}\n\n| Crate | Layer | What it is |\n|-------|-------|------------|\n"
            "| [roko-c](/guide/) | 1 | C. |\n| [roko-d](/01-A#part) | 2 | D. |",
            section,
        )

    def test_the_check_covers_the_page_section(self) -> None:
        root = self.fixture(self.complete())
        self.assertEqual(write(root)[1], [])
        page = root / PAGE
        written = page.read_text(encoding="utf-8")
        # The tool writes only between the markers.
        self.assertTrue(written.startswith(f"# Explorer\n\nBefore.\n\n{SECTION_START}\n\n::: details "))
        self.assertTrue(written.endswith(f" | D. |\n\n{SECTION_END}\n\nAfter.\n"))
        self.assertEqual(write(root)[1], [])
        self.assertEqual(page.read_text(encoding="utf-8"), written)

        # A hand-drawn edge is stale.
        page.write_text(written.replace("    roko_c --> roko_d\n", "    roko_d --> roko_c\n"), encoding="utf-8")
        self.assertEqual(check(root), [STALE_PAGE + "python3 tools/docs_integrity/crate_graph.py"])

        # Without its markers the page has no place for the section, and nothing is written.
        page.write_text("# Explorer\n", encoding="utf-8")
        (root / OUTPUT).unlink()
        self.assertEqual(check(root)[-1], NO_SECTION)
        self.assertEqual(write(root)[1], [NO_SECTION])
        self.assertFalse((root / OUTPUT).exists())
        self.assertEqual(page.read_text(encoding="utf-8"), "# Explorer\n")

    def drawn(self, full: str = DRAWN_FULL, part: str = DRAWN_PART) -> Path:
        return self.fixture({**self.complete(), **DRAWN_MANIFESTS, DRAWN_PAGES[0]: full, DRAWN_PAGES[1]: part})

    def test_hand_drawn_edges_match_the_manifests(self) -> None:
        full_page, part_page = DRAWN_PAGES
        opening = _line(DRAWN_FULL, "```mermaid")
        self.assertEqual(check_drawn(self.drawn()), [])

        def problems(old: str, new: str) -> list[str]:
            self.assertIn(old, DRAWN_FULL)
            return check_drawn(self.drawn(full=DRAWN_FULL.replace(old, new)))

        # An edge the manifests do not have, and one a longer path implies.
        self.assertEqual(
            problems("    c --> a\n", "    c --> a\n    a --> b\n    b --> a\n"),
            [
                f"{full_page}:{_line(DRAWN_FULL, '    c --> a') + 1}: roko-a -> roko-b: roko-a has no such dependency "
                "in its Cargo.toml",
                f"{full_page}:{_line(DRAWN_FULL, '    c --> a') + 2}: roko-b -> roko-a: a longer path of required "
                "dependencies implies it",
            ],
        )
        # A normal dependency, or a dev-dependency of the integration tests, that the diagram leaves out.
        self.assertEqual(
            problems("    c --> d\n", ""),
            [
                f"{full_page}:{opening}: the diagram leaves out roko-c -> roko-d, a normal dependency that no longer "
                "path implies: draw c --> d"
            ],
        )
        self.assertEqual(
            problems("    t -.->|dev| b\n", ""),
            [
                f"{full_page}:{opening}: the diagram leaves out roko-t -> roko-b, a dev-dependency that no longer "
                "path implies: draw t -.->|dev| b"
            ],
        )
        # An optional dependency's edge is drawn where the page wants it, solid when a default feature
        # turns it on (roko-d's fast, m's full by way of with-b) and dotted when none does.
        self.assertEqual(problems("    m --> b\n", ""), [])
        styled = _line(DRAWN_FULL, "    d -.->|with-c| c")
        self.assertEqual(
            problems("    d -.->|with-c| c\n", "    d --> c\n    d -.-> a\n    c -.-> a\n    t --> b\n"),
            [
                f"{full_page}:{styled}: roko-d -> roko-c is an optional dependency no default feature turns on "
                "(with-c): draw it -.->",
                f"{full_page}:{styled + 1}: roko-d -> roko-a is an optional dependency a default feature turns on "
                "(extra, fast): draw it -->",
                f"{full_page}:{styled + 2}: roko-c -> roko-a is a normal dependency: draw it -->",
                f"{full_page}:{styled + 3}: roko-t -> roko-b is a dev-dependency: draw it -.->",
            ],
        )

        # A changed dependency fails the check until the diagrams follow it: m, a member of the chain
        # workspace, now depends on roko-c, which implies its edge to roko-a.
        root = self.drawn()
        dependency = 'roko-c = { path = "../../crates/c" }\n'
        added = DRAWN_MANIFESTS["apps/m/Cargo.toml"].replace("[features]", dependency + "[features]")
        (root / "apps/m/Cargo.toml").write_text(added, encoding="utf-8")
        self.assertEqual(
            check_drawn(root),
            [
                f"{full_page}:{_line(DRAWN_FULL, '    m --> a')}: m -> roko-a: a longer path of required dependencies "
                "implies it",
                f"{full_page}:{opening}: the diagram leaves out m -> roko-c, a normal dependency that no longer path "
                "implies: draw m --> c",
            ],
        )
        (root / full_page).write_text(DRAWN_FULL.replace("    m --> a\n", "    m --> c\n"), encoding="utf-8")
        self.assertEqual(check_drawn(root), [])

        # roko-d drops its dependency on roko-a; the diagram of some crates draws an edge that is gone.
        (root / "crates/d/Cargo.toml").write_text(
            MANIFESTS["crates/d/Cargo.toml"].replace('roko-a = { path = "../a", optional = true }\n', "")
            .replace('fast = ["dep:roko-a"]\nextra = ["roko-a/extra"]\n', 'fast = []\n'),
            encoding="utf-8",
        )
        (root / full_page).write_text(
            DRAWN_FULL.replace("    m --> a\n", "    m --> c\n").replace("    d --> a\n", ""), encoding="utf-8"
        )
        gone = _line(DRAWN_PART, "    D --> A")
        self.assertEqual(
            check_drawn(root),
            [f"{part_page}:{gone}: roko-d -> roko-a: roko-d has no such dependency in its Cargo.toml"],
        )

    def test_a_hand_drawn_diagram_is_marked_and_read_whole(self) -> None:
        full_page, part_page = DRAWN_PAGES
        # A diagram without the mark is not checked, so a page without one fails.
        self.assertEqual(
            check_drawn(self.drawn(part=DRAWN_PART.replace(f"    {DRAWN_MARK}\n", ""))),
            [f"{part_page} has no Mermaid diagram with the line {DRAWN_MARK!r}, so no diagram of it is checked"],
        )
        # A line the check cannot read, a label that names no member, and a crate drawn twice.
        unknown, twice = '    x["<b>roko-x</b>"]', '    c2["roko-c"]'
        chained, undefined = "    b --> c --> d", "    x --> a"
        changed = DRAWN_FULL.replace("    b --> c\n", chained + "\n").replace(
            '    m["<b>m</b>"]\n', f'    m["<b>m</b>"]\n{unknown}\n{twice}\n{undefined}\n'
        )
        self.assertEqual(
            check_drawn(self.drawn(full=changed)),
            [
                f"{full_page}:{_line(changed, unknown)}: node x is labelled 'roko-x', which is no workspace member's "
                "package",
                f"{full_page}:{_line(changed, twice)}: nodes c and c2 both draw roko-c",
                f'{full_page}:{_line(changed, chained)}: this check reads nodes as id["label"] and edges as a --> b or '
                "a -.->|label| b, not: b --> c --> d",
                f"{full_page}:{_line(changed, undefined)}: x -> a: x draws no crate",
                f"{full_page}:{_line(changed, '```mermaid')}: the diagram leaves out roko-b -> roko-c, a normal "
                "dependency that no longer path implies: draw b --> c",
            ],
        )

    def test_crates_toml_must_describe_every_layered_member_and_only_members(self) -> None:
        files = self.complete()
        files[EDITORIAL] = EDITORIAL_TOML.replace(
            '[crates.roko-d]\ntier = "high"\npage = "/01-A#part"\ndescription = "D."\n',
            '[crates.roko-gone]\ntier = "high"\npage = "/01-A"\ndescription = "Gone."\n',
        )
        self.assertEqual(
            build(self.fixture(files))[1],
            [
                f"{EDITORIAL}: no entry for roko-d, a workspace member that declares a layer",
                f"{EDITORIAL}: roko-gone is not a workspace member",
            ],
        )

    def test_crates_toml_entries_are_checked(self) -> None:
        files = self.complete()
        files[EDITORIAL] = (
            EDITORIAL_TOML.replace('tier = "low"\npage = "/01-A"', 'tier = "middle"\npage = "/01-A"\nloc = 5241')
            .replace('page = "/depth/b"', 'page = "/depth/missing"')
            .replace('description = "C."', 'description = ""')
        )
        self.assertEqual(
            build(self.fixture(files))[1],
            [
                f"{EDITORIAL}: roko-a: unknown field loc (a crate's layer and dependencies come from its Cargo.toml)",
                f"{EDITORIAL}: roko-a: tier 'middle' is not one of its tiers",
                f"{EDITORIAL}: roko-b: docs page /depth/missing is not a page under docs/v3",
                f"{EDITORIAL}: roko-c has no description",
            ],
        )

    def test_the_drawing_reads_the_generated_data(self) -> None:
        source = (REPO_ROOT / "docs/v3/.vitepress/components/ArchitectureExplorer.vue").read_text(encoding="utf-8")
        self.assertTrue("from '../data/crates.json'" in source, "ArchitectureExplorer.vue does not import crates.json")
        # No crate table of its own: no counts, no dependency lists.
        for field in ("loc:", "tests:", "deps: ["):
            self.assertFalse(field in source, f"ArchitectureExplorer.vue holds a `{field}` field")

    def test_docs_lint_runs_the_check(self) -> None:
        workflow = (REPO_ROOT / ".github/workflows/docs-lint.yml").read_text(encoding="utf-8")
        for command in (
            "python3 -m unittest tools.docs_integrity.test_crate_graph",
            "python3 tools/docs_integrity/crate_graph.py --check",
        ):
            self.assertTrue(command in workflow, f"docs-lint.yml does not run {command}")
        for watched in ('"crates/*/Cargo.toml"', '"apps/*/Cargo.toml"', '"tests/Cargo.toml"'):
            with self.subTest(watched=watched):
                # A changed dependency changes a member's manifest; Docs Lint must run for it. The crate
                # map draws the integration tests' dev-dependencies.
                self.assertEqual(workflow.count(f"      - {watched}\n"), 2)


if __name__ == "__main__":
    unittest.main()
