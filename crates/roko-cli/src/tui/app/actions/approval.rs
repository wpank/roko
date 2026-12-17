//! Approval actions: approving or rejecting what waits for a person, a task
//! the run holds for review or an agent's own request.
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
            TuiAction::ApproveCommand => {
                if self.decide_held_task(true) {
                    return;
                }
                if !self.resolve_active_approval(true) {
                    self.tui_state.pending_approval = None;
                }
            }
            TuiAction::ApproveAll => {
                // An agent's own request when it is the pending approval,
                // answered while its prompt is open, then every task the run
                // holds for review.
                let agent_request = self
                    .tui_state
                    .pending_approval
                    .as_ref()
                    .is_some_and(|pending| !pending.held_task);
                if agent_request && !self.resolve_active_approval(true) {
                    self.tui_state.pending_approval = None;
                }
                self.approve_every_held_task();
            }
            TuiAction::RejectCommand => {
                if self.decide_held_task(false) {
                    return;
                }
                if !self.resolve_active_approval(false) {
                    self.tui_state.pending_approval = None;
                }
            }
            other => unreachable!("dispatch_action routed {other:?} to the approval actions"),
        }
    }
}
