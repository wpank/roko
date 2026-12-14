//! Modal actions: opening and closing the help, plan, task, wave and queue
//! modals and the task picker, and moving within them.

use super::*;

impl App {
    /// Apply one modal action; [`App::dispatch_action`] routes only those
    /// here.
    pub(super) fn dispatch_modal(&mut self, action: TuiAction) {
        match action {
            TuiAction::TaskPickerUp => {
                if let Some(ModalState::TaskPicker {
                    selected_index,
                    scroll_offset,
                    ..
                }) = self.tui_state.active_modal.as_mut()
                {
                    *selected_index = selected_index.saturating_sub(1);
                    *scroll_offset = (*selected_index).min(u16::MAX as usize) as u16;
                }
            }
            TuiAction::TaskPickerDown => {
                if let Some(ModalState::TaskPicker {
                    selected_index,
                    scroll_offset,
                    tasks,
                    ..
                }) = self.tui_state.active_modal.as_mut()
                {
                    let max = tasks.len().saturating_sub(1);
                    *selected_index = selected_index.saturating_add(1).min(max);
                    *scroll_offset = (*selected_index).min(u16::MAX as usize) as u16;
                }
            }
            TuiAction::ModalScrollUp => {
                if let Some(modal) = self.tui_state.active_modal.as_mut() {
                    match modal {
                        ModalState::WaveOverview { scroll_offset, .. }
                        | ModalState::BatchReview { scroll_offset, .. } => {
                            *scroll_offset = scroll_offset.saturating_sub(1);
                        }
                        ModalState::NotificationHistory {
                            scroll_offset,
                            selected_index,
                            ..
                        } => {
                            *selected_index = selected_index.saturating_sub(1);
                            *scroll_offset = scroll_offset.saturating_sub(1);
                        }
                        ModalState::QueueOverview { selected_index, .. } => {
                            *selected_index = selected_index.saturating_sub(1);
                        }
                        ModalState::TaskPicker { selected_index, .. } => {
                            *selected_index = selected_index.saturating_sub(1);
                        }
                        _ => {}
                    }
                }
            }
            TuiAction::ModalScrollDown => {
                if let Some(modal) = self.tui_state.active_modal.as_mut() {
                    match modal {
                        ModalState::WaveOverview { scroll_offset, .. }
                        | ModalState::BatchReview { scroll_offset, .. } => {
                            *scroll_offset = scroll_offset.saturating_add(1);
                        }
                        ModalState::NotificationHistory {
                            scroll_offset,
                            selected_index,
                            ..
                        } => {
                            *selected_index = selected_index.saturating_add(1);
                            *scroll_offset = scroll_offset.saturating_add(1);
                        }
                        ModalState::QueueOverview { selected_index, .. } => {
                            *selected_index = selected_index.saturating_add(1);
                        }
                        ModalState::TaskPicker { selected_index, .. } => {
                            *selected_index = selected_index.saturating_add(1);
                        }
                        _ => {}
                    }
                }
            }
            TuiAction::QueueOverviewUp => {
                if let Some(ModalState::QueueOverview {
                    selected_index,
                    scroll_offset,
                    ..
                }) = self.tui_state.active_modal.as_mut()
                {
                    *selected_index = selected_index.saturating_sub(1);
                    *scroll_offset = (*selected_index).min(u16::MAX as usize) as u16;
                }
            }
            TuiAction::QueueOverviewDown => {
                if let Some(ModalState::QueueOverview {
                    selected_index,
                    scroll_offset,
                    milestones,
                }) = self.tui_state.active_modal.as_mut()
                {
                    let max = milestones.len().saturating_sub(1);
                    *selected_index = selected_index.saturating_add(1).min(max);
                    *scroll_offset = (*selected_index).min(u16::MAX as usize) as u16;
                }
            }
            TuiAction::CloseModal => {
                if self.has_modal() {
                    self.dismiss_all_modals();
                }
            }
            TuiAction::ShowHelp => {
                self.tui_state.active_modal =
                    if matches!(self.tui_state.active_modal, Some(ModalState::Help)) {
                        None
                    } else {
                        self.tui_state.help_scroll = 0;
                        Some(ModalState::Help)
                    };
            }
            TuiAction::ShowPlanDetail => {
                let plan_id = self
                    .tui_state
                    .plans
                    .get(self.tui_state.selected_plan_idx)
                    .map(|plan| plan.id.clone());
                let is_same_plan_open = matches!(
                    self.tui_state.active_modal.as_ref(),
                    Some(ModalState::PlanDetail {
                        plan_id: active_plan_id
                    }) if plan_id.as_ref().is_some_and(|plan_id| active_plan_id == plan_id)
                );

                self.tui_state.active_modal = if is_same_plan_open {
                    None
                } else {
                    plan_id.map(|plan_id| {
                        self.tui_state.plan_detail_scroll = 0;
                        ModalState::PlanDetail { plan_id }
                    })
                };
            }
            TuiAction::ClosePlanDetail => {
                if matches!(
                    self.tui_state.active_modal,
                    Some(ModalState::PlanDetail { .. })
                ) {
                    self.tui_state.active_modal = None;
                }
            }
            TuiAction::ShowTaskDetail => {
                let task_count = self.tui_state.current_task_checklist.len();
                if task_count > 0 {
                    let task_idx = self.tui_state.task_scroll.min(task_count.saturating_sub(1));
                    self.tui_state.active_modal = Some(ModalState::TaskDetail {
                        task_idx,
                        scroll_offset: 0,
                    });
                }
            }
            TuiAction::CloseTaskDetail => {
                if matches!(
                    self.tui_state.active_modal,
                    Some(ModalState::TaskDetail { .. })
                ) {
                    self.tui_state.active_modal = None;
                }
            }
            TuiAction::ShowWaveOverview => {
                if matches!(
                    self.tui_state.active_modal,
                    Some(ModalState::WaveOverview { .. })
                ) {
                    self.tui_state.active_modal = None;
                } else {
                    self.tui_state.active_modal = Some(ModalState::WaveOverview {
                        waves: execution_waves_for_modal(&self.tui_state),
                        scroll_offset: 0,
                    });
                }
            }
            TuiAction::ShowQueueOverview => {
                if matches!(
                    self.tui_state.active_modal,
                    Some(ModalState::QueueOverview { .. })
                ) {
                    self.tui_state.active_modal = None;
                } else {
                    let milestones = queue_overview_milestones(&self.tui_state, &self.workdir);
                    self.tui_state.active_modal = Some(ModalState::QueueOverview {
                        selected_index: self
                            .tui_state
                            .current_wave()
                            .min(milestones.len().saturating_sub(1)),
                        scroll_offset: self.tui_state.current_wave() as u16,
                        milestones,
                    });
                }
            }
            TuiAction::OpenTaskPicker => {
                let tasks = task_picker_rows(&self.tui_state);
                let selected_index = self
                    .tui_state
                    .task_scroll
                    .min(tasks.len().saturating_sub(1));
                self.tui_state.active_modal = Some(ModalState::TaskPicker {
                    tasks,
                    selected_index,
                    scroll_offset: selected_index as u16,
                });
            }
            TuiAction::CloseTaskPicker => {
                if matches!(
                    self.tui_state.active_modal,
                    Some(ModalState::TaskPicker { .. })
                ) {
                    self.tui_state.active_modal = None;
                }
            }
            other => unreachable!("dispatch_action routed {other:?} to the modal actions"),
        }
    }
}
