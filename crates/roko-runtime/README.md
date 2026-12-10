# roko-runtime

Shared async runtime primitives for Roko. The crate knows nothing about agents, plans, gates or the TUI: it provides
the infrastructure the higher layers use.

## What it is for

| Module | What it is | Who uses it |
| --- | --- | --- |
| `process` | `ProcessSupervisor`: spawn, track, kill and reap child processes | roko-cli, roko-serve, roko-execution |
| `event_bus`, `pulse_bus` | Typed, bounded broadcast channels with replay | roko-serve, mirage-rs |
| `cancel` | Cooperative cancellation tokens and shutdown coordination | roko-cli, roko-serve |
| `state_hub`, `state_snapshot` | The push dashboard state (`DashboardEvent` in, a `watch` snapshot out) that the TUI, SSE and WebSocket read; the checksummed orchestration state snapshot | roko-cli, roko-serve |
| `run_registry` | Each plan's runs under `.roko/runs/` and the new, resume or rerun decision | roko-cli, roko-serve |
| `run_report` | `WorkflowRunReport`, the report of a one-task `roko run` | roko-cli |
| `jsonl_logger`, `http_event_sink` | serve's runtime-event log (`.roko/runtime-events.jsonl`); HTTP forwarding of runtime events | roko-serve; roko-cli, roko-acp |
| `lens_executor`, `builtin_lenses_*`, `telemetry_projection_aggregator` | The telemetry projections a graph's lenses compute | roko-cli, roko-serve |
| `connector_runtime` | Supervised HTTP JSON connectors | roko-serve |

## Parked

Behind cargo features that are off by default (decision 9201, decision 12):

- `cognitive-clock`: `heartbeat`, `heartbeat_attention`, `heartbeat_probes`, `theta_consumer`, `delta_consumer`.
- `channels`: `platforms`, `adapters`, `channel_binding` and the `reactive_agent` supervisor it runs on.

## Usage

```toml
[dependencies]
roko-runtime = { path = "../roko-runtime" }
```

## License

MIT OR Apache-2.0
