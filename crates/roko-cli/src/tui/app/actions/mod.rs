//! From input to action: key and mouse handling turn input into a
//! `TuiAction`, and `dispatch_action` routes each action to its concern's
//! handler, one file each beside this one (navigation, scrolling, modals,
//! prompts, notifications, approvals, run control, the config editor, text
//! input, view toggles). The selection, search, config-save and job-form
//! helpers those handlers share live here.

mod approval;
mod config_edit;
mod modal;
mod navigation;
mod notification;
mod prompt;
mod run_control;
mod scroll;
mod text_input;
mod view;

use super::*;

/// What the inject key says: the TUI cannot send a directive itself yet.
const INJECT_UNAVAILABLE: &str =
    "inject is not available in the TUI yet; send it with `roko inject <plan> <text>`";

impl App {
    pub(super) fn handle_key(&mut self, key: KeyEvent) {
        if key.code == crossterm::event::KeyCode::Esc {
            self.scroll_accel.reset();
        }

        // Route through the full TuiAction dispatch
        let action = input::handle_key(
            key,
            self.tui_state.input_mode,
            self.tui_state.active_tab,
            self.tui_state.focus,
            &input::ModalVisibility::from_active_modal(self.tui_state.active_modal.as_ref()),
        );

        self.dispatch_action(action);
    }

