//! `mcnet upload`, `fetch` and `world install`.

use mcnet_core::ops::bucket::{FetchRequest, UploadRequest, fetch, upload};
use mcnet_core::ops::world::{InstallRequest, UploadWorldRequest, install, upload_world};
use mcnet_core::report::{Level, Report};
use mcnet_core::source::{Source, UrlSource};

use super::{Output, network, open_bucket, require_bucket};
use crate::cli::{Command, GlobalOptions, UploadTarget, WorldCommand};

pub fn run(command: &Command, global: &GlobalOptions) -> anyhow::Result<Output> {
    let network = network(global)?;
    match command {
        Command::Upload {
            target:
                Some(UploadTarget::World {
                    name,
                    server,
                    force,
                }),
            ..
        } => {
            let (store, _) = require_bucket(&network)?;
            let request = UploadWorldRequest {
                world: name.clone(),
                server: server.clone(),
                force: *force,
                dry_run: global.dry_run,
            };
            let report = upload_world(&network, &store, &request)?;
            Ok(with_nothing(report, "the bucket already has this world\n"))
        }
        Command::Upload { target, options } => {
            let (store, _) = require_bucket(&network)?;
            let (options, all_jars, files) = match target {
                Some(UploadTarget::Plugins { all, options }) => (options, *all, false),
                _ => (options, false, true),
            };
            let request = UploadRequest {
                server: options.servers.server.clone(),
                force: options.force,
                skip: options.skip,
                all_jars,
                files,
                dry_run: global.dry_run,
            };
            let report = upload(&network, &store, &request)?;
            Ok(with_nothing(report, "nothing to upload\n"))
        }
        Command::Fetch { servers, force } => {
            let bucket = open_bucket(&network)?;
            let url = UrlSource::new();
            let mut sources: Vec<&dyn Source> = Vec::new();
            if let Some((store, _)) = &bucket {
                sources.push(store);
            }
            sources.push(&url);
            let request = FetchRequest {
                server: servers.server.clone(),
                force: *force,
                dry_run: global.dry_run,
            };
            let report = fetch(&network, &sources, &request)?;
            Ok(with_nothing(report, "nothing to fetch\n"))
        }
        Command::World(WorldCommand::Install { name, to, server }) => {
            let (store, _) = require_bucket(&network)?;
            let request = InstallRequest {
                world: name.clone(),
                server: server.clone(),
                to: to.clone(),
                dry_run: global.dry_run,
            };
            Ok(Output::report(install(&network, &store, &request)?))
        }
        _ => unreachable!("only transfers come here"),
    }
}

/// Says so on stdout when a command that succeeded had nothing to change.
pub fn with_nothing(report: Report, text: &str) -> Output {
    let stdout = if report.ok() && report.count(Level::Change) == 0 {
        text.to_owned()
    } else {
        String::new()
    };
    Output::new(report, stdout)
}
