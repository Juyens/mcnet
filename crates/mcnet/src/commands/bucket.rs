//! `mcnet check`, `upload`, `fetch` and `prune`.

use std::time::Duration;

use mcnet_core::ops::bucket::{
    CheckRequest, FetchRequest, PruneRequest, UploadRequest, check, fetch, prune, upload,
};
use mcnet_core::report::{Level, Report};
use mcnet_core::source::{Source, UrlSource};

use super::{Output, network, open_bucket, require_bucket};
use crate::cli::{Command, GlobalOptions};
use crate::prompt::TerminalConfirm;

pub fn run(command: &Command, global: &GlobalOptions) -> anyhow::Result<Output> {
    let network = network(global)?;
    match command {
        Command::Check { write } => {
            let (store, name) = require_bucket(&network)?;
            let request = CheckRequest {
                write: *write,
                dry_run: global.dry_run,
            };
            let report = check(&store, &name, &request)?;
            let access = if *write && !global.dry_run {
                "read, write and delete access ok"
            } else {
                "read access ok"
            };
            Ok(Output::new(report, format!("bucket {name}: {access}\n")))
        }
        Command::Upload {
            servers,
            force,
            skip,
            private_only,
        } => {
            let (store, _) = require_bucket(&network)?;
            let request = UploadRequest {
                server: servers.server.clone(),
                force: *force,
                skip: *skip,
                private_only: *private_only,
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
        Command::Prune { min_age, yes } => {
            let (store, _) = require_bucket(&network)?;
            let request = PruneRequest {
                min_age: Duration::from_hours(u64::from(*min_age) * 24),
                yes: *yes,
                dry_run: global.dry_run,
            };
            let report = prune(&network, &store, &request, &TerminalConfirm::new(global))?;
            Ok(with_nothing(report, "nothing to prune\n"))
        }
        _ => unreachable!("only bucket commands come here"),
    }
}

/// Says so on stdout when a command that succeeded had nothing to change.
fn with_nothing(report: Report, text: &str) -> Output {
    let stdout = if report.ok() && report.count(Level::Change) == 0 {
        text.to_owned()
    } else {
        String::new()
    };
    Output::new(report, stdout)
}
