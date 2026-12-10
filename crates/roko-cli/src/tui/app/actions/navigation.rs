//! Navigation actions: tabs and sub-views, focus, plan and agent selection,
//! expanding, drilling in and out, and waves. They change what the TUI shows,
//! never a run.

use super::*;

impl App {
    /// Apply one navigation action; [`App::dispatch_action`] routes only those
    /// here.
    pub(super) fn dispatch_navigation(&mut self, action: TuiAction) {
        match action {
            TuiAction::SwitchTab(tab) => {
                let previous_tab = self.tui_state.active_tab;
                self.tui_state.active_tab = tab;
                self.tui_state.focus = match tab {
                    Tab::Dashboard | Tab::Plans => FocusZone::PlanTree,
                    Tab::Agents => FocusZone::AgentOutput,
                    Tab::Git => FocusZone::GitBranches,
                    Tab::Logs => FocusZone::LogList,
                    Tab::Config => FocusZone::ConfigKeys,
                    Tab::Inspect => FocusZone::InspectTree,
                    Tab::Marketplace => FocusZone::MarketList,
                    Tab::Learning => FocusZone::LearningMetrics,
                    Tab::Providers => FocusZone::ProviderList,
                };
                // Warm the config editor cache on tab entry so the first F6
                // render shows config fields instead of only Runtime sections.
                if matches!(tab, Tab::Config) && self.tui_state.config_needs_refresh() {
                    self.tui_state.invalidate_config_cache();
                }
                if matches!(tab, Tab::Agents) && !matches!(previous_tab, Tab::Agents) {
                    self.request_agent_topology_refresh();
                } else if !matches!(tab, Tab::Agents) {
                    self.tui_state.close_agent_topology();
                }
                // Start a subtle fade-in transition when switching tabs.
                if previous_tab != tab && self.fx_config.screen_postfx {
                    self.tab_transition = Some((Instant::now(), Duration::from_millis(200)));
                }
            }
            TuiAction::FocusNext => {
                self.tui_state.focus = self.tui_state.focus.next(self.tui_state.active_tab);
            }
            TuiAction::FocusPrev => {
                self.tui_state.focus = self.tui_state.focus.prev(self.tui_state.active_tab);
            }
            TuiAction::SelectPlanUp => {
                if matches!(self.tui_state.active_tab, Tab::Agents)
                    && !matches!(
                        self.tui_state.focus,
                        FocusZone::AgentOutput | FocusZone::RightPanel
                    )
                {
                    self.tui_state.selected_agent = self.tui_state.selected_agent.saturating_sub(1);
                } else {
                    self.move_selected_plan(-1);
                }
            }
            TuiAction::SelectPlanDown => {
                if matches!(self.tui_state.active_tab, Tab::Agents)
                    && !matches!(
                        self.tui_state.focus,
                        FocusZone::AgentOutput | FocusZone::RightPanel
                    )
                {
                    let max = self.tui_state.agents.len().saturating_sub(1);
                    if self.tui_state.selected_agent < max {
                        self.tui_state.selected_agent += 1;
                    }
                } else {
                    self.move_selected_plan(1);
                }
            }
            TuiAction::SelectPlanByIndex(index) => {
                let visible = self.visible_plan_indices();
                if let Some(&plan_idx) = visible.get(index) {
                    self.tui_state.selected_plan_idx = plan_idx;
                }
            }
            TuiAction::ExpandCollapse => {
                if let Some(plan) = self
                    .tui_state
                    .plans
                    .get_mut(self.tui_state.selected_plan_idx)
                {
                    plan.expanded = !plan.expanded;
                }
            }
            TuiAction::SwitchAgentTab(idx) => {
                if idx == usize::MAX {
                    let agent_count = 7;
                    self.tui_state.selected_agent_tab =
                        (self.tui_state.selected_agent_tab + 1) % agent_count;
                } else {
                    let max_idx = self.tui_state.agents.len().saturating_sub(1).max(6);
                    self.tui_state.selected_agent_tab = idx.min(max_idx);
                }

                // P1.4: Switch selected agent to the first one matching the
                // newly selected role tab so the output panel updates.
                use crate::tui::views::agents_view::ROLE_TABS;
                if let Some(&(role, _)) = ROLE_TABS.get(self.tui_state.selected_agent_tab) {
                    // Check agent_summaries first (dashboard data), then agents (snapshot data).
                    let matching_idx = self
                        .tui_state
                        .agent_summaries
                        .iter()
                        .position(|a| a.label == role)
                        .or_else(|| self.tui_state.agents.iter().position(|a| a.role == role));
                    if let Some(agent_idx) = matching_idx {
                        self.tui_state.selected_agent = agent_idx;
                    }
                }
            }
            TuiAction::SwitchDetailTab(idx) => {
                self.tui_state.plan_detail_tab = idx;
                // The dashboard's right panel renders its own sub-tab, so its
                // a/o/d/e/... keys (e.g. `e:Verify`) must switch that one too.
                if matches!(self.tui_state.active_tab, Tab::Dashboard) {
                    self.tui_state.set_sub_tab_for(Tab::Dashboard, idx);
                }
                // Move focus to the right panel so subsequent Up/Down/j/k
                // keys scroll the detail pane (e.g. procs_scroll for the
                // Processes sub-tab) instead of the plan tree (P6.5/P7.3).
                if matches!(self.tui_state.active_tab, Tab::Dashboard | Tab::Plans) {
                    self.tui_state.focus = FocusZone::RightPanel;
                }
            }
            TuiAction::ToggleAgentPaneGroup => {
                self.tui_state.agent_pane_group = (self.tui_state.agent_pane_group + 1) % 2;
            }
            TuiAction::DrillIn => match self.tui_state.active_tab {
                Tab::Dashboard | Tab::Plans => {
                    if let Some(plan) = self
                        .tui_state
                        .plans
                        .get_mut(self.tui_state.selected_plan_idx)
                    {
                        plan.expanded = true;
                    }
                }
                Tab::Git => {
                    let max = self.git_branch_count().saturating_sub(1);
                    self.tui_state.git_branch_cursor =
                        (self.tui_state.git_branch_cursor + 1).min(max);
                }
                Tab::Inspect | Tab::Marketplace | Tab::Learning | Tab::Providers => {}
                Tab::Agents | Tab::Logs | Tab::Config => {}
            },
            TuiAction::DrillOut => match self.tui_state.active_tab {
                Tab::Dashboard | Tab::Plans => {
                    if let Some(plan) = self
                        .tui_state
                        .plans
                        .get_mut(self.tui_state.selected_plan_idx)
                    {
                        plan.expanded = false;
                    }
                }
                Tab::Git => {
                    self.tui_state.git_branch_cursor =
                        self.tui_state.git_branch_cursor.saturating_sub(1);
                }
                Tab::Inspect | Tab::Marketplace | Tab::Learning | Tab::Providers => {}
                Tab::Agents | Tab::Logs | Tab::Config => {}
            },
            TuiAction::WaveNext => {
                let max = self.tui_state.execution_waves.len().max(1);
                self.tui_state.selected_wave_idx = (self.tui_state.selected_wave_idx + 1) % max;
            }
            TuiAction::WavePrev => {
                let max = self.tui_state.execution_waves.len().max(1);
                self.tui_state.selected_wave_idx = self
                    .tui_state
                    .selected_wave_idx
                    .checked_sub(1)
                    .unwrap_or(max - 1);
            }
            TuiAction::SwitchSubView(idx) => {
                // UI-04: switch sub-view within the current tab region.
                // Map the sub-view index to the appropriate TuiState field
                // based on which tab is active. The sub_tab in ViewState
                // is derived from these fields via current_view_state().
                let tab = self.tui_state.active_tab;
                // Dashboard owns ten purpose-built detail panels.  It does
                // not use the older four-item generic SubView list.
                let max = if tab == Tab::Dashboard {
                    9
                } else {
                    views::SubView::for_tab(tab).len()
                };
                if idx < max {
                    self.tui_state.set_sub_tab_for(tab, idx);
                    if tab == Tab::Logs {
                        self.refresh_log_search_matches();
                    }
                }
            }
            other => unreachable!("dispatch_action routed {other:?} to the navigation actions"),
        }
    }
}
