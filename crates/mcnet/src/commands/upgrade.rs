//! `mcnet upgrade`.

use mcnet_core::ops::upgrade::{Releases, UpgradeRequest, upgrade};
use mcnet_core::report::Level;

use super::Output;
use crate::cli::GlobalOptions;

/// Another address of the repository in the GitHub API, such as a local
/// stub in tests.
const RELEASES_API: &str = "MCNET_RELEASES_API";

/// The releases of mcnet.
pub fn releases() -> Releases {
    match std::env::var(RELEASES_API) {
        Ok(api) if !api.is_empty() => Releases::with_api(&api),
        _ => Releases::new(),
    }
}

pub fn run(global: &GlobalOptions) -> anyhow::Result<Output> {
    let current = env!("CARGO_PKG_VERSION");
    let request = UpgradeRequest {
        program: std::env::current_exe()?,
        current: current.to_owned(),
        dry_run: global.dry_run,
    };
    let report = upgrade(&releases(), &request)?;
    let stdout = if report.count(Level::Change) == 0 {
        format!("mcnet {current} is the latest version\n")
    } else {
        String::new()
    };
    Ok(Output::new(report, stdout))
}
