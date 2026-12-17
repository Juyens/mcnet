//! `mcnet version`.

use mcnet_core::report::Report;
use serde_json::json;

use super::Output;

pub fn run() -> anyhow::Result<Output> {
    let version = env!("CARGO_PKG_VERSION");
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let mut report = Report::new("version");
    report.set_data(&json!({ "version": version, "os": os, "arch": arch }))?;
    Ok(Output {
        report,
        stdout: format!("mcnet {version} ({os} {arch})\n"),
    })
}
