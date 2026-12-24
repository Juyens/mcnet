//! `mcnet upload` and `fetch`, and `bucket status` and `prune`: jars in the
//! bucket.
//!
//! The bucket keeps every jar as `jars/<sha256>.jar`, every file of a
//! `bucket` rule as `files/<sha256>` and every world as
//! `worlds/<sha256>.zip`, so nothing overwrites a different one. Operations
//! work on a [`Store`] and never know whether it is S3. Worlds are uploaded
//! and installed in [`super::world`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use super::stored::{State, StoredFiles};
use super::{Answer, Confirm, Prompt, format_size, plural};
use crate::Error;
use crate::jar::sha256;
use crate::lock;
use crate::model::{Pin, ServerName, Sha256, WorldName};
use crate::network::{Network, layout};
use crate::ops::rules::stale_gitignore;
use crate::plan::{Plan, write_file};
use crate::progress;
use crate::report::{Code, Item, Report};
use crate::source::{
    Kind, LocalSource, Object, Source, Store, StoreError, obtain_files, obtain_pins, transfer,
};

/// A pinned file of one server.
#[derive(Debug, Clone)]
pub(super) struct ServerPin {
    pub server: ServerName,
    /// Relative to the root.
    rel: String,
    pub pin: Pin,
}

/// The pins of every server in the network. Fails when any server cannot
/// be read, so that an unreadable server never loses its jars.
pub(super) fn all_pins(network: &Network) -> Result<Vec<ServerPin>, Error> {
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

/// The files of the network that should hold each bucket file. Servers that
/// cannot be read are left out: they are only one more place to look.
fn local_files(network: &Network) -> Result<LocalSource, Error> {
    let mut local = LocalSource::new();
    for folder in network.server_folders()? {
        let Ok(name) = folder.parse::<ServerName>() else {
            continue;
        };
        let Ok(record) = network.load_bucket_files(&name) else {
            continue;
        };
        for (path, sha256) in record.files() {
            let rel = format!("{}/{path}", layout::files_dir(&name));
            if network.check_path(&rel).is_ok() {
                local.add(sha256.clone(), network.path(&rel));
            }
        }
    }
    Ok(local)
}

/// The bucket files of the servers that already have a `bucket.json`.
fn recorded_files(
    network: &Network,
    server: Option<&ServerName>,
) -> Result<Vec<StoredFiles>, Error> {
    let mut selected = Vec::new();
    for name in network.select(server)? {
        if network.path(&layout::bucket_file(&name)).exists() {
            let loaded = network.load_server(&name)?;
            let rules = network.load_rules(&loaded)?;
            selected.push(StoredFiles::read(network, &loaded, &rules)?);
        }
    }
    Ok(selected)
}

/// The bucket files of the selected servers, for an upload. A server whose
/// rules cannot be read is left out with a warning, unless it is known to
/// have some.
fn selected_files(
    network: &Network,
    server: Option<&ServerName>,
    report: &mut Report,
) -> Result<Vec<StoredFiles>, Error> {
    let mut selected = Vec::new();
    for name in network.select(server)? {
        let loaded = network.load_server(&name)?;
        match network.load_rules(&loaded) {
            Ok(rules) => selected.push(StoredFiles::read(network, &loaded, &rules)?),
            Err(error) if network.path(&layout::bucket_file(&name)).exists() => return Err(error),
            Err(error) => {
                let item = Item::warning(
                    Code::InvalidFile,
                    format!("bucket rules not applied: {error}"),
                )
                .server(name);
                report.push(match error.help() {
                    Some(help) => item.help(help),
                    None => item,
                });
            }
        }
    }
    Ok(selected)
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
pub struct StatusRequest {
    /// The bucket as the settings name it, for the report.
    pub bucket: String,
    pub endpoint: String,
    pub prefix: Option<String>,
    /// Without writing, so without trying to write and delete.
    pub dry_run: bool,
}

/// What `bucket status` found.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub bucket: String,
    pub endpoint: String,
    pub prefix: Option<String>,
    /// Whether a test object could be stored, and then deleted; `None` when
    /// not tried, as with `--dry-run`.
    pub write: Option<bool>,
    pub delete: Option<bool>,
    /// Objects of mcnet in the bucket, inside the prefix.
    pub objects: usize,
    pub bytes: u64,
    /// Objects no server uses; `None` when a server cannot be read.
    pub unused: Option<usize>,
    /// Files of `bucket.json` and worlds of `worlds.json` the bucket does not
    /// have.
    pub missing: Option<usize>,
}

/// Says whether the bucket can be read, written and cleaned up, what it
/// holds, and whether the network uses it all. Only a bucket that cannot be
/// listed is an error of the command.
pub fn status(
    network: &Network,
    store: &dyn Store,
    request: &StatusRequest,
) -> Result<(Report, Status), Error> {
    let mut report = Report::new("bucket status").dry_run(request.dry_run);
    let listing = progress::task("Listing", format!("bucket {}", request.bucket), None);
    let objects = list_all(store)?;
    drop(listing);
    let (write, delete) = if request.dry_run {
        (None, None)
    } else {
        let (write, delete) = try_write(store, &mut report)?;
        (Some(write), delete)
    };
    let (unused, missing) = match check_use(network, &objects, &mut report) {
        Some((unused, missing)) => (Some(unused), Some(missing)),
        None => (None, None),
    };
    let status = Status {
        bucket: request.bucket.clone(),
        endpoint: request.endpoint.clone(),
        prefix: request.prefix.clone(),
        write,
        delete,
        objects: objects.len(),
        bytes: objects.iter().map(|(_, object)| object.size).sum(),
        unused,
        missing,
    };
    report
        .set_data(&status)
        .expect("a status always serializes");
    Ok((report, status))
}

/// Every object of the store, of every kind.
fn list_all(store: &dyn Store) -> Result<Vec<(Kind, Object)>, Error> {
    let mut all = Vec::new();
    for kind in Kind::ALL {
        all.extend(store.list(kind)?.into_iter().map(|object| (kind, object)));
    }
    Ok(all)
}

/// Reports what the bucket holds for nobody and the bucket files and worlds
/// it lacks. Returns how many objects are unused and how many are missing. A
/// network that cannot be read does not stop the check of the bucket itself.
fn check_use(
    network: &Network,
    objects: &[(Kind, Object)],
    report: &mut Report,
) -> Option<(usize, usize)> {
    let used = match Used::read(network) {
        Ok(used) => used,
        Err(error) => {
            report.push(
                Item::warning(
                    Code::InvalidFile,
                    format!("cannot tell what the network uses: {error}"),
                )
                .help("run mcnet validate"),
            );
            return None;
        }
    };
    let unused: Vec<_> = objects
        .iter()
        .filter(|(kind, object)| !used.contains(*kind, &object.sha256))
        .collect();
    if !unused.is_empty() {
        let size = unused.iter().map(|(_, object)| object.size).sum();
        report.push(
            Item::warning(
                Code::BucketUnused,
                format!(
                    "no server uses {} of the bucket ({})",
                    plural(unused.len(), "file"),
                    format_size(size)
                ),
            )
            .help(
                "see them with mcnet bucket list --verbose, or delete them with mcnet bucket prune",
            ),
        );
    }
    let stored: BTreeSet<_> = objects
        .iter()
        .map(|(kind, object)| (*kind, &object.sha256))
        .collect();
    let mut missing = 0;
    for (hash, (server, rel)) in &used.files {
        if !stored.contains(&(Kind::File, hash)) {
            missing += 1;
            report.push(
                Item::error(Code::FileNotInBucket, "not in the bucket")
                    .server(server.clone())
                    .path(rel.clone())
                    .help("run mcnet upload on a machine that has it"),
            );
        }
    }
    for (hash, (server, world)) in &used.worlds {
        if !stored.contains(&(Kind::World, hash)) {
            missing += 1;
            report.push(
                Item::error(
                    Code::FileNotInBucket,
                    format!("world {world} is not in the bucket"),
                )
                .server(server.clone())
                .path(layout::worlds_file(server))
                .help(format!(
                    "run mcnet upload world {world} on a machine that has it"
                )),
            );
        }
    }
    Some((unused.len(), missing))
}

/// What the servers of a network use of the bucket.
struct Used {
    jars: BTreeSet<Sha256>,
    /// With one of the places where each file goes.
    files: BTreeMap<Sha256, (ServerName, String)>,
    /// With one of the servers and names of each world.
    worlds: BTreeMap<Sha256, (ServerName, WorldName)>,
}

impl Used {
    /// Fails when a server cannot be read: its objects would look unused.
    fn read(network: &Network) -> Result<Self, Error> {
        let pins = all_pins(network)?;
        let jars = pins.into_iter().map(|pin| pin.pin.sha256).collect();
        let mut files = BTreeMap::new();
        let mut worlds = BTreeMap::new();
        for name in network.select(None)? {
            for (path, hash) in network.load_bucket_files(&name)?.files() {
                let rel = format!("{}/{path}", layout::files_dir(&name));
                files.entry(hash.clone()).or_insert((name.clone(), rel));
            }
            for (world, hash) in network.load_worlds(&name)?.worlds() {
                let of = (name.clone(), world.clone());
                worlds.entry(hash.clone()).or_insert(of);
            }
        }
        Ok(Self {
            jars,
            files,
            worlds,
        })
    }

    fn contains(&self, kind: Kind, hash: &Sha256) -> bool {
        match kind {
            Kind::Jar => self.jars.contains(hash),
            Kind::File => self.files.contains_key(hash),
            Kind::World => self.worlds.contains_key(hash),
        }
    }
}

/// Stores a small object that no server pins, reads it back and deletes
/// it. Returns whether it could be written, and whether it could then be
/// deleted, with a warning for what failed. One left behind is for `prune`.
fn try_write(store: &dyn Store, report: &mut Report) -> Result<(bool, Option<bool>), Error> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let bytes = format!("mcnet status {nanos} {}", std::process::id()).into_bytes();
    let pin = Pin {
        path: "status.jar".parse().expect("a valid path"),
        version: None,
        sha256: sha256(&bytes),
        url: None,
    };
    let problem = |what: &str, error: StoreError| {
        let item = Item::warning(
            Code::SourceFailed,
            format!("cannot {what}: {}", error.message),
        );
        match error.help {
            Some(help) => item.help(help),
            None => item,
        }
    };
    if let Err(error) = store.put(Kind::Jar, &pin.sha256, &bytes) {
        report.push(problem("write to the bucket", error));
        return Ok((false, None));
    }
    let read = store.fetch(&pin);
    let deleted = match store.delete(Kind::Jar, &pin.sha256) {
        Ok(()) => true,
        Err(error) => {
            report.push(problem("delete from the bucket", error));
            false
        }
    };
    if read?.as_deref() != Some(&bytes[..]) {
        return Err(Error::invalid(
            "the bucket did not return the test object as written",
            "check that the endpoint and bucket are the right ones",
        ));
    }
    Ok((true, Some(deleted)))
}

