//! `mcnet server list`, `server add`, `server import`, `server update` and
//! `server remove`.

use mcnet_core::model::Text;
use mcnet_core::ops::server::{
    AddRequest, ImportRequest, RemoveRequest, Summary, UpdateRequest, add, import, list, remove,
    update,
};
use mcnet_core::report::Level;
use mcnet_core::resolve::{JarSource, PaperMcResolver, Resolvers};

use super::{Output, network};
use crate::cli::{GlobalOptions, ServerCommand};
use crate::prompt::TerminalConfirm;
use crate::table::columns;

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
        ServerCommand::Update {
            name,
            runtime,
            replace,
            minecraft,
            loader,
        } => {
            let request = UpdateRequest {
                name: name.clone(),
                runtime: runtime.as_deref().map(JarSource::parse),
                replace: replace.clone(),
                minecraft: minecraft.clone(),
                loader: loader.clone(),
                dry_run: global.dry_run,
            };
            let report = update(&network, &request, &resolvers())?;
            let text = if report.count(Level::Change) == 0 {
                format!("server {name} already has all of that\n")
            } else {
                String::new()
            };
            return Ok(Output::new(report, text));
        }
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
    let mut rows = vec![
        ["NAME", "MINECRAFT", "LOADER", "PLUGINS"]
            .map(str::to_owned)
            .to_vec(),
    ];
    rows.extend(servers.iter().map(|server| {
        vec![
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
    columns(&rows)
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
