//! `mcnet bucket status`, `list` and `prune`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::time::Duration;

use mcnet_core::model::ServerName;
use mcnet_core::ops::bucket::{PruneRequest, Status, StatusRequest, prune, status};
use mcnet_core::ops::format_size;
use mcnet_core::ops::listing::{Entry, Group, ListRequest, Listing, Unused, list, stored_size};

use super::transfer::with_nothing;
use super::{Output, bucket_config, network, require_bucket};
use crate::cli::{BucketCommand, GlobalOptions};
use crate::prompt::TerminalConfirm;

pub fn run(command: &BucketCommand, global: &GlobalOptions) -> anyhow::Result<Output> {
    let network = network(global)?;
    let (store, name) = require_bucket(&network)?;
    match command {
        BucketCommand::List { folder, servers } => {
            let request = ListRequest {
                server: servers.server.clone(),
                path: folder.clone(),
            };
            let (report, listing) = list(&network, &store, &request)?;
            let text = describe(&name, &listing, global.verbose);
            Ok(Output::new(report, text))
        }
        BucketCommand::Status => {
            let config = bucket_config(&network)?;
            let request = StatusRequest {
                bucket: name,
                endpoint: config.endpoint().to_owned(),
                prefix: config.prefix().map(str::to_owned),
                dry_run: global.dry_run,
            };
            let (report, status) = status(&network, &store, &request)?;
            Ok(Output::new(report, show_status(&status)))
        }
        BucketCommand::Prune { min_age, yes } => {
            let request = PruneRequest {
                min_age: Duration::from_hours(u64::from(*min_age) * 24),
                yes: *yes,
                dry_run: global.dry_run,
            };
            let report = prune(&network, &store, &request, &TerminalConfirm::new(global))?;
            Ok(with_nothing(report, "nothing to prune\n"))
        }
    }
}

/// The status for people, one line each.
fn show_status(status: &Status) -> String {
    let answer = |done: Option<bool>| match done {
        Some(true) => "ok",
        Some(false) => "no",
        None => "not tried",
    };
    let count = |count: Option<usize>| match count {
        Some(0) => "none".to_owned(),
        Some(count) => files(count),
        None => "unknown".to_owned(),
    };
    let mut lines = vec![
        ("Bucket", status.bucket.clone()),
        ("Endpoint", status.endpoint.clone()),
    ];
    if let Some(prefix) = &status.prefix {
        lines.push(("Prefix", format!("{prefix}/")));
    }
    lines.extend([
        ("Read", "ok".to_owned()),
        ("Write", answer(status.write).to_owned()),
        ("Delete", answer(status.delete).to_owned()),
        ("Holds", total(status.objects, status.bytes)),
        ("Unused", count(status.unused)),
        ("Missing", count(status.missing)),
    ]);
    let mut text = String::new();
    for (name, value) in lines {
        let _ = writeln!(text, "{name:<9} {value}");
    }
    text
}

/// The listing for people: jars one by one and files by rule, or one level
/// of the folder asked for. With `full`, every file has its line.
fn describe(bucket: &str, listing: &Listing, full: bool) -> String {
    let all = || {
        let jars_and_files = listing.jars.iter().chain(&listing.files);
        jars_and_files.chain(&listing.worlds)
    };
    // Whose each file is only matters when there is more than one server.
    let servers: BTreeSet<_> = all().flat_map(|entry| &entry.servers).collect();
    let several = servers.len() > 1;
    let entries = |entries: &[Entry]| -> Vec<Line> {
        let lines = entries.iter().map(|entry| Line::entry(entry, several));
        lines.collect()
    };
    let groups = |groups: &[Group]| -> Vec<Line> {
        let lines = groups.iter().map(|group| Line::group(group, several));
        lines.collect()
    };
    if let Some(path) = &listing.path {
        let mut text = format!("{path}: {}\n", total(all().count(), stored_size(all())));
        if full {
            table(&mut text, &entries(&listing.jars));
            table(&mut text, &entries(&listing.files));
        } else {
            table(&mut text, &groups(&listing.by_folder()));
        }
        return text;
    }

    let unused = listing.unused.as_deref().unwrap_or_default();
    let unused_size: u64 = unused.iter().map(|object| object.size).sum();
    let size = format_size(stored_size(all()) + unused_size);
    let mut text = match &listing.server {
        Some(server) => format!("bucket {bucket}, server {server}: {size}\n"),
        None => format!("bucket {bucket}: {size}\n"),
    };
    if !listing.jars.is_empty() {
        let total = total(listing.jars.len(), stored_size(&listing.jars));
        let _ = writeln!(text, "\nJars: {total}");
        let mut jars = listing.jars.clone();
        jars.sort_by_key(|jar| std::cmp::Reverse(jar.size));
        table(&mut text, &entries(&jars));
    }
    if !listing.files.is_empty() {
        let total = total(listing.files.len(), stored_size(&listing.files));
        let _ = writeln!(text, "\nFiles of bucket rules: {total}");
        if full {
            table(&mut text, &entries(&listing.files));
        } else {
            table(&mut text, &groups(&listing.by_rule()));
        }
    }
    if !listing.worlds.is_empty() {
        let total = total(listing.worlds.len(), stored_size(&listing.worlds));
        let _ = writeln!(text, "\nWorlds: {total}");
        table(&mut text, &entries(&listing.worlds));
    }
    if !unused.is_empty() {
        let total = total(unused.len(), unused_size);
        let _ = writeln!(text, "\nUnused: {total} (delete with mcnet bucket prune)");
        if full {
            let lines: Vec<_> = unused.iter().map(Line::unused).collect();
            table(&mut text, &lines);
        }
    }
    text
}

fn total(count: usize, size: u64) -> String {
    format!("{}, {}", files(count), format_size(size))
}

fn files(count: usize) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} file{plural}")
}

/// One line of a listing.
struct Line {
    size: String,
    /// Empty when the line is a single file.
    count: String,
    name: String,
    /// Empty when there is only one server.
    servers: String,
}

impl Line {
    fn entry(entry: &Entry, several: bool) -> Self {
        Self {
            size: format_size(entry.size),
            count: String::new(),
            name: entry.path.clone(),
            servers: names(&entry.servers, several),
        }
    }

    fn unused(object: &Unused) -> Self {
        Self {
            size: format_size(object.size),
            count: String::new(),
            name: object.key.clone(),
            servers: String::new(),
        }
    }

    fn group(group: &Group, several: bool) -> Self {
        let single = !group.name.ends_with(['/', '*']) && group.count == 1;
        Self {
            size: format_size(group.size),
            count: if single {
                String::new()
            } else {
                files(group.count)
            },
            name: group.name.clone(),
            servers: names(&group.servers, several),
        }
    }
}

fn names<'a>(servers: impl IntoIterator<Item = &'a ServerName>, several: bool) -> String {
    if !several {
        return String::new();
    }
    let servers: Vec<_> = servers.into_iter().map(ServerName::to_string).collect();
    format!("  ({})", servers.join(", "))
}

/// Writes the lines with their sizes and counts aligned on the right.
fn table(text: &mut String, lines: &[Line]) {
    let width = |of: fn(&Line) -> &String| lines.iter().map(|line| of(line).len()).max();
    let sizes = width(|line| &line.size).unwrap_or_default();
    let counts = width(|line| &line.count).unwrap_or_default();
    for line in lines {
        let _ = write!(text, "  {:>sizes$}", line.size);
        if counts > 0 {
            let _ = write!(text, "  {:>counts$}", line.count);
        }
        let _ = writeln!(text, "  {}{}", line.name, line.servers);
    }
}
