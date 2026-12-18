//! `mcnet deploy`.

use mcnet_core::Error;
use mcnet_core::ops::deploy::{Checkout, DeployRequest, deploy};
use mcnet_core::source::{Source, UrlSource};

use super::{Output, open_bucket, process_environment};
use crate::cli::{Command, GlobalOptions};

pub fn run(command: &Command, global: &GlobalOptions) -> anyhow::Result<Output> {
    let Command::Deploy {
        source,
        servers,
        to,
        git_ref,
        overwrite,
    } = command
    else {
        unreachable!("only deploy comes here");
    };
    if global.network.is_some() {
        return Err(Error::invalid(
            "deploy takes the network as its first argument",
            "leave out --network",
        )
        .into());
    }
    // The clone, if any, is removed when the checkout is dropped.
    let checkout = Checkout::open(source, git_ref.as_deref(), global.env.clone())?;
    let bucket = open_bucket(checkout.network())?;
    let url = UrlSource::new();
    let mut sources: Vec<&dyn Source> = Vec::new();
    if let Some((store, _)) = &bucket {
        sources.push(store);
    }
    sources.push(&url);
    let request = DeployRequest {
        servers: servers.clone(),
        to: to.clone(),
        overwrite: *overwrite,
        dry_run: global.dry_run,
        environment: process_environment(),
    };
    Ok(Output::report(deploy(&checkout, &sources, &request)?))
}
