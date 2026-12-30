//! Named CLI exit codes.
//!
//! Shared between the binary (`main.rs`) and library modules (e.g.
//! `custody.rs`) so all exit paths use symbolic constants instead of
//! bare `1` or `2`. How a failure reaches the person who ran the command,
//! and which of these it exits with, is in [`crate::cli_output`].

/// Successful execution: the command did what it was asked, or a view
/// showed what there is, nothing included.
pub const EXIT_SUCCESS: i32 = 0;
/// The command ran and its answer is a failure: a run, gate, check or
/// validation failed, what it was asked about is not there, or it refused
/// the request ([`crate::cli_output::CommandFailure::new`]).
pub const EXIT_FAILURE: i32 = 1;
/// Agent or gate failure (alias for `EXIT_FAILURE`, kept for backward compat).
pub const EXIT_AGENT_FAILURE: i32 = 1;
/// Something outside the request stopped the command: I/O, config or
/// infrastructure, such as a server it needs that is not running
/// ([`crate::cli_output::CommandFailure::system`]). Every error a command
/// returns that is not a [`crate::cli_output::CommandFailure`] exits with
/// it, as clap does on a command line it cannot parse.
pub const EXIT_SYSTEM_ERROR: i32 = 2;
