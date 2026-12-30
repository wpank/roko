+++
id = "bug-437240"
kind = "bug"
title = "Eight of docs/v3's Mermaid diagrams print a literal \\n in their labels: state and sequence diagrams break a label's line at <br/>, not at \\n"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "43477e03d"
source = "refactor round 3 worker r3-docs-followups, checking bug-6a1f05 in headless Chromium, 2026-12-28"
discovered_from = "bug-6a1f05"
anchors = ["docs/v3/00-INDEX.md:93", "docs/v3/01-SIGNAL.md:331", "docs/v3/03-GRAPH.md:745", "docs/v3/09-MEMORY.md:231", "docs/v3/10-DREAMS.md:59", "docs/v3/13-TELEMETRY.md:834", "docs/v3/17-GROUPS.md:132", "docs/v3/26-HTTP-API.md:380"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["bug-6a1f05"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "python3 -c \"import sys; from pathlib import Path; from tools.docs_integrity.check_mermaid import collect; found, _ = collect(Path('.'), ['docs/v3']); bad = [d.path + ':' + str(d.line) for d in found if d.text.lstrip().startswith(('stateDiagram', 'sequenceDiagram')) and chr(92) + 'n' in d.text]; print(*bad, sep=chr(10)); sys.exit(1 if bad else 0)\""

[closed]
at = 2026-12-30
at_ts = "2026-12-30T14:42:09Z"
commit = "43477e03d"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-30T13:40:50Z"
forced = false
evidence = "Commit 43477e03d: the eight state and sequence diagrams break their labels at <br/> (31 literal \\n on 28 lines gone; 13-TELEMETRY writes its semicolon as #59; so the label stays one box), and tools/docs_integrity/check_mermaid.py now names a \\n that Mermaid prints as text (every type but the flowchart family and block diagrams, plus markdown strings), with 5 new tests. Red: the new check on HEAD docs/v3 names the 28 lines and none of the 27 flowchart/block fences; the verify failed on HEAD. Green: the verify passes; check_mermaid.py passes (135 diagrams in 40 files); test_check_mermaid 15 tests OK; in headless Chromium on the built site (mermaid 11.17.2) 134 diagrams draw, 0 literal \\n in their SVGs (31 before), each changed label on two or more lines, and 26-HTTP-API message drawn as id: <seq> over data: {event JSON}."
+++

## Problem

Eight of docs/v3's Mermaid diagrams print `\n` as two characters in their labels, 31 times in all: seven state
diagrams and one sequence diagram, whose fences open at 00-INDEX.md:93, 01-SIGNAL.md:331, 03-GRAPH.md:745,
09-MEMORY.md:231, 10-DREAMS.md:59, 13-TELEMETRY.md:834, 17-GROUPS.md:132 and 26-HTTP-API.md:380. For example
01-SIGNAL's Signal Lifecycle reads `promote_to_working(min_score)\neffective score > threshold` on the page. Seen
on 2026-12-28 in headless Chromium on the built site (mermaid 11.17.2), counting the drawn SVGs whose text holds
a backslash and an `n`.

The other 27 fences that hold `\n` are flowcharts and block diagrams, which Mermaid draws with a line break there
(`<br>` in the label's HTML), so they are fine.

## Why it matters

Goal tooling: the labels read as escaped source text, not as the two lines their authors meant.

## Where

The eight fences above. VitePress's Mermaid plugin hands each fence's text to `mermaid.render` unchanged.

## Current state

Found while checking bug-6a1f05's fix, which made the two `::` labels on 01-SIGNAL and 03-GRAPH parse and kept
their `\n`.

## Plan

Replace each `\n` in those eight diagrams' labels with `<br/>` (or split the text another way), keeping the words.
Check in a browser that state transition labels and the sequence diagram draw `<br/>` as a line break, and run
`python3 tools/docs_integrity/check_mermaid.py` (with node and `npm ci` in docs/v3), which must still pass.

## Done when

The `[[verify]]` passes (no state or sequence diagram in docs/v3 holds `\n`), and a browser shows the labels on
two lines.
