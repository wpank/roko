//! Notification actions: dismissing toasts, and the notification history:
//! its filters, paging and the jump to what a notification is about.

use super::*;

impl App {
    /// Apply one notification action; [`App::dispatch_action`] routes only those
    /// here.
    pub(super) fn dispatch_notification(&mut self, action: TuiAction) {
        match action {
            TuiAction::DismissNotification => {
                if let Some(dismissed) = self.notifications.pop_front() {
                    self.push_notification_history(dismissed);
                }
                // Dismiss current warnings individually so new warnings still appear.
                let keys = self.tui_state.active_warning_keys();
                if keys.is_empty() {
                    self.tui_state.warnings_dismissed = true;
                } else {
                    for key in keys {
                        self.tui_state.dismissed_warning_keys.insert(key);
                    }
                }
            }
            TuiAction::ShowNotificationHistory => {
                if matches!(
                    self.tui_state.active_modal,
                    Some(ModalState::NotificationHistory { .. })
                ) {
                    self.tui_state.active_modal = None;
                } else {
                    self.tui_state.active_modal = Some(ModalState::NotificationHistory {
                        scroll_offset: 0,
                        selected_index: 0,
                        filter: crate::tui::modals::LevelFilter::default(),
                    });
                }
            }
            TuiAction::NotifFilterToggle(key) => {
                if let Some(ModalState::NotificationHistory {
                    filter,
                    selected_index,
                    ..
                }) = self.tui_state.active_modal.as_mut()
                {
                    filter.toggle(key);
                    // Reset selection when filters change.
                    *selected_index = 0;
                }
            }
            TuiAction::NotifPageUp => {
                if let Some(ModalState::NotificationHistory {
                    scroll_offset,
                    selected_index,
                    ..
                }) = self.tui_state.active_modal.as_mut()
                {
                    let page = 10u16;
                    *scroll_offset = scroll_offset.saturating_sub(page);
                    *selected_index = selected_index.saturating_sub(page as usize);
                }
            }
            TuiAction::NotifPageDown => {
                if let Some(ModalState::NotificationHistory {
                    scroll_offset,
                    selected_index,
                    ..
                }) = self.tui_state.active_modal.as_mut()
                {
                    let page = 10u16;
                    *scroll_offset = scroll_offset.saturating_add(page);
                    *selected_index = selected_index.saturating_add(page as usize);
                }
            }
            TuiAction::NotifHome => {
                if let Some(ModalState::NotificationHistory {
                    scroll_offset,
                    selected_index,
                    ..
                }) = self.tui_state.active_modal.as_mut()
                {
                    *scroll_offset = 0;
                    *selected_index = 0;
                }
            }
            TuiAction::NotifEnd => {
                // Compute count first to avoid double-borrow of tui_state.
                let count = if let Some(ModalState::NotificationHistory { filter, .. }) =
                    &self.tui_state.active_modal
                {
                    Some(
                        self.tui_state
                            .notification_history
                            .iter()
                            .filter(|e| filter.accepts(e.level))
                            .count(),
                    )
                } else {
                    None
                };
                if let (
                    Some(count),
                    Some(ModalState::NotificationHistory {
                        scroll_offset,
                        selected_index,
                        ..
                    }),
                ) = (count, self.tui_state.active_modal.as_mut())
                {
                    *selected_index = count.saturating_sub(1);
                    *scroll_offset = count.saturating_sub(1) as u16;
                }
            }
            TuiAction::NotifJumpToRelated => {
                // Extract the related target from the selected notification to
                // avoid holding a borrow on active_modal while mutating it.
                let jump_target = if let Some(ModalState::NotificationHistory {
                    selected_index,
                    filter,
                    ..
                }) = &self.tui_state.active_modal
                {
                    let filtered: Vec<&crate::tui::modals::NotificationRecord> = self
                        .tui_state
                        .notification_history
                        .iter()
                        .rev()
                        .filter(|e| filter.accepts(e.level))
                        .collect();
                    filtered
                        .get(*selected_index)
                        .map(|entry| (entry.related_task.clone(), entry.related_run.clone()))
                } else {
                    None
                };
                if let Some((related_task, related_run)) = jump_target {
                    if let Some(task_id) = related_task {
                        if let Some(idx) = self
                            .tui_state
                            .current_task_checklist
                            .iter()
                            .position(|t| t.id == task_id)
                        {
                            self.tui_state.active_modal = Some(ModalState::TaskDetail {
                                task_idx: idx,
                                scroll_offset: 0,
                            });
                        } else {
                            self.notifications
                                .push_back(crate::tui::modals::Notification::warn(format!(
                                    "Task {task_id} not found (may be stale)"
                                )));
                        }
                    } else if let Some(run_id) = related_run {
                        if let Some(idx) = self.tui_state.plans.iter().position(|p| p.id == run_id)
                        {
                            self.tui_state.active_modal = Some(ModalState::PlanDetail {
                                plan_id: self.tui_state.plans[idx].id.clone(),
                            });
                        } else {
                            self.notifications
                                .push_back(crate::tui::modals::Notification::warn(format!(
                                    "Run {run_id} not found (may be stale)"
                                )));
                        }
                    }
                }
            }
            other => unreachable!("dispatch_action routed {other:?} to the notification actions"),
        }
    }
}
