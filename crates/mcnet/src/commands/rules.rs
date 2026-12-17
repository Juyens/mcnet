//! `mcnet rules sync` and `rules explain`.

use std::fmt::Write as _;

use mcnet_core::ops::rules::{ExplainRequest, Explanation, Reason, SyncRequest, explain, sync};

use super::{Output, network};
use crate::cli::{GlobalOptions, RulesCommand};

pub fn run(command: &RulesCommand, global: &GlobalOptions) -> anyhow::Result<Output> {
    let network = network(global)?;
    match command {
        RulesCommand::Sync { servers } => {
            let request = SyncRequest {
                server: servers.server.clone(),
                dry_run: global.dry_run,
            };
            Ok(Output::report(sync(&network, &request)?))
        }
        RulesCommand::Explain { path, server } => {
            let request = ExplainRequest {
                server: server.clone(),
                path: path.clone(),
            };
            let (report, explanation) = explain(&network, &request)?;
            Ok(Output {
                report,
                stdout: describe(&explanation),
            })
        }
    }
}

fn describe(explanation: &Explanation) -> String {
    let mut text = format!(
        "{}: {}\n",
        explanation.path,
        explanation.destination.as_str()
    );
    let reason = match explanation.reason {
        Reason::Rule => {
            let rule = explanation.rule.as_ref().expect("a rule decides");
            let mut line = format!(
                "rule {} in {} (rule {})",
                rule.path,
                explanation.manifest.as_deref().unwrap_or_default(),
                explanation.position.unwrap_or_default()
            );
            if let Some(note) = &rule.note {
                let _ = write!(line, ", note: {note}");
            }
            line
        }
        Reason::NoRule => "no rule covers it, so Git ignores it".to_owned(),
        Reason::Gitignore => "the generated .gitignore always goes to Git".to_owned(),
        Reason::Jar => "jars are pinned by hash and never go to Git".to_owned(),
        Reason::Env => ".env files never go to Git".to_owned(),
        Reason::Internal => "Git and mcnet keep their own files out of Git".to_owned(),
    };
    let _ = writeln!(text, "  {reason}");
    text
}
