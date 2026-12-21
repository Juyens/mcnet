//! `mcnet validate`.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use mcnet_core::env::Values;
use mcnet_core::model::ServerName;
use mcnet_core::ops::validate::{Places, ValidateRequest, validate};
use mcnet_core::report::{Level, Report, Topic};
use mcnet_core::source::{Store, UrlSource};

use super::{Output, network, open_bucket};
use crate::cli::{GlobalOptions, ServerSelection, TopicSelection};
use crate::render::plural;

pub fn run(
    servers: &ServerSelection,
    topics: &TopicSelection,
    global: &GlobalOptions,
) -> anyhow::Result<Output> {
    let network = network(global)?;
    let request = ValidateRequest {
        server: servers.server.clone(),
        topics: topics.chosen(),
    };
    // A .env that cannot be read is an item of the report, not the end of
    // the command.
    let store = match Values::load(network.env_file()) {
        Ok(_) => open_bucket(&network)?,
        Err(_) => None,
    };
    let urls = UrlSource::new();
    let places = Places {
        bucket: store.as_ref().map(|(store, _)| store as &dyn Store),
        urls: Some(&urls),
    };
    let report = validate(&network, &request, places)?;
    // Without a question, only where the problems are. --quiet is for those
    // who want the errors and nothing else.
    let brief = request.topics.is_empty() && !global.verbose && !global.quiet;
    let stdout = if global.quiet {
        String::new()
    } else {
        summary(&report, &request.topics, brief, servers.server.as_ref())
    };
    let mut output = Output::new(report, stdout);
    output.brief = brief;
    Ok(output)
}

/// One line per question, with the command that shows its details when they
/// are not on the screen.
fn summary(
    report: &Report,
    chosen: &BTreeSet<Topic>,
    brief: bool,
    server: Option<&ServerName>,
) -> String {
    let count = |topic: Option<Topic>, level| {
        let items = report.items().iter();
        items
            .filter(|item| item.topic == topic && item.level == level)
            .count()
    };
    let result = |topic| {
        let (errors, warnings) = (count(topic, Level::Error), count(topic, Level::Warning));
        let found: Vec<_> = [(errors, "error"), (warnings, "warning")]
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, noun)| plural(count, noun))
            .collect();
        (!found.is_empty()).then(|| found.join(", "))
    };
    let mut lines = Vec::new();
    // Files such as server.json, whose problems are always shown in full.
    if let Some(found) = result(None) {
        lines.push(("Network", found, String::new()));
    }
    for topic in Topic::ALL {
        let found = result(Some(topic));
        if !chosen.is_empty() && !chosen.contains(&topic) && found.is_none() {
            continue;
        }
        let command = match (&found, server) {
            (Some(_), None) if brief => format!("mcnet validate --{}", topic.as_str()),
            (Some(_), Some(server)) if brief => {
                format!("mcnet validate --server {server} --{}", topic.as_str())
            }
            _ => String::new(),
        };
        lines.push((
            title(topic),
            found.unwrap_or_else(|| "ok".to_owned()),
            command,
        ));
    }
    let width = lines
        .iter()
        .map(|(_, found, _)| found.len())
        .max()
        .unwrap_or_default();
    let mut text = String::new();
    for (title, found, command) in lines {
        let line = format!("{title:<7}  {found:<width$}  {command}");
        let _ = writeln!(text, "{}", line.trim_end());
    }
    text
}

fn title(topic: Topic) -> &'static str {
    match topic {
        Topic::Rules => "Rules",
        Topic::Sources => "Sources",
        Topic::Jars => "Jars",
        Topic::Git => "Git",
    }
}

#[cfg(test)]
mod tests {
    use mcnet_core::network::Network;
    use mcnet_core::ops::validate::{Places, ValidateRequest, validate};

    use super::*;

    /// A network whose only problem is its missing root `.gitignore`.
    fn report() -> Report {
        let temp = tempfile::tempdir().unwrap();
        let init = mcnet_core::ops::init::InitRequest {
            folder: temp.path().to_owned(),
            dry_run: false,
        };
        mcnet_core::ops::init::init(&init).unwrap();
        // Without a root .gitignore that keeps jars out.
        std::fs::write(temp.path().join(".gitignore"), "").unwrap();
        let network = Network::open(temp.path()).unwrap();
        let request = ValidateRequest {
            server: None,
            topics: BTreeSet::new(),
        };
        validate(&network, &request, Places::default()).unwrap()
    }

    #[test]
    fn the_summary_says_where_to_look() {
        let none = BTreeSet::new();
        assert_eq!(
            summary(&report(), &none, true, None),
            "Rules    ok\nSources  ok\nJars     ok\nGit      1 error  mcnet validate --git\n"
        );
        let server = "hub".parse().unwrap();
        let text = summary(&report(), &none, true, Some(&server));
        assert!(
            text.ends_with("mcnet validate --server hub --git\n"),
            "{text}"
        );
        // With the details on the screen, the command is not needed.
        let git = BTreeSet::from([Topic::Git]);
        assert_eq!(summary(&report(), &git, false, None), "Git      1 error\n");
    }
}
