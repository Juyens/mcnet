//! `mcnet check`, `upload`, `fetch` and `prune`: jars in the bucket.
//!
//! The bucket keeps every jar as `jars/<sha256>.jar`, so a jar never
//! overwrites a different one. Operations work on a [`Store`] and never
//! know whether it is S3.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use super::{Answer, Confirm, Prompt, format_size, plural};
use crate::Error;
use crate::jar::sha256;
use crate::lock;
use crate::model::{Pin, ServerName, Sha256};
use crate::network::{Network, layout};
use crate::ops::rules::stale_gitignore;
use crate::plan::write_file;
use crate::report::{Code, Item, Report};
use crate::source::{LocalSource, Object, Source, Store, obtain};

/// A pinned file of one server.
#[derive(Debug, Clone)]
struct ServerPin {
    server: ServerName,
    /// Relative to the root.
    rel: String,
    pin: Pin,
}

/// The pins of every server in the network. Fails when any server cannot
/// be read, so that an unreadable server never loses its jars.
fn all_pins(network: &Network) -> Result<Vec<ServerPin>, Error> {
    let mut pins = Vec::new();
    for folder in network.server_folders()? {
        let name: ServerName = folder.parse().map_err(|error| {
            Error::invalid(
                format!("invalid server folder servers/{folder}/: {error}"),
                "rename the folder or move it out of servers/",
            )
        })?;
        pins.extend(server_pins(network, &name)?);
    }
    Ok(pins)
}

fn server_pins(network: &Network, name: &ServerName) -> Result<Vec<ServerPin>, Error> {
    let server = network.load_server(name)?;
    let files = layout::files_dir(name);
    let mut pins = Vec::new();
    for pin in server.pins() {
        let rel = format!("{files}/{}", pin.path);
        network.check_path(&rel)?;
        pins.push(ServerPin {
            server: name.clone(),
            rel,
            pin,
        });
    }
    Ok(pins)
}

/// The files of the network that should hold each jar.
fn local_source(network: &Network, pins: &[ServerPin]) -> LocalSource {
    let mut local = LocalSource::new();
    for pin in pins {
        local.add(pin.pin.sha256.clone(), network.path(&pin.rel));
    }
    local
}

/// The pins of the selected servers, with the stale `.gitignore` warnings
/// pushed to `report`.
fn selected_pins(
    network: &Network,
    server: Option<&ServerName>,
    report: &mut Report,
) -> Result<Vec<ServerPin>, Error> {
    let mut pins = Vec::new();
    for name in network.select(server)? {
        pins.extend(server_pins(network, &name)?);
        let loaded = network.load_server(&name)?;
        // The warning does not block: broken manifests are for validate.
        if let Ok(rules) = network.load_rules(&loaded)
            && let Some(item) = stale_gitignore(network, &name, &rules)
        {
            report.push(item);
        }
    }
    Ok(pins)
}

#[derive(Debug, Clone)]
pub struct CheckRequest {
    /// Also upload, download and delete a test object.
    pub write: bool,
    pub dry_run: bool,
}

#[derive(Debug, Serialize)]
struct CheckData<'a> {
    bucket: &'a str,
    jars: usize,
    /// Whether writing and deleting worked; `None` when not asked.
    write: Option<bool>,
}

/// Checks that the bucket can be listed and, with `write`, written.
pub fn check(store: &dyn Store, bucket: &str, request: &CheckRequest) -> Result<Report, Error> {
    let mut report = Report::new("check").dry_run(request.dry_run);
    let jars = store.list()?.len();
    let mut write = None;
    if request.write && !request.dry_run {
        test_write(store)?;
        write = Some(true);
    }
    report
        .set_data(&CheckData {
            bucket,
            jars,
            write,
        })
        .expect("check data always serializes");
    Ok(report)
}

/// Stores a small object that no server pins, reads it back and deletes
/// it. A delete that fails leaves it for `prune`.
fn test_write(store: &dyn Store) -> Result<(), Error> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let bytes = format!("mcnet check {nanos} {}", std::process::id()).into_bytes();
    let pin = Pin {
        path: "check.jar".parse().expect("a valid path"),
        version: None,
        sha256: sha256(&bytes),
        url: None,
    };
    store.put(&pin.sha256, &bytes)?;
    let read = store.fetch(&pin);
    store.delete(&pin.sha256)?;
    if read?.as_deref() != Some(&bytes[..]) {
        return Err(Error::invalid(
            "the bucket did not return the test object as written",
            "check that the endpoint and bucket are the right ones",
        ));
    }
    Ok(())
}

