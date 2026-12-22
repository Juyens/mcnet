//! `mcnet server list`, `server add`, `server import`, `server update` and
//! `server remove`.

mod update;

use std::path::{Path, PathBuf};

use serde::Serialize;

pub use update::{UpdateRequest, update};

use super::plugin::resolve;
use super::{Answer, Confirm, Prompt, format_size, plural};
use crate::Error;
use crate::gitignore;
use crate::jar::{read_descriptor, sha256, sha256_file};
use crate::model::{
    FormatError, JarPath, Manifest, Pin, Plugin, PluginName, RelPath, Server, ServerName, Text,
};
use crate::network::{
    Network, Owner, Rules, SERVERS, Source, WalkedFile, describe, is_jar, is_reserved, layout, walk,
};
use crate::plan::Plan;
use crate::report::{Code, Item, Report};
use crate::resolve::{JarSource, Options, ResolveContext, Resolvers};

/// A server of `server list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub name: ServerName,
    pub minecraft: Option<Text>,
    pub proxy: bool,
    pub loader: Option<Text>,
    /// How many plugins it pins.
    pub plugins: usize,
}

/// Lists the servers of the network. One that cannot be read is an error
/// item, and the others are still listed.
pub fn list(network: &Network) -> Result<(Report, Vec<Summary>), Error> {
    let mut report = Report::new("server list");
    let mut servers = Vec::new();
    for folder in network.server_folders()? {
        let loaded = folder
            .parse::<ServerName>()
            .map_err(|error| Error::invalid(error.to_string(), "rename the folder"))
            .and_then(|name| network.load_server(&name));
        match loaded {
            Ok(server) => servers.push(Summary {
                name: server.name().clone(),
                minecraft: server.minecraft().cloned(),
                proxy: server.is_proxy(),
                loader: server.loader().cloned(),
                plugins: server.plugins().len(),
            }),
            Err(error) => {
                let item = Item::error(Code::InvalidFile, describe(&error, network.root()))
                    .path(format!("{SERVERS}/{folder}/"));
                report.push(match error.help() {
                    Some(help) => item.help(help),
                    None => item,
                });
            }
        }
    }
    report
        .set_data(&serde_json::json!({ "servers": servers }))
        .expect("servers always serialize");
    Ok((report, servers))
}

#[derive(Debug, Clone)]
pub struct AddRequest {
    pub name: ServerName,
    /// Files the server needs to start, such as the server jar: a path, or
    /// `scheme:spec` for a resolver.
    pub runtime: Vec<JarSource>,
    /// Can only be left out for a proxy, or when `from` has one.
    pub minecraft: Option<Text>,
    /// Whether to create a proxy instead of a Minecraft server.
    pub proxy: bool,
    /// When missing, the one a resolver gives with the runtime, or else that
    /// of `from`.
    pub loader: Option<Text>,
    /// A server to copy, except its `ignore` files and its runtime.
    pub from: Option<ServerName>,
    pub dry_run: bool,
}

/// Creates a server: `server.json` with the runtime pinned, `files/` with
/// the runtime files, an empty `server.rules.json` and the `.gitignore`.
/// With `from`, the other server's plugins, manifests and `git` files come
/// along.
pub fn add(
    network: &Network,
    request: &AddRequest,
    resolvers: &Resolvers,
) -> Result<Report, Error> {
    let name = &request.name;
    ensure_new(network, name)?;
    let other = request
        .from
        .as_ref()
        .map(|from| network.load_server(from))
        .transpose()?;
    let platform = Platform::of(request.minecraft.as_ref(), request.proxy, other.as_ref())?;
    let files = layout::files_dir(name);
    let mut plan = Plan::new(network.root());

    let mut runtime = Vec::new();
    let mut resolved_loader = None;
    for source in &request.runtime {
        let pin = match source {
            JarSource::File(file) => {
                let pin = pin_file(file, file_name(file)?)?;
                plan.copy(file, format!("{files}/{}", pin.path))?;
                pin
            }
            JarSource::Resolve { scheme, spec } => {
                let minecraft = platform.minecraft.as_ref();
                let (pin, bytes, loader) = download(scheme, spec, minecraft, resolvers)?;
                resolved_loader = resolved_loader.or(loader);
                let rel = format!("{files}/{}", pin.path);
                plan.copy_bytes(rel.clone(), bytes, format!("{rel} from {source}"))?;
                pin
            }
        };
        runtime.push(pin);
    }

    let mut plugins = Vec::new();
    let mut sources = Vec::new();
    let mut warnings = Vec::new();
    if let Some(other) = &other {
        sources = copy_from(network, &mut plan, name, other, &mut warnings)?;
        plugins = other.plugins().to_vec();
    } else {
        sources.push(write_empty_manifest(&mut plan, name, Owner::Server)?);
    }

    let loader = request
        .loader
        .clone()
        .or(resolved_loader)
        .or_else(|| other.as_ref()?.loader().cloned());
    let server = Server::new(name.clone(), platform.minecraft, runtime, plugins)
        .and_then(|server| server.with_proxy(platform.proxy))
        .map_err(|error| invalid_server(&error))?
        .with_loader(loader);
    note_pins(&mut plan, &server);
    plan.write(layout::server_file(name), server.to_json())?;
    plan.write(
        layout::gitignore(name),
        gitignore::generate(&Rules::new(sources)),
    )?;

    let mut report = Report::new("server add").dry_run(request.dry_run);
    plan.apply(&mut report)?;
    for warning in warnings {
        report.push(warning);
    }
    Ok(report)
}