    /// Apply one action from the keyboard, the mouse or the loop, then keep
    /// every scroll position within its view.
    ///
    /// Each concern has its own handler, in its own file under `actions/`;
    /// this match only routes. It names every variant, so a new action does
    /// not compile until it has a handler.
    pub(super) fn dispatch_action(&mut self, action: TuiAction) {
        match action {
            action @ (TuiAction::SwitchTab(_)
            | TuiAction::SwitchSubView(_)
            | TuiAction::SelectPlanUp
            | TuiAction::SelectPlanDown
            | TuiAction::SelectPlanByIndex(_)
            | TuiAction::SwitchAgentTab(_)
            | TuiAction::FocusNext
            | TuiAction::FocusPrev
            | TuiAction::ExpandCollapse
            | TuiAction::SwitchDetailTab(_)
            | TuiAction::ToggleAgentPaneGroup
            | TuiAction::DrillIn
            | TuiAction::DrillOut
            | TuiAction::WaveNext
            | TuiAction::WavePrev) => self.dispatch_navigation(action),
            action @ (TuiAction::ScrollLogUp
            | TuiAction::ScrollLogDown
            | TuiAction::ScrollLogEnd
            | TuiAction::ScrollFocusedUp
            | TuiAction::ScrollFocusedDown
            | TuiAction::ScrollPageUp
            | TuiAction::ScrollPageDown
            | TuiAction::ScrollFocusedHome
            | TuiAction::ScrollFocusedEnd
            | TuiAction::ScrollDetailUp
            | TuiAction::ScrollDetailDown
            | TuiAction::ScrollAgentUp
            | TuiAction::ScrollAgentDown
            | TuiAction::ScrollAgentEnd
            | TuiAction::ScrollDiffUp
            | TuiAction::ScrollDiffDown
            | TuiAction::MouseClick { .. }
            | TuiAction::MouseScrollUp { .. }
            | TuiAction::MouseScrollDown { .. }) => self.dispatch_scroll(action),
            action @ (TuiAction::ShowHelp
            | TuiAction::ShowPlanDetail
            | TuiAction::ClosePlanDetail
            | TuiAction::ShowTaskDetail
            | TuiAction::CloseTaskDetail
            | TuiAction::ShowWaveOverview
            | TuiAction::ShowQueueOverview
            | TuiAction::OpenTaskPicker
            | TuiAction::CloseTaskPicker
            | TuiAction::CloseModal
            | TuiAction::TaskPickerUp
            | TuiAction::TaskPickerDown
            | TuiAction::ModalScrollUp
            | TuiAction::ModalScrollDown
            | TuiAction::QueueOverviewUp
            | TuiAction::QueueOverviewDown) => self.dispatch_modal(action),
            action @ (TuiAction::Quit
            | TuiAction::QuitConfirmed
            | TuiAction::RequestConfirm(_)
            | TuiAction::ConfirmYes
            | TuiAction::ConfirmNo
            | TuiAction::WelcomeInit
            | TuiAction::WelcomeDismiss) => self.dispatch_prompt(action),
            action @ (TuiAction::DismissNotification
            | TuiAction::ShowNotificationHistory
            | TuiAction::NotifFilterToggle(_)
            | TuiAction::NotifJumpToRelated
            | TuiAction::NotifPageUp
            | TuiAction::NotifPageDown
            | TuiAction::NotifHome
            | TuiAction::NotifEnd) => self.dispatch_notification(action),
            action @ (TuiAction::ApproveCommand
            | TuiAction::ApproveAll
            | TuiAction::RejectCommand) => self.dispatch_approval(action),
            action @ (TuiAction::RestartPhase
            | TuiAction::RestartPlan
            | TuiAction::ForceAdvance
            | TuiAction::CancelSelectedPlan
            | TuiAction::ReverifyPlan
            | TuiAction::TogglePause
            | TuiAction::SoftRetry
            | TuiAction::DiagnoseSelected
            | TuiAction::RepairWithContext
            | TuiAction::ReverifyGatesOnly) => self.dispatch_run_control(action),
            action @ (TuiAction::ConfigUp
            | TuiAction::ConfigDown
            | TuiAction::ConfigToggle
            | TuiAction::ConfigCycleLeft
            | TuiAction::ConfigCycleRight
            | TuiAction::ConfigCommitEdit
            | TuiAction::ConfigCancelEdit
            | TuiAction::ConfigSave
            | TuiAction::ConfigReload) => self.dispatch_config_edit(action),
            action @ (TuiAction::StartInject
            | TuiAction::SubmitInject
            | TuiAction::CancelInject
            | TuiAction::InputChar(_)
            | TuiAction::InputBackspace
            | TuiAction::StartFilter
            | TuiAction::AcceptFilter
            | TuiAction::CancelFilter
            | TuiAction::StartLogSearch
            | TuiAction::AcceptLogSearch
            | TuiAction::CancelLogSearch
            | TuiAction::NextLogMatch
            | TuiAction::PrevLogMatch
            | TuiAction::ToggleLogFilterMode
            | TuiAction::YankLogEntry
            | TuiAction::StartPlanFilter
            | TuiAction::AcceptPlanFilter
            | TuiAction::CancelPlanFilter
            | TuiAction::StartAgentOutputSearch
            | TuiAction::AcceptAgentOutputSearch
            | TuiAction::CancelAgentOutputSearch
            | TuiAction::NextAgentOutputMatch
            | TuiAction::PrevAgentOutputMatch) => self.dispatch_text_input(action),
            action @ (TuiAction::ToggleLogFilter(_)
            | TuiAction::ShowAllLogFilters
            | TuiAction::ToggleAgentTopology
            | TuiAction::CycleEffectsPreset
            | TuiAction::ToggleScreenPostFx
            | TuiAction::ToggleAgentOutputFold
            | TuiAction::Refresh
            | TuiAction::SubmitJob
            | TuiAction::CycleCostSort
            | TuiAction::None) => self.dispatch_view(action),
        }

        self.clamp_scroll_state_to_view();
    }

    pub(super) fn selected_plan_id(&self) -> Option<String> {
        self.tui_state
            .plans
            .get(self.tui_state.selected_plan_idx)
            .map(|plan| plan.id.clone())
    }

    pub(super) fn visible_plan_indices(&self) -> Vec<usize> {
        let filter = &self.tui_state.plan_tree_filter;
        let filtering = filter.active && !filter.pattern.is_empty();
        self.tui_state
            .plans
            .iter()
            .enumerate()
            .filter_map(|(index, plan)| {
                (!filtering || filter.matches_plan_or_tasks(plan)).then_some(index)
            })
            .collect()
    }