/// Each flag of the command is a separate switch.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct UploadRequest {
    /// One server, or every server when `None`.
    pub server: Option<ServerName>,
    /// Upload again the jars the bucket already has.
    pub force: bool,
    /// Leave out, with a warning, jars that are not on this machine,
    /// instead of uploading nothing.
    pub skip: bool,
    /// Only jars pinned without a url, which cannot be downloaded from
    /// anywhere else.
    pub private_only: bool,
    pub dry_run: bool,
}

#[derive(Debug, Serialize)]
struct UploadData {
    uploaded: Vec<Sha256>,
    /// Pinned jars the bucket already had.
    present: usize,
}

/// Uploads the pinned jars the bucket does not have.
pub fn upload(
    network: &Network,
    store: &dyn Store,
    request: &UploadRequest,
) -> Result<Report, Error> {
    let mut report = Report::new("upload").dry_run(request.dry_run);
    let pins = selected_pins(network, request.server.as_ref(), &mut report)?;
    // A jar may be on this machine only under another server.
    let local = local_source(network, &all_pins(network).unwrap_or_else(|_| pins.clone()));
    let present: BTreeSet<Sha256> = store.list()?.into_iter().map(|o| o.sha256).collect();

    let mut seen = BTreeSet::new();
    let mut wanted = Vec::new();
    let mut skipped = false;
    let mut already = 0;
    for pin in &pins {
        if request.private_only && pin.pin.url.is_some() {
            continue;
        }
        if !seen.insert(pin.pin.sha256.clone()) {
            continue;
        }
        if present.contains(&pin.pin.sha256) && !request.force {
            already += 1;
            continue;
        }
        if local.fetch(&pin.pin)?.is_some() {
            wanted.push(pin);
        } else {
            skipped = true;
            report.push(cannot_upload(network, pin, request.skip));
        }
    }
    let mut uploaded = Vec::new();
    if !skipped || request.skip {
        for pin in wanted {
            if !request.dry_run {
                // Read again, one jar at a time, checking the hash once more.
                let Some(bytes) = local.fetch(&pin.pin)? else {
                    report.push(cannot_upload(network, pin, false));
                    break;
                };
                if let Err(error) = store.put(&pin.pin.sha256, &bytes) {
                    report.push(failed(error.message, error.help));
                    break;
                }
            }
            uploaded.push(pin.pin.sha256.clone());
            report.push(Item::change(Code::Upload, pin.rel.clone()).server(pin.server.clone()));
        }
    }
    report
        .set_data(&UploadData {
            uploaded,
            present: already,
        })
        .expect("upload data always serializes");
    Ok(report)
}

fn cannot_upload(network: &Network, pin: &ServerPin, skip: bool) -> Item {
    let (code, message) = if network.path(&pin.rel).is_file() {
        (Code::JarHashMismatch, "the file differs from its pin")
    } else {
        (Code::JarMissing, "the pinned file is not on this machine")
    };
    let item = if skip {
        Item::warning(code, format!("{message}, not uploaded"))
    } else {
        Item::error(code, message).help("run mcnet fetch, or pass --skip to leave it out")
    };
    item.server(pin.server.clone()).path(pin.rel.clone())
}

fn failed(message: String, help: Option<String>) -> Item {
    let item = Item::error(Code::Failed, message);
    match help {
        Some(help) => item.help(help),
        None => item,
    }
}

#[derive(Debug, Clone)]
pub struct FetchRequest {
    /// One server, or every server when `None`.
    pub server: Option<ServerName>,
    /// Write even while a server is running.
    pub force: bool,
    pub dry_run: bool,
}

