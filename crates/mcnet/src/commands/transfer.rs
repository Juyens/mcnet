//! `mcnet upload` and `fetch`.

use mcnet_core::ops::bucket::{FetchRequest, UploadRequest, fetch, upload};
use mcnet_core::report::{Level, Report};
use mcnet_core::source::{Source, UrlSource};

use super::{Output, network, open_bucket, require_bucket};
use crate::cli::{Command, GlobalOptions};

pub fn run(command: &Command, global: &GlobalOptions) -> anyhow::Result<Output> {
    let network = network(global)?;
    match command {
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
