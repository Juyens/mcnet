//! `mcnet rules sync` and `rules explain`.

use serde::Serialize;

use crate::Error;
use crate::gitignore;
use crate::model::{Destination, RelPath, Rule, ServerName};
use crate::network::{Network, Owner, Rules, is_internal, is_jar, layout};
use crate::plan::Plan;
use crate::report::{Code, Item, Report};

#[derive(Debug, Clone)]
pub struct SyncRequest {
    /// One server, or every server when `None`.
    pub server: Option<ServerName>,
    pub dry_run: bool,
}

/// Regenerates the `.gitignore` of each server from its rules.
pub fn sync(network: &Network, request: &SyncRequest) -> Result<Report, Error> {
    let servers = network.select(request.server.as_ref())?;
    let mut plan = Plan::new(network.root());
    for name in &servers {
        let server = network.load_server(name)?;
        let rules = network.load_rules(&server)?;
        plan.write(layout::gitignore(name), gitignore::generate(&rules))?;
    }
    let mut report = Report::new("rules sync").dry_run(request.dry_run);
    plan.apply(&mut report)?;
    report
        .set_data(&serde_json::json!({ "servers": servers }))
        .expect("names always serialize");
    Ok(report)
}

/// A warning when the server's `.gitignore` does not match its rules, for
/// the commands that rely on it without changing it.
pub fn stale_gitignore(network: &Network, server: &ServerName, rules: &Rules) -> Option<Item> {
    let rel = layout::gitignore(server);
    let current = std::fs::read_to_string(network.path(&rel))
        .is_ok_and(|text| gitignore::is_current(&text, rules));
    (!current).then(|| {
        Item::warning(
            Code::GitignoreStale,
            "the .gitignore does not match the rules",
        )
        .server(server.clone())
        .path(rel)
        .help(format!("run mcnet rules sync --server {server}"))
    })
}

#[derive(Debug, Clone)]
pub struct ExplainRequest {
    pub server: ServerName,
    /// A path relative to the server's `files/` folder. A path that starts
    /// with `servers/<server>/files/` is accepted too.
    pub path: String,
}

/// Why a path goes where it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    /// A rule decides it.
    Rule,
    /// No rule matches it, so Git ignores it.
    NoRule,
    /// The `.gitignore` mcnet generates, always in Git.
    Gitignore,
    /// A jar: pinned by hash, never in Git.
    Jar,
    /// A `.env` file, never in Git.
    Env,
    /// Git's own folder or a file mcnet writes for itself.
    Internal,
}

/// The answer of `rules explain`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Explanation {
    pub server: ServerName,
    pub path: String,
    pub destination: Destination,
    pub reason: Reason,
    /// The deciding rule, when a rule decides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<Rule>,
    /// The manifest of the rule, relative to the network root.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<Owner>,
    /// The position of the rule in its manifest, from 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
}

/// Says which rule, from which manifest, decides the destination of a path.
pub fn explain(
    network: &Network,
    request: &ExplainRequest,
) -> Result<(Report, Explanation), Error> {
    let name = &request.server;
    let path = normalize(name, &request.path)?;
    let server = network.load_server(name)?;
    let rules = network.load_rules(&server)?;
    let mut report = Report::new("rules explain");
    if let Some(item) = stale_gitignore(network, name, &rules) {
        report.push(item);
    }

    let lower = path.to_ascii_lowercase();
    let managed = if path == ".gitignore" {
        Some((Destination::Git, Reason::Gitignore))
    } else if is_jar(&path) {
        Some((Destination::Ignore, Reason::Jar))
    } else if lower.split('/').any(|part| part == ".env") {
        Some((Destination::Ignore, Reason::Env))
    } else if lower
        .split('/')
        .any(|part| part == ".git" || is_internal(part))
    {
        Some((Destination::Ignore, Reason::Internal))
    } else {
        None
    };
    let mut explanation = Explanation {
        server: name.clone(),
        path: path.clone(),
        destination: Destination::Ignore,
        reason: Reason::NoRule,
        rule: None,
        manifest: None,
        owner: None,
        position: None,
    };
    if let Some((destination, reason)) = managed {
        explanation.destination = destination;
        explanation.reason = reason;
    } else if let Some(found) = rules.first_match(&path) {
        explanation.destination = found.rule.to;
        explanation.reason = Reason::Rule;
        explanation.rule = Some(found.rule.clone());
        explanation.manifest = Some(found.source.file.clone());
        explanation.owner = Some(found.source.owner.clone());
        explanation.position = Some(found.index + 1);
    } else {
        report.push(
            Item::warning(Code::NoRule, "no rule covers this path, so Git ignores it")
                .server(name.clone())
                .path(format!("{}/{path}", layout::files_dir(name)))
                .help(format!(
                    "add a rule to {} or to the manifest of the plugin that owns it",
                    layout::rules_file(name)
                )),
        );
    }
    report
        .set_data(&explanation)
        .expect("an explanation always serializes");
    Ok((report, explanation))
}

/// Accepts `\` separators, a leading `./` and the `servers/<s>/files/`
/// prefix, and returns the path relative to `files/`.
fn normalize(server: &ServerName, path: &str) -> Result<String, Error> {
    let mut path = path.replace('\\', "/");
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.to_owned();
    }
    let prefix = format!("{}/", layout::files_dir(server));
    if let Some(rest) = path.strip_prefix(&prefix) {
        path = rest.to_owned();
    }
    let path = path.trim_end_matches('/');
    path.parse::<RelPath>().map(String::from).map_err(|error| {
        Error::invalid(
            error.to_string(),
            format!("pass a path relative to {}/", layout::files_dir(server)),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_paths() {
        let server: ServerName = "survival".parse().unwrap();
        for (input, want) in [
            ("config/a.yml", "config/a.yml"),
            ("config\\a.yml", "config/a.yml"),
            ("./config/a.yml", "config/a.yml"),
            ("servers/survival/files/config/a.yml", "config/a.yml"),
            ("world/", "world"),
        ] {
            assert_eq!(normalize(&server, input).unwrap(), want, "{input}");
        }
        for input in ["", "../a", "/abs", "C:/x"] {
            assert!(normalize(&server, input).is_err(), "{input}");
        }
    }
}
