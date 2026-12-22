//! `mcnet plugin list`, `plugin add`, `plugin update` and `plugin remove`.

use std::collections::BTreeSet;

use mcnet_core::ops::plugin::{
    AddRequest, Listed, RemoveRequest, UpdateRequest, add, list, remove, update,
};
use mcnet_core::report::Level;
use mcnet_core::resolve::{JarSource, ModrinthResolver, Options, Resolvers};

use super::{Output, network};
use crate::cli::{GlobalOptions, PluginCommand, PluginJar};
use crate::prompt::TerminalConfirm;
use crate::table::columns;

pub fn run(command: &PluginCommand, global: &GlobalOptions) -> anyhow::Result<Output> {
    let network = network(global)?;
    let resolvers = resolvers();
    let report = match command {
        PluginCommand::List { servers } => {
            let (report, plugins) = list(&network, servers.server.as_ref())?;
            let text = if plugins.is_empty() && report.ok() {
                "no plugins yet; add one with mcnet plugin add\n".to_owned()
            } else {
                table(&plugins)
            };
            return Ok(Output::new(report, text));
        }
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

/// The plugins in columns, or nothing without plugins. The server is only
/// said when there is more than one.
fn table(plugins: &[Listed]) -> String {
    if plugins.is_empty() {
        return String::new();
    }
    let servers: BTreeSet<_> = plugins.iter().map(|plugin| &plugin.server).collect();
    let several = servers.len() > 1;
    let row = |server: &str, name: &str, version: &str, source: &str| {
        let cells = [name, version, source].map(str::to_owned);
        let server = several.then(|| server.to_owned());
        server.into_iter().chain(cells).collect::<Vec<_>>()
    };
    let mut rows = vec![row("SERVER", "NAME", "VERSION", "SOURCE")];
    rows.extend(plugins.iter().map(|plugin| {
        let source = plugin
            .url
            .as_ref()
            .map_or("no url", |url| host(url.as_str()));
        let (server, name) = (plugin.server.as_str(), plugin.name.as_str());
        row(server, name, plugin.version.as_str(), source)
    }));
    columns(&rows)
}

/// The host of a url, such as `cdn.modrinth.com`.
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_source_is_the_host_and_the_server_only_when_there_are_several() {
        let plugin = |server: &str, name: &str, url: Option<&str>| Listed {
            server: server.parse().unwrap(),
            name: name.parse().unwrap(),
            version: "1.0".parse().unwrap(),
            path: format!("plugins/{name}.jar").parse().unwrap(),
            url: url.map(|url| url.parse().unwrap()),
        };
        let one = [
            plugin(
                "hub",
                "LuckPerms",
                Some("https://cdn.modrinth.com/data/x.jar"),
            ),
            plugin("hub", "Vegas", None),
        ];
        assert_eq!(
            table(&one),
            "\
NAME       VERSION  SOURCE
LuckPerms  1.0      cdn.modrinth.com
Vegas      1.0      no url
"
        );
        let two = [one[1].clone(), plugin("survival", "Vegas", None)];
        assert_eq!(
            table(&two),
            "\
SERVER    NAME   VERSION  SOURCE
hub       Vegas  1.0      no url
survival  Vegas  1.0      no url
"
        );
    }
}
