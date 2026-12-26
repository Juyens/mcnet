//! `mcnet upload world` and `mcnet world install`: a world as one zip in
//! the bucket.
//!
//! A world is what `world.rules.json` declares: folders inside the one of
//! `level-name`, and other files such as the regions of a plugin. In the zip
//! they are under `world/` and `files/`, so the folder of `level-name` may
//! have another name where the world is installed. Installing replaces each
//! declared path whole, since a mix of two worlds would leave chunks of both.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

use super::bucket::listed;
use super::installed::Installed;
use super::sync::{SyncRequest, can_change};
use super::{Answer, Confirm, Prompt, format_size, plural};
use crate::Error;
use crate::jar::sha256;
use crate::lock;
use crate::model::{Destination, RelPath, ServerName, Sha256, World, WorldName, Worlds};
use crate::network::{Network, check_path, is_reserved, layout, to_os_path, walk};
use crate::plan::Plan;
use crate::progress;
use crate::report::{Code, Item, Report};
use crate::secrets::lookup;
use crate::source::{Kind, Source, Store, obtain_world};

pub use crate::network::WORLD_BACKUPS as BACKUPS;

const PROPERTIES: &str = "server.properties";

/// The folders of the zip.
const IN_WORLD: &str = "world";
const IN_FILES: &str = "files";

#[derive(Debug, Clone)]
pub struct UploadWorldRequest {
    pub world: WorldName,
    /// The only server that declares the world when `None`.
    pub server: Option<ServerName>,
    /// Upload it even when the bucket already has it.
    pub force: bool,
    pub dry_run: bool,
}

#[derive(Debug, Clone)]
pub struct InstallRequest {
    pub world: WorldName,
    /// The only server that declares the world when `None`.
    pub server: Option<ServerName>,
    /// The folder that holds one folder per server, as in a deploy. The
    /// server of the network itself when `None`.
    pub to: Option<PathBuf>,
    /// Check everything, also the zip, while the server may be running.
    pub dry_run: bool,
}

#[derive(Debug, Serialize)]
struct WorldData {
    server: ServerName,
    world: WorldName,
    sha256: Sha256,
    files: usize,
    /// The size of the zip.
    bytes: u64,
    /// Where the replaced world is.
    #[serde(skip_serializing_if = "Option::is_none")]
    backup: Option<String>,
}

/// A declared path: its place in the zip and in a server folder.
struct Place {
    archived: String,
    /// Relative to the server folder.
    rel: String,
}

/// The places of a world in a server folder whose world is `level`.
fn places(world: &World, level: &str) -> Vec<Place> {
    let in_world = world.world.iter().map(|path| Place {
        archived: format!("{IN_WORLD}/{path}"),
        rel: format!("{level}/{path}"),
    });
    let in_files = world.files.iter().map(|path| Place {
        archived: format!("{IN_FILES}/{path}"),
        rel: path.to_string(),
    });
    in_world.chain(in_files).collect()
}

/// The server that declares `name`, and the declaration.
fn find(
    network: &Network,
    name: &WorldName,
    server: Option<&ServerName>,
) -> Result<(ServerName, World), Error> {
    let mut found = Vec::new();
    let mut declared = BTreeSet::new();
    for server in network.select(server)? {
        let rules = network.load_world_rules(&server)?;
        declared.extend(rules.worlds().iter().map(|world| world.name.to_string()));
        if let Some(world) = rules.get(name) {
            found.push((server, world.clone()));
        }
    }
    if found.len() > 1 {
        let servers: Vec<_> = found.iter().map(|(server, _)| server.as_str()).collect();
        return Err(Error::invalid(
            format!(
                "several servers declare world {name}: {}",
                servers.join(", ")
            ),
            "pass --server <name>",
        ));
    }
    found.pop().ok_or_else(|| {
        let file = match server {
            Some(server) => layout::world_rules_file(server),
            None => "manifests/<server>/world.rules.json".to_owned(),
        };
        let help = if declared.is_empty() {
            format!("declare it in {file}")
        } else {
            let declared: Vec<_> = declared.into_iter().collect();
            format!(
                "declare it in {file}, or use one of the declared: {}",
                declared.join(", ")
            )
        };
        Error::invalid(format!("no world {name} is declared"), help)
    })
}

