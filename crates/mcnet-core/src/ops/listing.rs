//! `mcnet bucket list`: what the bucket holds, with the names the network
//! gives it. The bucket itself only knows hashes.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::bucket::all_pins;
use crate::Error;
use crate::model::{Destination, RelPath, ServerName, Sha256};
use crate::network::{Network, layout};
use crate::report::Report;
use crate::source::{Kind, Object, Store};

#[derive(Debug, Clone, Default)]
pub struct ListRequest {
    /// One server, or every server when `None`.
    pub server: Option<ServerName>,
    /// Only this file or what is inside this folder, relative to `files/`.
    /// The pattern of a rule, such as `models/**`, and a path that starts
    /// with `servers/<server>/files/` are accepted too.
    pub path: Option<String>,
}

/// An object of the bucket under one of its names in the network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// Relative to `files/`, or the name of a world.
    pub path: String,
    /// The servers that have it at this path.
    pub servers: Vec<ServerName>,
    pub sha256: Sha256,
    pub size: u64,
    /// The `bucket` rule that keeps it out of Git; `None` for a jar, a
    /// world, and a file whose rule is gone.
    pub rule: Option<String>,
}

/// An object no server uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unused {
    /// Its key in the bucket.
    pub key: String,
    pub size: u64,
}

/// What the bucket holds of the selected servers and folder.
#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    /// The only server listed, when one was asked for.
    pub server: Option<ServerName>,
    /// The folder or file asked for, relative to `files/`.
    pub path: Option<String>,
    pub jars: Vec<Entry>,
    pub files: Vec<Entry>,
    /// The worlds, by name; empty when a folder was asked for.
    pub worlds: Vec<Entry>,
    /// What `bucket prune` could delete. `None` when only a part of the
    /// network was asked for.
    pub unused: Option<Vec<Unused>>,
}

/// Several entries shown as one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// A rule, a folder with a final `/`, or a file.
    pub name: String,
    pub count: usize,
    pub size: u64,
    pub servers: BTreeSet<ServerName>,
}

impl Listing {
    /// The files by the rule that keeps them out of Git, biggest first.
    pub fn by_rule(&self) -> Vec<Group> {
        group(&self.files, |entry| {
            entry.rule.as_deref().unwrap_or("no bucket rule").to_owned()
        })
    }

    /// The jars and files one level below the folder asked for, biggest
    /// first.
    pub fn by_folder(&self) -> Vec<Group> {
        let start = self.path.as_ref().map_or(0, |path| path.len() + 1);
        group(self.jars.iter().chain(&self.files), |entry| {
            // The path asked for may be a file.
            let Some(rest) = entry.path.get(start..) else {
                return entry.path.clone();
            };
            match rest.split_once('/') {
                Some((folder, _)) => format!("{folder}/"),
                None => rest.to_owned(),
            }
        })
    }
}

/// How much `entries` take in the bucket, which stores equal ones once.
pub fn stored_size<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> u64 {
    let sizes: BTreeMap<_, _> = entries
        .into_iter()
        .map(|entry| (&entry.sha256, entry.size))
        .collect();
    sizes.values().sum()
}

fn group<'a>(
    entries: impl IntoIterator<Item = &'a Entry>,
    name: impl Fn(&Entry) -> String,
) -> Vec<Group> {
    let mut groups: BTreeMap<String, Vec<&Entry>> = BTreeMap::new();
    for entry in entries {
        groups.entry(name(entry)).or_default().push(entry);
    }
    let mut groups: Vec<_> = groups
        .into_iter()
        .map(|(name, entries)| Group {
            name,
            count: entries.len(),
            size: stored_size(entries.iter().copied()),
            servers: entries
                .iter()
                .flat_map(|entry| entry.servers.iter().cloned())
                .collect(),
        })
        .collect();
    groups.sort_by_key(|group| std::cmp::Reverse(group.size));
    groups
}

