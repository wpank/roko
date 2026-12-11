import tempfile
import unittest
from pathlib import Path

from tools.docs_integrity.check_member_readmes import REPO_ROOT, check


ROOT_MANIFEST = '[workspace]\nmembers = ["crates/a", "crates/b"]\n'
CHAIN_MANIFEST = '[workspace]\nmembers = ["../crates/c"]\n'
INDEX = (
    "| [a](../crates/a/README.md) | A |\n"
    "| [b](../crates/b/README.md#b) | B |\n"
    "[chain workspace](../chain/README.md)\n"
)


class MemberReadmeCheckTests(unittest.TestCase):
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
        return {
            "Cargo.toml": ROOT_MANIFEST,
            "crates/a/Cargo.toml": "",
            "crates/a/README.md": "# a\n",
            "crates/b/Cargo.toml": "",
            "crates/b/README.md": "# b\n",
            "chain/Cargo.toml": CHAIN_MANIFEST,
            "chain/README.md": "# chain\n\n## c\n",
            "crates/c/Cargo.toml": "",
            "docs/README.md": INDEX,
        }

    def test_every_member_documented_and_linked_passes(self) -> None:
        self.assertEqual(check(self.fixture(self.complete())), [])

    def test_member_without_readme_is_reported(self) -> None:
        files = self.complete()
        del files["crates/b/README.md"]
        self.assertEqual(
            check(self.fixture(files)),
            ["crates/b/README.md: workspace member has no README"],
        )

    def test_readme_missing_from_the_docs_index_is_reported(self) -> None:
        files = self.complete()
        files["docs/README.md"] = INDEX.replace("| [a](../crates/a/README.md) | A |\n", "")
        self.assertEqual(
            check(self.fixture(files)),
            ["docs/README.md: does not link crates/a/README.md"],
        )

    def test_chain_workspace_needs_one_readme_naming_each_member(self) -> None:
        files = self.complete()
        files["chain/README.md"] = "# chain\n"
        self.assertEqual(
            check(self.fixture(files)),
            ["chain/README.md: does not name chain workspace member c"],
        )
        del files["chain/README.md"]
        self.assertEqual(
            check(self.fixture(files)),
            ["chain/README.md: the chain workspace has no README"],
        )

    def test_docs_lint_runs_the_check(self) -> None:
        workflow = (REPO_ROOT / ".github/workflows/docs-lint.yml").read_text(encoding="utf-8")
        self.assertIn("python3 -m unittest tools.docs_integrity.test_check_member_readmes", workflow)
        self.assertIn("python3 tools/docs_integrity/check_member_readmes.py", workflow)
        for watched in ('"Cargo.toml"', '"chain/Cargo.toml"'):
            with self.subTest(watched=watched):
                # A new member changes a manifest; Docs Lint must run for it.
                self.assertEqual(workflow.count(f"      - {watched}\n"), 2)


if __name__ == "__main__":
    unittest.main()
