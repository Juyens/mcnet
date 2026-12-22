//! `mcnet plugin list`, `plugin add`, `plugin update` and `plugin remove`.
//!
//! A plugin is a pinned jar in `files/plugins/` plus its manifest. The
//! files a plugin owns are the ones whose first matching rule is in its
//! manifest; `plugin remove` deletes those, wherever they are.

use std::collections::BTreeMap;

use serde::Serialize;

use super::{Answer, Confirm, Prompt, format_size, plural};
use crate::Error;
use crate::gitignore;
use crate::jar::{read_descriptor, sha256};
use crate::model::{
    BucketFiles, FormatError, JarPath, Manifest, Plugin, PluginName, Server, ServerName, Text, Url,
};
use crate::network::{
    Network, Owner, Rules, Source, describe as describe_error, is_jar, is_reserved, layout, walk,
};
use crate::plan::Plan;
use crate::report::{Code, Item, Report};
use crate::resolve::{JarSource, Options, ResolveContext, ResolveError, Resolved, Resolvers};

/// The folder of plugin jars, relative to `files/`.
const PLUGINS: &str = "plugins";

/// A plugin of `plugin list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Listed {
    pub server: ServerName,
    pub name: PluginName,
    pub version: Text,
    /// Relative to `files/`.
    pub path: JarPath,
    /// Where anyone can download it. Without it, the jar is in the bucket or
    /// only on this machine.
    pub url: Option<Url>,
}

/// Lists the plugins of one server, or of every server, by name. A server
/// that cannot be read is an error item, and the others are still listed.
pub fn list(
    network: &Network,
    server: Option<&ServerName>,
) -> Result<(Report, Vec<Listed>), Error> {
    let mut report = Report::new("plugin list");
    let mut plugins = Vec::new();
    for name in network.select(server)? {
        let loaded = match network.load_server(&name) {
            Ok(loaded) => loaded,
            Err(error) => {
                let message = describe_error(&error, network.root());
                let item = Item::error(Code::InvalidFile, message)
                    .server(name.clone())
                    .path(layout::server_file(&name));
                report.push(match error.help() {
                    Some(help) => item.help(help),
                    None => item,
                });
                continue;
            }
        };
        let mut own: Vec<_> = loaded.plugins().iter().collect();
        own.sort_by_key(|plugin| plugin.name.as_str().to_lowercase());
        plugins.extend(own.into_iter().map(|plugin| Listed {
            server: name.clone(),
            name: plugin.name.clone(),
            version: plugin.version.clone(),
            path: plugin.path.clone(),
            url: plugin.url.clone(),
        }));
    }
    report
        .set_data(&serde_json::json!({ "plugins": plugins }))
        .expect("plugins always serialize");
    Ok((report, plugins))
}

#[derive(Debug, Clone)]
pub struct AddRequest {
    pub server: ServerName,
    /// A jar file, or `scheme:spec` for a resolver.
    pub source: JarSource,
    /// Options for the resolver, such as `loader`.
    pub options: Options,
    /// The name, for a jar without a descriptor.
    pub name: Option<PluginName>,
    /// The version, for a jar without a descriptor.
    pub version: Option<Text>,
    pub dry_run: bool,
}

