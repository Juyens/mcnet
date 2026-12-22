//! `mcnet server update`: another server jar, version or loader.

use std::path::Path;

use super::{download, file_name, invalid_server, missing_runtime};
use crate::Error;
use crate::jar::sha256;
use crate::lock;
use crate::model::{Pin, RelPath, Server, ServerName, Text};
use crate::network::{Network, is_jar, layout};
use crate::plan::Plan;
use crate::report::{Code, Item, Report};
use crate::resolve::{JarSource, Resolvers};

/// A start script is short; a bigger file is something else.
const MAX_SCRIPT: u64 = 64 << 10;

#[derive(Debug, Clone)]
pub struct UpdateRequest {
    pub name: ServerName,
    /// The new startup file: a path, or `scheme:spec` for a resolver.
    pub runtime: Option<JarSource>,
    /// The startup file it takes the place of. Only needed when the server
    /// has several.
    pub replace: Option<RelPath>,
    pub minecraft: Option<Text>,
    pub loader: Option<Text>,
    pub dry_run: bool,
}

/// Changes what a server runs. The old startup file is deleted, and its
/// configuration, plugins and worlds stay as they are. Without anything new
/// the report has no changes.
pub fn update(
    network: &Network,
    request: &UpdateRequest,
    resolvers: &Resolvers,
) -> Result<Report, Error> {
    if request.runtime.is_none() && request.minecraft.is_none() && request.loader.is_none() {
        return Err(Error::invalid(
            "nothing to update",
            "pass --runtime, --minecraft or --loader",
        ));
    }
    let name = &request.name;
    let server = network.load_server(name)?;
    if server.is_proxy() && request.minecraft.is_some() {
        return Err(Error::invalid(
            "a proxy has no Minecraft version",
            "leave out --minecraft",
        ));
    }
    lock::ensure_stopped(network, name)?;

    let mut plan = Plan::new(network.root());
    let mut warnings = Vec::new();
    let minecraft = request.minecraft.clone();
    let minecraft = minecraft.or_else(|| server.minecraft().cloned());
    let mut loader = request.loader.clone();
    let mut runtime = server.runtime().to_vec();
    if let Some(source) = &request.runtime {
        let (mut pin, bytes, resolved) = match source {
            JarSource::File(file) => read(file)?,
            JarSource::Resolve { scheme, spec } => {
                download(scheme, spec, minecraft.as_ref(), resolvers)?
            }
        };
        loader = loader.or(resolved);
        let index = replaced(&server, &pin, request.replace.as_ref())?;
        let old = runtime[index].clone();
        // The same bytes keep what is known about them.
        if old.sha256 == pin.sha256 {
            pin.url = pin.url.or_else(|| old.url.clone());
            pin.version = pin.version.or_else(|| old.version.clone());
        }
        replace(network, name, &mut plan, (&old, &pin), bytes)?;
        if old.path != pin.path {
            warnings = still_named(network, name, &old.path, &pin.path)?;
        }
        runtime[index] = pin;
    }
    let loader = loader.or_else(|| server.loader().cloned());

    let updated = server
        .with_runtime(runtime)
        .and_then(|server| server.with_minecraft(minecraft))
        .map_err(|error| invalid_server(&error))?
        .with_loader(loader);
    plan.write(layout::server_file(name), updated.to_json())?;
    let mut report = Report::new("server update").dry_run(request.dry_run);
    plan.apply(&mut report)?;
    report.extend(warnings);
    report
        .set_data(&serde_json::json!({
            "server": name,
            "minecraft": updated.minecraft(),
            "loader": updated.loader(),
            "runtime": updated.runtime(),
        }))
        .expect("a server always serializes");
    Ok(report)
}

fn read(file: &Path) -> Result<(Pin, Vec<u8>, Option<Text>), Error> {
    if !file.is_file() {
        return Err(missing_runtime(file));
    }
    let bytes = std::fs::read(file).map_err(Error::io_with("read", file))?;
    let pin = Pin {
        path: file_name(file)?,
        version: None,
        sha256: sha256(&bytes),
        url: None,
    };
    Ok((pin, bytes, None))
}