    pub(super) fn normalize_selected_plan_for_filter(&mut self) {
        let visible = self.visible_plan_indices();
        if visible.is_empty() {
            return;
        }
        if !visible.contains(&self.tui_state.selected_plan_idx) {
            self.tui_state.selected_plan_idx = visible[0];
            self.tui_state.plan_scroll_offset = 0;
        }
    }

    pub(super) fn move_selected_plan(&mut self, direction: i8) {
        let visible = self.visible_plan_indices();
        if visible.is_empty() {
            return;
        }
        let current = visible
            .iter()
            .position(|index| *index == self.tui_state.selected_plan_idx)
            .unwrap_or(0);
        let next = if direction < 0 {
            current.saturating_sub(1)
        } else {
            current.saturating_add(1).min(visible.len() - 1)
        };
        self.tui_state.selected_plan_idx = visible[next];
    }

    pub(super) fn refresh_log_search_matches(&mut self) {
        let signals_only = self.tui_state.sub_tab_for(Tab::Logs) == 1;
        let entries = self
            .tui_state
            .unified_log_entries()
            .iter()
            .filter(|entry| self.tui_state.log_level_visible(entry.level.filter_level()))
            .filter(|entry| {
                !signals_only
                    || entry.source.starts_with("signal:")
                    || entry.source.starts_with("episode:")
            })
            .cloned()
            .collect::<Vec<_>>();
        self.tui_state.log_search.update_matches(&entries);
    }

    pub(super) fn current_log_match_display_index(&self) -> Option<usize> {
        let search = &self.tui_state.log_search;
        if search.mode == super::super::state::SearchMode::Filter {
            (search.match_count > 0).then_some(search.current_match)
        } else {
            search.match_indices.get(search.current_match).copied()
        }
    }

    /// Refresh agent output search matches for the currently selected agent (#367).
    pub(super) fn refresh_agent_output_search_matches(&mut self) {
        let selected_id = self
            .tui_state
            .agent_summaries
            .get(self.tui_state.selected_agent)
            .map(|a| a.id.clone())
            .unwrap_or_default();
        self.tui_state
            .agent_output_search
            .update_matches(&self.tui_state.agent_output_history, &selected_id);
    }

    pub(super) fn current_git_branch(&self) -> String {
        if !self.tui_state.git_branch.is_empty() {
            return self.tui_state.git_branch.clone();
        }

        self.tui_state
            .git_view_data
            .as_ref()
            .map(|git| git.current_branch.clone())
            .filter(|branch| !branch.is_empty())
            .unwrap_or_default()
    }

    pub(super) fn completed_plan_branches(&self) -> Vec<String> {
        self.tui_state
            .plans
            .iter()
            .filter(|plan| !plan.active && !plan.status.is_failed())
            .map(|plan| plan.id.clone())
            .collect()
    }

    /// Map a hit_test::FocusZone to the input::FocusZone used by keyboard/scroll routing.
    pub(super) fn handle_mouse(&mut self, mouse: MouseEvent) {
        // When a modal is open, scroll/click cannot affect underlying content
        // (#368). Route scroll to the modal and consume all other events.
        if self.tui_state.active_modal.is_some() {
            let action = match mouse.kind {
                MouseEventKind::ScrollUp => TuiAction::ModalScrollUp,
                MouseEventKind::ScrollDown => TuiAction::ModalScrollDown,
                _ => TuiAction::None,
            };
            self.dispatch_action(action);
            return;
        }

        let action = match mouse.kind {
            MouseEventKind::Down(crossterm::event::MouseButton::Left) => TuiAction::MouseClick {
                x: mouse.column,
                y: mouse.row,
            },
            MouseEventKind::ScrollUp => TuiAction::MouseScrollUp {
                x: mouse.column,
                y: mouse.row,
            },
            MouseEventKind::ScrollDown => TuiAction::MouseScrollDown {
                x: mouse.column,
                y: mouse.row,
            },
            _ => TuiAction::None,
        };
        self.dispatch_action(action);
    }