/// Pins a new plugin: copies the jar into `files/plugins/`, pins it in
/// `server.json`, creates its empty manifest (or keeps one already there)
/// and regenerates the `.gitignore`.
pub fn add(
    network: &Network,
    request: &AddRequest,
    resolvers: &Resolvers,
) -> Result<Report, Error> {
    let server = network.load_server(&request.server)?;
    crate::lock::ensure_stopped(network, server.name())?;
    let mut report = Report::new("plugin add").dry_run(request.dry_run);
    let jar = fetch(&server, &request.source, &request.options, resolvers)?;
    let mut plugin = describe(
        &server,
        &jar,
        request.name.as_ref(),
        request.version.as_ref(),
    )?;
    if let Some(existing) = server.plugin(plugin.name.as_str()) {
        return Err(Error::invalid(
            format!(
                "plugin {} is already on server {}",
                existing.name,
                server.name()
            ),
            format!(
                "use mcnet plugin update {} --server {}",
                request.source,
                server.name()
            ),
        ));
    }
    check_target(network, &server, &plugin, &jar.bytes, None)?;
    if matches!(request.source, JarSource::File(_)) {
        plugin.url = identify(&server, &jar.bytes, resolvers, &mut report);
    }

    let name = server.name().clone();
    let mut rules = network.load_rules(&server)?;
    let mut plan = Plan::new(network.root());
    plan.copy_bytes(
        format!("{}/{}", layout::files_dir(&name), plugin.path),
        jar.bytes,
        plugin.path.to_string(),
    )?;
    let mut plugins = server.plugins().to_vec();
    plugins.push(plugin.clone());
    let updated = server
        .with_plugins(plugins)
        .map_err(|e| invalid_server(&e))?;
    let file = layout::server_file(&name);
    plan.note(
        Code::Pin,
        file.clone(),
        format!("{} {} in {file}", plugin.name, plugin.version),
    );
    plan.write(file, updated.to_json())?;

    let owner = Owner::Plugin(plugin.name.clone());
    let manifest_file = owner.manifest(&name);
    network.check_path(&manifest_file)?;
    let manifest = if network.path(&manifest_file).is_file() {
        let manifest = network.load_manifest(&manifest_file)?;
        report.push(
            Item::info(
                Code::ManifestUnused,
                format!(
                    "kept the manifest that was already there, with {}",
                    plural(manifest.rules().len(), "rule")
                ),
            )
            .server(name.clone())
            .path(manifest_file.clone()),
        );
        manifest
    } else {
        let manifest = Manifest::new(Manifest::PLUGIN_SCHEMA_REF, Vec::new(), Vec::new())
            .expect("an empty manifest is valid");
        let message = format!("{manifest_file} (no rules yet)");
        plan.write_with_message(manifest_file.clone(), manifest.to_json(), message)?;
        manifest
    };
    let mut sources = rules.sources().to_vec();
    sources.push(Source {
        owner,
        file: manifest_file,
        manifest,
    });
    rules = Rules::new(sources);
    plan.write(layout::gitignore(&name), gitignore::generate(&rules))?;

    plan.apply(&mut report)?;
    set_data(&mut report, &name, &plugin, None);
    Ok(report)
}

#[derive(Debug, Clone)]
pub struct UpdateRequest {
    pub server: ServerName,
    /// A jar file, or `scheme:spec` for a resolver.
    pub source: JarSource,
    pub options: Options,
    /// The name, for a jar without a descriptor.
    pub name: Option<PluginName>,
    /// The version, for a jar without a descriptor.
    pub version: Option<Text>,
    pub dry_run: bool,
}

