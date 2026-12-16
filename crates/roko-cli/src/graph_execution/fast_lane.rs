//! FAST lane (`./dev.sh fast`) for Graph plan runs: FAST mode read from the
//! environment in one place.
//!
//! `ROKO_FAST_MODE` is FAST's switch, and `dev.sh` its one entry point. This
//! module is the only reader of it and of FAST's knobs: a plan run resolves
//! them once, at its start, into the [`FastMode`] it carries
//! ([`FastMode::from_env`]), so every part of one run sees the same mode
//! whatever the environment does meanwhile (serve hosts several runs in one
//! process, and tests set variables). What reads FAST outside a plan run
//! (plan policy and plan generation, `roko run`'s checks on the base before
//! its run starts) asks [`fast_mode_on`], the same switch.
//!
//! With `ROKO_FAST_MODE` truthy, a run gets `ROKO_FAST_PLAN_DEADLINE_SECS`
//! (default 300) of wall-clock time ([`FastMode::deadline`]). `dev.sh` sets
//! that deadline to its own hard deadline minus settlement headroom, so the
//! run stops cleanly before the evidence wrapper kills it. The deadline is the
//! run's time limit ([`super::time_limit`]): the running graph is cancelled,
//! its checkpoint is finalized as `interrupted`, and the run exits 143, as on
//! SIGTERM. Its summary and `--log-file` name the stop `deadline`, not SIGTERM
//! (gap-9efe8e). A FAST run probes no rung of the ladder.
//!
//! Each task attempt is bounded as well ([`FastAttemptBounds`], gap-4a6dcb):
//! at most `ROKO_FAST_MAX_AGENT_TURNS` turns (default 6) and 90 s, so it can
//! stay silent no longer either; a system prompt section that tells the agent
//! to patch and hand off without running Cargo; simple cargo verify commands
//! built in the `dev-fast` profile when the workspace declares it; no `cargo
//! fix` after a failed verify; and no judgement of a failed test against the
//! base. Verify step timeouts stay as authored.

use std::path::Path;
use std::time::Duration;

use crate::dispatch::AgentDispatchRequest;
use crate::runner::cargo_command::{cargo_command_with_profile, cargo_profile_available};

/// Run deadline when `ROKO_FAST_PLAN_DEADLINE_SECS` is unset or invalid.
const DEFAULT_PLAN_DEADLINE: Duration = Duration::from_secs(300);

/// Turns a FAST attempt may take when `ROKO_FAST_MAX_AGENT_TURNS` is unset,
/// zero or invalid.
const DEFAULT_FAST_MAX_TURNS: u32 = 6;

/// The longest a FAST attempt may run, in milliseconds.
const FAST_ATTEMPT_TIMEOUT_MS: u64 = 90_000;

/// The Cargo profile FAST verify commands build in when the workspace
/// declares it: a build cache apart from `target/debug`.
const FAST_CARGO_PROFILE: &str = "dev-fast";

/// Appended to a FAST attempt's system prompt.
const FAST_PROMPT_SECTION: &str = "\n\n## FAST implementation mode\n\nProduce the smallest \
    correct patch and hand off quickly. Do not run cargo, tests, clippy, npm, builds, or \
    servers; the runner owns verification. Avoid broad refactors and unrelated edits. End with \
    a structured summary of files changed, behavior implemented, and verification the runner \
    should perform.\n";

/// FAST mode as a plan run resolves it, once, at its start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastMode {
    /// The run's wall-clock deadline: `ROKO_FAST_PLAN_DEADLINE_SECS` when it
    /// is a positive number of seconds, else 300 s.
    pub deadline: Duration,
    /// How each task attempt is bounded.
    pub attempts: FastAttemptBounds,
}

impl FastMode {
    /// FAST mode as the environment sets it for a run in `workdir`; `None`
    /// outside FAST mode.
    #[must_use]
    pub fn from_env(workdir: &Path) -> Option<Self> {
        if !fast_mode_on() {
            return None;
        }
        let deadline = std::env::var("ROKO_FAST_PLAN_DEADLINE_SECS").ok();
        let max_turns = std::env::var("ROKO_FAST_MAX_AGENT_TURNS").ok();
        let profile = cargo_profile_available(workdir, FAST_CARGO_PROFILE);
        Some(Self {
            deadline: plan_deadline(deadline.as_deref()),
            attempts: FastAttemptBounds {
                max_turns: fast_max_turns(max_turns.as_deref()),
                cargo_profile: profile.then_some(FAST_CARGO_PROFILE),
            },
        })
    }
}

/// Whether FAST mode is on: `ROKO_FAST_MODE` is `1`, `true`, `yes` or `on`.
/// A plan run reads it once, through [`FastMode::from_env`]; this is for what
/// runs outside one.
#[must_use]
pub fn fast_mode_on() -> bool {
    env_flag("ROKO_FAST_MODE")
}

/// Whether the environment variable `name` is on ([`switch_on`]).
pub(crate) fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| switch_on(&value))
}

