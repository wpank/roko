//! Task progress on stdout for an editor that runs a roko command over ACP.
//!
//! roko-acp runs an editor's slash command (`/plan run`, ...) as a `roko`
//! subprocess with `ROKO_ACP_PROGRESS=1` and reads its stdout line by line
//! (`roko_acp::bridge_events::slash_commands::forward_slash_command_streams`):
//! a `ROKO_PROGRESS: <json>` line opens or closes a task card in the editor,
//! and any other line is shown as text. [`AcpProgress`] writes those lines
//! for a Graph run. It is an [`EventTap`] on the run's StateHub that maps
//! each task's start and end to the three records the bridge reads:
//!
//! ```text
//! ROKO_PROGRESS: {"type":"task_started","plan_id":"p","task_id":"T1","title":"Add the flag"}
//! ROKO_PROGRESS: {"type":"task_completed","plan_id":"p","task_id":"T1","outcome":"passed","completed":1,"total":2}
//! ROKO_PROGRESS: {"type":"task_failed","plan_id":"p","task_id":"T2","error":"failed"}
//! ```
//!
//! A task that passed, was accepted with failures, was already satisfied or
//! ran with no check judging it is completed, and counts toward `completed`
//! out of the run's `total`, the task count of its `PlanSetLoaded`. A task
//! that failed is failed, and so is a started task that a stop cut off or
//! that was skipped, so that its card closes. A task that ends without a
//! start of its own (it started and ended between two polls of the engine)
//! gets its `task_started` first, so every card the bridge closes was opened.
//! A blocked task, or one skipped or cancelled before it started, gets no
//! card.
//!
//! Only the exact value `1` turns the lines on: scripts read `roko plan run`'s
//! stdout, its `--json` report among them, which stays as it is without the
//! variable.

use std::collections::BTreeSet;
use std::io::Write;

use roko_core::DashboardEvent;
use roko_core::dashboard_snapshot::{TaskOutcomeClass, classify_task_outcome};

use super::event_log::{EventTap, Tapped};
use crate::state_hub::StateHub;

/// The variable roko-acp sets on the `roko` subprocess of a slash command.
pub(crate) const ACP_PROGRESS_ENV: &str = "ROKO_ACP_PROGRESS";

/// What starts a progress line; the bridge parses the JSON after it.
const PROGRESS_PREFIX: &str = "ROKO_PROGRESS: ";

/// Whether `value`, the value of [`ACP_PROGRESS_ENV`], asks for progress
/// lines: only the exact `1` does.
fn requested(value: Option<&str>) -> bool {
    value == Some("1")
}

/// A Graph run's progress lines for ACP (see the module docs).
pub(crate) struct AcpProgress {
    tap: EventTap<ProgressWriter<std::io::Stdout>>,
}

impl AcpProgress {
    /// Start writing `hub`'s task progress to stdout when the process runs
    /// for ACP ([`ACP_PROGRESS_ENV`] is `1`); `None` otherwise.
    pub(crate) fn spawn_if_requested(hub: &StateHub) -> Option<Self> {
        requested(std::env::var(ACP_PROGRESS_ENV).ok().as_deref()).then(|| Self {
            tap: EventTap::spawn(
                hub,
                ProgressWriter::new(std::io::stdout()),
                ProgressWriter::record,
            ),
        })
    }

    /// Write the progress of the events published so far, and stop.
    pub(crate) async fn finish(self) {
        if let Err(error) = self.tap.finish().await {
            tracing::warn!(
                error = %format!("{error:#}"),
                "the run's ACP progress lines are incomplete"
            );
        }
    }
}

/// Folds a run's hub events into progress lines on `out`.
struct ProgressWriter<W> {
    out: W,
    /// Tasks whose card is open: started and not yet ended.
    open: BTreeSet<(String, String)>,
    /// Tasks completed so far.
    completed: usize,
    /// The run's tasks, from its `PlanSetLoaded`.
    total: usize,
}

impl<W: Write> ProgressWriter<W> {
    fn new(out: W) -> Self {
        Self {
            out,
            open: BTreeSet::new(),
            completed: 0,
            total: 0,
        }
    }

