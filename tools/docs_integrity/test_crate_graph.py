import json
import tempfile
import unittest
from pathlib import Path

from tools.docs_integrity.crate_graph import EDITORIAL, OUTPUT, REPO_ROOT, build, check, render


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
}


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
        self.assertEqual(check(root), [stale + "python3 tools/docs_integrity/crate_graph.py"])
        (root / OUTPUT).write_text(render(build(root)[0]), encoding="utf-8")
        self.assertEqual(check(root), [])

        manifest = root / "crates/a/Cargo.toml"
        manifest.write_text(MANIFESTS["crates/a/Cargo.toml"] + '[dependencies]\nroko-c = { path = "../c" }\n')
        self.assertEqual(len(check(root)), 1)
        (root / OUTPUT).write_text(render(build(root)[0]), encoding="utf-8")
        self.assertEqual(check(root), [])
        written = json.loads((root / OUTPUT).read_text(encoding="utf-8"))
        self.assertEqual(written["crates"][0]["deps"], ["roko-c"])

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

    def test_the_drawings_read_the_generated_data(self) -> None:
        components = REPO_ROOT / "docs/v3/.vitepress/components"
        for name in ("ArchitectureExplorer.vue", "CrateGraph3D.vue"):
            with self.subTest(component=name):
                source = (components / name).read_text(encoding="utf-8")
                self.assertTrue("from '../data/crates.json'" in source, f"{name} does not import crates.json")
                # No crate table of its own: no counts, no dependency lists.
                for field in ("loc:", "tests:", "deps: ["):
                    self.assertFalse(field in source, f"{name} holds a `{field}` field")

    def test_docs_lint_runs_the_check(self) -> None:
        workflow = (REPO_ROOT / ".github/workflows/docs-lint.yml").read_text(encoding="utf-8")
        for command in (
            "python3 -m unittest tools.docs_integrity.test_crate_graph",
            "python3 tools/docs_integrity/crate_graph.py --check",
        ):
            self.assertTrue(command in workflow, f"docs-lint.yml does not run {command}")
        for watched in ('"crates/*/Cargo.toml"', '"apps/*/Cargo.toml"'):
            with self.subTest(watched=watched):
                # A changed dependency changes a member's manifest; Docs Lint must run for it.
                self.assertEqual(workflow.count(f"      - {watched}\n"), 2)


if __name__ == "__main__":
    unittest.main()