/// Which startup file `pin` takes the place of: the one asked for, the one
/// with its name, or the only one.
fn replaced(server: &Server, pin: &Pin, asked: Option<&RelPath>) -> Result<usize, Error> {
    let runtime = server.runtime();
    let position = |path: &RelPath| {
        let same = |other: &Pin| other.path.as_str().eq_ignore_ascii_case(path.as_str());
        runtime.iter().position(same)
    };
    let known = || {
        let names: Vec<_> = runtime.iter().map(|pin| pin.path.as_str()).collect();
        names.join(", ")
    };
    match (asked, runtime) {
        (Some(path), _) => position(path).ok_or_else(|| {
            Error::invalid(
                format!("server {} has no startup file {path}", server.name()),
                format!("it has {}", known()),
            )
        }),
        (None, []) => Err(Error::invalid(
            format!("server {} has no startup file to update", server.name()),
            "add it to runtime in its server.json",
        )),
        (None, [_]) => Ok(0),
        (None, _) => position(&pin.path).ok_or_else(|| {
            Error::invalid(
                format!("server {} has several startup files", server.name()),
                format!("say which one to replace with --replace: {}", known()),
            )
        }),
    }
}

/// Plans the new file in the place of the old one.
fn replace(
    network: &Network,
    name: &ServerName,
    plan: &mut Plan,
    (old, new): (&Pin, &Pin),
    bytes: Vec<u8>,
) -> Result<(), Error> {
    let files = layout::files_dir(name);
    let (old_rel, new_rel) = (
        format!("{files}/{}", old.path),
        format!("{files}/{}", new.path),
    );
    network.check_path(&new_rel)?;
    let renamed = old.path != new.path;
    let case_only = renamed && old_rel.eq_ignore_ascii_case(&new_rel);
    let target = network.path(&new_rel);
    if renamed && !case_only && target.exists() {
        let there = std::fs::read(&target).map_err(Error::io_with("read", &target))?;
        if there != bytes {
            return Err(Error::invalid(
                format!("{new_rel} already exists and is another file"),
                "rename or delete it first",
            ));
        }
    }
    let old_exists = renamed && network.path(&old_rel).is_file();
    // Where names ignore case, the new name is the old file: it goes first,
    // or deleting it would take the new one too.
    if case_only && old_exists {
        plan.remove(old_rel.clone(), None)?;
    }
    plan.copy_bytes(new_rel.clone(), bytes, new_rel)?;
    if !case_only && old_exists {
        plan.remove(old_rel, None)?;
    }
    if old != new {
        let file = layout::server_file(name);
        plan.note(
            Code::Pin,
            file.clone(),
            format!("{} in {file} (was {})", new.path, old.path),
        );
    }
    Ok(())
}

/// A warning for each file next to the jar, such as a start script, that
/// still names the old one.
fn still_named(
    network: &Network,
    name: &ServerName,
    old: &RelPath,
    new: &RelPath,
) -> Result<Vec<Item>, Error> {
    let files = layout::files_dir(name);
    let dir = network.path(&files);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Error::io("read", &dir, error)),
    };
    let mut named = Vec::new();
    for entry in entries {
        let entry = entry.map_err(Error::io_with("read", &dir))?;
        let file = entry.file_name().to_string_lossy().into_owned();
        let small = entry
            .metadata()
            .is_ok_and(|data| data.is_file() && data.len() <= MAX_SCRIPT);
        if !small || is_jar(&file) {
            continue;
        }
        // What is not text names nothing.
        if std::fs::read_to_string(entry.path()).is_ok_and(|text| text.contains(old.as_str())) {
            named.push(file);
        }
    }
    named.sort();
    Ok(named
        .into_iter()
        .map(|file| {
            Item::warning(Code::RuntimeRenamed, format!("it still names {old}"))
                .server(name.clone())
                .path(format!("{files}/{file}"))
                .help(format!("change it to {new}"))
        })
        .collect())
}