    fn record(&mut self, tapped: Tapped<'_>) {
        let Tapped::Event(envelope) = tapped else {
            return;
        };
        match &envelope.payload {
            DashboardEvent::PlanSetLoaded { plans } => {
                self.total = plans.iter().map(|plan| plan.tasks_total).sum();
            }
            DashboardEvent::TaskStarted {
                plan_id,
                task_id,
                title,
                ..
            } => {
                self.open.insert((plan_id.clone(), task_id.clone()));
                self.started(plan_id, task_id, title);
            }
            DashboardEvent::TaskCompleted {
                plan_id,
                task_id,
                outcome,
            } => self.ended(plan_id, task_id, outcome),
            _ => {}
        }
    }

    fn ended(&mut self, plan_id: &str, task_id: &str, outcome: &str) {
        let was_open = self
            .open
            .remove(&(plan_id.to_string(), task_id.to_string()));
        let completed = match classify_task_outcome(outcome) {
            TaskOutcomeClass::Passed
            | TaskOutcomeClass::AcceptedWithFailures
            | TaskOutcomeClass::AlreadySatisfied
            | TaskOutcomeClass::Unverified => true,
            TaskOutcomeClass::Failed => false,
            TaskOutcomeClass::Skipped | TaskOutcomeClass::Blocked | TaskOutcomeClass::Cancelled
                if was_open =>
            {
                false
            }
            TaskOutcomeClass::Skipped | TaskOutcomeClass::Blocked | TaskOutcomeClass::Cancelled => {
                return;
            }
        };
        if !was_open {
            self.started(plan_id, task_id, "");
        }
        if completed {
            self.completed += 1;
            let record = serde_json::json!({
                "type": "task_completed",
                "plan_id": plan_id,
                "task_id": task_id,
                "outcome": outcome,
                "completed": self.completed,
                "total": self.total.max(self.completed),
            });
            self.emit(&record);
        } else {
            self.emit(&serde_json::json!({
                "type": "task_failed",
                "plan_id": plan_id,
                "task_id": task_id,
                "error": outcome,
            }));
        }
    }

    /// Open the task's card, titled `title`, or the task id when that is
    /// empty.
    fn started(&mut self, plan_id: &str, task_id: &str, title: &str) {
        let title = if title.is_empty() { task_id } else { title };
        self.emit(&serde_json::json!({
            "type": "task_started",
            "plan_id": plan_id,
            "task_id": task_id,
            "title": title,
        }));
    }