/// Lists what the store holds. Every server must be readable: one that is
/// not would make its objects look unused.
pub fn list(
    network: &Network,
    store: &dyn Store,
    request: &ListRequest,
) -> Result<(Report, Listing), Error> {
    let (server, path) = target(network, request)?;
    let shown = |of: &ServerName, at: &str| {
        server.as_ref().is_none_or(|server| server == of)
            && path.as_ref().is_none_or(|path| {
                at.strip_prefix(path.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
    };
    let by_hash = |kind| -> Result<BTreeMap<Sha256, Object>, Error> {
        let objects = store.list(kind)?.into_iter();
        Ok(objects
            .map(|object| (object.sha256.clone(), object))
            .collect())
    };
    let listing = crate::progress::task("Listing", "the bucket", None);
    let (stored_jars, stored_files) = (by_hash(Kind::Jar)?, by_hash(Kind::File)?);
    let stored_worlds = by_hash(Kind::World)?;
    drop(listing);

    let mut used = BTreeSet::new();
    let mut jars = Entries::default();
    for pin in all_pins(network)? {
        used.insert((Kind::Jar, pin.pin.sha256.clone()));
        let path = pin.pin.path.as_str();
        if let Some(object) = stored_jars.get(&pin.pin.sha256)
            && shown(&pin.server, path)
        {
            jars.add(path, &pin.server, object, None);
        }
    }
    let mut files = Entries::default();
    let mut worlds = Entries::default();
    for name in network.select(None)? {
        for (world, sha256) in network.load_worlds(&name)?.worlds() {
            used.insert((Kind::World, sha256.clone()));
            if let Some(object) = stored_worlds.get(sha256)
                && path.is_none()
                && server.as_ref().is_none_or(|server| *server == name)
            {
                worlds.add(world.as_str(), &name, object, None);
            }
        }
        let recorded = network.load_bucket_files(&name)?;
        if recorded.files().is_empty() {
            continue;
        }
        let rules = network.load_rules(&network.load_server(&name)?)?;
        for (path, sha256) in recorded.files() {
            used.insert((Kind::File, sha256.clone()));
            let path = path.as_str();
            if let Some(object) = stored_files.get(sha256)
                && shown(&name, path)
            {
                let rule = rules
                    .first_match(path)
                    .filter(|found| found.rule.to == Destination::Bucket)
                    .map(|found| found.rule.path.as_str().to_owned());
                files.add(path, &name, object, rule);
            }
        }
    }
    let stored = [
        (Kind::Jar, stored_jars),
        (Kind::File, stored_files),
        (Kind::World, stored_worlds),
    ];
    let unused = stored
        .into_iter()
        .flat_map(|(kind, objects)| objects.into_values().map(move |object| (kind, object)))
        .filter(|(kind, object)| !used.contains(&(*kind, object.sha256.clone())))
        .map(|(kind, object)| Unused {
            key: kind.key(&object.sha256),
            size: object.size,
        })
        .collect();
    let listing = Listing {
        unused: (server.is_none() && path.is_none()).then_some(unused),
        jars: jars.sorted(),
        files: files.sorted(),
        worlds: worlds.sorted(),
        server,
        path,
    };
    if let Some(path) = &listing.path
        && listing.jars.is_empty()
        && listing.files.is_empty()
    {
        return Err(Error::invalid(
            format!("the bucket has nothing in {path}"),
            "run mcnet bucket list to see its folders; paths are relative to servers/<server>/files/",
        ));
    }
    let mut report = Report::new("bucket list");
    report
        .set_data(&listing)
        .expect("a listing always serializes");
    Ok((report, listing))
}

/// The entries by path and hash, so that servers with the same file share
/// one.
#[derive(Default)]
struct Entries(BTreeMap<(String, Sha256), Entry>);

impl Entries {
    fn add(&mut self, path: &str, server: &ServerName, object: &Object, rule: Option<String>) {
        self.0
            .entry((path.to_owned(), object.sha256.clone()))
            .or_insert_with(|| Entry {
                path: path.to_owned(),
                servers: Vec::new(),
                sha256: object.sha256.clone(),
                size: object.size,
                rule,
            })
            .servers
            .push(server.clone());
    }

    fn sorted(self) -> Vec<Entry> {
        self.0.into_values().collect()
    }
}

/// The server and the path of a request, both `None` for everything.
fn target(
    network: &Network,
    request: &ListRequest,
) -> Result<(Option<ServerName>, Option<String>), Error> {
    let mut server = request.server.clone();
    if server.is_some() {
        network.select(server.as_ref())?;
    }
    let Some(path) = &request.path else {
        return Ok((server, None));
    };
    let mut path = format!("{}/", path.replace('\\', "/").trim_end_matches('/'));
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.to_owned();
    }
    for name in network.select(server.as_ref())? {
        if let Some(rest) = path.strip_prefix(&format!("{}/", layout::files_dir(&name))) {
            path = rest.to_owned();
            server = Some(name);
            break;
        }
    }
    let path = path.trim_end_matches("**/").trim_end_matches('/');
    if path.is_empty() {
        return Ok((server, None));
    }
    let path = path.parse::<RelPath>().map_err(|error| {
        Error::invalid(
            error.to_string(),
            "pass a path relative to servers/<server>/files/",
        )
    })?;
    Ok((server, Some(path.into())))
}
