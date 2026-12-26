//! Brings servers up to date with the network: what `mcnet fetch` does, and
//! `mcnet run` before it starts one.
//!
//! [`fetch`] writes the jars and the bucket files. Here the plugins that left
//! the network go away, or an old version would load next to the new one, and
//! the worlds are installed. What somebody added or built on this machine is
//! never replaced without asking.

use std::collections::BTreeSet;

use super::Confirm;
use super::bucket::{FetchRequest, fetch};
use super::deploy::{OLD, PLUGINS, free_name};
use super::installed::Installed;
use super::world::update_worlds;
use crate::Error;
use crate::jar::sha256_file;
use crate::lock;
use crate::model::{Server, ServerName, Sha256};
use crate::network::{Network, layout};
use crate::report::{Code, Item, Report};
use crate::source::Source;

/// Each choice comes from a separate switch of the command line.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct SyncRequest {
    /// One server, or every server when `None`.
    pub server: Option<ServerName>,
    /// Write jars and files even while a server is running. Worlds wait.
    pub force: bool,
    /// Fail instead of replacing a jar that was changed on this machine.
    pub keep_changed: bool,
    /// Replace the worlds that are out of date without asking.
    pub yes: bool,
    pub dry_run: bool,
}

pub fn sync(
    network: &Network,
    remote: &[&dyn Source],
    request: &SyncRequest,
    confirm: &dyn Confirm,
) -> Result<Report, Error> {
    let names = network.select(request.server.as_ref())?;
    if request.keep_changed {
        let mut report = Report::new("fetch").dry_run(request.dry_run);
        for name in &names {
            report.extend(changed_jars(network, &network.load_server(name)?)?);
        }
        if !report.ok() {
            return Ok(report);
        }
    }
    let mut report = fetch(
        network,
        remote,
        &FetchRequest {
            server: request.server.clone(),
            force: request.force,
            dry_run: request.dry_run,
        },
    )?;
    if !report.ok() {
        return Ok(report);
    }
    for name in &names {
        // Without --server, fetch leaves out a server that cannot be read.
        let Ok(server) = network.load_server(name) else {
            continue;
        };
        let mut installed = Installed::load(network, name);
        retire(network, &server, &mut installed, request, &mut report)?;
        update_worlds(
            network,
            name,
            remote,
            request,
            confirm,
            &mut installed,
            &mut report,
        )?;
    }
    Ok(report)
}

/// Whether work that needs `server` stopped can go on. While it runs, that is
/// an error, or a warning with `--force`.
pub(super) fn can_change(
    network: &Network,
    server: &ServerName,
    force: bool,
    report: &mut Report,
) -> Result<bool, Error> {
    if !force {
        lock::ensure_stopped(network, server)?;
        return Ok(true);
    }
    let Some(held) = lock::running(network, server)? else {
        return Ok(true);
    };
    let message = format!("the old plugins and the worlds were left as they are: {held} is locked");
    report.push(
        Item::warning(Code::Failed, message)
            .server(server.clone())
            .help("stop the server and run mcnet fetch again"),
    );
    Ok(false)
}

/// The pinned jars whose file here is neither the pinned one nor the one of
/// the last fetch: somebody is trying another build.
fn changed_jars(network: &Network, server: &Server) -> Result<Vec<Item>, Error> {
    let installed = Installed::load(network, server.name());
    let mut items = Vec::new();
    for plugin in server.plugins() {
        let rel = format!("{}/{}", layout::files_dir(server.name()), plugin.path);
        let Some(hash) = hash_of(network, &rel)? else {
            continue;
        };
        if hash != plugin.sha256 && installed.jars.get(&plugin.path) != Some(&hash) {
            items.push(
                Item::error(
                    Code::JarHashMismatch,
                    "the jar changed on this machine, so it was not replaced",
                )
                .server(server.name().clone())
                .path(rel)
                .help("run mcnet plugin update to share it, mcnet fetch to take the network's, or pass --allow-missing to start with it"),
            );
        }
    }
    Ok(items)
}

/// Moves to `plugins/.old/` the jars of an earlier fetch that the network no
/// longer pins, and remembers the ones it pins now.
fn retire(
    network: &Network,
    server: &Server,
    installed: &mut Installed,
    request: &SyncRequest,
    report: &mut Report,
) -> Result<(), Error> {
    let name = server.name();
    let files = layout::files_dir(name);
    let mut old = Vec::new();
    for (path, hash) in &installed.jars {
        let pinned = server
            .plugins()
            .iter()
            .any(|plugin| plugin.path.as_str().eq_ignore_ascii_case(path.as_str()));
        if !pinned && hash_of(network, &format!("{files}/{path}"))?.as_ref() == Some(hash) {
            old.push(path.clone());
        }
    }
    if !old.is_empty() && !can_change(network, name, request.force, report)? {
        return Ok(());
    }
    let folder = format!("{files}/{PLUGINS}/{OLD}");
    network.check_path(&folder)?;
    let mut taken = BTreeSet::new();
    for path in old {
        let from = format!("{files}/{path}");
        let jar = path.as_str().rsplit('/').next().unwrap_or(path.as_str());
        let to = format!(
            "{folder}/{}",
            free_name(&network.path(&folder), jar, &mut taken)
        );
        if !request.dry_run {
            let (source, target) = (network.path(&from), network.path(&to));
            std::fs::create_dir_all(network.path(&folder))
                .map_err(Error::io_with("create", &target))?;
            std::fs::rename(&source, &target).map_err(Error::io_with("move", &source))?;
        }
        report.push(
            Item::change(Code::Move, from.clone())
                .server(name.clone())
                .message(format!("{from} to {to}: the network no longer has it")),
        );
    }
    if request.dry_run {
        return Ok(());
    }
    installed.jars = server
        .plugins()
        .iter()
        .map(|plugin| (plugin.path.clone(), plugin.sha256.clone()))
        .collect();
    installed.save(network, name)
}

fn hash_of(network: &Network, rel: &str) -> Result<Option<Sha256>, Error> {
    network.check_path(rel)?;
    let path = network.path(rel);
    match sha256_file(&path) {
        Ok(hash) => Ok(Some(hash)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::io("read", &path, error)),
    }
}
