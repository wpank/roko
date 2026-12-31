//! Shared path helpers for workspace-local `.roko` artifacts.

use std::path::{Path, PathBuf};

pub use crate::plan::plans_dir;

/// Resolve the workspace-local `.roko` root.
#[must_use]
pub fn roko_dir(workdir: &Path) -> PathBuf {
    roko_fs::RokoLayout::for_project(&workdir)
        .root()
        .to_path_buf()
}
