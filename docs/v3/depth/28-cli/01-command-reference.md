# 28.01 -- Command Reference

> Depth file for [28-CLI.md](../../28-CLI.md).

---

## Top-Level Flags

Every subcommand inherits these global flags, before or after it:

| Flag | Type | Default | Description |
|---|---|---|---|
| `--workdir` | `PathBuf` | `--repo`, else cwd | The workspace, used as given; wins over `--repo` |
| `--repo` | `PathBuf` | cwd | Workspace root |
| `--config` | `PathBuf` | `./roko.toml` | The config file of every load in the process |
| `--model` | `String` | config | Override the model; aliases `--force-model`, `--force-backend` |
| `--json` | `bool` | `false` | JSON output format |
| `--quiet` | `bool` | `false` | Suppress non-essential output |
| `-v`, `--verbose` | `bool` | `false` | Tracing to stderr as well as `.roko/roko.log` |
| `--log-format` | `text\|json` | `text` | Tracing format |
| `--color` | `auto\|always\|never` | `auto` | ANSI colour for every command's output |
| `--timing` | `bool` | `false` | Print the elapsed time |
| `--no-serve` | `bool` | `false` | Do not start the HTTP control plane in the background |

`roko run` and `roko research` also take `--role` and `--effort` (research takes `--resume <session>` too).

Positional `[prompt]` enables one-shot mode without a subcommand.

## Command Tree

### Core Workflow

```
roko init                        Create .roko/ directory and roko.toml
roko setup                       Interactive setup wizard
  --global                       Write the global config instead (agent CLI, budget, gates)
roko run "<prompt>"              Size the prompt: one checked task, or a plan first
  --plan                         Always write a plan first; ask before running it
  --dry-run                      With --plan: write the plan and stop
  --yes                          Run a written plan without asking
  --complexity <band>            trivial/simple/standard/complex
roko run plans/<slug>            Run an existing plan (same run as plan run)
roko show [subject]              Inspect workspace state
  costs|agents|knowledge|plans|learning|history
roko status                      Query signals, report counts
roko doctor [subject]            Diagnose workspace
  disk|network|clean
roko diagnose <plan-id>          Diagnose plan failure (JSON output)
roko resume [run-id]             Resume plan from last checkpoint
roko think "<question>"          Research without executing
roko note "<text>"               Capture quick note (no LLM)
  --tags <tags>                  Comma-separated tags
roko                             Interactive chat (no subcommand, on a terminal)
roko "<prompt>"                  One chat turn; prints the reply
roko vision-loop <file>          Iterative vision-guided UI refinement
roko history [id]                List or show past sessions
roko cache status|prune          Cache lifecycle
  prune --apply                  Actually delete (default: dry-run)
  prune --target-budget-gb N
  prune --evidence-budget-mb N
roko github status               GitHub config and CI state
```

### Planning

```
roko plan list                   List plans
roko plan show <dir>             Show plan details
roko plan create                 Create plan interactively
roko plan run <dir>              Execute via Graph engine
  --resume-plan                  Resume from checkpoint
roko plan generate <prompt>      Write plans/<slug>/ from a prompt; runs nothing
  --from-file <spec>             From a written spec instead
roko plan regenerate <dir>       Regenerate plan tasks
roko plan index                  Rebuild plans/INDEX.md
roko plan pause <dir>            Pause running plan
roko plan resume <dir>           Resume paused plan
roko plan cancel <dir>           Cancel running plan
roko plan retry <dir>            Retry failed tasks
roko plan status <dir>           Show execution status
roko plan queue show|validate|init  Queue manifest operations
roko plan validate <dir>         Lint tasks.toml without executing
roko plan audit                  tasks.toml statuses against the Graph runs on record
```

### Agents

```
roko agent create --name X --domain Y  Create agent from manifest
roko agent delete --name X             Delete with 8-step shutdown
roko agent start --name X              Start long-running agent
roko agent stop --name X               Stop running agent
roko agent list                        List agents with status
roko agent status --name X             Detailed agent health
roko agent serve                       Start per-agent HTTP sidecar
roko agent chat --agent X              Interactive chat REPL
```

### Research