/// Downloads a startup file with the resolver of `scheme`: its pin, its
/// bytes and the loader it is.
fn download(
    scheme: &str,
    spec: &str,
    minecraft: Option<&Text>,
    resolvers: &Resolvers,
) -> Result<(Pin, Vec<u8>, Option<Text>), Error> {
    let context = ResolveContext {
        minecraft: minecraft.cloned(),
        loader: None,
    };
    let jar = resolve(scheme, spec, &Options::new(), &context, resolvers)?;
    let pin = Pin {
        path: file_name(Path::new(&jar.file_name))?,
        version: jar.version,
        sha256: sha256(&jar.bytes),
        url: jar.url,
    };
    Ok((pin, jar.bytes, jar.loader))
}

/// What a new server is: one with a Minecraft version, or a proxy.
struct Platform {
    minecraft: Option<Text>,
    proxy: bool,
}

impl Platform {
    /// What was asked for, or else what `other`, the server it copies, is.
    fn of(minecraft: Option<&Text>, proxy: bool, other: Option<&Server>) -> Result<Self, Error> {
        let (minecraft, proxy) = match (minecraft, proxy, other) {
            (Some(_), true, _) => {
                return Err(Error::invalid(
                    "a proxy has no Minecraft version",
                    "pass --proxy or --minecraft, not both",
                ));
            }
            (None, false, Some(other)) => (other.minecraft().cloned(), other.is_proxy()),
            (minecraft, proxy, _) => (minecraft.cloned(), proxy),
        };
        if minecraft.is_none() && !proxy {
            return Err(Error::invalid(
                match other {
                    Some(other) => {
                        format!("server {} does not say its Minecraft version", other.name())
                    }
                    None => "the Minecraft version is missing".to_owned(),
                },
                "pass --minecraft <version>, such as --minecraft 26.3, or --proxy for a proxy",
            ));
        }
        Ok(Self { minecraft, proxy })
    }
}

/// Plans the copy of `other`'s `git` files, pinned plugin jars and
/// manifests into server `name`, and returns the copied manifests.
fn copy_from(
    network: &Network,
    plan: &mut Plan,
    name: &ServerName,
    other: &Server,
    warnings: &mut Vec<Item>,
) -> Result<Vec<Source>, Error> {
    let from = other.name();
    let files = layout::files_dir(name);
    let rules = network.load_rules(other)?;
    let other_files = layout::files_dir(from);
    let walked = walk(&network.path(&other_files))?;
    let git_files: Vec<String> = walked
        .files
        .into_iter()
        .map(|file| file.rel)
        .filter(|rel| {
            !is_reserved(rel)
                && rules
                    .first_match(rel)
                    .is_some_and(|found| found.rule.to == crate::model::Destination::Git)
        })
        .collect();
    let message = format!(
        "{} from {other_files}/ into {files}/",
        plural(git_files.len(), "file")
    );
    plan.copy_tree(
        &network.path(&other_files),
        files.clone(),
        git_files,
        message,
    )?;
    for plugin in other.plugins() {
        let source = format!("{other_files}/{}", plugin.path);
        network.check_path(&source)?;
        let path = network.path(&source);
        if !path.is_file() {
            warnings.push(
                Item::warning(
                    Code::JarMissing,
                    "pinned jar not copied, it is not on this machine",
                )
                .server(name.clone())
                .path(source)
                .help(format!(
                    "get it into servers/{name}/files/{} before running the server",
                    plugin.path
                )),
            );
        } else if sha256_file(&path).map_err(Error::io_with("read", &path))? == plugin.sha256 {
            plan.copy(&path, format!("{files}/{}", plugin.path))?;
        } else {
            return Err(Error::invalid(
                format!("{source} does not match its pin"),
                format!("put the pinned jar back in {source}, or pin this one in server {from}"),
            ));
        }
    }
    // The hashes are enough: mcnet fetch copies the files on this machine.
    let bucket = layout::bucket_file(from);
    network.check_path(&bucket)?;
    if network.path(&bucket).is_file() {
        plan.copy(&network.path(&bucket), layout::bucket_file(name))?;
    }
    let mut sources = Vec::new();
    for source in rules.sources() {
        let owner = source.owner.clone();
        let file = owner.manifest(name);
        plan.copy(&network.path(&source.file), file.clone())?;
        sources.push(Source {
            owner,
            file,
            manifest: source.manifest.clone(),
        });
    }
    Ok(sources)
}