/// Replaces a pinned plugin's jar and updates its `path`, `version`,
/// `sha256` and `url`. The manifest does not change.
pub fn update(
    network: &Network,
    request: &UpdateRequest,
    resolvers: &Resolvers,
) -> Result<Report, Error> {
    let server = network.load_server(&request.server)?;
    crate::lock::ensure_stopped(network, server.name())?;
    let mut report = Report::new("plugin update").dry_run(request.dry_run);
    let jar = fetch(&server, &request.source, &request.options, resolvers)?;
    let mut plugin = describe(
        &server,
        &jar,
        request.name.as_ref(),
        request.version.as_ref(),
    )?;
    let name = server.name().clone();
    let Some(index) = server.plugins().iter().position(|other| {
        other
            .name
            .as_str()
            .eq_ignore_ascii_case(plugin.name.as_str())
    }) else {
        return Err(Error::invalid(
            format!("plugin {} is not on server {name}", plugin.name),
            format!("use mcnet plugin add {} --server {name}", request.source),
        ));
    };
    let old = server.plugins()[index].clone();
    if old.name != plugin.name {
        // The manifest is named after the pin and plugin update never
        // renames it, while validate compares the pin with the jar.
        return Err(Error::invalid(
            format!(
                "the jar names itself {}, the pin says {}",
                plugin.name, old.name
            ),
            format!(
                "remove the plugin with mcnet plugin remove {} --server {name} and add it again",
                old.name
            ),
        ));
    }
    let same_jar = old.sha256 == plugin.sha256;
    let in_place = same_jar && old.path == plugin.path;
    // A local jar is looked up unless the pin already has the url of it.
    if matches!(request.source, JarSource::File(_)) && !(same_jar && old.url.is_some()) {
        plugin.url = identify(&server, &jar.bytes, resolvers, &mut report);
    }
    // The same bytes keep their url.
    if same_jar && plugin.url.is_none() {
        plugin.url.clone_from(&old.url);
    }
    if in_place && plugin.url == old.url {
        report.push(
            Item::info(
                Code::Pin,
                format!("{} {} is already pinned to this jar", old.name, old.version),
            )
            .server(name.clone())
            .path(layout::server_file(&name)),
        );
        set_data(&mut report, &name, &plugin, Some(&old));
        return Ok(report);
    }
    check_target(network, &server, &plugin, &jar.bytes, Some(&old.path))?;

    let files = layout::files_dir(&name);
    let old_rel = format!("{files}/{}", old.path);
    let renamed = old.path != plugin.path;
    let case_only = renamed && old.path.as_str().eq_ignore_ascii_case(plugin.path.as_str());
    let old_exists = network.path(&old_rel).is_file();
    let mut plan = Plan::new(network.root());
    // On a file system that ignores case, the new name is the old file:
    // delete it first, or the delete would take the new jar too.
    if case_only && old_exists {
        plan.remove(old_rel.clone(), None)?;
    }
    plan.copy_bytes(
        format!("{files}/{}", plugin.path),
        jar.bytes,
        plugin.path.to_string(),
    )?;
    if renamed && !case_only && old_exists {
        plan.remove(old_rel, None)?;
    }
    let mut plugins = server.plugins().to_vec();
    plugins[index] = plugin.clone();
    let updated = server
        .with_plugins(plugins)
        .map_err(|e| invalid_server(&e))?;
    let file = layout::server_file(&name);
    let note = if in_place {
        format!("the url of {} {} in {file}", plugin.name, plugin.version)
    } else {
        format!(
            "{} {} in {file} (was {})",
            plugin.name, plugin.version, old.version
        )
    };
    plan.note(Code::Pin, file.clone(), note);
    plan.write(file, updated.to_json())?;
    plan.apply(&mut report)?;
    set_data(&mut report, &name, &plugin, Some(&old));
    Ok(report)
}

#[derive(Debug, Clone)]
pub struct RemoveRequest {
    pub server: ServerName,
    /// The plugin name, compared without case.
    pub name: String,
    /// Skip the confirmation.
    pub yes: bool,
    pub dry_run: bool,
}