```
roko research topic "<topic>"          Deep research with citations
roko research search "<query>"         Direct web search (Perplexity)
roko research enhance-plan <dir>       Enhance plan with research
roko research enhance-tasks <dir>      Enhance tasks with research
roko research analyze                  Analyze execution data
roko research list                     List research artifacts
```

### Knowledge

```
roko knowledge query "<topic>"         Search durable knowledge
roko knowledge stats                   Store statistics
roko knowledge gc                      Garbage collection
roko knowledge backup                  Backup with genomic bottleneck
roko knowledge restore                 Restore with decay
roko knowledge sync <peer>             Mesh knowledge sync
roko knowledge dream run|report|schedule  Dream consolidation
roko knowledge dream journal|archive   Dream journal/archive
roko knowledge export                  Export knowledge entries
roko knowledge import                  Import knowledge entries
roko knowledge backfill-hdc            Backfill HDC fingerprints
roko knowledge custody list|show|verify  Custody audit chain
roko knowledge archive                 Cold storage archival
```

### Learning and Feedback

```
roko learn all                         Full learning state overview
roko learn router                      Cascade router state
roko learn experiments                 Prompt experiments
roko learn efficiency                  Efficiency metrics
roko learn episodes                    Episode history
roko learn reflexes                    T0 reflex rules
roko learn gates                       Adaptive gate thresholds
roko learn knowledge-stats             Knowledge entry counts
roko learn inspect gates|routing|budget  Read-only subsystem inspection
```

### Jobs and Marketplace

```
roko job list                          List marketplace jobs
roko job create                        Create job
roko job show <id>                     Show job detail
roko job execute <id>                  Execute job
roko job cancel <id>                   Cancel job
roko job match                         Find matching jobs
```

### Configuration

```
roko config show|path|edit|set         Core config management
roko config validate [--quick]         Config health check (--quick: offline)
roko config migrate                    Legacy config migration
roko config export                     Export as env vars
roko config env                        List recognized env vars
roko config providers list|health|test  Provider inspection
roko config providers available|discover|add|catalog
roko config models list|route          Model inspection
roko config subscriptions list|add|remove
roko config events                     Configured event sources
roko config plugins list|install|remove|audit|publish
roko config secrets set|get|list|rotate|check  Provider keys (~/.roko/.env); --project: .roko/secrets.toml
roko config mcp list|test|add          MCP server configuration
roko config preset gates|routing|budget|model  Apply presets
  --dry-run                            Preview only
  --yes                                Skip confirmation
```

### Server and Deployment

```
roko serve                             HTTP control plane on :6677
roko acp                               ACP server for editor integration
roko daemon start|stop|status|logs|install
roko deploy railway|fly|docker         Cloud deployment
roko worker                            Run as deployed worker
roko login [url]                       Authenticate with server
roko logout                            Remove credentials
roko whoami                            Show auth status
```

### Graph, Feeds, Recipes, Triggers

```
roko graph run|validate|inspect        Graph execution
roko feed list|status|start|stop       Feed management
roko recipe list|show|validate|run     Recipe evaluation
roko trigger list|show|create|fire     Trigger bindings
```

### Utilities

```
roko dashboard                         Interactive TUI (F1-F10)
roko replay <hash>                     Walk signal DAG
roko inject <session> <payload>        Signal injection
roko index build|rebuild|search|stats  Code intelligence index
roko run-index repair                  Rebuild derived indexes
roko bench demo|swe                    Benchmark evaluations
roko new <type> <name>                 Scaffold boilerplate
roko explain <topic>                   Concept explainer (3 depths)
roko completions <shell>               Shell completion scripts
```

## Exit Codes

| Code | Constant | Meaning |
|---|---|---|
| 0 | `EXIT_SUCCESS` | The command did what it was asked, or a view showed what there is |
| 1 | `EXIT_FAILURE` | The answer is a failure: a run or check failed, what was asked about is not there, or the request was refused |
| 2 | `EXIT_SYSTEM_ERROR` | Something outside the request stopped the command: I/O, config, infrastructure |

The contract, with the `--json` error document, is in [28-CLI.md](../../28-CLI.md#exit-codes).

## Source

- `crates/roko-cli/src/main.rs` -- Top-level CLI definition
- `crates/roko-cli/src/commands/` -- Subcommand implementations