/// Whether an environment switch set to `value` is on: `1`, `true`, `yes`
/// or `on`, in any case, spaces around it ignored.
fn switch_on(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// How FAST mode bounds each task attempt of a run (gap-4a6dcb).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastAttemptBounds {
    /// The most turns an attempt may take.
    pub max_turns: u32,
    /// The profile simple cargo verify commands build in: `dev-fast` when
    /// the workspace's `Cargo.toml` declares it.
    pub cargo_profile: Option<&'static str>,
}

impl FastAttemptBounds {
    /// Bound `request`: at most [`Self::max_turns`] turns and 90 s, never
    /// more than it asked for, and the patch-only section on its system
    /// prompt.
    pub(crate) fn bound(&self, request: &mut AgentDispatchRequest) {
        request.max_turns = capped(request.max_turns, self.max_turns);
        request.timeout_ms = capped(request.timeout_ms, FAST_ATTEMPT_TIMEOUT_MS);
        request.system_prompt.push_str(FAST_PROMPT_SECTION);
    }

    /// `command` as a FAST verify step runs it, when that differs: a simple
    /// cargo `check`, `clippy` or `test` builds in [`Self::cargo_profile`].
    /// A composed or quoted command runs as authored.
    pub(crate) fn verify_command(&self, command: &str) -> Option<String> {
        cargo_command_with_profile(command, self.cargo_profile?)
    }
}

/// `value` capped at `cap`; an unset value takes the cap.
fn capped<T: Ord + Copy>(value: Option<T>, cap: T) -> Option<T> {
    Some(value.map_or(cap, |value| value.min(cap)))
}

/// The FAST turn cap: `configured` when it is a positive number.
fn fast_max_turns(configured: Option<&str>) -> u32 {
    configured
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|turns| *turns > 0)
        .unwrap_or(DEFAULT_FAST_MAX_TURNS)
}

/// The FAST run deadline: `configured` seconds when it is a positive number.
fn plan_deadline(configured: Option<&str>) -> Duration {
    configured
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map_or(DEFAULT_PLAN_DEADLINE, Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_deadline_parses_positive_seconds_only() {
        assert_eq!(plan_deadline(Some("270")), Duration::from_secs(270));
        assert_eq!(plan_deadline(Some(" 45 ")), Duration::from_secs(45));
        assert_eq!(plan_deadline(Some("0")), DEFAULT_PLAN_DEADLINE);
        assert_eq!(plan_deadline(Some("soon")), DEFAULT_PLAN_DEADLINE);
        assert_eq!(plan_deadline(None), DEFAULT_PLAN_DEADLINE);
    }

    /// gap-4a6dcb: the FAST turn cap comes from `ROKO_FAST_MAX_AGENT_TURNS`
    /// when it is a positive number, and an attempt's turns and time are
    /// capped, never raised.
    #[test]
    fn fast_attempts_are_capped_never_raised() {
        assert_eq!(fast_max_turns(Some("4")), 4);
        assert_eq!(fast_max_turns(Some(" 9 ")), 9);
        assert_eq!(fast_max_turns(Some("0")), DEFAULT_FAST_MAX_TURNS);
        assert_eq!(fast_max_turns(Some("many")), DEFAULT_FAST_MAX_TURNS);
        assert_eq!(fast_max_turns(None), DEFAULT_FAST_MAX_TURNS);
        assert_eq!(capped(Some(60), 6), Some(6));
        assert_eq!(capped(Some(3), 6), Some(3));
        assert_eq!(capped(None, 6), Some(6));
        let timeout = capped(Some(120_000), FAST_ATTEMPT_TIMEOUT_MS);
        assert_eq!(timeout, Some(90_000));
    }

    /// gap-4a6dcb: a simple cargo verify command builds in the FAST profile;
    /// a composed command, a non-cargo one, or a workspace without the
    /// profile runs as authored.
    #[test]
    fn fast_verify_commands_build_in_the_fast_profile() {
        let fast = FastAttemptBounds {
            max_turns: 6,
            cargo_profile: Some(FAST_CARGO_PROFILE),
        };
        assert_eq!(
            fast.verify_command("cargo test -p demo").as_deref(),
            Some("cargo test -p demo --profile dev-fast")
        );
        assert_eq!(fast.verify_command("cargo test && echo done"), None);
        assert_eq!(fast.verify_command("grep -q Trait src/lib.rs"), None);
        let without_profile = FastAttemptBounds {
            cargo_profile: None,
            ..fast
        };
        assert_eq!(without_profile.verify_command("cargo test -p demo"), None);
    }

    /// find-0c1982: an environment switch is on for `1`, `true`, `yes` and
    /// `on`, in any case and with spaces around it, and off for anything
    /// else or when unset.
    #[test]
    fn an_environment_switch_reads_the_usual_words() {
        for (value, on) in [
            ("1", true),
            ("TRUE", true),
            (" yes ", true),
            ("On", true),
            ("0", false),
            ("off", false),
            ("", false),
        ] {
            assert_eq!(switch_on(value), on, "{value:?}");
        }
        assert!(!env_flag("ROKO_FAST_LANE_TEST_SWITCH_NOBODY_SETS"));
    }
}