/// Removes a plugin: its pin, its jar, its manifest and every file whose
/// first matching rule is in that manifest, data included, after
/// confirmation.
pub fn remove(
    network: &Network,
    request: &RemoveRequest,
    confirm: &dyn Confirm,
) -> Result<Report, Error> {
    let server = network.load_server(&request.server)?;
    crate::lock::ensure_stopped(network, server.name())?;
    let name = server.name().clone();
    let Some(plugin) = server.plugin(&request.name).cloned() else {
        return Err(Error::invalid(
            format!("there is no plugin {} on server {name}", request.name),
            format!("the plugins are listed in {}", layout::server_file(&name)),
        ));
    };
    let rules = network.load_rules(&server)?;
    let owner = Owner::Plugin(plugin.name.clone());
    let manifest_file = owner.manifest(&name);
    let files = layout::files_dir(&name);
    let walked = walk(&network.path(&files))?;

    let mut plan = Plan::new(network.root());
    let mut details = Vec::new();
    let jar = format!("{files}/{}", plugin.path);
    network.check_path(&jar)?;
    if network.path(&jar).is_file() {
        plan.remove(jar.clone(), None)?;
        details.push(jar);
    }
    let plugin_files = owned_files(&walked, &rules, &owner);
    for (group, (count, size)) in group_by_folder(&walked, &plugin_files) {
        let rel = format!("{files}/{group}");
        let detail = if group.ends_with('/') {
            format!("{rel} ({}, {})", plural(count, "file"), format_size(size))
        } else {
            rel.clone()
        };
        plan.remove(rel.trim_end_matches('/'), Some(detail.clone()))?;
        details.push(detail);
    }
    network.check_path(&manifest_file)?;
    if network.path(&manifest_file).is_file() {
        plan.remove(manifest_file.clone(), None)?;
        details.push(manifest_file.clone());
    }

    let plugins = server
        .plugins()
        .iter()
        .filter(|other| other.name != plugin.name)
        .cloned()
        .collect();
    let updated = server
        .with_plugins(plugins)
        .map_err(|e| invalid_server(&e))?;
    let file = layout::server_file(&name);
    plan.note(
        Code::Unpin,
        file.clone(),
        format!("{} {} from {file}", plugin.name, plugin.version),
    );
    plan.write(file, updated.to_json())?;
    let mut stored = network.load_bucket_files(&name)?.files().clone();
    let before = stored.len();
    stored.retain(|path, _| {
        rules
            .first_match(path.as_str())
            .is_none_or(|found| found.source.owner != owner)
    });
    if stored.len() != before {
        plan.write(
            layout::bucket_file(&name),
            BucketFiles::new(stored).to_json(),
        )?;
    }
    let remaining = rules
        .sources()
        .iter()
        .filter(|source| source.owner != owner)
        .cloned()
        .collect();
    plan.write(
        layout::gitignore(&name),
        gitignore::generate(&Rules::new(remaining)),
    )?;

    if !request.dry_run && !request.yes {
        let prompt = Prompt {
            message: format!("remove plugin {} and delete its files", plugin.name),
            details,
        };
        match confirm.confirm(&prompt) {
            Answer::Yes => {}
            Answer::No => return Err(Error::Cancelled),
            Answer::CannotAsk => {
                return Err(Error::NeedsConfirmation {
                    action: format!("removing plugin {}", plugin.name),
                });
            }
        }
    }
    let mut report = Report::new("plugin remove").dry_run(request.dry_run);
    plan.apply(&mut report)?;
    if let Some(item) = leftovers(&walked, &plugin_files, &plugin, &name, &manifest_file) {
        report.push(item);
    }
    set_data(&mut report, &name, &plugin, None);
    Ok(report)
}

/// A jar ready to pin, from a file or a resolver.
struct Fetched {
    /// The file name to give it in `plugins/`.
    file_name: String,
    bytes: Vec<u8>,
    url: Option<crate::model::Url>,
}

/// The public url of a local jar, from the first resolver that knows its
/// bytes. A resolver that cannot answer leaves a warning.
fn identify(
    server: &Server,
    bytes: &[u8],
    resolvers: &Resolvers,
    report: &mut Report,
) -> Option<crate::model::Url> {
    for resolver in resolvers.iter() {
        match resolver.identify(bytes) {
            Ok(Some(url)) => return Some(url),
            Ok(None) => {}
            Err(error) => report.push(
                Item::warning(
                    Code::JarNoUrl,
                    format!("{}: cannot look up the url: {error}", resolver.scheme()),
                )
                .server(server.name().clone()),
            ),
        }
    }
    None
}

fn fetch(
    server: &Server,
    source: &JarSource,
    options: &Options,
    resolvers: &Resolvers,
) -> Result<Fetched, Error> {
    match source {
        JarSource::File(path) => {
            if let Some(option) = options.keys().next() {
                return Err(Error::invalid(
                    format!("--{option} only applies to a scheme:spec source"),
                    format!("leave out --{option} for a jar file"),
                ));
            }
            if !path.is_file() {
                return Err(Error::invalid(
                    format!("jar {} not found", path.display()),
                    "pass the path of a jar file",
                ));
            }
            let bytes = std::fs::read(path).map_err(Error::io_with("read", path))?;
            let file_name = path
                .file_name()
                .map_or_default(|name| name.to_string_lossy().into_owned());
            Ok(Fetched {
                file_name,
                bytes,
                url: None,
            })
        }
        JarSource::Resolve { scheme, spec } => {
            let context = ResolveContext {
                minecraft: server.minecraft().cloned(),
                loader: server.loader().cloned(),
            };
            let jar = resolve(scheme, spec, options, &context, resolvers)?;
            Ok(Fetched {
                file_name: jar.file_name,
                bytes: jar.bytes,
                url: jar.url,
            })
        }
    }
}

