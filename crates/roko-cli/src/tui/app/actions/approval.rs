//! Approval actions: approving or rejecting the pending approval, a task the
//! run holds for review or an agent's own request.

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
                // P1-40: Emit SurfaceEvent for the approval action.
                if let Some(approval) = &self.tui_state.pending_approval {
                    self.emit_surface_event(roko_core::runtime_event::SurfaceEvent::HumanRespond {
                        run_id: approval.run_id.clone().unwrap_or_default(),
                        cell_id: approval.approval_id.clone().unwrap_or_default(),
                        response: serde_json::json!({"approved": true}),
                    });
                }
                if !self.resolve_active_approval(true) {
                    self.tui_state.pending_approval = None;
                }
            }
            TuiAction::ApproveAll => {
                if self.decide_held_task(true) {
                    return;
                }
                if let Some(approval) = &self.tui_state.pending_approval {
                    self.emit_surface_event(roko_core::runtime_event::SurfaceEvent::HumanRespond {
                        run_id: approval.run_id.clone().unwrap_or_default(),
                        cell_id: approval.approval_id.clone().unwrap_or_default(),
                        response: serde_json::json!({"approved": true, "all": true}),
                    });
                }
                if !self.resolve_active_approval(true) {
                    self.tui_state.pending_approval = None;
                }
            }
            TuiAction::RejectCommand => {
                if self.decide_held_task(false) {
                    return;
                }
                if let Some(approval) = &self.tui_state.pending_approval {
                    self.emit_surface_event(roko_core::runtime_event::SurfaceEvent::HumanRespond {
                        run_id: approval.run_id.clone().unwrap_or_default(),
                        cell_id: approval.approval_id.clone().unwrap_or_default(),
                        response: serde_json::json!({"approved": false}),
                    });
                }
                if !self.resolve_active_approval(false) {
                    self.tui_state.pending_approval = None;
                }
            }
            other => unreachable!("dispatch_action routed {other:?} to the approval actions"),
        }
    }
}