/// The folder of the world in a server folder: `level-name` in its
/// `server.properties`, or the default of Minecraft.
fn level_name(folder: &Path) -> Result<String, Error> {
    let path = folder.join(PROPERTIES);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(Error::io("read", &path, error)),
    };
    let level = lookup(PROPERTIES, &text, "level-name")
        .ok()
        .flatten()
        .filter(|level| !level.is_empty())
        .unwrap_or_else(|| "world".to_owned());
    match level.parse::<RelPath>() {
        Ok(level) => Ok(level.into()),
        Err(error) => Err(Error::invalid(
            format!("cannot use level-name of {}: {error}", path.display()),
            "use a folder inside the server folder",
        )),
    }
}

/// Uploads a world as a zip and records its hash in `worlds.json`.
pub fn upload_world(
    network: &Network,
    store: &dyn Store,
    request: &UploadWorldRequest,
) -> Result<Report, Error> {
    let (server, world) = find(network, &request.world, request.server.as_ref())?;
    // Its files change while it runs, and a copy could be half written.
    lock::ensure_stopped(network, &server)?;
    let mut report = Report::new("upload world").dry_run(request.dry_run);
    let packing = progress::task("Packing", format!("world {}", world.name), None);
    let files = world_files(network, &server, &world)?;
    let zip = pack(network, &files)?;
    drop(packing);
    lock::ensure_stopped(network, &server)?;

    let hash = sha256(&zip);
    let bytes = zip.len() as u64;
    if request.force || !listed(store, Kind::World)?.contains(&hash) {
        if !request.dry_run {
            let uploading = format!("world {} ({})", world.name, format_size(bytes));
            let _uploading = progress::task("Uploading", uploading, None);
            store.put(Kind::World, &hash, &zip)?;
        }
        let shown = format!(
            "world {} of {server} ({}, {} zipped)",
            world.name,
            plural(files.len(), "file"),
            format_size(bytes)
        );
        report.push(
            Item::change(Code::Upload, Kind::World.key(&hash))
                .server(server.clone())
                .message(shown),
        );
    }
    // After the upload, so that it never names a world the bucket lacks.
    // What is no longer declared goes, for prune to delete its zip.
    let rules = network.load_world_rules(&server)?;
    let mut recorded = network.load_worlds(&server)?.worlds().clone();
    recorded.retain(|name, _| rules.get(name).is_some());
    recorded.insert(world.name.clone(), hash.clone());
    let mut plan = Plan::new(network.root());
    plan.write(
        layout::worlds_file(&server),
        Worlds::new(recorded).to_json(),
    )?;
    plan.apply(&mut report)?;
    if !request.dry_run {
        remember(network, &server, &world.name, &hash)?;
    }
    set_data(
        &mut report,
        &WorldData {
            server,
            world: world.name,
            sha256: hash,
            files: files.len(),
            bytes,
            backup: None,
        },
    );
    Ok(report)
}

fn set_data(report: &mut Report, data: &WorldData) {
    report.set_data(data).expect("world data always serializes");
}

/// The files of a world by their name in the zip, with their path relative
/// to the root.
fn world_files(
    network: &Network,
    server: &ServerName,
    world: &World,
) -> Result<BTreeMap<String, String>, Error> {
    let folder = layout::files_dir(server);
    network.check_path(&folder)?;
    let level = level_name(&network.path(&folder))?;
    let rules = network.load_rules(&network.load_server(server)?)?;
    let mut files = BTreeMap::new();
    for place in places(world, &level) {
        let base = format!("{folder}/{}", place.rel);
        network.check_path(&base)?;
        let path = network.path(&base);
        let before = files.len();
        if path.is_file() {
            files.insert(place.archived, base.clone());
        } else {
            let walked = walk(&path)?;
            if let Some(link) = walked.links.first() {
                return Err(Error::invalid(
                    format!("{base}/{link} is a link, which mcnet does not follow"),
                    "replace the link with a real file or folder",
                ));
            }
            for file in walked.files {
                let name = file.rel.rsplit('/').next().unwrap_or_default();
                // The lock belongs to the server that has the world open.
                if name != lock::SESSION_LOCK && !is_reserved(&file.rel) {
                    let archived = format!("{}/{}", place.archived, file.rel);
                    files.insert(archived, format!("{base}/{}", file.rel));
                }
            }
        }
        if files.len() == before {
            return Err(Error::invalid(
                format!("world {} has nothing in {base}", world.name),
                format!("fix its path in {}", layout::world_rules_file(server)),
            ));
        }
    }
    for rel in files.values() {
        let in_server = &rel[folder.len() + 1..];
        // A deploy also writes these, so the two would undo each other.
        if let Some(found) = rules.first_match(in_server)
            && found.rule.to != Destination::Ignore
        {
            return Err(Error::invalid(
                format!(
                    "{rel} already goes to {} by rule {} of {}",
                    found.rule.to.as_str(),
                    found.rule.path.as_str(),
                    found.source.file
                ),
                format!(
                    "leave it out of {}, or send it to ignore",
                    layout::world_rules_file(server)
                ),
            ));
        }
    }
    Ok(files)
}

