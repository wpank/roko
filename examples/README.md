# Examples

Sample provider configs, graph definitions and walkthroughs. Tests read the configs and the graphs, so a change
that stops one parsing fails `cargo test`.

## Provider configs (`roko-*.toml`)

Each file is a complete `roko.toml` for one provider setup. Use one in place of your project's config with
`ROKO_CONFIG` (the loader reads the file it names before the project's `roko.toml`), or copy the parts you want:

```bash
ROKO_CONFIG=examples/roko-ollama.toml roko run "Add a --verbose flag to the CLI"
```

| File | What it sets up |
|---|---|
| [`roko-gemini.toml`](roko-gemini.toml) | Gemini as the main backend |
| [`roko-glm.toml`](roko-glm.toml) | Z.ai's GLM models through the OpenAI-compatible adapter |
| [`roko-kimi.toml`](roko-kimi.toml) | Moonshot's Kimi models through the OpenAI-compatible adapter |
| [`roko-lmstudio.toml`](roko-lmstudio.toml) | A model served by a local LM Studio |
| [`roko-ollama.toml`](roko-ollama.toml) | A model served by a local Ollama, through its OpenAI-compatible endpoint |
| [`roko-openrouter.toml`](roko-openrouter.toml) | Several models behind one OpenRouter endpoint, for the cascade router to learn across |
| [`roko-perplexity.toml`](roko-perplexity.toml) | Claude for coding, with Perplexity for the researcher and fact-checker roles |
| [`roko-multi-provider.toml`](roko-multi-provider.toml) | Claude, Gemini and Perplexity together, each for the work it is cheapest at |

Unit tests in `crates/roko-core/src/config/schema.rs` parse each of these files with `RokoConfig::from_toml`
(`include_str!`), so `cargo test -p roko-core` fails when one stops parsing. A config added here needs a test
there too. Provider keys go in `~/.roko/.env` or `<workdir>/.roko/.env`, never in these files.

## Graph definitions (`graphs/`)

Graph TOML for the Graph engine ([roko-graph](../crates/roko-graph/README.md)): nodes, each a cell type, and the
edges between them. `roko graph validate`, `show` and `run` take a file path.

| File | What it shows |
|---|---|
| [`single-gate.toml`](graphs/single-gate.toml) | The smallest graph: one compile gate |
| [`linear-gates.toml`](graphs/linear-gates.toml) | A Rust CI pipeline: compile, then test, then clippy |
| [`parallel-gates.toml`](graphs/parallel-gates.toml) | Gates that run side by side after prompt assembly |
| [`task-execution.toml`](graphs/task-execution.toml) | Compose, an `agent.task` run, then gates, with a retry on failure |
| [`trigger-agent-task.toml`](graphs/trigger-agent-task.toml) | A trigger's event starts a gated `agent.task` between two shell checks |
| [`conditional-branch.toml`](graphs/conditional-branch.toml) | Edges chosen by a quality gate's score |
| [`score-compose.toml`](graphs/score-compose.toml) | The score, compose and act steps of the kernel loop |
| [`cognitive-loop.toml`](graphs/cognitive-loop.toml) | The agent loop as cells: sense, assess, compose, act, verify, persist, react |
| [`observed-cost.toml`](graphs/observed-cost.toml) | Cost and latency lenses stacked on one node, with a derived cost trend |

`roko graph run` grants `read_fs`, `bus` and `shell`, and a cell gets an elevated capability such as `shell` only
when the graph declares it too, under `[graph.policy] capabilities` (`crates/roko-graph/src/profile.rs`):

- The gate graphs (`single-gate.toml`, `linear-gates.toml`, `parallel-gates.toml`) declare
  `capabilities = ["read_fs", "shell"]`, so `roko graph run` runs them: their gates run `cargo` in the working
  directory.
- `task-execution.toml` and `trigger-agent-task.toml` use `agent.task`, which needs `llm`, a capability
  `roko graph run` never grants (gap-1a4563). `trigger-agent-task.toml` declares `llm` and runs from a trigger, whose
  graph is granted it.
- `conditional-branch.toml`, `score-compose.toml`, `cognitive-loop.toml` and `observed-cost.toml` use stub cells
  (`claude-agent`, `act`, `gate-pipeline`, `store-writer`, `noop`), which a production start refuses so that a graph
  cannot pass through a cell that does nothing (bug-91a34e, bug-147b45, bug-197e33). `roko graph validate` names
  each one. `roko agent serve --allow-stub-cognitive-loop` runs the cognitive loop in a debug build.

`crates/roko-graph/tests/example_graphs.rs` loads every file in `graphs/` and pins the shape of several, so
`cargo test -p roko-graph --test example_graphs` fails when one stops parsing or changes shape, and
`example_gate_graphs_pass_graph_run_preflight` (`crates/roko-cli/src/commands/graph.rs`) puts every file through
the checks `roko graph run` makes before a node runs and holds each to the outcome above. The trigger example
also has a test that fires it (`crates/roko-cli/src/graph_entry_cells.rs`), and `roko agent serve` loads
`cognitive-loop.toml` from the workspace root (`crates/roko-cli/src/agent_serve.rs`), so keep both files where they
are.

## Walkthroughs

| Walkthrough | What it covers |
|---|---|
| [`plan-workflow/`](plan-workflow/README.md) | The plan-first workflow: an agent writes a plan from your prompt, you review and edit it, roko runs it |
| [`plan-execution/`](plan-execution/README.md) | Running a hand-written plan on the Graph engine, from `tasks.toml` to what its checks found |
| [`http-monitoring/`](http-monitoring/README.md) | The endpoints `roko serve` offers for watching plan runs, system health and learning metrics |
| [`adding-a-provider.md`](adding-a-provider.md) | Adding a model provider to roko |
| [`adding-a-custom-protocol.md`](adding-a-custom-protocol.md) | Adding a provider that speaks its own protocol |
| [`adding-custom-tools.md`](adding-custom-tools.md) | Giving agents custom tools through an MCP server |

Docs Lint checks the links in every Markdown file here (`tools/docs_integrity/check_markdown_links.py`).
