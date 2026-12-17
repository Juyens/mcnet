//! `mcnet plugin add`, `plugin update` and `plugin remove`.

use mcnet_core::ops::plugin::{AddRequest, RemoveRequest, UpdateRequest, add, remove, update};
use mcnet_core::report::Level;
use mcnet_core::resolve::{JarSource, Options, Resolvers};

use super::{Output, network};
use crate::cli::{GlobalOptions, PluginCommand};
use crate::prompt::TerminalConfirm;

pub fn run(command: &PluginCommand, global: &GlobalOptions) -> anyhow::Result<Output> {
    let network = network(global)?;
    // No resolver yet: a scheme:spec source is refused with a hint.
    let resolvers = Resolvers::new();
    let report = match command {
        PluginCommand::Add { jar } => add(
            &network,
            &AddRequest {
                server: jar.server.clone(),
                source: JarSource::parse(&jar.source),
                options: Options::new(),
                name: jar.name.clone(),
                version: jar.version.clone(),
                dry_run: global.dry_run,
            },
            &resolvers,
        )?,
        PluginCommand::Update { jar } => {
            let report = update(
                &network,
                &UpdateRequest {
                    server: jar.server.clone(),
                    source: JarSource::parse(&jar.source),
                    options: Options::new(),
                    name: jar.name.clone(),
                    version: jar.version.clone(),
                    dry_run: global.dry_run,
                },
                &resolvers,
            )?;
            if report.count(Level::Change) == 0 {
                // Nothing changed, so no status line says what happened.
                let data = report.data();
                let stdout = format!(
                    "{} {} is already pinned to this jar\n",
                    data["plugin"].as_str().unwrap_or_default(),
                    data["version"].as_str().unwrap_or_default()
                );
                return Ok(Output::new(report, stdout));
            }
            report
        }
        PluginCommand::Remove { name, server, yes } => remove(
            &network,
            &RemoveRequest {
                server: server.clone(),
                name: name.clone(),
                yes: *yes,
                dry_run: global.dry_run,
            },
            &TerminalConfirm::new(global),
        )?,
    };
    Ok(Output::report(report))
}