/// The zip of `files`. The same files always give the same bytes, so an
/// unchanged world is not uploaded twice.
fn pack(network: &Network, files: &BTreeMap<String, String>) -> Result<Vec<u8>, Error> {
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(DateTime::default())
        .unix_permissions(0o644);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, rel) in files {
        let path = network.path(rel);
        let bytes = std::fs::read(&path).map_err(Error::io_with("read", &path))?;
        let large = u32::try_from(bytes.len()).is_err();
        zip.start_file(name.as_str(), options.large_file(large))
            .map_err(std::io::Error::from)
            .and_then(|()| zip.write_all(&bytes))
            .map_err(Error::io_with("pack", &path))?;
    }
    let packed = zip.finish().map_err(|error| {
        Error::invalid(
            format!("cannot pack the world: {error}"),
            "check the files of the world",
        )
    })?;
    Ok(packed.into_inner())
}

/// Remembers which version of a world this machine has.
fn remember(
    network: &Network,
    server: &ServerName,
    world: &WorldName,
    hash: &Sha256,
) -> Result<(), Error> {
    let mut installed = Installed::load(network, server);
    installed.worlds.insert(world.clone(), hash.clone());
    installed.save(network, server)
}

/// Replaces a world of a server in `<to>/<server>/`, or of the network, with
/// the uploaded one. Everything is checked and unpacked before the first
/// change, and a failure puts the previous world back.
pub fn install(
    network: &Network,
    source: &dyn Source,
    request: &InstallRequest,
) -> Result<Report, Error> {
    let (server, world) = find(network, &request.world, request.server.as_ref())?;
    let name = &world.name;
    let recorded = network.load_worlds(&server)?;
    let hash = recorded.worlds().get(name).ok_or_else(|| {
        Error::invalid(
            format!("world {name} of {server} was never uploaded"),
            format!("run mcnet upload world {name} and commit worlds.json"),
        )
    })?;
    let target = match &request.to {
        Some(to) => Target::deployed(to, &server),
        None => Target::network(network, &server)?,
    };
    if !target.folder.is_dir() {
        return Err(Error::invalid(
            format!("there is no server in {}", target.folder.display()),
            "deploy the server first, or check --to",
        ));
    }
    let mut report = Report::new("world install").dry_run(request.dry_run);
    let data = put(&server, &world, hash, &[source], &target, &mut report)?;
    if request.to.is_none() && !request.dry_run {
        remember(network, &server, name, hash)?;
    }
    set_data(&mut report, &data);
    Ok(report)
}

/// A server folder that gets a world, and where its previous one goes.
struct Target {
    folder: PathBuf,
    /// The folder that `backups` is relative to.
    base: PathBuf,
    backups: String,
}

impl Target {
    fn deployed(to: &Path, server: &ServerName) -> Self {
        Self {
            folder: to.join(server.as_str()),
            base: to.to_owned(),
            backups: format!("{BACKUPS}/{server}"),
        }
    }

    fn network(network: &Network, server: &ServerName) -> Result<Self, Error> {
        let files = layout::files_dir(server);
        network.check_path(&files)?;
        Ok(Self {
            folder: network.path(&files),
            base: network.root().to_owned(),
            backups: format!("{files}/{BACKUPS}"),
        })
    }
}

