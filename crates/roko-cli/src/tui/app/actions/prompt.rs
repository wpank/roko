//! Prompt actions: quitting (which asks first), the confirmation prompt for a
//! plan or branch action and its answer, and the first-run welcome screen.

use super::*;

impl App {
    /// Apply one prompt action; [`App::dispatch_action`] routes only those
    /// here.
    pub(super) fn dispatch_prompt(&mut self, action: TuiAction) {
        match action {
            TuiAction::Quit => {
                if self.has_modal() {
                    self.dismiss_all_modals();
                } else {
                    self.tui_state.input_mode = InputMode::Confirm;
                    self.tui_state.active_modal = Some(ModalState::Quit);
                }
            }
            TuiAction::QuitConfirmed => {
                tracing::info!("TUI exiting: user quit");
                self.running = false;
                self.exit = TuiExit::Quit;
            }
            TuiAction::WelcomeInit => {
                // Initialize workspace: create .roko/ and default roko.toml
                let roko_dir = roko_fs::RokoLayout::for_project(&self.workdir)
                    .root()
                    .to_path_buf();
                let roko_toml = self.workdir.join("roko.toml");
                if let Err(err) = roko_core::roko_dir::create_dir_all(&roko_dir) {
                    tracing::warn!(error = %err, "failed to create .roko/");
                }
                // Create subdirectories matching `roko init`
                for sub in &[
                    "state",
                    "learn",
                    "jobs",
                    "task-outputs",
                    "research",
                    "subscriptions",
                    "templates",
                ] {
                    let _ = roko_core::roko_dir::create_dir_all(&roko_dir.join(sub));
                }
                // Create roko.toml if absent: the `roko init` template, which
                // is checked like `roko config validate` before it is written.
                if !roko_toml.exists() {
                    let written =
                        crate::init::InitOptions::detect(&self.workdir, false, None, None)
                            .and_then(|options| crate::init::write_init(&self.workdir, &options));
                    if let Err(err) = written {
                        tracing::warn!("failed to write roko.toml: {err:#}");
                    }
                    if let Err(err) = crate::init::ensure_roko_gitignored(&self.workdir) {
                        tracing::warn!("failed to add .roko/ to .gitignore: {err:#}");
                    }
                }
                // Update workspace state
                self.tui_state.workdir = self.workdir.clone();
                self.tui_state.refresh_mcp_config_view();
                // Transition to the confirmation screen
                self.tui_state.active_modal = Some(ModalState::Welcome { initialized: true });
                tracing::info!(workdir = %self.workdir.display(), "workspace initialized from TUI welcome modal");
            }
            TuiAction::WelcomeDismiss => {
                self.dismiss_all_modals();
            }
            TuiAction::RequestConfirm(action) => {
                self.open_confirm_modal(self.resolve_confirm_action(action));
            }
            TuiAction::ConfirmYes => {
                if self.resolve_active_approval(true) {
                    return;
                }
                self.tui_state.input_mode = InputMode::Normal;
                if matches!(self.tui_state.active_modal, Some(ModalState::Quit)) {
                    self.dismiss_all_modals();
                    self.dispatch_action(TuiAction::QuitConfirmed);
                    return;
                }
                // Execute the confirmed action by writing a signal
                if let Some(action) = &self.tui_state.pending_confirm {
                    let action_str = action.to_string();
                    let signal_path =
                        roko_fs::RokoLayout::for_project(&self.workdir).signals_path();
                    let ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis();
                    let entry = serde_json::json!({
                        "id": format!("confirm-{ts}"),
                        "kind": "roko.tui.confirm",
                        "created_at_ms": ts,
                        "payload": { "action": action_str },
                    });
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&signal_path)
                        .inspect_err(|err| {
                            tracing::warn!(
                                error = %err,
                                path = %signal_path.display(),
                                "failed to open signal file for confirm"
                            );
                        })
                        .ok()
                        .and_then(|mut f| {
                            roko_core::io::write_jsonl_line(&mut f, &entry.to_string())
                                .inspect_err(|err| {
                                    tracing::warn!(
                                        error = %err,
                                        path = %signal_path.display(),
                                        "failed to append confirm signal"
                                    );
                                })
                                .ok()
                        });
                    self.notifications
                        .push_back(crate::tui::modals::Notification::info(format!(
                            "Confirmed: {}",
                            truncate_str(&action_str, 40)
                        )));
                    // Also send the corresponding ExecutionCommand to the executor
                    // (P1.1). If no executor channel is connected, show a warning
                    // so the user knows the action was not forwarded.
                    let dispatched = self.send_tui_command_for_confirm(action);
                    if !dispatched {
                        self.notifications
                            .push_back(crate::tui::modals::Notification::warn(
                                "not connected to a running executor — command not forwarded",
                            ));
                    }
                }
                self.tui_state.pending_confirm = None;
                self.tui_state.active_modal = None;
            }
            TuiAction::ConfirmNo => {
                if !self.resolve_active_approval(false) {
                    self.dismiss_all_modals();
                }
            }
            other => unreachable!("dispatch_action routed {other:?} to the prompt actions"),
        }
    }
}
