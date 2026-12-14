//! Text input actions: typed characters and backspace, and the prompts that
//! take them: inject, the filter, log search, the plan filter and agent output
//! search, with their matches.

use super::*;

impl App {
    /// Apply one text input action; [`App::dispatch_action`] routes only those
    /// here.
    pub(super) fn dispatch_text_input(&mut self, action: TuiAction) {
        match action {
            // No transport reaches a live run yet, so inject fails closed, as
            // `roko inject` does: no prompt for a directive nothing would
            // read, and nothing written (bug-6c3491, gap-f118b3).
            TuiAction::StartInject => {
                self.notifications
                    .push_back(crate::tui::modals::Notification::warn(INJECT_UNAVAILABLE));
            }
            TuiAction::SubmitInject => {
                self.tui_state.input_mode = InputMode::Normal;
                self.tui_state.message_input.clear();
                self.notifications
                    .push_back(crate::tui::modals::Notification::warn(INJECT_UNAVAILABLE));
            }
            TuiAction::CancelInject => {
                self.tui_state.input_mode = InputMode::Normal;
                self.tui_state.message_input.clear();
            }
            TuiAction::InputChar(c) => {
                if self.tui_state.input_mode == InputMode::ConfigEdit {
                    self.tui_state.config_edit_buffer.push(c);
                } else if self.tui_state.input_mode == InputMode::Inject {
                    self.tui_state.message_input.push(c);
                } else if self.tui_state.input_mode == InputMode::Filter {
                    self.tui_state.filter_text.push(c);
                    self.tui_state.filter = self.tui_state.filter_text.clone();
                    self.tui_state.filter_active = !self.tui_state.filter.is_empty();
                } else if self.tui_state.input_mode == InputMode::LogSearch {
                    self.tui_state.log_search.pattern.push(c);
                    self.tui_state.log_search.recompile();
                    self.refresh_log_search_matches();
                } else if self.tui_state.input_mode == InputMode::PlanFilter {
                    self.tui_state.plan_tree_filter.pattern.push(c);
                    self.tui_state.plan_tree_filter.reparse();
                    self.normalize_selected_plan_for_filter();
                } else if self.tui_state.input_mode == InputMode::AgentOutputSearch {
                    self.tui_state.agent_output_search.pattern.push(c);
                    self.tui_state.agent_output_search.recompile();
                    self.refresh_agent_output_search_matches();
                }
            }
            TuiAction::InputBackspace => {
                if self.tui_state.input_mode == InputMode::ConfigEdit {
                    self.tui_state.config_edit_buffer.pop();
                } else if self.tui_state.input_mode == InputMode::Inject {
                    self.tui_state.message_input.pop();
                } else if self.tui_state.input_mode == InputMode::Filter {
                    self.tui_state.filter_text.pop();
                    self.tui_state.filter = self.tui_state.filter_text.clone();
                    self.tui_state.filter_active = !self.tui_state.filter.is_empty();
                } else if self.tui_state.input_mode == InputMode::LogSearch {
                    self.tui_state.log_search.pattern.pop();
                    self.tui_state.log_search.recompile();
                    self.refresh_log_search_matches();
                } else if self.tui_state.input_mode == InputMode::PlanFilter {
                    self.tui_state.plan_tree_filter.pattern.pop();
                    self.tui_state.plan_tree_filter.reparse();
                    self.normalize_selected_plan_for_filter();
                } else if self.tui_state.input_mode == InputMode::AgentOutputSearch {
                    self.tui_state.agent_output_search.pattern.pop();
                    self.tui_state.agent_output_search.recompile();
                    self.refresh_agent_output_search_matches();
                }
            }
            TuiAction::StartFilter => {
                self.tui_state.input_mode = InputMode::Filter;
                self.tui_state.filter_text.clear();
                self.tui_state.filter.clear();
                self.tui_state.filter_active = false;
            }
            TuiAction::AcceptFilter => {
                self.tui_state.filter = self.tui_state.filter_text.clone();
                self.tui_state.input_mode = InputMode::Normal;
                self.tui_state.filter_active = !self.tui_state.filter_text.is_empty();
            }
            TuiAction::CancelFilter => {
                self.tui_state.input_mode = InputMode::Normal;
                self.tui_state.filter_text.clear();
                self.tui_state.filter.clear();
                self.tui_state.filter_active = false;
            }
            // -- Log search (#217) --
            TuiAction::StartLogSearch => {
                self.tui_state.input_mode = InputMode::LogSearch;
                self.tui_state.log_search.active = true;
                self.tui_state.log_search.pattern.clear();
                self.tui_state.log_search.recompile();
            }
            TuiAction::AcceptLogSearch => {
                self.tui_state.input_mode = InputMode::Normal;
                // Keep search active with the current pattern for n/N navigation
            }
            TuiAction::CancelLogSearch => {
                self.tui_state.input_mode = InputMode::Normal;
                self.tui_state.log_search.clear();
            }
            TuiAction::NextLogMatch => {
                self.tui_state.log_search.next_match();
                if let Some(line_idx) = self.current_log_match_display_index() {
                    self.tui_state.log_scroll = line_idx;
                    self.tui_state.log_auto_tail = false;
                }
            }
            TuiAction::PrevLogMatch => {
                self.tui_state.log_search.prev_match();
                if let Some(line_idx) = self.current_log_match_display_index() {
                    self.tui_state.log_scroll = line_idx;
                    self.tui_state.log_auto_tail = false;
                }
            }
            TuiAction::ToggleLogFilterMode => {
                use crate::tui::state::SearchMode;
                self.tui_state.log_search.mode = match self.tui_state.log_search.mode {
                    SearchMode::Highlight => SearchMode::Filter,
                    SearchMode::Filter => SearchMode::Highlight,
                };
                self.refresh_log_search_matches();
            }
            TuiAction::YankLogEntry => {
                let entries = self.tui_state.unified_log_entries().to_vec();
                let idx = if self.tui_state.log_auto_tail {
                    entries.len().saturating_sub(1)
                } else {
                    (self.tui_state.log_scroll).min(entries.len().saturating_sub(1))
                };
                if let Some(entry) = entries.get(idx) {
                    let text = format!("[{}] {} {}", entry.timestamp, entry.source, entry.message);
                    // Clipboard integration deferred (arboard/copypasta).
                    let _ = text;
                }
            }

            // -- Plan tree filter (#219) --
            TuiAction::StartPlanFilter => {
                self.tui_state.input_mode = InputMode::PlanFilter;
                self.tui_state.plan_tree_filter.active = true;
                self.tui_state.plan_tree_filter.pattern.clear();
                self.tui_state.plan_tree_filter.reparse();
                self.normalize_selected_plan_for_filter();
            }
            TuiAction::AcceptPlanFilter => {
                self.tui_state.input_mode = InputMode::Normal;
                // Keep filter active
            }
            TuiAction::CancelPlanFilter => {
                self.tui_state.input_mode = InputMode::Normal;
                self.tui_state.plan_tree_filter.clear();
                self.normalize_selected_plan_for_filter();
            }

            // -- Agent output search (#367) --
            TuiAction::StartAgentOutputSearch => {
                self.tui_state.input_mode = InputMode::AgentOutputSearch;
                self.tui_state.agent_output_search.active = true;
                self.tui_state.agent_output_search.pattern.clear();
                self.tui_state.agent_output_search.recompile();
            }
            TuiAction::AcceptAgentOutputSearch => {
                self.tui_state.input_mode = InputMode::Normal;
                // Keep search active with the current pattern for n/N navigation
            }
            TuiAction::CancelAgentOutputSearch => {
                self.tui_state.input_mode = InputMode::Normal;
                self.tui_state.agent_output_search.clear();
            }
            TuiAction::NextAgentOutputMatch => {
                self.tui_state.agent_output_search.next_match();
                // Scroll to the current match if we have one
                if self
                    .tui_state
                    .agent_output_search
                    .current_match_seq()
                    .is_some()
                {
                    // Pin the scroll (switch from tail to pinned mode)
                    if self.tui_state.agent_scroll.is_none() {
                        self.tui_state.agent_scroll = Some(0);
                    }
                }
            }
            TuiAction::PrevAgentOutputMatch => {
                self.tui_state.agent_output_search.prev_match();
                if self
                    .tui_state
                    .agent_output_search
                    .current_match_seq()
                    .is_some()
                {
                    if self.tui_state.agent_scroll.is_none() {
                        self.tui_state.agent_scroll = Some(0);
                    }
                }
            }
            other => unreachable!("dispatch_action routed {other:?} to the text input actions"),
        }
    }
}