    pub(super) fn save_config_changes(&mut self) {
        if self.tui_state.config_pending.is_empty() {
            self.notifications
                .push_back(super::super::modals::Notification::info(
                    "No pending changes to save",
                ));
            return;
        }

        match super::super::config_meta::save_pending_edits(
            &self.workdir,
            &self.tui_state.config_pending,
        ) {
            Ok(()) => {
                self.tui_state.config_pending.clear();
                self.tui_state.invalidate_config_cache();
                self.fx_config = EffectsConfig::load_from_root(&self.workdir);
                self.pending_refresh = true;
                self.notifications
                    .push_back(super::super::modals::Notification::info(
                        "Config saved and reloaded",
                    ));
            }
            Err(error) => {
                self.notifications
                    .push_back(super::super::modals::Notification::error(&format!(
                        "Save failed: {error}"
                    )));
            }
        }
    }

    pub(super) fn submit_marketplace_job(&mut self) {
        let title = self.tui_state.job_form_title.trim().to_string();
        if title.is_empty() {
            self.notifications
                .push_back(super::super::modals::Notification::warn(
                    "Job title is required",
                ));
            return;
        }

        let job_type = {
            let t = self.tui_state.job_form_type.trim().to_string();
            if t.is_empty() {
                "coding_task".to_string()
            } else {
                t
            }
        };
        let priority = {
            let p = self.tui_state.job_form_priority.trim().to_string();
            if p.is_empty() {
                "medium".to_string()
            } else {
                p
            }
        };
        let description = self.tui_state.job_form_description.trim().to_string();

        let now = chrono::Utc::now().to_rfc3339();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let id = format!(
            "job-{}-{:04x}",
            now.replace([':', '-', 'T', '+'], "")
                .get(..14)
                .unwrap_or("0"),
            nanos & 0xFFFF
        );

        let job = roko_core::MarketplaceJob {
            id: id.clone(),
            title: title.clone(),
            description,
            job_type,
            status: "pending".to_string(),
            priority,
            posted_by: "tui".to_string(),
            created_at: now.clone(),
            updated_at: now,
            ..Default::default()
        };

        let jobs_dir = roko_fs::RokoLayout::for_project(&self.workdir).jobs_dir();
        if let Err(e) = std::fs::create_dir_all(&jobs_dir) {
            self.notifications
                .push_back(super::super::modals::Notification::error(&format!(
                    "Failed to create jobs directory: {e}"
                )));
            return;
        }

        let path = jobs_dir.join(format!("{id}.json"));
        match serde_json::to_string_pretty(&job) {
            Ok(json) => match std::fs::write(&path, json) {
                Ok(()) => {
                    self.tui_state
                        .command_results
                        .push(super::super::state::CommandResult {
                            ok: true,
                            label: "create-job".to_string(),
                            message: format!("Created job '{title}' ({id})"),
                        });
                    // Reset form fields.
                    self.tui_state.job_form_title.clear();
                    self.tui_state.job_form_type.clear();
                    self.tui_state.job_form_priority.clear();
                    self.tui_state.job_form_description.clear();
                    self.tui_state.job_form_editing = false;

                    self.pending_refresh = true;
                    self.notifications
                        .push_back(super::super::modals::Notification::info(format!(
                            "Job '{title}' created"
                        )));
                }
                Err(e) => {
                    self.notifications
                        .push_back(super::super::modals::Notification::error(&format!(
                            "Failed to write job file: {e}"
                        )));
                }
            },
            Err(e) => {
                self.notifications
                    .push_back(super::super::modals::Notification::error(&format!(
                        "Failed to serialize job: {e}"
                    )));
            }
        }
    }