/// Hands `spec` to the resolver of `scheme`.
pub(super) fn resolve(
    scheme: &str,
    spec: &str,
    options: &Options,
    context: &ResolveContext,
    resolvers: &Resolvers,
) -> Result<Resolved, Error> {
    let Some(resolver) = resolvers.get(scheme) else {
        let known: Vec<_> = resolvers
            .iter()
            .map(|r| format!("{}:", r.scheme()))
            .collect();
        let help = if known.is_empty() {
            "pass the path of a jar file".to_owned()
        } else {
            format!(
                "pass the path of a jar file or a {} source",
                known.join(" or ")
            )
        };
        return Err(Error::invalid(format!("unknown source {scheme}:"), help));
    };
    if let Some(option) = options
        .keys()
        .find(|option| !resolver.options().contains(&option.as_str()))
    {
        return Err(Error::invalid(
            format!("{scheme}: does not take --{option}"),
            format!("leave out --{option}"),
        ));
    }
    resolver
        .resolve(spec, options, context)
        .map_err(|error| resolve_error(scheme, error))
}

fn resolve_error(scheme: &str, error: ResolveError) -> Error {
    Error::Invalid {
        message: format!("{scheme}: {}", error.message),
        help: error.help,
    }
}

/// The pin for a jar, from its descriptor. `--name` and `--version` stand
/// in for a missing descriptor; they may not contradict one.
fn describe(
    server: &Server,
    jar: &Fetched,
    name: Option<&PluginName>,
    version: Option<&Text>,
) -> Result<Plugin, Error> {
    let file = &jar.file_name;
    if !is_jar(file) {
        return Err(Error::invalid(
            format!("{file} is not a .jar file"),
            "pass a plugin jar",
        ));
    }
    let known = |name: &str| server.plugin(name).is_some();
    let descriptor = read_descriptor(&jar.bytes, server.is_proxy(), known).map_err(|error| {
        Error::invalid(format!("cannot read {file}: {error}"), "pass a plugin jar")
    })?;
    let (found_name, found_version) = match &descriptor {
        Some(descriptor) => (
            Some(descriptor.name.as_str()),
            Some(descriptor.version.as_str()).filter(|v| !v.trim().is_empty()),
        ),
        None => (None, None),
    };
    let name = pick(file, "name", found_name, name.map(PluginName::as_str))?;
    let version = pick(file, "version", found_version, version.map(Text::as_str))?;
    let path = format!("{PLUGINS}/{file}");
    Ok(Plugin {
        name: name
            .parse()
            .map_err(|error| Error::invalid(format!("{error}"), "pass --name <name>"))?,
        path: path
            .parse::<JarPath>()
            .map_err(|error| Error::invalid(format!("{error}"), "rename the jar"))?,
        version: version
            .parse()
            .map_err(|error| Error::invalid(format!("{error}"), "pass --version <version>"))?,
        sha256: sha256(&jar.bytes),
        url: jar.url.clone(),
    })
}

/// The value the jar gives, or the one passed for a jar that lacks it.
fn pick<'a>(
    file: &str,
    what: &str,
    found: Option<&'a str>,
    given: Option<&'a str>,
) -> Result<&'a str, Error> {
    match (found, given) {
        (Some(found), Some(given)) if found != given => Err(Error::invalid(
            format!("{file} says its {what} is {found}, not {given}"),
            format!("leave out --{what}"),
        )),
        (Some(value), _) | (None, Some(value)) => Ok(value),
        (None, None) => Err(Error::invalid(
            format!(
                "{file} has no {what} in a plugin.yml, paper-plugin.yml or velocity-plugin.json"
            ),
            format!("pass --{what} <{what}>"),
        )),
    }
}

