//! Scrolling and the mouse: the focused panel, the logs, agent output, diffs
//! and details (the help modal takes the focused-panel keys while it is open),
//! and mouse clicks and wheel events, which go where the pointer is.

use super::*;

impl App {
    /// Apply one scroll action; [`App::dispatch_action`] routes only those
    /// here.
    pub(super) fn dispatch_scroll(&mut self, action: TuiAction) {
        match action {
            TuiAction::ScrollFocusedUp
                if matches!(self.tui_state.active_modal, Some(ModalState::Help)) =>
            {
                self.tui_state.help_scroll = self.tui_state.help_scroll.saturating_sub(1);
            }
            TuiAction::ScrollFocusedDown
                if matches!(self.tui_state.active_modal, Some(ModalState::Help)) =>
            {
                self.tui_state.help_scroll = self.tui_state.help_scroll.saturating_add(1);
            }
            TuiAction::ScrollPageUp
                if matches!(self.tui_state.active_modal, Some(ModalState::Help)) =>
            {
                self.tui_state.help_scroll = self.tui_state.help_scroll.saturating_sub(10);
            }
            TuiAction::ScrollPageDown
                if matches!(self.tui_state.active_modal, Some(ModalState::Help)) =>
            {
                self.tui_state.help_scroll = self.tui_state.help_scroll.saturating_add(10);
            }
            TuiAction::ScrollFocusedHome
                if matches!(self.tui_state.active_modal, Some(ModalState::Help)) =>
            {
                self.tui_state.help_scroll = 0;
            }
            TuiAction::ScrollFocusedEnd
                if matches!(self.tui_state.active_modal, Some(ModalState::Help)) =>
            {
                // Sentinel; render will clamp.
                self.tui_state.help_scroll = usize::MAX;
            }
            TuiAction::ScrollFocusedUp => {
                let delta = i32::from(self.scroll_accel.tick(-1));
                self.scroll_focused(delta);
            }
            TuiAction::ScrollFocusedDown => {
                let delta = i32::from(self.scroll_accel.tick(1));
                self.scroll_focused(delta);
            }
            TuiAction::ScrollPageUp => self.scroll_focused(-self.page_scroll_lines()),
            TuiAction::ScrollPageDown => self.scroll_focused(self.page_scroll_lines()),
            TuiAction::ScrollFocusedHome => self.set_focused_scroll(0),
            TuiAction::ScrollFocusedEnd => self.set_focused_scroll(usize::MAX),
            TuiAction::ScrollLogUp => {
                let delta = i32::from(self.scroll_accel.tick(-1));
                self.scroll_logs_by(delta);
            }
            TuiAction::ScrollLogDown => {
                let delta = i32::from(self.scroll_accel.tick(1));
                self.scroll_logs_by(delta);
            }
            TuiAction::ScrollLogEnd => {
                self.tui_state.log_auto_tail = true;
                self.tui_state.log_scroll = 0;
            }
            TuiAction::ScrollAgentUp => {
                let delta = i32::from(self.scroll_accel.tick(-1));
                self.scroll_agent_output_by(delta);
            }
            TuiAction::ScrollAgentDown => {
                let delta = i32::from(self.scroll_accel.tick(1));
                self.scroll_agent_output_by(delta);
            }
            TuiAction::ScrollAgentEnd => {
                if self.tui_state.agent_topology_visible {
                    self.tui_state.agent_topology_scroll_offset =
                        self.current_agent_topology_max_scroll();
                } else {
                    self.tui_state.agent_scroll = None; // Resume auto-tail
                }
            }
            TuiAction::ScrollDiffUp => {
                let delta = self.scroll_accel.tick(-1);
                self.tui_state.diff_scroll =
                    Self::apply_signed_scroll(self.tui_state.diff_scroll, delta);
            }
            TuiAction::ScrollDiffDown => {
                let delta = self.scroll_accel.tick(1);
                self.tui_state.diff_scroll =
                    Self::apply_signed_scroll(self.tui_state.diff_scroll, delta);
            }
            TuiAction::ScrollDetailUp => {
                if matches!(
                    self.tui_state.active_modal,
                    Some(ModalState::PlanDetail { .. })
                ) {
                    self.tui_state.plan_detail_scroll =
                        self.tui_state.plan_detail_scroll.saturating_sub(1);
                } else if let Some(ModalState::TaskDetail { scroll_offset, .. }) =
                    self.tui_state.active_modal.as_mut()
                {
                    *scroll_offset = scroll_offset.saturating_sub(1);
                } else {
                    self.tui_state.plan_detail_scroll =
                        self.tui_state.plan_detail_scroll.saturating_sub(1);
                }
            }
            TuiAction::ScrollDetailDown => {
                if matches!(
                    self.tui_state.active_modal,
                    Some(ModalState::PlanDetail { .. })
                ) {
                    self.tui_state.plan_detail_scroll =
                        self.tui_state.plan_detail_scroll.saturating_add(1);
                } else if let Some(ModalState::TaskDetail { scroll_offset, .. }) =
                    self.tui_state.active_modal.as_mut()
                {
                    *scroll_offset = scroll_offset.saturating_add(1);
                } else {
                    self.tui_state.plan_detail_scroll =
                        self.tui_state.plan_detail_scroll.saturating_add(1);
                }
            }
            TuiAction::MouseClick { x, y } => {
                // Use hit_test registry to determine click target (#368).
                let zones = crate::tui::hit_test::HitZones::compute(
                    crate::tui::layout::responsive_outer_margin(Rect::new(
                        0,
                        0,
                        self.terminal_size.0,
                        self.terminal_size.1,
                    )),
                    self.tui_state.active_tab as usize,
                    Tab::ALL.len(),
                );
                let registry = zones.into_registry(self.tui_state.active_tab);
                if let Some(region) = registry.region_at(x, y) {
                    match region.click_target {
                        crate::tui::hit_test::ClickTarget::SwitchTab(idx) => {
                            if let Some(&tab) = Tab::ALL.get(idx) {
                                self.dispatch_action(TuiAction::SwitchTab(tab));
                            }
                        }
                        crate::tui::hit_test::ClickTarget::SwitchSubView(idx) => {
                            self.dispatch_action(TuiAction::SwitchSubView(idx));
                        }
                        crate::tui::hit_test::ClickTarget::SetFocus(zone) => {
                            let mapped = self.map_hit_zone(zone);
                            self.tui_state.focus = mapped;
                        }
                        crate::tui::hit_test::ClickTarget::None => {}
                    }
                }
            }
            TuiAction::MouseScrollUp { x, y } => self.scroll_at(x, y, -3),
            TuiAction::MouseScrollDown { x, y } => self.scroll_at(x, y, 3),
            other => unreachable!("dispatch_action routed {other:?} to the scroll actions"),
        }
    }
}
