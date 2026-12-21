//! `mcnet server list`, `server add`, `server import` and `server remove`.

use std::fmt::Write as _;

use mcnet_core::model::Text;
use mcnet_core::ops::server::{
    AddRequest, ImportRequest, RemoveRequest, Summary, add, import, list, remove,
};
use mcnet_core::resolve::{JarSource, PaperMcResolver, Resolvers};

use super::{Output, network};
use crate::cli::{GlobalOptions, ServerCommand};
use crate::prompt::TerminalConfirm;

pub fn run(command: &ServerCommand, global: &GlobalOptions) -> anyhow::Result<Output> {
    let network = network(global)?;
    let report = match command {
        ServerCommand::List => {
            let (report, servers) = list(&network)?;
            let text = if servers.is_empty() && report.ok() {
                "no servers yet; create one with mcnet server add\n".to_owned()
            } else {
                table(&servers)
            };
            return Ok(Output::new(report, text));
        }
        ServerCommand::Add {
            name,
            minecraft,
            proxy,
            runtime,
            loader,
            from,
        } => add(
            &network,
            &AddRequest {
                name: name.clone(),
                runtime: runtime.iter().map(|text| JarSource::parse(text)).collect(),
                minecraft: minecraft.clone(),
                proxy: *proxy,
                loader: loader.clone(),
                from: from.clone(),
                dry_run: global.dry_run,
            },
            &resolvers(),
        )?,
        ServerCommand::Import {
            folder,
            runtime,
            name,
            minecraft,
            proxy,
            loader,
        } => import(
            &network,
            &ImportRequest {
                folder: folder.clone(),
                runtime: runtime.clone(),
                name: name.clone(),
                minecraft: minecraft.clone(),
                proxy: *proxy,
                loader: loader.clone(),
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

/// Another address of the PaperMC API, such as a local stub in tests.
const PAPERMC_API: &str = "MCNET_PAPERMC_API";

/// The resolvers of server jars.
fn resolvers() -> Resolvers {
    let papermc = match std::env::var(PAPERMC_API) {
        Ok(api) if !api.is_empty() => PaperMcResolver::with_api(api),
        _ => PaperMcResolver::new(),
    };
    Resolvers::new().with(Box::new(papermc))
}

/// The servers in columns, or nothing without servers.
fn table(servers: &[Summary]) -> String {
    if servers.is_empty() {
        return String::new();
    }
    let or_not_set = |value: &Option<Text>| {
        value
            .as_ref()
            .map_or_else(|| "not set".to_owned(), Text::to_string)
    };
    let mut rows = vec![["NAME", "MINECRAFT", "LOADER", "PLUGINS"].map(str::to_owned)];
    rows.extend(servers.iter().map(|server| {
        [
            server.name.to_string(),
            if server.proxy {
                "proxy".to_owned()
            } else {
                or_not_set(&server.minecraft)
            },
            or_not_set(&server.loader),
            server.plugins.to_string(),
        ]
    }));
    let width = |column: usize| {
        let cells = rows.iter().map(|row| row[column].chars().count());
        cells.max().unwrap_or_default()
    };
    let (names, versions, loaders) = (width(0), width(1), width(2));
    let mut text = String::new();
    for [name, version, loader, plugins] in &rows {
        let _ = writeln!(
            text,
            "{name:<names$}  {version:<versions$}  {loader:<loaders$}  {plugins}"
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_missing_is_not_set() {
        let server = |name: &str, minecraft: Option<&str>, loader: Option<&str>, plugins| Summary {
            name: name.parse().unwrap(),
            minecraft: minecraft.map(|text| text.parse().unwrap()),
            proxy: loader == Some("velocity"),
            loader: loader.map(|text| text.parse().unwrap()),
            plugins,
        };
        let servers = [
            server("proxy", None, Some("velocity"), 3),
            server("survival", Some("26.3"), None, 37),
            server("test", None, None, 0),
        ];
        assert_eq!(
            table(&servers),
            "\
NAME      MINECRAFT  LOADER    PLUGINS
proxy     proxy      velocity  3
survival  26.3       not set   37
test      not set    not set   0
"
        );
        assert_eq!(table(&[]), "");
    }
}