/// Puts the world of `hash` in `target`, which must be stopped unless the
/// report is a dry run.
fn put(
    server: &ServerName,
    world: &World,
    hash: &Sha256,
    sources: &[&dyn Source],
    target: &Target,
    report: &mut Report,
) -> Result<WorldData, Error> {
    let name = &world.name;
    let folder = &target.folder;
    if !report.is_dry_run() {
        check_stopped(server, folder)?;
    }
    let level = level_name(folder)?;
    let places = places(world, &level);
    for place in &places {
        check_path(folder, &place.rel)?;
    }

    let fetching = progress::task("Fetching", format!("world {name}"), None);
    let obtained = obtain_world(sources, hash);
    drop(fetching);
    let Some((zip, from)) = obtained.found else {
        let why = if obtained.problems.is_empty() {
            let names: Vec<_> = sources.iter().map(|source| source.name()).collect();
            match names.as_slice() {
                [] => "there is nowhere to get it from".to_owned(),
                [only] => format!("{only} does not have it"),
                names => format!("none of these has it: {}", names.join(", ")),
            }
        } else {
            obtained.problems.join("; ")
        };
        return Err(Error::invalid(
            format!("cannot get world {name}: {why}"),
            format!(
                "check the MCNET_BUCKET_ variables in the .env, or run mcnet upload world {name} on a machine that has it"
            ),
        ));
    };
    let files = unpack(name, &zip, &places)?;

    let replaced = places
        .iter()
        .any(|place| to_os_path(folder, &place.rel).exists());
    let backup = replaced.then(|| {
        let time = timestamp(SystemTime::now());
        format!("{}/{name}-{time}", target.backups)
    });
    if !report.is_dry_run() {
        let backup = backup.as_ref().map(|rel| to_os_path(&target.base, rel));
        let staging = folder.join(format!(".mcnet-tmp-world-{}", std::process::id()));
        let result = write_all(&staging, &files).and_then(|()| {
            // It may have started while the zip was on its way.
            check_stopped(server, folder)?;
            swap(folder, &staging, backup.as_deref(), &places)
        });
        let _ = std::fs::remove_dir_all(&staging);
        result?;
    }
    if let Some(backup) = &backup {
        report.push(
            Item::change(Code::Move, backup.clone())
                .server(server.clone())
                .message(format!("the previous {name} to {backup}")),
        );
    }
    report.push(
        Item::change(Code::Install, server.to_string())
            .server(server.clone())
            .message(format!(
                "world {name} in {server} from {from} ({})",
                plural(files.len(), "file")
            )),
    );
    Ok(WorldData {
        world: name.clone(),
        sha256: hash.clone(),
        files: files.len(),
        bytes: zip.len() as u64,
        backup,
        server: server.clone(),
    })
}

/// Installs the uploaded worlds a server of the network does not have, and
/// offers the ones that are another version. A world is asked about once per
/// version, because playing in it changes its files and nothing tells that
/// from building.
pub(super) fn update_worlds(
    network: &Network,
    server: &ServerName,
    sources: &[&dyn Source],
    request: &SyncRequest,
    confirm: &dyn Confirm,
    installed: &mut Installed,
    report: &mut Report,
) -> Result<(), Error> {
    let recorded = network.load_worlds(server)?;
    if recorded.worlds().is_empty() {
        return Ok(());
    }
    let rules = network.load_world_rules(server)?;
    let target = Target::network(network, server)?;
    let level = level_name(&target.folder)?;
    let mut checked = false;
    for world in rules.worlds() {
        let Some(hash) = recorded.worlds().get(&world.name) else {
            continue;
        };
        let here = is_here(&target.folder, world, &level);
        let known = installed.worlds.get(&world.name) == Some(hash);
        if here && known {
            continue;
        }
        let same = || {
            let files = world_files(network, server, world)?;
            Ok::<_, Error>(sha256(&pack(network, &files)?) == *hash)
        };
        // One that cannot be read whole is not the uploaded one.
        if here && same().unwrap_or(false) {
            installed.worlds.insert(world.name.clone(), hash.clone());
            continue;
        }
        if !checked {
            if !request.dry_run && !can_change(network, server, request.force, report)? {
                return Ok(());
            }
            checked = true;
        }
        if here && !request.yes {
            let answer = if request.dry_run {
                Answer::CannotAsk
            } else {
                confirm.confirm(&offer(&world.name, &target))
            };
            if answer != Answer::Yes {
                report.push(kept(server, &world.name, answer));
                if answer == Answer::No {
                    installed.worlds.insert(world.name.clone(), hash.clone());
                }
                continue;
            }
        }
        match put(server, world, hash, sources, &target, report) {
            Ok(_) => {
                installed.worlds.insert(world.name.clone(), hash.clone());
            }
            Err(error) => {
                let item = Item::error(Code::Failed, error.to_string()).server(server.clone());
                report.push(match error.help() {
                    Some(help) => item.help(help),
                    None => item,
                });
            }
        }
    }
    if request.dry_run {
        return Ok(());
    }
    installed.save(network, server)
}