/// Each flag of the command is a separate switch.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct UploadRequest {
    /// One server, or every server when `None`.
    pub server: Option<ServerName>,
    /// Upload again what the bucket already has, and take this machine's
    /// copy of the bucket files changed on both sides.
    pub force: bool,
    /// Leave out, with a warning, what cannot be uploaded, such as jars that
    /// are not on this machine, instead of uploading nothing.
    pub skip: bool,
    /// Also the jars pinned with a url, which can be downloaded from there.
    pub all_jars: bool,
    /// Also the files of `bucket` rules, and not only jars.
    pub files: bool,
    pub dry_run: bool,
}

#[derive(Debug, Serialize)]
struct UploadData {
    uploaded: Vec<Sha256>,
    /// Pinned jars and bucket files the bucket already had.
    present: usize,
}

/// Uploads the pinned jars without a url and the bucket files the bucket
/// does not have, and records the hashes of those files in each
/// `bucket.json`.
pub fn upload(
    network: &Network,
    store: &dyn Store,
    request: &UploadRequest,
) -> Result<Report, Error> {
    let mut report = Report::new("upload").dry_run(request.dry_run);
    let pins = selected_pins(network, request.server.as_ref(), &mut report)?;
    // A jar may be on this machine only under another server.
    let local = local_source(network, &all_pins(network).unwrap_or_else(|_| pins.clone()));
    let present = listed(store, Kind::Jar)?;
    let files = if request.files {
        selected_files(network, request.server.as_ref(), &mut report)?
    } else {
        Vec::new()
    };

    let mut seen = BTreeSet::new();
    let mut wanted = Vec::new();
    let mut skipped = false;
    let mut already = 0;
    for pin in &pins {
        if !request.all_jars && pin.pin.url.is_some() {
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
    let mut updates = Vec::new();
    for stored in &files {
        let update = plan_upload(stored, request, &mut report);
        skipped |= update.left_out;
        updates.push(update);
    }
    let mut uploaded = Vec::new();
    if !skipped || request.skip {
        let sent = transfer(Kind::Jar, ("Uploading", "jars"), &wanted, |pin| {
            if request.dry_run {
                return Ok(());
            }
            // Read again, checking the hash once more.
            let bytes = local
                .fetch(&pin.pin)
                .map_err(|error| failed(error.message, error.help))?
                .ok_or_else(|| cannot_upload(network, pin, false))?;
            store
                .put(Kind::Jar, &pin.pin.sha256, &bytes)
                .map_err(|error| failed(error.message, error.help))
        });
        let sent = wanted.iter().zip(sent).map(|(pin, sent)| {
            let change = Item::change(Code::Upload, pin.rel.clone()).server(pin.server.clone());
            (&pin.pin.sha256, change, sent)
        });
        report_sent(sent, &mut uploaded, &mut report);
        // An error now is an upload that stopped halfway.
        if report.ok() {
            already += upload_files(
                network,
                store,
                request,
                &updates,
                &mut uploaded,
                &mut report,
            )?;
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

/// Reports the objects that were uploaded and then, when the upload stopped
/// halfway, the first reason.
fn report_sent<'a>(
    sent: impl Iterator<Item = (&'a Sha256, Item, Option<Result<(), Item>>)>,
    uploaded: &mut Vec<Sha256>,
    report: &mut Report,
) {
    let mut stopped = None;
    for (hash, change, result) in sent {
        match result {
            Some(Ok(())) => {
                uploaded.push(hash.clone());
                report.push(change);
            }
            Some(Err(problem)) => stopped = stopped.or(Some(problem)),
            None => {}
        }
    }
    report.extend(stopped);
}

/// The hashes of every object of one kind.
pub(super) fn listed(store: &dyn Store, kind: Kind) -> Result<BTreeSet<Sha256>, Error> {
    let objects = store.list(kind)?;
    Ok(objects.into_iter().map(|object| object.sha256).collect())
}

/// What an upload does with the bucket files of one server.
struct FilesUpdate<'a> {
    stored: &'a StoredFiles,
    /// The files whose bytes must be in the bucket.
    wanted: Vec<(&'a str, &'a Sha256)>,
    /// The files that stop being part of the network.
    dropped: Vec<&'a str>,
    /// Whether some file cannot be uploaded.
    left_out: bool,
}

fn plan_upload<'a>(
    stored: &'a StoredFiles,
    request: &UploadRequest,
    report: &mut Report,
) -> FilesUpdate<'a> {
    let mut update = FilesUpdate {
        stored,
        wanted: Vec::new(),
        dropped: stored.stale().collect(),
        left_out: false,
    };
    for file in stored.files() {
        let (code, message, help) = match file.state {
            State::Same | State::New | State::Changed => {
                update
                    .wanted
                    .extend(file.local.map(|hash| (file.path, hash)));
                continue;
            }
            State::Conflict | State::Removed if request.force => {
                update
                    .wanted
                    .extend(file.local.map(|hash| (file.path, hash)));
                continue;
            }
            State::Deleted => {
                update.dropped.push(file.path);
                continue;
            }
            // Another machine uploaded it; it only has to be fetched here.
            State::Missing => continue,
            State::Outdated => (
                Code::FileOutdated,
                "the file is older than the network's",
                "run mcnet fetch to get the new one",
            ),
            State::Conflict => (
                Code::FileConflict,
                "the file changed both here and in the network",
                "pass --force to share this one, or delete it and run mcnet fetch to take the network's",
            ),
            State::Removed => (
                Code::FileOutdated,
                "the file is no longer part of the network",
                "delete it, or pass --force to add it again",
            ),
        };
        update.left_out = true;
        let item = if request.skip {
            Item::warning(code, format!("{message}, not uploaded"))
        } else {
            Item::error(code, message)
        };
        report.push(
            item.server(stored.server().clone())
                .path(stored.rel(file.path))
                .help(help),
        );
    }
    update
}

/// Uploads the bucket files and then records them, so that a `bucket.json`
/// never names a file that is not in the bucket. Returns how many were
/// already there.
fn upload_files(
    network: &Network,
    store: &dyn Store,
    request: &UploadRequest,
    updates: &[FilesUpdate<'_>],
    uploaded: &mut Vec<Sha256>,
    report: &mut Report,
) -> Result<usize, Error> {
    let mut already = 0;
    let mut present = if updates.iter().any(|update| !update.wanted.is_empty()) {
        listed(store, Kind::File)?
    } else {
        BTreeSet::new()
    };
    if request.force {
        present.clear();
    }
    let mut to_send = Vec::new();
    for update in updates {
        for (path, hash) in &update.wanted {
            if present.insert((*hash).clone()) {
                to_send.push((update.stored, update.stored.rel(path), *hash));
            } else {
                already += 1;
            }
        }
    }
    let sent = transfer(
        Kind::File,
        ("Uploading", "files"),
        &to_send,
        |(_, rel, hash)| {
            if request.dry_run {
                return Ok(());
            }
            send_file(network, store, rel, hash)
        },
    );
    let sent = to_send.iter().zip(sent).map(|((stored, rel, hash), sent)| {
        let change = Item::change(Code::Upload, rel.clone()).server(stored.server().clone());
        (*hash, change, sent)
    });
    report_sent(sent, uploaded, report);
    if !report.ok() {
        return Ok(already);
    }
    for update in updates {
        let stored = update.stored;
        let wanted = update.wanted.iter().copied();
        let record = layout::bucket_file(stored.server());
        let mut plan = Plan::new(network.root());
        for path in &update.dropped {
            plan.note(Code::Unpin, record.clone(), format!("{path} from {record}"));
        }
        if let Some(files) = stored.updated(wanted.clone(), &update.dropped) {
            plan.write(record, files.to_json())?;
        }
        plan.apply(report)?;
        if !request.dry_run {
            stored.save_synced(network, wanted)?;
        }
    }
    Ok(already)
}

/// Uploads one bucket file, or says why not.
fn send_file(network: &Network, store: &dyn Store, rel: &str, hash: &Sha256) -> Result<(), Item> {
    let bytes = std::fs::read(network.path(rel))
        .map_err(|error| failed(format!("cannot read the file: {error}"), None).path(rel))?;
    if &sha256(&bytes) != hash {
        let help = "close what is writing it and run mcnet upload again";
        return Err(failed(
            "the file changed while uploading".to_owned(),
            Some(help.to_owned()),
        )
        .path(rel));
    }
    store
        .put(Kind::File, hash, &bytes)
        .map_err(|error| failed(error.message, error.help))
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
/// pin, and every bucket file that is missing or out of date, from another
/// copy on this machine or else from `remote`, in order. A bucket file
/// changed on this machine is kept. Nothing is written unless every file
/// can be obtained.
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
    let files = recorded_files(network, request.server.as_ref())?;
    let mut wanted_files = Vec::new();
    for stored in &files {
        for file in stored.files() {
            match (file.state, file.recorded) {
                (State::Missing | State::Deleted | State::Outdated, Some(hash)) => {
                    wanted_files.push((stored, file.path, hash));
                }
                (state, _) => report.extend(kept(stored, file.path, state)),
            }
        }
    }
    if !request.force {
        let servers: BTreeSet<_> = wanted
            .iter()
            .map(|pin| &pin.server)
            .chain(wanted_files.iter().map(|(stored, ..)| stored.server()))
            .collect();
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
    let mut all = obtain_pins(&sources, wanted.iter().map(|pin| &pin.pin));
    let mut jars: BTreeMap<Sha256, (Vec<u8>, String)> = BTreeMap::new();
    let mut writes: Vec<(PathBuf, &ServerPin, Sha256)> = Vec::new();
    let mut missing = false;
    for pin in &wanted {
        let hash = pin.pin.sha256.clone();
        if !jars.contains_key(&hash) {
            let obtained = all.get_mut(&hash).expect("every pin was asked for");
            if let Some(found) = obtained.found.take() {
                for problem in obtained.problems.drain(..) {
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
    let contents = obtain_wanted(network, remote, &wanted_files, &mut report)?;
    let Some(contents) = contents.filter(|_| !missing) else {
        return Ok(report);
    };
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
    put_files(network, &files, &wanted_files, &contents, &mut report)?;
    Ok(report)
}

/// A bucket file to fetch: its server, its path in `files/` and its hash.
type Wanted<'a> = (&'a StoredFiles, &'a str, &'a Sha256);

/// Bytes by hash, with the name of their source.
type Contents<'a> = BTreeMap<&'a Sha256, (Vec<u8>, String)>;

/// Writes the obtained bucket files and remembers them as the ones this
/// machine has in common with the network.
fn put_files(
    network: &Network,
    files: &[StoredFiles],
    wanted: &[Wanted<'_>],
    contents: &Contents<'_>,
    report: &mut Report,
) -> Result<(), Error> {
    let dry_run = report.is_dry_run();
    for (stored, path, hash) in wanted {
        let (bytes, from) = &contents[hash];
        let rel = stored.rel(path);
        if !dry_run {
            write_file(&network.path(&rel), bytes)?;
        }
        report.push(
            Item::change(Code::Fetch, rel.clone())
                .server(stored.server().clone())
                .message(format!("{rel} from {from}")),
        );
    }
    if dry_run {
        return Ok(());
    }
    for stored in files {
        let fetched = wanted
            .iter()
            .filter(|(of, ..)| of.server() == stored.server())
            .map(|(_, path, hash)| (*path, *hash));
        stored.save_synced(network, fetched)?;
    }
    Ok(())
}

/// Obtains each wanted bucket file once, by hash, with its source. `None`
/// when one is missing, with an error item for each.
fn obtain_wanted<'a>(
    network: &Network,
    remote: &[&dyn Source],
    wanted: &[Wanted<'a>],
    report: &mut Report,
) -> Result<Option<Contents<'a>>, Error> {
    let mut contents = BTreeMap::new();
    if wanted.is_empty() {
        return Ok(Some(contents));
    }
    let here = local_files(network)?;
    let mut sources: Vec<&dyn Source> = vec![&here];
    sources.extend_from_slice(remote);
    let mut all = obtain_files(&sources, wanted.iter().map(|(_, _, hash)| *hash));
    let mut complete = true;
    for (stored, path, hash) in wanted {
        if contents.contains_key(hash) {
            continue;
        }
        let place = |item: Item| item.server(stored.server().clone()).path(stored.rel(path));
        let obtained = all.get_mut(*hash).expect("every file was asked for");
        if let Some(found) = obtained.found.take() {
            for problem in obtained.problems.drain(..) {
                report.push(place(Item::warning(Code::SourceFailed, problem)));
            }
            contents.insert(*hash, found);
        } else {
            complete = false;
            report.push(place(cannot_get_file(&obtained.problems)));
        }
    }
    Ok(complete.then_some(contents))
}

/// What `fetch` says about a bucket file it leaves as it is.
fn kept(stored: &StoredFiles, path: &str, state: State) -> Option<Item> {
    let (code, message, help) = match state {
        State::Changed => (
            Code::NotUploaded,
            "the file changed on this machine, so it was kept",
            "run mcnet upload to share it",
        ),
        State::Conflict => (
            Code::FileConflict,
            "the file changed both here and in the network, so it was kept",
            "delete it and run mcnet fetch to take the network's, or run mcnet upload --force to share this one",
        ),
        State::Removed => (
            Code::FileOutdated,
            "the file is no longer part of the network",
            "delete it, or run mcnet upload --force to add it again",
        ),
        _ => return None,
    };
    Some(
        Item::warning(code, message)
            .help(help)
            .server(stored.server().clone())
            .path(stored.rel(path)),
    )
}

/// The error for a bucket file no source has.
pub(super) fn cannot_get_file(problems: &[String]) -> Item {
    let why = if problems.is_empty() {
        String::new()
    } else {
        format!(": {}", problems.join("; "))
    };
    Item::error(Code::FileMissing, format!("cannot get the bucket file{why}")).help(
        "set the MCNET_BUCKET_ variables in the .env, and check that it was uploaded with mcnet upload",
    )
}

#[derive(Debug, Clone)]
pub struct PruneRequest {
    /// Keep what was uploaded more recently than this, which another machine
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

/// Deletes from the store the jars, bucket files and worlds no server uses.
pub fn prune(
    network: &Network,
    store: &dyn Store,
    request: &PruneRequest,
    confirm: &dyn Confirm,
) -> Result<Report, Error> {
    let used = Used::read(network)?;
    if used.jars.is_empty() {
        return Err(Error::invalid(
            "no server of the network pins any jar, so bucket prune would empty the bucket",
            "run it from the network that uses the bucket",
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
    let mut unused = Vec::new();
    let mut young = Vec::new();
    for (kind, object) in list_all(store)? {
        if used.contains(kind, &object.sha256) {
            continue;
        }
        if old_enough(&object) {
            unused.push((kind, object));
        } else {
            young.push((kind, object));
        }
    }
    let bytes = unused.iter().map(|(_, object)| object.size).sum();
    if !unused.is_empty() && !request.dry_run && !request.yes {
        let prompt = Prompt {
            message: format!(
                "delete {} from the bucket ({})",
                plural(unused.len(), noun(&unused)),
                format_size(bytes)
            ),
            details: unused
                .iter()
                .map(|(kind, object)| describe(*kind, object))
                .collect(),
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
    let mut report = Report::new("bucket prune").dry_run(request.dry_run);
    let mut deleted = Vec::new();
    let deleting = progress::task("Deleting", "files", Some(unused.len()));
    for (kind, object) in &unused {
        if !request.dry_run
            && let Err(error) = store.delete(*kind, &object.sha256)
        {
            report.push(failed(error.message, error.help));
            break;
        }
        deleting.add(1);
        deleted.push(object.sha256.clone());
        report.push(
            Item::change(Code::Delete, kind.key(&object.sha256)).message(describe(*kind, object)),
        );
    }
    if !young.is_empty() {
        report.push(Item::info(
            Code::JarYoung,
            format!(
                "{} kept: uploaded less than the minimum age ago",
                plural(young.len(), &format!("unused {}", noun(&young)))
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

/// `jar`, unless some of the objects are not.
fn noun(objects: &[(Kind, Object)]) -> &'static str {
    if objects.iter().all(|(kind, _)| *kind == Kind::Jar) {
        "jar"
    } else {
        "file"
    }
}

fn describe(kind: Kind, object: &Object) -> String {
    format!(
        "{} ({})",
        kind.key(&object.sha256),
        format_size(object.size)
    )
}
