//! `mcnet plugin add`, `plugin update` and `plugin remove`.

use mcnet_core::ops::plugin::{AddRequest, RemoveRequest, UpdateRequest, add, remove, update};
use mcnet_core::report::Level;
use mcnet_core::resolve::{JarSource, ModrinthResolver, Options, Resolvers};

use super::{Output, network};
use crate::cli::{GlobalOptions, PluginCommand, PluginJar};
use crate::prompt::TerminalConfirm;

pub fn run(command: &PluginCommand, global: &GlobalOptions) -> anyhow::Result<Output> {
    let network = network(global)?;
    let resolvers = resolvers();
    let report = match command {
        PluginCommand::Add { jar } => add(
            &network,
            &AddRequest {
                server: jar.server.clone(),
                source: JarSource::parse(&jar.source),
                options: options(jar),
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
                    options: options(jar),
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

/// Another address of the Modrinth API, such as a local stub in tests.
const MODRINTH_API: &str = "MCNET_MODRINTH_API";

/// Every resolver mcnet knows.
fn resolvers() -> Resolvers {
    let modrinth = match std::env::var(MODRINTH_API) {
        Ok(api) if !api.is_empty() => ModrinthResolver::with_api(api),
        _ => ModrinthResolver::new(),
    };
    Resolvers::new().with(Box::new(modrinth))
}

/// The resolver options of the command line.
fn options(jar: &PluginJar) -> Options {
    jar.loader
        .iter()
        .map(|loader| ("loader".to_owned(), loader.clone()))
        .collect()
}