#[derive(Debug, Clone)]
pub struct ImportRequest {
    /// The folder of an existing server.
    pub folder: PathBuf,
    /// Files inside `folder` the server needs to start.
    pub runtime: Vec<PathBuf>,
    /// The server name; the folder name when missing.
    pub name: Option<ServerName>,
    /// Can only be left out for a proxy.
    pub minecraft: Option<Text>,
    pub proxy: bool,
    pub loader: Option<Text>,
    pub dry_run: bool,
}

/// Adopts an existing server: copies its folder into `files/`, pins the
/// runtime and every jar in `plugins/`, and creates empty manifests.
pub fn import(network: &Network, request: &ImportRequest) -> Result<Report, Error> {
    let platform = Platform::of(request.minecraft.as_ref(), request.proxy, None)?;
    let folder =
        std::path::absolute(&request.folder).map_err(Error::io_with("resolve", &request.folder))?;
    if !folder.is_dir() {
        return Err(Error::invalid(
            format!("{} is not a folder", folder.display()),
            "pass the folder of the server to import",
        ));
    }
    let name = match &request.name {
        Some(name) => name.clone(),
        None => folder
            .file_name()
            .map_or_default(|name| name.to_string_lossy().into_owned())
            .parse()
            .map_err(|error| Error::invalid(format!("{error}"), "pass --name <name>"))?,
    };
    ensure_new(network, &name)?;
    check_not_nested(network, &folder)?;

    let walked = walk(&folder)?;
    if let Some(link) = walked.links.first() {
        return Err(Error::invalid(
            format!("cannot import {}: {link} is a link", folder.display()),
            "replace links with real files or folders, then import again",
        ));
    }
    let copied: Vec<_> = walked
        .files
        .iter()
        .filter(|file| {
            file.rel != ".gitignore" && !file.rel.split('/').any(crate::network::is_internal)
        })
        .collect();

    let mut runtime = Vec::new();
    for file in &request.runtime {
        let (path, rel) = inside(&folder, file)?;
        runtime.push(pin_file(&path, rel)?);
    }

    let plugins = identify_plugins(&folder, &copied, platform.proxy)?;

    let server = Server::new(name.clone(), platform.minecraft, runtime, plugins)
        .and_then(|server| server.with_proxy(platform.proxy))
        .map_err(|error| invalid_server(&error))?
        .with_loader(request.loader.clone());
    let files = layout::files_dir(&name);
    let mut plan = Plan::new(network.root());
    let size: u64 = copied.iter().map(|file| file.size).sum();
    let message = format!(
        "{} ({}) from {} into {files}/",
        plural(copied.len(), "file"),
        format_size(size),
        folder.display()
    );
    let count = copied.len();
    plan.copy_tree(
        &folder,
        files,
        copied.into_iter().map(|file| file.rel.clone()).collect(),
        message,
    )?;
    note_pins(&mut plan, &server);
    plan.write(layout::server_file(&name), server.to_json())?;
    let sources = Owner::all(&server)
        .into_iter()
        .map(|owner| write_empty_manifest(&mut plan, &name, owner))
        .collect::<Result<Vec<_>, _>>()?;
    plan.write(
        layout::gitignore(&name),
        gitignore::generate(&Rules::new(sources)),
    )?;

    let mut report = Report::new("server import").dry_run(request.dry_run);
    plan.apply(&mut report)?;
    report
        .set_data(&serde_json::json!({
            "server": name,
            "files": count,
            "plugins": server.plugins().len(),
        }))
        .expect("plain values always serialize");
    Ok(report)
}

