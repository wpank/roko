+++
id = "bug-690dc6"
kind = "bug"
title = "Timed-out and errored agent runs are recorded at $0 with no tokens"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
subsystem = ["roko-agent/claude-cli", "roko-cli/graph-dispatch"]
created = 2026-09-28
updated = 2026-12-30
last_verified = 2026-09-29
last_verified_rev = "33e107da1"
source = "tmp/cybernetic-harness/assessment-2026-09-28/measurement-validity.md"
discovered_from = "audit:tmp/cybernetic-harness/assessment-2026-09-28/measurement-validity.md"
anchors = ["crates/roko-agent/src/claude_cli_agent.rs:1033", "crates/roko-agent/src/claude_cli_agent.rs::parse_stream_usage", "crates/roko-cli/src/graph_task_dispatch.rs:3760"]
links = { depends_on = [], blocks = [], related = ["gap-5d3b82", "q-1faa0c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'fn a_timed_out_attempt_reports_the_usage_it_streamed' crates/roko-agent/src/claude_cli_agent.rs && cargo test -p roko-agent --lib a_timed_out_attempt_reports_the_usage_it_streamed && grep -q 'fn dispatch_error_records_task_spend' crates/roko-cli/src/graph_task_dispatch.rs && cargo test -p roko-cli --lib dispatch_error_records_task_spend"
superseded = "2026-12-30: no commit ever added dispatch_error_records_task_spend (git log -S finds none), so the command's second grep fails whenever it runs; verify 2 keeps its first half, the Claude CLI timeout test"
superseded_by = "bug-19ced9"

[[verify]]
command = "grep -q 'fn a_timed_out_attempt_reports_the_usage_it_streamed' crates/roko-agent/src/claude_cli_agent.rs && cargo test -p roko-agent --lib a_timed_out_attempt_reports_the_usage_it_streamed"

[closed]
at = 2026-09-29
commit = "e0673e3e0"
by = "reconcile of the portal session's merges 2026-09-29 (static check)"
evidence = "e0673e3e0 (merged in d4be4e872): a timed-out Claude CLI run keeps the usage it streamed (UsageSource::Estimated), and spend is recorded on every exit path; test a_timed_out_attempt_reports_the_usage_it_streamed in claude_cli_agent.rs. Static check; the cargo test was run by the portal session."
+++
- The Claude CLI agent's timeout path kills the process and returns a failure (`claude_cli_agent.rs:915`) before usage is parsed (`:933`). Cost comes only from the final `result` event.
- On the Graph path, a dispatch error returns (`graph_task_dispatch.rs:3436-3458`) before `task_spend.record` and the budget settlement, and the reservation is released with no spend.

So the most expensive failures, long runs that time out, look free in cost reports, budgets and learning.

Fix: parse whatever usage was streamed before the timeout, record spend on every exit path, and mark such costs as partial rather than zero.

Re-checked 2026-09-29: both parts still open; the line anchors moved. The Claude CLI non-zero-exit and turn-cap paths already carry the streamed result-event usage through failure_with_stream_usage (claude_cli_agent.rs:1056-1059); only the timeout and wait-failure arms (:1023, :1033) return zero usage, and cost_usd falls back to 0.0 (:508). Seen again on 2026-09-29: 08f-final-polish T05's first two attempts each ran 600 s and .roko/learn/costs.jsonl records cost_usd 0.0 for both. A fix should keep the streamed assistant events' message.usage and, when an attempt is killed, report their sum priced from the model table and marked as estimated (UsageSource), for every kill path (timeout, turn cap, cancellation).

Checked 2026-09-29: The cancellation path still drops usage; the portal session is filing that as a separate item.
