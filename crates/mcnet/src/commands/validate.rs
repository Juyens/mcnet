//! `mcnet validate`.

use mcnet_core::env::Values;
use mcnet_core::ops::validate::{ValidateRequest, validate};
use mcnet_core::report::Level;
use mcnet_core::source::Store;

use super::{Output, network, open_bucket};
use crate::cli::{GlobalOptions, ServerSelection};

pub fn run(
    servers: &ServerSelection,
    bucket: bool,
    global: &GlobalOptions,
) -> anyhow::Result<Output> {
    let network = network(global)?;
    let request = ValidateRequest {
        server: servers.server.clone(),
        bucket,
    };
    // A .env that cannot be read is an item of the report, not the end of
    // the command.
    let store = match Values::load(network.env_file()) {
        Ok(_) => open_bucket(&network)?,
        Err(_) => None,
    };
    let store = store.as_ref().map(|(store, _)| store as &dyn Store);
    let report = validate(&network, &request, store)?;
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