/// Whether the server has the world. Only its folders count: a plugin may
/// write the other files before the world exists.
fn is_here(folder: &Path, world: &World, level: &str) -> bool {
    let in_world = world.world.len();
    let places = places(world, level);
    let main = if in_world == 0 {
        &places[..]
    } else {
        &places[..in_world]
    };
    main.iter()
        .any(|place| to_os_path(folder, &place.rel).exists())
}

fn offer(world: &WorldName, target: &Target) -> Prompt {
    Prompt {
        message: format!("replace world {world} with the one of the network"),
        details: vec![
            format!("world {world} here is not the one of the network"),
            format!("it would move to {}/", target.backups),
            "what was built here and not uploaded stays only there".to_owned(),
        ],
    }
}

fn kept(server: &ServerName, world: &WorldName, answer: Answer) -> Item {
    let help = if answer == Answer::No {
        format!(
            "run mcnet world install {world} to take the network's, or mcnet upload world {world} to share this one"
        )
    } else {
        "run mcnet fetch in a terminal to choose, or pass --yes to replace it".to_owned()
    };
    Item::warning(
        Code::FileOutdated,
        format!("world {world} is not the one of the network, so it was kept"),
    )
    .server(server.clone())
    .help(help)
}

fn check_stopped(server: &ServerName, target: &Path) -> Result<(), Error> {
    match lock::running_in(target)? {
        None => Ok(()),
        Some(held) => Err(Error::invalid(
            format!("server {server} is running: {held} is locked"),
            "stop the server first",
        )),
    }
}

/// The files of the zip by their path in the server folder. It must hold
/// something for every place, or installing it would empty one, and nothing
/// out of them.
fn unpack(
    name: &WorldName,
    zip: &[u8],
    places: &[Place],
) -> Result<BTreeMap<String, Vec<u8>>, Error> {
    let wrong = |what: String| {
        Error::invalid(
            format!("the zip of world {name} {what}"),
            format!("run mcnet upload world {name} again"),
        )
    };
    let broken = |error: &dyn std::fmt::Display| wrong(format!("cannot be read: {error}"));
    let mut archive = ZipArchive::new(Cursor::new(zip)).map_err(|error| broken(&error))?;
    let mut files = BTreeMap::new();
    let mut used = vec![false; places.len()];
    for at in 0..archive.len() {
        let mut entry = archive.by_index(at).map_err(|error| broken(&error))?;
        let path = entry.name().map_err(|error| broken(&error))?.into_owned();
        let place = places.iter().enumerate().find_map(|(at, place)| {
            let rest = path.strip_prefix(&place.archived)?;
            (rest.is_empty() || rest.starts_with('/')).then(|| (at, format!("{}{rest}", place.rel)))
        });
        let Some((at, rel)) =
            place.filter(|(_, rel)| rel.parse::<RelPath>().is_ok() && entry.is_file())
        else {
            return Err(wrong(format!("has {path}, which it does not declare")));
        };
        used[at] = true;
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|error| broken(&error))?;
        files.insert(rel, bytes);
    }
    if let Some(at) = used.iter().position(|used| !used) {
        return Err(wrong(format!("has nothing in {}", places[at].archived)));
    }
    Ok(files)
}

fn write_all(folder: &Path, files: &BTreeMap<String, Vec<u8>>) -> Result<(), Error> {
    if folder.exists() {
        std::fs::remove_dir_all(folder).map_err(Error::io_with("delete", folder))?;
    }
    for (rel, bytes) in files {
        let path = to_os_path(folder, rel);
        create_parent(&path)?;
        std::fs::write(&path, bytes).map_err(Error::io_with("write", &path))?;
    }
    Ok(())
}