/// Refuses a jar whose file is pinned to something else, or that would sit
/// next to another copy of the same plugin. `old` is the path being
/// replaced by `plugin update`.
fn check_target(
    network: &Network,
    server: &Server,
    plugin: &Plugin,
    bytes: &[u8],
    old: Option<&JarPath>,
) -> Result<(), Error> {
    let is_old = |path: &str| old.is_some_and(|old| old.as_str() == path);
    let target = plugin.path.as_str();
    let pinned = server
        .runtime()
        .iter()
        .map(|pin| (pin.path.as_str(), "the runtime".to_owned()))
        .chain(
            server
                .plugins()
                .iter()
                .map(|other| (other.path.as_str(), format!("plugin {}", other.name))),
        );
    for (path, owner) in pinned {
        if !is_old(path) && path.eq_ignore_ascii_case(target) {
            return Err(Error::invalid(
                format!("{path} is already pinned to {owner}"),
                "rename the jar",
            ));
        }
    }
    let dir = format!("{}/{PLUGINS}", layout::files_dir(server.name()));
    for file in walk(&network.path(&dir))?.files {
        let rel = format!("{PLUGINS}/{}", file.rel);
        if file.rel.contains('/') || !is_jar(&file.rel) || is_old(&rel) {
            continue;
        }
        let path = network.path(&format!("{dir}/{}", file.rel));
        let existing = std::fs::read(&path).map_err(Error::io_with("read", &path))?;
        if rel.eq_ignore_ascii_case(target) {
            if rel == target && existing == bytes {
                // The jar is already in place, as after copying it by hand.
                continue;
            }
            return Err(Error::invalid(
                format!("{dir}/{} already exists", file.rel),
                "move that jar out of plugins/ first",
            ));
        }
        let same = |name: &str| name.eq_ignore_ascii_case(plugin.name.as_str());
        let Ok(Some(descriptor)) = read_descriptor(&existing, server.is_proxy(), same) else {
            continue;
        };
        if same(&descriptor.name) {
            return Err(Error::invalid(
                format!("{dir}/{} is also plugin {}", file.rel, descriptor.name),
                "keep one jar per plugin: move that jar out of plugins/ first",
            ));
        }
    }
    Ok(())
}

/// The files, relative to `files/`, whose first matching rule belongs to
/// `owner`.
fn owned_files(walked: &crate::network::Walk, rules: &Rules, owner: &Owner) -> Vec<String> {
    walked
        .files
        .iter()
        .filter(|file| {
            !is_reserved(&file.rel)
                && rules
                    .first_match(&file.rel)
                    .is_some_and(|found| &found.source.owner == owner)
        })
        .map(|file| file.rel.clone())
        .collect()
}

/// Groups `owned` files by the highest folder all of whose files are owned,
/// so a plugin's data folder is one line, not thousands. Each group maps to
/// its file count and size; a file outside such a folder is its own group.
fn group_by_folder(
    walked: &crate::network::Walk,
    owned: &[String],
) -> BTreeMap<String, (usize, u64)> {
    let owned_set: std::collections::HashSet<&str> = owned.iter().map(String::as_str).collect();
    // For each folder: how many entries it holds and how many are owned.
    let mut folders: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let entries = walked
        .files
        .iter()
        .map(|file| (file.rel.as_str(), owned_set.contains(file.rel.as_str())))
        .chain(walked.links.iter().map(|link| (link.as_str(), false)));
    for (rel, is_owned) in entries {
        for folder in ancestors(rel) {
            let (total, mine) = folders.entry(folder).or_default();
            *total += 1;
            *mine += usize::from(is_owned);
        }
    }
    let mut groups: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    for file in &walked.files {
        if !owned_set.contains(file.rel.as_str()) {
            continue;
        }
        let group = ancestors(&file.rel)
            .into_iter()
            .find(|folder| {
                folders
                    .get(folder)
                    .is_some_and(|(total, mine)| total == mine)
            })
            .unwrap_or_else(|| file.rel.clone());
        let (count, size) = groups.entry(group).or_default();
        *count += 1;
        *size += file.size;
    }
    groups
}