    pub(super) fn current_view_state(&self) -> ViewState {
        match self.tui_state.active_tab {
            Tab::Dashboard => ViewState {
                scroll: self.tui_state.agent_scroll.unwrap_or(0) as u16,
                selected: self.tui_state.selected_plan_idx,
                sub_tab: self.tui_state.sub_tab_for(Tab::Dashboard),
                secondary_selected: 0,
                auto_tail: self.tui_state.agent_scroll.is_none(),
                search_query: self.tui_state.filter.clone(),
            },
            Tab::Plans => ViewState {
                scroll: self.tui_state.plan_scroll_offset as u16,
                selected: self.tui_state.selected_plan_idx,
                sub_tab: self.tui_state.plan_detail_tab,
                secondary_selected: 0,
                auto_tail: false,
                search_query: self.tui_state.filter.clone(),
            },
            Tab::Agents => ViewState {
                scroll: self.tui_state.agent_scroll.unwrap_or(0) as u16,
                selected: self.tui_state.selected_agent,
                sub_tab: self.tui_state.selected_agent_tab,
                secondary_selected: 0,
                auto_tail: self.tui_state.agent_scroll.is_none(),
                search_query: self.tui_state.filter.clone(),
            },
            Tab::Git => ViewState {
                scroll: self.tui_state.git_detail_scroll.min(u16::MAX as usize) as u16,
                selected: self.tui_state.git_branch_cursor,
                sub_tab: self.tui_state.sub_tab_for(Tab::Git),
                secondary_selected: 0,
                auto_tail: false,
                search_query: self.tui_state.filter.clone(),
            },
            Tab::Logs => ViewState {
                scroll: self.tui_state.log_scroll.min(u16::MAX as usize) as u16,
                selected: 0,
                sub_tab: self.tui_state.sub_tab_for(Tab::Logs),
                secondary_selected: 0,
                auto_tail: self.tui_state.log_auto_tail,
                search_query: self.tui_state.filter.clone(),
            },
            Tab::Config => ViewState {
                scroll: self.tui_state.config_scroll_offset.min(u16::MAX as usize) as u16,
                selected: self.tui_state.config_cursor,
                sub_tab: self.tui_state.sub_tab_for(Tab::Config),
                secondary_selected: 0,
                auto_tail: false,
                search_query: self.tui_state.filter.clone(),
            },
            Tab::Inspect => ViewState {
                scroll: self.tui_state.inspect_detail_scroll.min(u16::MAX as usize) as u16,
                selected: 0,
                sub_tab: self.tui_state.sub_tab_for(Tab::Inspect),
                secondary_selected: 0,
                auto_tail: false,
                search_query: self.tui_state.filter.clone(),
            },
            Tab::Marketplace => ViewState {
                scroll: 0,
                selected: self.tui_state.marketplace_selected_job,
                sub_tab: self.tui_state.sub_tab_for(Tab::Marketplace),
                secondary_selected: 0,
                auto_tail: false,
                search_query: self.tui_state.filter.clone(),
            },
            Tab::Learning => ViewState {
                scroll: 0,
                selected: 0,
                sub_tab: self.tui_state.sub_tab_for(Tab::Learning),
                secondary_selected: 0,
                auto_tail: false,
                search_query: String::new(),
            },
            Tab::Providers => ViewState {
                scroll: self
                    .tui_state
                    .providers_detail_scroll
                    .min(u16::MAX as usize) as u16,
                selected: self.tui_state.providers_selected,
                sub_tab: self.tui_state.sub_tab_for(Tab::Providers),
                secondary_selected: 0,
                auto_tail: false,
                search_query: String::new(),
            },
        }
    }

    pub(super) fn git_branch_count(&self) -> usize {
        self.tui_state
            .git_view_data
            .as_ref()
            .map_or(self.tui_state.git_branch_tree.len(), |data| {
                data.branches.len()
            })
    }

    /// Approve, or reject, the task a Graph run holds for review that the
    /// pending approval offers (1218), and close its prompt. The offer stays
    /// until the task no longer waits. `false` when no held task is offered.
    pub(super) fn decide_held_task(&mut self, approved: bool) -> bool {
        let Some(approval_id) = self
            .tui_state
            .pending_approval
            .as_ref()
            .filter(|pending| pending.held_task)
            .and_then(|pending| pending.approval_id.clone())
        else {
            return false;
        };
        self.close_approval_prompt();
        self.send_held_task_decisions(&[approval_id], approved);
        true
    }

