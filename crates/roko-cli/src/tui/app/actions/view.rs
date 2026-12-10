//! View actions: how a tab shows what it shows (log level filters, output
//! folds, the agent topology, cost sort, post-FX and effects presets), a full
//! refresh, and submitting the job form.

use super::*;

impl App {
    /// Apply one view action; [`App::dispatch_action`] routes only those
    /// here.
    pub(super) fn dispatch_view(&mut self, action: TuiAction) {
        match action {
            TuiAction::ToggleLogFilter(level) => {
                self.tui_state.toggle_log_filter_level(level);
                self.refresh_log_search_matches();
            }
            TuiAction::ShowAllLogFilters => {
                self.tui_state.show_all_log_filter_levels();
                self.refresh_log_search_matches();
            }
            TuiAction::ToggleScreenPostFx => {
                self.fx_config.screen_postfx = !self.fx_config.screen_postfx;
                let state = if self.fx_config.screen_postfx {
                    "enabled"
                } else {
                    "disabled"
                };
                self.notifications
                    .push_back(crate::tui::modals::Notification::info(&format!(
                        "Screen postfx {state}"
                    )));
            }
            TuiAction::CycleEffectsPreset => {
                let preset = self.fx_config.cycle_preset();
                match self.fx_config.save_preset(&self.workdir) {
                    Ok(()) => {
                        self.notifications
                            .push_back(crate::tui::modals::Notification::info(&format!(
                                "Effects: {}",
                                preset.label()
                            )));
                    }
                    Err(error) => {
                        self.notifications
                            .push_back(crate::tui::modals::Notification::error(&format!(
                                "Effects preset save failed: {error}"
                            )));
                    }
                }
            }
            TuiAction::ToggleAgentTopology => {
                let was_visible = self.tui_state.agent_topology_visible;
                self.tui_state.active_tab = Tab::Agents;
                self.tui_state.focus = FocusZone::AgentOutput;
                self.tui_state.toggle_agent_topology();
                if !was_visible && self.tui_state.agent_topology_visible {
                    self.request_agent_topology_refresh();
                }
            }
            TuiAction::Refresh => self.pending_refresh = true,
            TuiAction::SubmitJob => {
                self.submit_marketplace_job();
            }

            TuiAction::ToggleAgentOutputFold => {
                // Collect tool IDs from the selected agent's output and toggle
                // the most recent one. Falls back to toggling the last tool ID
                // when no scroll position context is available.
                use crate::tui::widgets::stream_output::{StreamRecord, parse_stream_line};
                let selected_id = self
                    .tui_state
                    .agents
                    .get(self.tui_state.selected_agent)
                    .map(|a| a.id.as_str())
                    .unwrap_or("");
                let history_records = self.tui_state.agent_output_history.records_for(selected_id);
                let lines: Vec<String> = if history_records.is_empty() {
                    self.tui_state
                        .agents
                        .get(self.tui_state.selected_agent)
                        .map(|a| a.output_lines.clone())
                        .unwrap_or_default()
                } else {
                    history_records.iter().map(|r| r.text.clone()).collect()
                };
                // Find the last tool ID in the output.
                let mut last_tool_id: Option<String> = None;
                for line in &lines {
                    match parse_stream_line(line) {
                        StreamRecord::ToolStart { tool_id, .. }
                        | StreamRecord::ToolResult { tool_id, .. } => {
                            last_tool_id = Some(tool_id);
                        }
                        _ => {}
                    }
                }
                if let Some(tid) = last_tool_id {
                    if !self.tui_state.agent_output_unfolded.remove(&tid) {
                        self.tui_state.agent_output_unfolded.insert(tid);
                    }
                }
            }

            TuiAction::CycleCostSort => {
                self.tui_state.cost_sort_mode = self.tui_state.cost_sort_mode.next();
            }

            TuiAction::None => {}
            other => unreachable!("dispatch_action routed {other:?} to the view actions"),
        }
    }
}
