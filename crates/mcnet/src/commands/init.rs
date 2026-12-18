//! `mcnet init`.

use std::path::Path;

use mcnet_core::ops::init::{InitRequest, init};

use super::Output;
use crate::cli::GlobalOptions;

pub fn run(folder: Option<&Path>, global: &GlobalOptions) -> anyhow::Result<Output> {
    let request = InitRequest {
        folder: folder.unwrap_or(Path::new(".")).to_owned(),
        dry_run: global.dry_run,
    };
    Ok(Output::report(init(&request)?))
}