    /// Write one progress line. The line goes out in one write, so it never
    /// interleaves with the run's other stdout output.
    fn emit(&mut self, record: &serde_json::Value) {
        let line = format!("{PROGRESS_PREFIX}{record}\n");
        if let Err(error) = self
            .out
            .write_all(line.as_bytes())
            .and_then(|()| self.out.flush())
        {
            tracing::debug!(%error, "an ACP progress line could not be written");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::dashboard_snapshot::PlanSetEntry;

    /// The progress lines of `events`, published on a hub the writer taps.
    async fn progress_lines(events: Vec<DashboardEvent>) -> Vec<u8> {
        let hub = crate::state_hub::shared_state_hub();
        let tap = EventTap::spawn(
            &hub,
            ProgressWriter::new(Vec::new()),
            ProgressWriter::record,
        );
        let sender = hub.sender();
        for event in events {
            sender.publish(event);
        }
        tap.finish().await.expect("finish the tap").out
    }

    fn plan_set(tasks_total: usize) -> DashboardEvent {
        DashboardEvent::PlanSetLoaded {
            plans: vec![PlanSetEntry {
                plan_id: "p".into(),
                tasks_total,
                ..PlanSetEntry::default()
            }],
        }
    }

    fn started(task_id: &str, title: &str) -> DashboardEvent {
        DashboardEvent::TaskStarted {
            plan_id: "p".into(),
            task_id: task_id.into(),
            title: title.into(),
            phase: "graph-executing".into(),
        }
    }

    fn ended(task_id: &str, outcome: &str) -> DashboardEvent {
        DashboardEvent::TaskCompleted {
            plan_id: "p".into(),
            task_id: task_id.into(),
            outcome: outcome.into(),
        }
    }

    fn records(lines: &[u8]) -> Vec<serde_json::Value> {
        String::from_utf8(lines.to_vec())
            .expect("utf-8")
            .lines()
            .map(|line| {
                let json = line
                    .strip_prefix(PROGRESS_PREFIX)
                    .unwrap_or_else(|| panic!("not a progress line: {line}"));
                serde_json::from_str(json).expect("progress JSON")
            })
            .collect()
    }

    #[test]
    fn only_the_exact_value_one_asks_for_progress() {
        assert!(requested(Some("1")));
        for value in [None, Some(""), Some("0"), Some("true"), Some(" 1")] {
            assert!(!requested(value), "{value:?}");
        }
    }

    /// A task that ends without a start of its own gets one first; a
    /// started task that a stop cut off fails, so its card closes; a task
    /// skipped before it started, and a blocked one, get no card.
    #[tokio::test]
    async fn every_closed_card_was_opened_and_unstarted_tasks_get_none() {
        let lines = progress_lines(vec![
            plan_set(4),
            ended("T1", "passed"),
            started("T2", "beta"),
            ended("T2", "cancelled"),
            ended("T3", "skipped"),
            DashboardEvent::TaskBlocked {
                plan_id: "p".into(),
                task_id: "T4".into(),
                title: "delta".into(),
                blocked_by: Some("T2".into()),
                reason: String::new(),
            },
        ])
        .await;
        let shapes: Vec<(String, String)> = records(&lines)
            .iter()
            .map(|record| {
                (
                    record["type"].as_str().unwrap_or_default().to_string(),
                    record["task_id"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        let expected = [
            ("task_started", "T1"),
            ("task_completed", "T1"),
            ("task_started", "T2"),
            ("task_failed", "T2"),
        ]
        .map(|(kind, task)| (kind.to_string(), task.to_string()));
        assert_eq!(shapes, expected);
        let records = records(&lines);
        assert_eq!(
            records[0]["title"], "T1",
            "an unstarted task's card is titled by its id"
        );
        assert_eq!(records[1]["completed"], 1);
        assert_eq!(records[1]["total"], 4);
        assert_eq!(records[3]["error"], "cancelled");
    }

    /// RUN-01: what the writer prints is what the ACP bridge reads. Its
    /// parser opens a card for each started task and closes it, completed
    /// with "N/M tasks done" or failed with the outcome, and shows no line
    /// as plain text.
    #[cfg(feature = "acp")]
    #[tokio::test]
    async fn the_acp_bridge_reads_every_progress_line_as_a_task_card() {
        use roko_acp::bridge_events::CognitiveEvent;
        use roko_acp::bridge_events::slash_commands::{
            SlashCommandStreamOutcome, forward_slash_command_streams,
        };
        use roko_acp::session::CancelToken;
        use roko_acp::types::{ContentBlock, ToolCallStatus};

        let lines = progress_lines(vec![
            plan_set(2),
            started("T1", "alpha"),
            ended("T1", "passed"),
            started("T2", "beta"),
            ended("T2", "failed"),
        ])
        .await;

        let (sender, mut receiver) = tokio::sync::mpsc::channel(64);
        let outcome = forward_slash_command_streams(
            "acp-progress",
            lines.as_slice(),
            &b""[..],
            &CancelToken::new(),
            &sender,
        )
        .await;
        assert_eq!(
            outcome,
            SlashCommandStreamOutcome::Completed { had_output: true }
        );
        drop(sender);
        let mut cards = Vec::new();
        while let Some(event) = receiver.recv().await {
            cards.push(match event {
                CognitiveEvent::ToolCallStart {
                    tool_call_id,
                    title,
                    ..
                } => format!("start {tool_call_id} {title}"),
                CognitiveEvent::ToolCallComplete {
                    tool_call_id,
                    status,
                    content,
                } => {
                    let text = content
                        .iter()
                        .map(|block| match block {
                            ContentBlock::Text { text } => text.clone(),
                            other => format!("{other:?}"),
                        })
                        .collect::<String>();
                    let status = match status {
                        ToolCallStatus::Completed => "completed",
                        ToolCallStatus::Failed => "failed",
                        _ => "other",
                    };
                    format!("{status} {tool_call_id} {text}")
                }
                other => panic!("the bridge did not read a line as progress: {other:?}"),
            });
        }
        assert_eq!(
            cards,
            [
                "start progress-T1-1 alpha",
                "completed progress-T1-1 1/2 tasks done",
                "start progress-T2-2 beta",
                "failed progress-T2-2 failed",
            ]
        );
    }
}