#[derive(Debug, Clone)]
pub struct RemoveRequest {
    pub name: ServerName,
    /// Skip the confirmation.
    pub yes: bool,
    pub dry_run: bool,
}

/// Deletes the server's folder and its manifests, data included, after
/// confirmation.
pub fn remove(
    network: &Network,
    request: &RemoveRequest,
    confirm: &dyn Confirm,
) -> Result<Report, Error> {
    let name = &request.name;
    let mut plan = Plan::new(network.root());
    let mut details = Vec::new();
    for rel in [layout::server_dir(name), layout::manifests_dir(name)] {
        network.check_path(&rel)?;
        let path = network.path(&rel);
        if !path.exists() {
            continue;
        }
        let walked = walk(&path)?;
        let detail = format!(
            "{rel}/ ({}, {})",
            plural(walked.files.len(), "file"),
            format_size(walked.total_size())
        );
        plan.remove(rel, Some(detail.clone()))?;
        details.push(detail);
    }
    if details.is_empty() {
        return Err(Error::invalid(
            format!("there is no server {name}"),
            "check the name; the servers are the folders in servers/",
        ));
    }
    crate::lock::ensure_stopped(network, name)?;
    if !request.dry_run && !request.yes {
        let prompt = Prompt {
            message: format!("delete server {name} and all its files"),
            details,
        };
        match confirm.confirm(&prompt) {
            Answer::Yes => {}
            Answer::No => return Err(Error::Cancelled),
            Answer::CannotAsk => {
                return Err(Error::NeedsConfirmation {
                    action: format!("deleting server {name}"),
                });
            }
        }
    }
    let mut report = Report::new("server remove").dry_run(request.dry_run);
    plan.apply(&mut report)?;
    Ok(report)
}

fn ensure_new(network: &Network, name: &ServerName) -> Result<(), Error> {
    for rel in [layout::server_dir(name), layout::manifests_dir(name)] {
        network.check_path(&rel)?;
        if std::fs::symlink_metadata(network.path(&rel)).is_ok() {
            return Err(Error::invalid(
                format!("{rel} already exists"),
                format!(
                    "choose another name, or remove the server with mcnet server remove {name}"
                ),
            ));
        }
    }
    Ok(())
}

/// Refuses a folder that holds the network or that is already part of it.
fn check_not_nested(network: &Network, folder: &Path) -> Result<(), Error> {
    let canonical = |path: &Path| path.canonicalize().map_err(Error::io_with("resolve", path));
    let folder = canonical(folder)?;
    let root = canonical(network.root())?;
    let inside = [crate::network::SERVERS, crate::network::MANIFESTS]
        .iter()
        .any(|dir| folder.starts_with(root.join(dir)));
    if root.starts_with(&folder) || inside {
        return Err(Error::invalid(
            format!(
                "cannot import {}: it overlaps the network",
                folder.display()
            ),
            "import a server folder that is outside servers/ and manifests/ and does not hold the network",
        ));
    }
    Ok(())
}

/// The path of a runtime file and its path relative to `folder`. A
/// relative `file` is looked up in `folder` first.
fn inside(folder: &Path, file: &Path) -> Result<(PathBuf, RelPath), Error> {
    let in_folder = folder.join(file);
    let path = if file.is_relative() && in_folder.is_file() {
        in_folder
    } else {
        std::path::absolute(file).map_err(Error::io_with("resolve", file))?
    };
    let outside = || {
        Error::invalid(
            format!(
                "runtime file {} is not inside {}",
                file.display(),
                folder.display()
            ),
            "pass runtime files that are part of the imported folder",
        )
    };
    let canonical_folder = folder
        .canonicalize()
        .map_err(Error::io_with("resolve", folder))?;
    let canonical = path.canonicalize().map_err(|_| missing_runtime(file))?;
    let rel = canonical
        .strip_prefix(&canonical_folder)
        .map_err(|_| outside())?;
    let rel: Vec<String> = rel
        .iter()
        .map(|part| part.to_string_lossy().into_owned())
        .collect();
    let rel = rel
        .join("/")
        .parse()
        .map_err(|error| Error::invalid(format!("{error}"), "rename the file"))?;
    Ok((path, rel))
}