/// Puts in place every pinned file that is missing or differs from its
/// pin, from another copy on this machine or else from `remote`, in order.
/// Nothing is written unless every file can be obtained.
pub fn fetch(
    network: &Network,
    remote: &[&dyn Source],
    request: &FetchRequest,
) -> Result<Report, Error> {
    let mut report = Report::new("fetch").dry_run(request.dry_run);
    let pins = selected_pins(network, request.server.as_ref(), &mut report)?;
    let local = local_source(network, &all_pins(network).unwrap_or_else(|_| pins.clone()));
    let mut wanted = Vec::new();
    for pin in pins {
        let path = network.path(&pin.rel);
        let in_place = match std::fs::read(&path) {
            Ok(bytes) => sha256(&bytes) == pin.pin.sha256,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(Error::io("read", &path, error)),
        };
        if !in_place {
            wanted.push(pin);
        }
    }
    if !request.force {
        let servers: BTreeSet<_> = wanted.iter().map(|pin| &pin.server).collect();
        for server in servers {
            if let Some(held) = lock::running(network, server)? {
                return Err(Error::invalid(
                    format!("server {server} is running: {held} is locked"),
                    "stop the server first, or pass --force",
                ));
            }
        }
    }

    let mut sources: Vec<&dyn Source> = vec![&local];
    sources.extend_from_slice(remote);
    // Each jar once, even when several servers pin it.
    let mut jars: BTreeMap<Sha256, (Vec<u8>, String)> = BTreeMap::new();
    let mut writes: Vec<(PathBuf, &ServerPin, Sha256)> = Vec::new();
    let mut missing = false;
    for pin in &wanted {
        let hash = pin.pin.sha256.clone();
        if !jars.contains_key(&hash) {
            let obtained = obtain(&sources, &pin.pin);
            if let Some(found) = obtained.found {
                for problem in obtained.problems {
                    report.push(
                        Item::warning(Code::SourceFailed, problem)
                            .server(pin.server.clone())
                            .path(pin.rel.clone()),
                    );
                }
                jars.insert(hash.clone(), found);
            } else {
                missing = true;
                let why = if obtained.problems.is_empty() {
                    String::new()
                } else {
                    format!(": {}", obtained.problems.join("; "))
                };
                report.push(
                    Item::error(Code::JarMissing, format!("cannot get the pinned file{why}"))
                        .server(pin.server.clone())
                        .path(pin.rel.clone())
                        .help("upload it from a machine that has it, or give the pin a url"),
                );
                continue;
            }
        }
        writes.push((network.path(&pin.rel), pin, hash));
    }
    if missing {
        return Ok(report);
    }
    for (path, pin, hash) in writes {
        let (bytes, from) = &jars[&hash];
        if !request.dry_run {
            write_file(&path, bytes)?;
        }
        report.push(
            Item::change(Code::Fetch, pin.rel.clone())
                .server(pin.server.clone())
                .message(format!("{} from {from}", pin.rel)),
        );
    }
    Ok(report)
}

#[derive(Debug, Clone)]
pub struct PruneRequest {
    /// Keep jars uploaded more recently than this, which another machine
    /// may have pinned in a commit not pulled yet.
    pub min_age: Duration,
    /// Delete without asking.
    pub yes: bool,
    pub dry_run: bool,
}

#[derive(Debug, Serialize)]
struct PruneData {
    deleted: Vec<Sha256>,
    bytes: u64,
    /// Unused jars kept because they are younger than the minimum age.
    young: usize,
}

/// Deletes from the store the jars no server pins.
pub fn prune(
    network: &Network,
    store: &dyn Store,
    request: &PruneRequest,
    confirm: &dyn Confirm,
) -> Result<Report, Error> {
    let used: BTreeSet<Sha256> = all_pins(network)?
        .into_iter()
        .map(|pin| pin.pin.sha256)
        .collect();
    if used.is_empty() {
        return Err(Error::invalid(
            "no server of the network pins any jar, so prune would empty the bucket",
            "run prune from the network that uses the bucket",
        ));
    }
    let now = SystemTime::now();
    let old_enough = |object: &Object| {
        request.min_age.is_zero()
            || object.modified.is_some_and(|modified| {
                now.duration_since(modified)
                    .is_ok_and(|age| age >= request.min_age)
            })
    };
    let (unused, young): (Vec<Object>, Vec<Object>) = store
        .list()?
        .into_iter()
        .filter(|object| !used.contains(&object.sha256))
        .partition(old_enough);
    let bytes = unused.iter().map(|object| object.size).sum();
    if !unused.is_empty() && !request.dry_run && !request.yes {
        let prompt = Prompt {
            message: format!(
                "delete {} from the bucket ({})",
                plural(unused.len(), "jar"),
                format_size(bytes)
            ),
            details: unused.iter().map(describe).collect(),
        };
        match confirm.confirm(&prompt) {
            Answer::Yes => {}
            Answer::No => return Err(Error::Cancelled),
            Answer::CannotAsk => {
                return Err(Error::NeedsConfirmation {
                    action: "deleting jars from the bucket".to_owned(),
                });
            }
        }
    }
    let mut report = Report::new("prune").dry_run(request.dry_run);
    let mut deleted = Vec::new();
    for object in &unused {
        if !request.dry_run
            && let Err(error) = store.delete(&object.sha256)
        {
            report.push(failed(error.message, error.help));
            break;
        }
        deleted.push(object.sha256.clone());
        report.push(
            Item::change(Code::Delete, crate::source::jar_key(&object.sha256))
                .message(describe(object)),
        );
    }
    if !young.is_empty() {
        report.push(Item::info(
            Code::JarYoung,
            format!(
                "{} kept: uploaded less than the minimum age ago",
                plural(young.len(), "unused jar")
            ),
        ));
    }
    report
        .set_data(&PruneData {
            deleted,
            bytes,
            young: young.len(),
        })
        .expect("prune data always serializes");
    Ok(report)
}

fn describe(object: &Object) -> String {
    format!(
        "{} ({})",
        crate::source::jar_key(&object.sha256),
        format_size(object.size)
    )
}
