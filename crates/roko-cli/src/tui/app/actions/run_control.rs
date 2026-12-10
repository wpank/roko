//! Run-control actions: pause and resume, restart, force-advance, cancel,
//! re-verify, retry, diagnose and repair. They act on the run the TUI watches,
//! as execution commands through its command sender.

use super::*;

impl App {
    /// Apply one run control action; [`App::dispatch_action`] routes only those
    /// here.
    pub(super) fn dispatch_run_control(&mut self, action: TuiAction) {
        match action {
            TuiAction::TogglePause => {
                if let Some(sender) = &self.exec_cmd_sender {
                    let requested_pause = !self.tui_state.is_paused;
                    let kind = if requested_pause {
                        crate::execution_control::ExecutionCommandKind::Pause
                    } else {
                        crate::execution_control::ExecutionCommandKind::Resume
                    };
                    let cmd = sender.build_command(kind.clone(), None, None, None);
                    let cmd_id = cmd.command_id.clone();
                    match sender.try_send(cmd) {
                        Ok(()) => {
                            // Track the pending command so we can commit state on ack.
                            self.pending_exec_commands.insert(cmd_id, kind);
                            // State changes on Completed ack; show pending.
                            self.notifications
                                .push_back(crate::tui::modals::Notification::info(
                                    if requested_pause {
                                        "Pause requested"
                                    } else {
                                        "Resume requested"
                                    },
                                ));
                        }
                        Err(crate::execution_control::CommandSendError::Full(_)) => {
                            self.notifications
                                .push_back(crate::tui::modals::Notification::warn(
                                    "command queue full",
                                ));
                        }
                        Err(crate::execution_control::CommandSendError::Disconnected(_)) => {
                            self.notifications
                                .push_back(crate::tui::modals::Notification::warn(
                                    "executor disconnected",
                                ));
                        }
                    }
                } else {
                    self.notifications
                        .push_back(crate::tui::modals::Notification::warn(
                            "Pause is available only during a connected plan run",
                        ));
                }
            }
            TuiAction::RestartPhase => {
                self.tui_state.input_mode = InputMode::Confirm;
                self.tui_state.pending_confirm = Some(ConfirmAction::RestartPhase);
                let modal_action = modals_mod::ConfirmAction::Custom {
                    message: "Restart current phase?".to_string(),
                };
                self.tui_state.active_modal = Some(ModalState::Confirm {
                    action: modal_action,
                });
            }
            TuiAction::RestartPlan => {
                if let Some(plan) = self.tui_state.plans.get(self.tui_state.selected_plan_idx) {
                    let plan_id = plan.id.clone();
                    self.tui_state.input_mode = InputMode::Confirm;
                    self.tui_state.pending_confirm =
                        Some(ConfirmAction::ResetSelectedPlan(plan_id.clone()));
                    let modal_action = modals_mod::ConfirmAction::Custom {
                        message: format!("Reset plan '{plan_id}'?"),
                    };
                    self.tui_state.active_modal = Some(ModalState::Confirm {
                        action: modal_action,
                    });
                }
            }
            TuiAction::ForceAdvance => {
                if let Some(plan) = self.tui_state.plans.get(self.tui_state.selected_plan_idx) {
                    let plan_id = plan.id.clone();
                    self.tui_state.input_mode = InputMode::Confirm;
                    self.tui_state.pending_confirm =
                        Some(ConfirmAction::ForceAdvance(plan_id.clone()));
                    let modal_action = modals_mod::ConfirmAction::Custom {
                        message: format!("Force-advance plan '{plan_id}'?"),
                    };
                    self.tui_state.active_modal = Some(ModalState::Confirm {
                        action: modal_action,
                    });
                }
            }
            TuiAction::CancelSelectedPlan => {
                if let Some(plan) = self.tui_state.plans.get(self.tui_state.selected_plan_idx) {
                    let plan_id = plan.id.clone();
                    self.tui_state.input_mode = InputMode::Confirm;
                    self.tui_state.pending_confirm =
                        Some(ConfirmAction::CancelPlan(plan_id.clone()));
                    let modal_action = modals_mod::ConfirmAction::Custom {
                        message: format!("Cancel plan '{plan_id}'?"),
                    };
                    self.tui_state.active_modal = Some(ModalState::Confirm {
                        action: modal_action,
                    });
                }
            }
            TuiAction::ReverifyPlan => {
                if let Some(plan) = self.tui_state.plans.get(self.tui_state.selected_plan_idx) {
                    let plan_id = plan.id.clone();
                    self.tui_state.input_mode = InputMode::Confirm;
                    self.tui_state.pending_confirm =
                        Some(ConfirmAction::ReverifyPlan(plan_id.clone()));
                    let modal_action = modals_mod::ConfirmAction::Custom {
                        message: format!("Re-verify plan '{plan_id}'?"),
                    };
                    self.tui_state.active_modal = Some(ModalState::Confirm {
                        action: modal_action,
                    });
                }
            }
            // -- Recovery keybindings (#119) --
            TuiAction::SoftRetry => {
                if let Some(plan) = self.tui_state.plans.get(self.tui_state.selected_plan_idx) {
                    if plan.status.is_failed() || plan.tasks_failed > 0 {
                        let plan_id = plan.id.clone();
                        self.open_confirm_modal(ConfirmAction::SoftRetryPlan(plan_id));
                    } else {
                        self.notifications
                            .push_back(crate::tui::modals::Notification::info(
                                "No failed tasks to retry",
                            ));
                    }
                }
            }
            TuiAction::DiagnoseSelected => {
                if let Some(plan) = self.tui_state.plans.get(self.tui_state.selected_plan_idx) {
                    let plan_id = plan.id.clone();
                    // Show a diagnose detail modal with plan error context
                    let diag_lines: Vec<String> = plan
                        .tasks
                        .iter()
                        .filter(|t| t.status.is_failed())
                        .map(|t| format!("FAILED: {} ({})", t.name, t.id))
                        .collect();
                    let message = if diag_lines.is_empty() {
                        format!("Plan '{plan_id}' -- no failed tasks found.")
                    } else {
                        format!("Plan '{plan_id}' diagnostics:\n{}", diag_lines.join("\n"))
                    };
                    self.tui_state.active_modal = Some(ModalState::PlanDetail { plan_id });
                    self.notifications
                        .push_back(crate::tui::modals::Notification::info(truncate_str(
                            &message, 80,
                        )));
                }
            }
            TuiAction::RepairWithContext => {
                if let Some(plan) = self.tui_state.plans.get(self.tui_state.selected_plan_idx) {
                    let plan_id = plan.id.clone();
                    self.open_confirm_modal(ConfirmAction::RepairPlanPreserve(plan_id));
                }
            }
            TuiAction::ReverifyGatesOnly => {
                if let Some(plan) = self.tui_state.plans.get(self.tui_state.selected_plan_idx) {
                    let plan_id = plan.id.clone();
                    self.open_confirm_modal(ConfirmAction::ReverifyPlan(plan_id));
                }
            }

            other => unreachable!("dispatch_action routed {other:?} to the run control actions"),
        }
    }
}