fn file_name(file: &Path) -> Result<RelPath, Error> {
    let name = file
        .file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned());
    name.parse()
        .map_err(|error| Error::invalid(format!("{error}"), "rename the file"))
}

fn missing_runtime(file: &Path) -> Error {
    Error::invalid(
        format!("runtime file {} not found", file.display()),
        "pass the path of an existing file to --runtime",
    )
}

/// Pins the file at `path` as `rel`.
fn pin_file(path: &Path, rel: RelPath) -> Result<Pin, Error> {
    if !path.is_file() {
        return Err(missing_runtime(path));
    }
    Ok(Pin {
        path: rel,
        version: None,
        sha256: sha256_file(path).map_err(Error::io_with("read", path))?,
        url: None,
    })
}

/// Reads a jar's descriptor into a plugin pin, or says why it cannot.
fn identify(rel: &str, bytes: &[u8], proxy: bool) -> Result<Plugin, String> {
    let descriptor = read_descriptor(bytes, proxy, |_| false)
        .map_err(|error| error.to_string())?
        .ok_or("no plugin.yml, paper-plugin.yml or velocity-plugin.json")?;
    let name: PluginName = descriptor
        .name
        .parse()
        .map_err(|error| format!("{error}"))?;
    Ok(Plugin {
        name,
        path: rel.parse::<JarPath>().map_err(|error| format!("{error}"))?,
        version: descriptor
            .version
            .parse()
            .map_err(|error| format!("{error}"))?,
        sha256: sha256(bytes),
        url: None,
    })
}

/// Pins every jar directly in `plugins/` from its descriptor; refuses the
/// import when any of them cannot be identified.
fn identify_plugins(
    folder: &Path,
    files: &[&WalkedFile],
    proxy: bool,
) -> Result<Vec<Plugin>, Error> {
    let mut plugins = Vec::new();
    let mut unknown = Vec::new();
    for file in files {
        let Some(jar) = file.rel.strip_prefix("plugins/") else {
            continue;
        };
        if jar.contains('/') || !is_jar(jar) {
            continue;
        }
        let path = crate::network::to_os_path(folder, &file.rel);
        let bytes = std::fs::read(&path).map_err(Error::io_with("read", &path))?;
        match identify(&file.rel, &bytes, proxy) {
            Ok(plugin) => plugins.push(plugin),
            Err(reason) => unknown.push(format!("{jar} ({reason})")),
        }
    }
    if !unknown.is_empty() {
        return Err(Error::invalid(
            format!(
                "cannot identify {} in plugins/: {}",
                plural(unknown.len(), "jar"),
                unknown.join(", ")
            ),
            "move them out of plugins/ before importing, and add them later with mcnet plugin add",
        ));
    }
    Ok(plugins)
}

/// Plans an empty manifest for `owner` in server `name`.
fn write_empty_manifest(plan: &mut Plan, name: &ServerName, owner: Owner) -> Result<Source, Error> {
    let schema_ref = match owner {
        Owner::Server => Manifest::SERVER_SCHEMA_REF,
        Owner::Plugin(_) => Manifest::PLUGIN_SCHEMA_REF,
    };
    let manifest = empty_manifest(schema_ref);
    let file = owner.manifest(name);
    let message = format!("{file} (no rules yet)");
    plan.write_with_message(file.clone(), manifest.to_json(), message)?;
    Ok(Source {
        owner,
        file,
        manifest,
    })
}

fn note_pins(plan: &mut Plan, server: &Server) {
    let file = layout::server_file(server.name());
    for pin in server.runtime() {
        plan.note(Code::Pin, file.clone(), format!("{} in {file}", pin.path));
    }
    for plugin in server.plugins() {
        plan.note(
            Code::Pin,
            file.clone(),
            format!("{} {} in {file}", plugin.name, plugin.version),
        );
    }
}

fn empty_manifest(schema_ref: &str) -> Manifest {
    Manifest::new(schema_ref, Vec::new(), Vec::new()).expect("an empty manifest is valid")
}

fn invalid_server(error: &FormatError) -> Error {
    Error::invalid(
        error.to_string(),
        "each plugin and runtime file must appear once",
    )
}
