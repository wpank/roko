//! TUI/dashboard support for the CLI.
//!
//! The dashboard snapshot and scaffold types stay in place for text-mode and
//! API consumers. The interactive terminal shell lives in `app`, `event`,
//! `pages`, and `widgets`. The Mori-style modal+focus+tab system is in
//! `input`, `state`, and `tabs`.
//!
//! # How the interactive TUI gets its data
//!
//! Everything drawn is in [`TuiState`]; the render path reads it and does no
//! I/O.
//!
//! - **Run state** (plans, tasks, agents, gates, SPENT, the transcript) has
//!   one source: a StateHub (TUI-03). A TUI connected to its caller's hub
//!   (`roko plan run --tui`, a dashboard beside a run that serves its hub
//!   over `.roko/runtime/hub.sock`, a serve-owned run it follows) reads that
//!   hub. A standalone `roko dashboard` builds an in-process hub, seeds it
//!   once from the workspace and feeds it `.roko/events.jsonl` through one
//!   `event_log_follow` follower, on each `.roko/` change and on `r`. The
//!   App applies the hub's snapshot (`TuiState::update_from_dashboard_snapshot`)
//!   and takes transcript lines and timer nudges from its event
//!   subscription.
//! - **Learning files** the hub does not carry: each snapshot apply tails
//!   `.roko/learn/` (efficiency events, experiments) and reads the immune
//!   incidents; a standalone dashboard's `r` also loads [`DashboardData`] for
//!   the rest (c-factor, episodes, the signal log's conductor alerts and gate
//!   verdict rows, budget config) through `TuiState::apply_learning_files`.
//!   Never run state.
//! - **Side channels**, decoration, never run state: the sys-metrics
//!   sampler, the git watcher, the gate verdict aggregator over the signal
//!   log, and the agent-topology fetch from the workspace's own roko serve.
//!   None of them may write plans, tasks, agents, gates or spend into
//!   `TuiState`. An agent's output reaches the Agents tab from the hub alone,
//!   as `AgentOutput` events (bug-3587b3).
#![deny(unused_imports)]

pub mod ansi;
pub mod app;
pub mod approval_ipc;
pub mod atmosphere;
pub mod config_meta;
mod cursors;
pub mod dashboard;
pub(crate) mod dashboard_model;
pub(crate) mod dashboard_types;
pub mod display_utils;
pub mod effects_config;
pub mod empty_state;
pub mod event;
pub(crate) mod event_log_follow;
pub mod fs_watch;
pub(crate) mod git_watch;
pub mod hit_test;
pub mod input;
mod jsonl_cursor;
pub mod jsonl_tailer;
pub mod layout;
pub mod modals;
pub mod pages;
pub mod postfx;
pub mod postfx_pipeline;
pub mod screenshot_diff;
pub mod scroll;
pub mod segment;
pub mod snapshot;
pub mod state;
pub mod tabs;
pub mod task_outputs;
pub mod theme;
pub mod util;
pub mod verdicts;
pub mod views;
pub mod widgets;

pub use app::{App, TuiExit};
pub use approval_ipc::{ApprovalChannel, ApprovalRequest};
pub use atmosphere::Atmosphere;
pub use dashboard::{DashboardData, DashboardScaffold, DashboardSummary};
pub use effects_config::EffectsConfig;
pub use event::{Event, EventHandler, FrameStats, RenderDirty, TickPolicy};
pub use hit_test::{
    ClickTarget, HitRegion, HitRegionRegistry, HitZones, ScrollTarget, Z_MODAL, Z_PANEL,
};
pub use input::{ConfirmAction, FocusZone, InputMode, TuiAction};
pub use layout::{centered_rect, responsive_outer_margin};
pub use modals::{ModalState, Notification, NotificationLevel, render_modals};
pub use pages::{Page, PageId, PageRegistry, PageScaffold, WidgetScaffold};
pub use scroll::ScrollAccel;
pub use state::TuiState;
pub use tabs::Tab;
pub use task_outputs::TaskOutputCursors;
pub use theme::Theme;
