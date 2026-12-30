import os
import shutil
import tempfile
import unittest
from pathlib import Path

from tools.docs_integrity.check_markdown_links import DEFAULT_INPUTS
from tools.docs_integrity.check_mermaid import (
    REPO_ROOT,
    SITE,
    MermaidUnavailable,
    check,
    collect,
    diagram_type,
    diagrams,
    parse,
    printed_newlines,
)


MERMAID_INSTALLED = shutil.which("node") is not None and (REPO_ROOT / SITE / "node_modules/mermaid").is_dir()
# Docs Lint installs docs/v3's packages before it runs these tests, so in CI a missing node or
# Mermaid fails them instead of skipping them.
needs_mermaid = unittest.skipUnless(
    MERMAID_INSTALLED or os.environ.get("CI"), "needs node on PATH and `npm ci` in docs/v3"
)


class FenceTests(unittest.TestCase):
    def test_a_fence_is_a_diagram_when_its_info_string_is_mermaid(self) -> None:
        text = "\n".join(
            [
                "# Page",  # 1
                "```mermaid",  # 2
                "graph TD",
                "    a --> b",
                "```",
                "~~~ mermaid ",  # 6: tildes, and spaces around the info string
                "sequenceDiagram",
                "~~~",
                "```mermaid title",  # 9: another info string is a code block
                "graph TD",
                "```",
                "```rust",
                "fn main() {}",
                "```",
                "  ```mermaid",  # 15: indented; its lines lose up to as much indentation
                "  graph LR",
                "     a --> b",
                " c --> d",
                "  ```",
            ]
        )
        found, unread = diagrams(text)
        self.assertEqual(
            found,
            [
                (2, "graph TD\n    a --> b\n"),
                (6, "sequenceDiagram\n"),
                (15, "graph LR\n   a --> b\nc --> d\n"),
            ],
        )
        self.assertEqual(unread, [])

    def test_a_fence_inside_another_fence_is_its_text(self) -> None:
        text = "\n".join(
            [
                "````markdown",  # a longer fence holds a Mermaid fence as an example
                "```mermaid",
                "graph TD",
                "```",
                "````",
                "~~~",  # so does a fence of the other character
                "```mermaid",
                "```",
                "~~~",
                "```mermaid",  # 10: a fence with no close runs to the end
                "graph TD",
                "",
            ]
        )
        self.assertEqual(diagrams(text), ([(10, "graph TD\n")], []))

    def test_crlf_line_ends_read_as_newlines(self) -> None:
        self.assertEqual(diagrams("```mermaid\r\ngraph TD\r\n```\r\n"), ([(1, "graph TD\n")], []))

    def test_a_mermaid_fence_this_scan_cannot_read_is_a_problem(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        (root / "docs").mkdir()
        (root / "docs/page.md").write_text(
            "\n".join(
                [
                    "> ```mermaid",  # 1: in a quote
                    "> graph TD",
                    "> ```",
                    "",
                    "1. A step",
                    "",
                    "    ```mermaid",  # 7: four spaces into a list item
                    "    graph TD",
                    "    ```",
                    "",
                    "```mermaid",  # 11
                    "graph TD",
                    "```",
                ]
            ),
            encoding="utf-8",
        )
        # A package's own Markdown is not the docs'.
        (root / "docs/node_modules/x").mkdir(parents=True)
        (root / "docs/node_modules/x/README.md").write_text("```mermaid\nnot a diagram\n```\n", encoding="utf-8")
        found, problems = collect(root, ["docs"])
        self.assertEqual([(diagram.path, diagram.line) for diagram in found], [("docs/page.md", 11)])
        unread = ": a Mermaid fence in a quote or a list item, which this check does not read: "
        self.assertEqual(
            problems,
            [
                f"docs/page.md:1{unread}put it at the start of a line of its own",
                f"docs/page.md:7{unread}put it at the start of a line of its own",
            ],
        )

    def test_a_scan_that_finds_no_diagram_fails(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        (root / "README.md").write_text("# No diagrams\n", encoding="utf-8")
        self.assertEqual(collect(root, ["README.md"]), ([], ["no Mermaid diagram in README.md: nothing was checked"]))

    def test_the_default_inputs_are_the_link_checks_and_hold_the_site(self) -> None:
        self.assertIn(SITE, DEFAULT_INPUTS)


class PrintedNewlineTests(unittest.TestCase):
    """bug-437240: where Mermaid prints a `\\n` as text, and where it breaks a label's line."""

    def test_state_sequence_and_other_types_print_a_backslash_n(self) -> None:
        state = "\n".join(
            [
                "stateDiagram-v2",  # 1
                "    A --> B : first\\nsecond",
                "    B --> C : first<br/>second",
                "    note right of A : one\\ntwo",
                "    A: Active\\n(described)",  # 5
                "",
            ]
        )
        self.assertEqual(printed_newlines(state), [2, 4, 5])
        self.assertEqual(printed_newlines("sequenceDiagram\n    A->>B: id: 1\\ndata: {}\n"), [2])
        self.assertEqual(printed_newlines("classDiagram\n    class A[\"a\\nb\"]\n"), [2])
        self.assertEqual(printed_newlines("mindmap\n  root((a\\nb))\n"), [2])
        self.assertEqual(printed_newlines("timeline\n  2020 : a\\nb\n"), [2])

    def test_flowcharts_and_block_diagrams_break_a_plain_label_at_it(self) -> None:
        for text in (
            'graph TD\n    a["one\\ntwo"] -->|"three\\nfour"| b\n',
            "flowchart LR\n    a[one\\ntwo]\n",
            'flowchart-elk TD\n    a["one\\ntwo"]\n',
            'block-beta\n    a["one\\ntwo"]\n',
        ):
            with self.subTest(text=text):
                self.assertEqual(printed_newlines(text), [])

    def test_a_markdown_string_prints_it_in_a_flowchart_too(self) -> None:
        text = 'flowchart LR\n    a["plain\\nlabel"] --> b["`markdown\n    string\\nlabel`"]\n'
        self.assertEqual(printed_newlines(text), [3])

    def test_comments_and_front_matter_are_not_drawn(self) -> None:
        text = "\n".join(
            [
                "---",  # 1
                "title: a\\nb",
                "---",
                "%%{init: {'theme': 'dark'}}%%",
                "%% a comment\\n",  # 5
                "stateDiagram-v2",
                "    A --> B : x\\ny",  # 7
                "",
            ]
        )
        self.assertEqual(diagram_type(text), "stateDiagram-v2")
        self.assertEqual(printed_newlines(text), [7])
        flowchart = "---\nconfig:\n  look: classic\n---\nflowchart LR\n    a[x\\ny]\n"
        self.assertEqual(diagram_type(flowchart), "flowchart")
        self.assertEqual(printed_newlines(flowchart), [])
        self.assertIsNone(diagram_type("%% only a comment\n"))


@needs_mermaid
class MermaidTests(unittest.TestCase):
    def test_mermaid_rejects_the_faults_bug_6a1f05_found_and_takes_their_fixes(self) -> None:
        texts = [
            # A state transition's label may not hold `::`; an entity code draws the same text.
            "stateDiagram-v2\n    [*] --> Transient : Signal::builder().build()\n",
            "stateDiagram-v2\n    [*] --> Transient : Signal#58;#58;builder().build()\n",
            # `graph` is a keyword, so it is no node id.
            'graph TD\n    subgraph T2 ["Tier 2"]\n        graph["roko-graph"]\n    end\n',
            'graph TD\n    subgraph T2 ["Tier 2"]\n        graph_e["roko-graph"]\n    end\n',
            "%%{init: {'theme': 'dark'}}%%\nsequenceDiagram\n    A->>B: hello\n",
            "notADiagram\n    a --> b\n",
        ]
        version, errors = parse(texts, REPO_ROOT / SITE)
        self.assertRegex(version, r"^\d+\.\d+\.\d+")
        self.assertIn("Parse error on line 2:", errors[0])
        self.assertIsNone(errors[1])
        self.assertIn("Parse error on line 3:", errors[2])
        self.assertIsNone(errors[3])
        self.assertIsNone(errors[4])
        self.assertIn("No diagram type detected", errors[5])

    def test_the_check_names_each_diagram_that_does_not_parse(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        (root / "docs").mkdir()
        (root / "docs/page.md").write_text(
            "# Page\n\n```mermaid\ngraph TD\n    a --> b\n```\n\n```mermaid\ngraph TD\n    graph --> b\n```\n",
            encoding="utf-8",
        )
        problems, checked = check(root, ["docs"], REPO_ROOT / SITE)
        self.assertEqual(len(problems), 1)
        self.assertTrue(
            problems[0].startswith("docs/page.md:8: this Mermaid diagram does not parse:\n    Parse error on line 2:"),
            problems[0],
        )
        self.assertRegex(checked, r"^2 Mermaid diagrams in 1 file, parsed with mermaid \d+\.\d+\.\d+$")

    def test_the_check_names_each_line_whose_backslash_n_mermaid_prints(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        (root / "docs").mkdir()
        (root / "docs/page.md").write_text(
            "\n".join(
                [
                    "# Page",  # 1
                    "",
                    "```mermaid",
                    "stateDiagram-v2",
                    "    A --> B : one\\ntwo",  # 5
                    "    B --> C : one<br/>two",
                    "```",
                    "",
                    "```mermaid",
                    "flowchart LR",  # 10
                    "    a[one\\ntwo] --> b",
                    "```",
                    "",
                    "```mermaid",
                    "timeline",  # 15
                    "    2020 : one\\ntwo",
                    "```",
                    "",
                ]
            ),
            encoding="utf-8",
        )
        problems, checked = check(root, ["docs"], REPO_ROOT / SITE)
        self.assertEqual(
            problems,
            [
                "docs/page.md:5: Mermaid prints this stateDiagram-v2 label's \\n as text: break the line with <br/>",
                "docs/page.md:16: Mermaid prints this timeline label's \\n as text: break the line with <br>",
            ],
        )
        self.assertRegex(checked, r"^3 Mermaid diagrams in 1 file")

    def test_without_the_sites_packages_mermaid_cannot_run(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        with self.assertRaisesRegex(MermaidUnavailable, "run npm ci"):
            parse(["graph TD\n"], Path(temporary.name))


class DocsLintTests(unittest.TestCase):
    def test_docs_lint_installs_the_sites_packages_and_runs_the_check(self) -> None:
        workflow = (REPO_ROOT / ".github/workflows/docs-lint.yml").read_text(encoding="utf-8")
        for command in (
            "npm ci --prefix docs/v3",
            "python3 -m unittest tools.docs_integrity.test_check_mermaid",
            "python3 tools/docs_integrity/check_mermaid.py",
        ):
            with self.subTest(command=command):
                self.assertTrue(command in workflow, f"docs-lint.yml does not run {command}")
        # A changed diagram or a new Mermaid in the lock file must run Docs Lint.
        self.assertEqual(workflow.count('      - "docs/v3/**"\n'), 2)


if __name__ == "__main__":
    unittest.main()