    /// Approve every task a Graph run holds for review that the last
    /// snapshot shows waiting and this TUI has not decided yet, each by its
    /// own decision, and close the approval prompt (bug-04e175).
    pub(super) fn approve_every_held_task(&mut self) {
        let undecided: Vec<String> = self
            .held_tasks
            .iter()
            .filter(|(_, decided)| !**decided)
            .map(|(approval_id, _)| approval_id.clone())
            .collect();
        if undecided.is_empty() {
            return;
        }
        self.close_approval_prompt();
        self.send_held_task_decisions(&undecided, true);
    }

    /// Close the approval prompt, if it is open.
    fn close_approval_prompt(&mut self) {
        if matches!(
            self.tui_state.active_modal,
            Some(ModalState::Approval { .. })
        ) {
            self.tui_state.active_modal = None;
        }
    }

    /// Decide each held task `approval_ids` names (`<plan>/<task>`) through
    /// the review log, as the module doc says: an Approve or Reject command to
    /// the attached run, whose acknowledgement shows, or with no run attached
    /// a line recorded here. A task decided so is not offered again while it
    /// waits for the run to take the decision.
    fn send_held_task_decisions(&mut self, approval_ids: &[String], approved: bool) {
        use super::super::modals::Notification;
        use crate::execution_control::{CommandSendError, ExecutionCommandKind};

        let Some(sender) = &self.exec_cmd_sender else {
            let (decision, note) = if approved {
                ("approved", "")
            } else {
                ("rejected", "rejected in the TUI")
            };
            for approval_id in approval_ids {
                let Some((plan_id, task_id)) = approval_id.rsplit_once('/') else {
                    continue;
                };
                let recorded = crate::graph_task_dispatch::record_review(
                    &self.workdir,
                    plan_id,
                    task_id,
                    decision,
                    note,
                );
                match recorded {
                    Ok(attempt_key) => {
                        if let Some(decided) = self.held_tasks.get_mut(approval_id) {
                            *decided = true;
                        }
                        self.notifications.push_back(Notification::info(format!(
                            "{decision} attempt {attempt_key} of {approval_id}"
                        )));
                    }
                    Err(error) => {
                        self.notifications
                            .push_back(Notification::warn(format!("{approval_id}: {error}")));
                    }
                }
            }
            return;
        };
        for approval_id in approval_ids {
            let (plan_id, task_id) = approval_id
                .rsplit_once('/')
                .map(|(plan_id, task_id)| (plan_id.to_string(), task_id.to_string()))
                .unzip();
            let kind = if approved {
                ExecutionCommandKind::Approve {
                    approval_id: approval_id.clone(),
                }
            } else {
                ExecutionCommandKind::RejectApproval {
                    approval_id: approval_id.clone(),
                    reason: "rejected in the TUI".to_string(),
                }
            };
            let cmd = sender.build_command(kind.clone(), plan_id, task_id, None);
            let cmd_id = cmd.command_id.clone();
            match sender.try_send(cmd) {
                Ok(()) => {
                    self.pending_exec_commands.insert(cmd_id, kind);
                    if let Some(decided) = self.held_tasks.get_mut(approval_id) {
                        *decided = true;
                    }
                }
                Err(CommandSendError::Full(_)) => {
                    self.notifications
                        .push_back(Notification::warn("command queue full"));
                }
                Err(CommandSendError::Disconnected(_)) => {
                    self.notifications
                        .push_back(Notification::warn("executor disconnected"));
                }
            }
        }
    }

    pub(super) fn dismiss_all_modals(&mut self) {
        // A held task's offer outlives its prompt: closing the prompt decides
        // nothing.
        let held_task = self
            .tui_state
            .pending_approval
            .as_ref()
            .is_some_and(|pending| pending.held_task);
        let approval_open = matches!(
            self.tui_state.active_modal,
            Some(ModalState::Approval { .. })
        );
        if approval_open && !held_task {
            let _ = self.resolve_active_approval(false);
        }
        self.tui_state.active_modal = None;
        self.tui_state.pending_confirm = None;
        if self.tui_state.input_mode == InputMode::Confirm {
            self.tui_state.input_mode = InputMode::Normal;
        }
    }
}