fn create_parent(path: &Path) -> Result<(), Error> {
    let parent = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(Error::io_with("create", parent))
}

/// Moves each place of `target` to `backup` and the one of `staging` in, or
/// undoes it all.
fn swap(
    target: &Path,
    staging: &Path,
    backup: Option<&Path>,
    places: &[Place],
) -> Result<(), Error> {
    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut step = |from: PathBuf, to: PathBuf| -> Result<(), Error> {
        create_parent(&to)?;
        std::fs::rename(&from, &to).map_err(Error::io_with("move", &from))?;
        done.push((from, to));
        Ok(())
    };
    let mut all = || {
        for place in places {
            let current = to_os_path(target, &place.rel);
            if let Some(backup) = backup
                && current.exists()
            {
                step(current.clone(), to_os_path(backup, &place.rel))?;
            }
            step(to_os_path(staging, &place.rel), current)?;
        }
        Ok(())
    };
    let result = all();
    if result.is_err() {
        for (from, to) in done.iter().rev() {
            if let Err(error) = std::fs::rename(to, from) {
                return Err(Error::invalid(
                    format!(
                        "the install failed and {} could not be put back: {error}",
                        from.display()
                    ),
                    format!("move it by hand from {}", to.display()),
                ));
            }
        }
        // Only the empty folders are left there.
        if let Some(backup) = backup {
            let _ = std::fs::remove_dir_all(backup);
        }
    }
    result
}

/// `20261224-153000`, in UTC.
fn timestamp(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Counting years from March, so that the leap day is the last one.
    let days = days + 719_468;
    let era = days / 146_097;
    let day = days % 146_097;
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    format!(
        "{:04}{month:02}{date:02}-{:02}{:02}{:02}",
        era * 400 + year + next,
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn timestamps() {
        for (seconds, text) in [
            (0, "19700101-000000"),
            (951_782_400, "20000229-000000"),
            (1_797_515_130, "20261217-134530"),
            (1_798_761_599, "20261231-235959"),
        ] {
            assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(seconds)), text);
        }
    }

    #[test]
    fn a_failed_swap_puts_everything_back() {
        let dir = tempfile::tempdir().unwrap();
        let (target, staging, backup) = (
            dir.path().join("server"),
            dir.path().join("staging"),
            dir.path().join("backup"),
        );
        let old = BTreeMap::from([("w/hub/a".to_owned(), b"old".to_vec())]);
        let new = BTreeMap::from([("w/hub/a".to_owned(), b"new".to_vec())]);
        write_all(&target, &old).unwrap();
        write_all(&staging, &new).unwrap();
        // The second place is not in the staging folder.
        let places = ["w/hub", "regions.yml"].map(|rel| Place {
            archived: rel.to_owned(),
            rel: rel.to_owned(),
        });
        assert!(swap(&target, &staging, Some(&backup), &places).is_err());
        assert_eq!(std::fs::read(target.join("w/hub/a")).unwrap(), b"old");
        assert!(!backup.exists());
    }

    #[test]
    fn a_zip_with_other_files_or_without_a_place_is_rejected() {
        let zip = |names: &[&str]| {
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            for name in names {
                zip.start_file(*name, SimpleFileOptions::default()).unwrap();
                zip.write_all(b"x").unwrap();
            }
            zip.finish().unwrap().into_inner()
        };
        let name: WorldName = "hub".parse().unwrap();
        let places =
            [("world/hub", "level/hub"), ("files/r.yml", "r.yml")].map(|(archived, rel)| Place {
                archived: archived.to_owned(),
                rel: rel.to_owned(),
            });
        let files = unpack(&name, &zip(&["world/hub/a", "files/r.yml"]), &places).unwrap();
        assert_eq!(files.keys().collect::<Vec<_>>(), ["level/hub/a", "r.yml"]);
        for (names, message) in [
            (&["world/hub/a"][..], "has nothing in files/r.yml"),
            (&["world/hub/../../x", "files/r.yml"], "does not declare"),
            (&["world/hub2/a", "files/r.yml"], "does not declare"),
            (&["other", "files/r.yml"], "does not declare"),
        ] {
            let error = unpack(&name, &zip(names), &places).unwrap_err().to_string();
            assert!(error.contains(message), "{error}");
        }
        assert!(unpack(&name, b"not a zip", &places).is_err());
    }
}
