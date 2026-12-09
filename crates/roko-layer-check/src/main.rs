//! `roko-layer-check`: run the workspace layer and architecture check from the repository root and exit 0
//! (clean) or 1 (violations). CI's `Layer Check` job runs it as `cargo run -p roko-layer-check`; the rules are
//! in the library's docs.

use anyhow::{Context, Result};

fn main() -> Result<std::process::ExitCode> {
    let code = roko_layer_check::run_layer_check()?;
    let code = u8::try_from(code).context("layer check exit code out of range")?;
    Ok(std::process::ExitCode::from(code))
}
