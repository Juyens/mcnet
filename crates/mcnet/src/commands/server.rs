//! `mcnet server add`, `server import` and `server remove`.

use mcnet_core::ops::server::{AddRequest, ImportRequest, RemoveRequest, add, import, remove};

use super::{Output, network};
use crate::cli::{GlobalOptions, ServerCommand};
use crate::prompt::TerminalConfirm;

pub fn run(command: &ServerCommand, global: &GlobalOptions) -> anyhow::Result<Output> {
    let network = network(global)?;
    let report = match command {
        ServerCommand::Add {
            name,
            runtime,
            minecraft,
            from,
        } => add(
            &network,
            &AddRequest {
                name: name.clone(),
                runtime: runtime.clone(),
                minecraft: minecraft.clone(),
                from: from.clone(),
                dry_run: global.dry_run,
            },
        )?,
        ServerCommand::Import {
            folder,
            runtime,
            name,
            minecraft,
        } => import(
            &network,
            &ImportRequest {
                folder: folder.clone(),
                runtime: runtime.clone(),
                name: name.clone(),
                minecraft: minecraft.clone(),
                dry_run: global.dry_run,
            },
        )?,
        ServerCommand::Remove { name, yes } => remove(
            &network,
            &RemoveRequest {
                name: name.clone(),
                yes: *yes,
                dry_run: global.dry_run,
            },
            &TerminalConfirm::new(global),
        )?,
    };
    Ok(Output::report(report))
}
