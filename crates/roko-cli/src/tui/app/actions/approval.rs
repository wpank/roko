//! Approval actions: approving or rejecting what waits for a person, a task
//! the run holds for review.
//!
//! A held task is decided the way roko decides it everywhere: by a line in
//! the review log that the held attempt polls
//! ([`crate::graph_task_dispatch::record_review`]), which `roko plan review`,
//! serve's review route and the MCP `confirm_answer` tool write too. A TUI
//! attached to the run sends it an Approve or Reject command, which records
//! that line and acknowledges it; a TUI with no run attached records the line
//! itself.

use super::*;

impl App {
    /// Apply one approval action; [`App::dispatch_action`] routes only those
    /// here.
    pub(super) fn dispatch_approval(&mut self, action: TuiAction) {
        match action {
            TuiAction::ApproveCommand => self.decide_held_task(true),
            TuiAction::ApproveAll => self.approve_every_held_task(),
            TuiAction::RejectCommand => self.decide_held_task(false),
            other => unreachable!("dispatch_action routed {other:?} to the approval actions"),
        }
    }
}
