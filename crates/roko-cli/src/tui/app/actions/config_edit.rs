//! Config editor actions (F6): moving through the fields, toggling and
//! cycling values, editing one, saving and reloading.

use super::*;

impl App {
    /// Apply one config edit action; [`App::dispatch_action`] routes only those
    /// here.
    pub(super) fn dispatch_config_edit(&mut self, action: TuiAction) {
        match action {
            TuiAction::ConfigUp => {
                self.tui_state.config_cursor = self.tui_state.config_cursor.saturating_sub(1);
                // Skip headers when navigating up
                let items = self.tui_state.config_items().to_vec();
                while self.tui_state.config_cursor > 0 {
                    if let Some(crate::tui::config_meta::ConfigItem::Header(_)) =
                        items.get(self.tui_state.config_cursor)
                    {
                        self.tui_state.config_cursor =
                            self.tui_state.config_cursor.saturating_sub(1);
                    } else {
                        break;
                    }
                }
            }
            TuiAction::ConfigDown => {
                let items = self.tui_state.config_items().to_vec();
                let max_idx = items.len().saturating_sub(1);
                self.tui_state.config_cursor = (self.tui_state.config_cursor + 1).min(max_idx);
                // Skip headers when navigating down
                while self.tui_state.config_cursor < max_idx {
                    if let Some(crate::tui::config_meta::ConfigItem::Header(_)) =
                        items.get(self.tui_state.config_cursor)
                    {
                        self.tui_state.config_cursor += 1;
                    } else {
                        break;
                    }
                }
            }
            TuiAction::ConfigToggle => {
                let items = self.tui_state.config_items().to_vec();
                if let Some(item) = items.get(self.tui_state.config_cursor) {
                    match item {
                        crate::tui::config_meta::ConfigItem::Field {
                            meta,
                            value,
                            source,
                        } => {
                            match &meta.kind {
                                crate::tui::config_meta::ConfigFieldKind::Bool => {
                                    let new_val = if value == "true" { "false" } else { "true" };
                                    self.tui_state
                                        .config_pending
                                        .insert(meta.key.to_string(), new_val.to_string());
                                }
                                crate::tui::config_meta::ConfigFieldKind::ReadOnly => {}
                                crate::tui::config_meta::ConfigFieldKind::Enum(_)
                                | crate::tui::config_meta::ConfigFieldKind::Int { .. } => {
                                    // For enums/presets, Enter cycles right
                                    if *source != crate::tui::config_meta::ConfigSource::Env {
                                        if let Some(new_val) = cycle_field_value(meta, value, true)
                                        {
                                            self.tui_state
                                                .config_pending
                                                .insert(meta.key.to_string(), new_val);
                                        }
                                    }
                                }
                                _ => {
                                    // Start text edit for free-form fields
                                    if *source != crate::tui::config_meta::ConfigSource::Env {
                                        self.tui_state.config_editing = true;
                                        self.tui_state.config_edit_buffer = value.clone();
                                        self.tui_state.config_edit_key = Some(meta.key.to_string());
                                        self.tui_state.input_mode = InputMode::ConfigEdit;
                                    }
                                }
                            }
                        }
                        crate::tui::config_meta::ConfigItem::SaveButton => {
                            self.save_config_changes();
                        }
                        crate::tui::config_meta::ConfigItem::Header(_) => {}
                    }
                }
            }
            TuiAction::ConfigCycleLeft | TuiAction::ConfigCycleRight => {
                let items = self.tui_state.config_items().to_vec();
                if let Some(crate::tui::config_meta::ConfigItem::Field {
                    meta,
                    value,
                    source,
                }) = items.get(self.tui_state.config_cursor)
                {
                    if *source == crate::tui::config_meta::ConfigSource::Env {
                        // Env-overridden: not editable
                    } else {
                        let direction = matches!(action, TuiAction::ConfigCycleRight);
                        if let Some(new_val) = cycle_field_value(meta, value, direction) {
                            self.tui_state
                                .config_pending
                                .insert(meta.key.to_string(), new_val);
                        }
                    }
                }
            }
            TuiAction::ConfigCommitEdit => {
                if self.tui_state.config_editing {
                    if let Some(key) = self.tui_state.config_edit_key.take() {
                        let val = self.tui_state.config_edit_buffer.clone();
                        self.tui_state.config_pending.insert(key, val);
                    }
                    self.tui_state.config_editing = false;
                    self.tui_state.config_edit_buffer.clear();
                    self.tui_state.input_mode = InputMode::Normal;
                }
            }
            TuiAction::ConfigCancelEdit => {
                self.tui_state.config_editing = false;
                self.tui_state.config_edit_buffer.clear();
                self.tui_state.config_edit_key = None;
                self.tui_state.input_mode = InputMode::Normal;
            }
            TuiAction::ConfigSave => {
                self.save_config_changes();
            }
            TuiAction::ConfigReload => {
                self.tui_state.invalidate_config_cache();
            }
            other => unreachable!("dispatch_action routed {other:?} to the config edit actions"),
        }
    }
}
