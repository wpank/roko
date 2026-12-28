//! The error the cross-cut functors return.
//!
//! Only the functors parked behind `cross-cut-functors` return a
//! [`ComposeError`], so the module is parked with them. Prompt assembly
//! reports its errors as roko-core's `RokoError`.

/// Error from prompt assembly or composition operations.
#[derive(Debug, thiserror::Error)]
pub enum ComposeError {
    /// Template rendering failed.
    #[error("template render failed: {0}")]
    Template(String),

    /// Token counter exceeded a budget constraint.
    #[error("token budget exceeded: used {used}, budget {budget}")]
    TokenBudgetExceeded {
        /// Tokens consumed.
        used: usize,
        /// Configured budget.
        budget: usize,
    },

    /// Generic catch-all.
    #[error("{0}")]
    Other(String),
}