/// The folders above `rel`, outermost first, each ending in `/`.
fn ancestors(rel: &str) -> Vec<String> {
    rel.match_indices('/')
        .map(|(end, _)| format!("{}/", &rel[..end]))
        .collect()
}

/// Files left in `plugins/<Name>/` that the plugin's rules do not own:
/// they stay, and the user may want to delete them.
fn leftovers(
    walked: &crate::network::Walk,
    owned: &[String],
    plugin: &Plugin,
    server: &ServerName,
    manifest_file: &str,
) -> Option<Item> {
    let prefix = format!("{PLUGINS}/{}/", plugin.name).to_ascii_lowercase();
    let left = walked
        .files
        .iter()
        .filter(|file| {
            file.rel.to_ascii_lowercase().starts_with(&prefix) && !owned.contains(&file.rel)
        })
        .count();
    (left > 0).then(|| {
        Item::warning(
            Code::NoRule,
            format!(
                "{} stay{}: no rule of {manifest_file} decides {}",
                plural(left, "file"),
                if left == 1 { "s" } else { "" },
                if left == 1 { "it" } else { "them" }
            ),
        )
        .server(server.clone())
        .path(format!(
            "{}/{PLUGINS}/{}/",
            layout::files_dir(server),
            plugin.name
        ))
        .help("delete by hand what belongs to the plugin")
    })
}

fn set_data(report: &mut Report, server: &ServerName, plugin: &Plugin, old: Option<&Plugin>) {
    report
        .set_data(&serde_json::json!({
            "server": server,
            "plugin": plugin.name,
            "version": plugin.version,
            "path": plugin.path,
            "sha256": plugin.sha256,
            "url": plugin.url,
            "previous": old.map(|old| serde_json::json!({
                "version": old.version,
                "path": old.path,
                "sha256": old.sha256,
            })),
        }))
        .expect("plain values always serialize");
}

fn invalid_server(error: &FormatError) -> Error {
    Error::invalid(
        error.to_string(),
        "each plugin and runtime file must appear once",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ancestors_are_outermost_first() {
        assert_eq!(
            ancestors("plugins/LuckPerms/data/a.db"),
            ["plugins/", "plugins/LuckPerms/", "plugins/LuckPerms/data/"]
        );
        assert_eq!(ancestors("eula.txt"), Vec::<String>::new());
    }

    #[test]
    fn files_are_grouped_by_the_highest_folder_owned_whole() {
        let file = |rel: &str| crate::network::WalkedFile {
            rel: rel.to_owned(),
            size: 10,
        };
        let walked = crate::network::Walk {
            files: vec![
                file("plugins/LuckPerms/config.yml"),
                file("plugins/LuckPerms/data/a.db"),
                file("plugins/LuckPerms/data/b.db"),
                file("plugins/LuckPerms/notes.txt"),
                file("plugins/Other/config.yml"),
            ],
            links: Vec::new(),
        };
        let owned: Vec<String> = [
            "plugins/LuckPerms/config.yml",
            "plugins/LuckPerms/data/a.db",
            "plugins/LuckPerms/data/b.db",
        ]
        .map(String::from)
        .to_vec();
        let groups: Vec<_> = group_by_folder(&walked, &owned).into_iter().collect();
        assert_eq!(
            groups,
            [
                ("plugins/LuckPerms/config.yml".to_owned(), (1, 10)),
                ("plugins/LuckPerms/data/".to_owned(), (2, 20)),
            ]
        );
    }

    #[test]
    fn a_descriptor_wins_and_flags_fill_gaps() {
        assert_eq!(pick("a.jar", "name", Some("A"), None).unwrap(), "A");
        assert_eq!(pick("a.jar", "name", Some("A"), Some("A")).unwrap(), "A");
        assert_eq!(pick("a.jar", "name", None, Some("B")).unwrap(), "B");
        let error = pick("a.jar", "name", Some("A"), Some("B")).unwrap_err();
        assert_eq!(error.to_string(), "a.jar says its name is A, not B");
        let error = pick("a.jar", "version", None, None).unwrap_err();
        assert_eq!(error.help().as_deref(), Some("pass --version <version>"));
    }
}
