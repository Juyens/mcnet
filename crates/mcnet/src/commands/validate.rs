//! `mcnet validate`.

use mcnet_core::ops::validate::{ValidateRequest, validate};
use mcnet_core::report::Level;

use super::{Output, network};
use crate::cli::{GlobalOptions, ServerSelection};

pub fn run(servers: &ServerSelection, global: &GlobalOptions) -> anyhow::Result<Output> {
    let network = network(global)?;
    let request = ValidateRequest {
        server: servers.server.clone(),
    };
    let report = validate(&network, &request)?;
    let stdout = if report.ok() {
        match report.count(Level::Warning) {
            0 => "validation passed\n".to_owned(),
            1 => "validation passed with 1 warning\n".to_owned(),
            count => format!("validation passed with {count} warnings\n"),
        }
    } else {
        String::new()
    };
    Ok(Output::new(report, stdout))
}
