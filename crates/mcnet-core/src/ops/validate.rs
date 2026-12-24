//! `mcnet validate`: read-only checks of a network.
//!
//! It answers the questions of [`Topic`]. Problems are report items, never
//! errors: validate goes on after each one so a single run shows everything
//! to fix.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Serialize;

use super::plural;
use crate::Error;
use crate::env::Values;
use crate::gitignore;
use crate::jar::{read_descriptor, sha256_file};
use crate::model::{Destination, Pin, Secret, Server, ServerName, Sha256};
use crate::network::{
    MANIFESTS, Match, Network, Owner, Rules, SCHEMA, SERVERS, Source, WalkedFile, describe,
    folders, is_jar, is_reserved, layout, walk,
};
use crate::ops::stored::{State, StoredFiles};
use crate::report::{Code, Item, Report, Topic};
use crate::schema;
use crate::secrets::{lookup, placeholder, scan};
use crate::source::{Kind, Probe, SourceError, Store, UrlSource, transfer};

#[derive(Debug, Clone)]
pub struct ValidateRequest {
    /// One server, or every server when `None`.
    pub server: Option<ServerName>,
    /// The questions to answer; every one when empty.
    pub topics: BTreeSet<Topic>,
}

/// Where jars can come from. Without one of the two, nothing is asked about
/// it.
#[derive(Clone, Copy, Default)]
pub struct Places<'a> {
    pub bucket: Option<&'a dyn Store>,
    pub urls: Option<&'a UrlSource>,
}

/// The jars of the bucket, listed once and only when a check needs them.
struct Listing<'a> {
    store: Option<&'a dyn Store>,
    jars: OnceCell<Result<BTreeSet<Sha256>, SourceError>>,
}

impl Listing<'_> {
    /// `None` without a bucket or when it cannot be listed.
    fn jars(&self) -> Option<&BTreeSet<Sha256>> {
        let store = self.store?;
        self.jars
            .get_or_init(|| {
                let objects = store.list(Kind::Jar)?.into_iter();
                Ok(objects.map(|object| object.sha256).collect())
            })
            .as_ref()
            .ok()
    }

    /// The warning when listing failed.
    fn problem(&self) -> Option<Item> {
        let error = self.jars.get()?.as_ref().err()?.clone();
        let item = Item::warning(Code::SourceFailed, error.message);
        Some(match error.help {
            Some(help) => item.help(help),
            None => item,
        })
    }
}

/// The command's own result: the files without a rule, by server and then
/// by folder.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Validation {
    /// The questions that were answered.
    pub topics: Vec<Topic>,
    pub servers: Vec<String>,
    pub no_rule: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

/// Runs `work` and says that what it reports answers `topic`.
fn on<T>(
    report: &mut Report,
    topic: Topic,
    work: impl FnOnce(&mut Report) -> Result<T, Error>,
) -> Result<T, Error> {
    let start = report.items().len();
    let result = work(report)?;
    report.set_topic(start, topic);
    Ok(result)
}

pub fn validate(
    network: &Network,
    request: &ValidateRequest,
    places: Places<'_>,
) -> Result<Report, Error> {
    let topics: BTreeSet<Topic> = if request.topics.is_empty() {
        Topic::ALL.into()
    } else {
        request.topics.clone()
    };
    let listing = Listing {
        store: places.bucket,
        jars: OnceCell::new(),
    };
    let mut report = Report::new("validate");
    let mut data = Validation {
        topics: topics.iter().copied().collect(),
        ..Validation::default()
    };
    let folders_to_check = if let Some(server) = &request.server {
        network.select(Some(server))?;
        vec![server.to_string()]
    } else {
        if topics.contains(&Topic::Git) {
            on(&mut report, Topic::Git, |report| {
                root_gitignore(network, report);
                stale_schemas(network, report);
                Ok(())
            })?;
        }
        if topics.contains(&Topic::Rules) {
            on(&mut report, Topic::Rules, |report| {
                unused_manifest_folders(network, report)
            })?;
        }
        network.server_folders()?
    };
    // Values of declared secrets, to find them copied elsewhere. Never shown.
    let env = Values::load(network.env_file()).unwrap_or_else(|error| {
        report.push(
            Item::error(Code::InvalidFile, error.to_string())
                .path(".env")
                .help(error.help().unwrap_or_default()),
        );
        Values::new()
    });
    let mut variables = BTreeMap::new();
    for folder in folders_to_check {
        let name: ServerName = match folder.parse() {
            Ok(name) => name,
            Err(error) => {
                report.push(
                    Item::error(Code::InvalidFile, format!("invalid server folder: {error}"))
                        .path(format!("{SERVERS}/{folder}/"))
                        .help("rename the folder or move it out of servers/"),
                );
                continue;
            }
        };
        data.servers.push(name.to_string());
        let checks = ServerChecks {
            network,
            name: &name,
            env: &env,
            bucket: &listing,
            urls: places.urls,
            topics: &topics,
        };
        if let Some(groups) = checks.run(&mut report, &mut variables)? {
            data.no_rule.insert(name.to_string(), groups);
        }
    }
    if topics.contains(&Topic::Git) {
        on(&mut report, Topic::Git, |report| {
            env_example(network, &variables, report);
            Ok(())
        })?;
    }
    on(&mut report, Topic::Sources, |report| {
        report.extend(listing.problem());
        Ok(())
    })?;
    report.sort_by_topic();
    report
        .set_data(&data)
        .expect("a validation always serializes");
    Ok(report)
}

struct ServerChecks<'a> {
    network: &'a Network,
    name: &'a ServerName,
    env: &'a Values,
    bucket: &'a Listing<'a>,
    urls: Option<&'a UrlSource>,
    topics: &'a BTreeSet<Topic>,
}

type Groups = BTreeMap<String, Vec<String>>;

impl ServerChecks<'_> {
    /// Checks one server. Returns its files without a rule, grouped by
    /// folder, when that was asked and its rules could be read.
    fn run(
        &self,
        report: &mut Report,
        variables: &mut BTreeMap<String, String>,
    ) -> Result<Option<Groups>, Error> {
        let _checking = crate::progress::task("Checking", format!("server {}", self.name), None);
        let server_file = layout::server_file(self.name);
        let server = match self.network.load_server(self.name) {
            Ok(server) => server,
            Err(error) => {
                self.invalid_file(report, &server_file, &error);
                return Ok(None);
            }
        };
        let asked = |topic| self.topics.contains(&topic);
        if asked(Topic::Sources) {
            on(report, Topic::Sources, |report| {
                self.sources(&server, report);
                Ok(())
            })?;
        }
        if asked(Topic::Jars) {
            on(report, Topic::Jars, |report| {
                self.pins(&server, report)?;
                self.plugin_jars(&server, report)
            })?;
        }
        if !asked(Topic::Rules) && !asked(Topic::Git) {
            return Ok(None);
        }
        // Without its rules nothing can be said about Git either, so a
        // manifest that cannot be read is reported for both.
        let (rules, complete) = on(report, Topic::Rules, |report| {
            Ok(self.rules(&server, report))
        })?;
        for (source, secret) in rules.secrets() {
            variables
                .entry(secret.env.to_string())
                .or_insert_with(|| source.file.clone());
        }
        if asked(Topic::Git) && complete {
            on(report, Topic::Git, |report| {
                self.gitignore(&rules, report);
                self.declared_secrets(&rules, report)?;
                self.plaintext_secrets(&rules, report)?;
                self.bucket_files(&server, &rules, report)?;
                self.worlds(report);
                Ok(())
            })?;
        }
        if !asked(Topic::Rules) {
            return Ok(None);
        }
        on(report, Topic::Rules, |report| {
            self.unused_plugin_manifests(&server, report)?;
            if complete {
                Ok(Some(self.files(&server, &rules, report)?))
            } else {
                Ok(None)
            }
        })
    }

    fn item(&self, item: Item) -> Item {
        item.server(self.name.clone())
    }

    fn invalid_file(&self, report: &mut Report, rel: &str, error: &Error) {
        let mut item = self
            .item(Item::error(Code::InvalidFile, describe(error, self.network.root())).path(rel));
        if let Some(help) = error.help() {
            item = item.help(help);
        }
        report.push(item);
    }

    /// Loads every manifest it can. The flag says whether all of them
    /// loaded, which the `.gitignore` and rule checks need.
    fn rules(&self, server: &Server, report: &mut Report) -> (Rules, bool) {
        let mut sources = Vec::new();
        let mut complete = true;
        for owner in Owner::all(server) {
            let file = owner.manifest(self.name);
            if !self.network.path(&file).exists() {
                complete = false;
                let help = match &owner {
                    Owner::Server => format!("create {file} with an empty rules list"),
                    Owner::Plugin(_) => {
                        format!("create {file} with an empty rules list, or remove the plugin")
                    }
                };
                report.push(
                    self.item(
                        Item::error(Code::ManifestMissing, "the manifest does not exist")
                            .path(file)
                            .help(help),
                    ),
                );
                continue;
            }
            match self.network.load_manifest(&file) {
                Ok(manifest) => sources.push(Source {
                    owner,
                    file,
                    manifest,
                }),
                Err(error) => {
                    complete = false;
                    self.invalid_file(report, &file, &error);
                }
            }
        }
        (Rules::new(sources), complete)
    }

    fn unused_plugin_manifests(&self, server: &Server, report: &mut Report) -> Result<(), Error> {
        let dir = layout::plugin_manifests_dir(self.name);
        let listed = walk(&self.network.path(&dir))?;
        for file in listed.files {
            let Some(stem) = file.rel.strip_suffix(".json") else {
                continue;
            };
            if stem.contains('/')
                || server
                    .plugins()
                    .iter()
                    .any(|plugin| plugin.name.as_str() == stem)
            {
                continue;
            }
            report.push(
                self.item(Item::warning(
                    Code::ManifestUnused,
                    "no plugin of the server uses this manifest",
                ))
                .path(format!("{dir}/{}", file.rel))
                .help("delete it, or pin the plugin it belongs to"),
            );
        }
        Ok(())
    }

    /// Checks the hash of every pinned file that is here.
    fn pins(&self, server: &Server, report: &mut Report) -> Result<(), Error> {
        for pin in server.pins() {
            let rel = self.rel(&pin);
            if let Err(error) = self.network.check_path(&rel) {
                self.invalid_file(report, &rel, &error);
                continue;
            }
            let os_path = self.network.path(&rel);
            if !os_path.is_file() {
                report.push(
                    self.item(Item::info(
                        Code::JarMissing,
                        "the pinned file is not on this machine",
                    ))
                    .path(rel)
                    .help("run mcnet fetch"),
                );
                continue;
            }
            let actual = sha256_file(&os_path).map_err(Error::io_with("read", &os_path))?;
            if actual != pin.sha256 {
                report.push(
                    self.item(Item::error(
                        Code::JarHashMismatch,
                        "the file differs from its pin",
                    ))
                    .path(rel)
                    .help("run mcnet fetch to put the pinned file back, or pin this one again"),
                );
            }
        }
        Ok(())
    }

    fn rel(&self, pin: &Pin) -> String {
        format!("{}/{}", layout::files_dir(self.name), pin.path)
    }

    /// Warns about the jars another machine cannot get: those with neither
    /// a url that works nor a copy in the bucket.
    fn sources(&self, server: &Server, report: &mut Report) {
        let in_bucket = |pin: &Pin| {
            self.bucket
                .jars()
                .is_some_and(|jars| jars.contains(&pin.sha256))
        };
        let (with_url, without_url): (Vec<Pin>, Vec<Pin>) =
            server.pins().partition(|pin| pin.url.is_some());
        for pin in without_url.iter().filter(|pin| !in_bucket(pin)) {
            let (message, help) = if self.bucket.jars().is_some() {
                (
                    "it has no url and is not in the bucket",
                    "upload it with mcnet upload, or add a url",
                )
            } else {
                (
                    "it has no url",
                    "without a url it exists only on this machine: add a url, or keep it in a bucket",
                )
            };
            report.push(
                self.item(Item::warning(Code::JarNoUrl, message))
                    .path(self.rel(pin))
                    .help(help),
            );
        }
        let Some(urls) = self.urls.filter(|_| !with_url.is_empty()) else {
            return;
        };
        let probes: Vec<(&Pin, Probe)> =
            transfer(Kind::File, ("Checking", "urls"), &with_url, |pin| {
                let url = pin.url.as_ref().expect("only pins with a url");
                Ok::<_, std::convert::Infallible>(urls.probe(url.as_str()))
            })
            .into_iter()
            .flatten()
            .flatten()
            .zip(&with_url)
            .map(|(probe, pin)| (pin, probe))
            .collect();
        // With no connection every url fails for the same reason.
        if let [(_, Probe::Unreachable(why)), ..] = probes.as_slice()
            && probes
                .iter()
                .all(|(_, probe)| matches!(probe, Probe::Unreachable(_)))
        {
            let count = plural(probes.len(), "url");
            report.push(
                self.item(Item::warning(
                    Code::UrlFailed,
                    format!("cannot check {count}: {why}"),
                ))
                .path(layout::server_file(self.name))
                .help("check the internet connection of this machine"),
            );
            return;
        }
        for (pin, probe) in probes {
            let why = match probe {
                Probe::Works => continue,
                Probe::Fails(status) => format!("its url answered {status}"),
                Probe::Unreachable(why) => format!("its url does not answer: {why}"),
            };
            let item = if in_bucket(pin) {
                Item::info(Code::UrlFailed, format!("{why}, but the bucket has it"))
            } else {
                Item::warning(Code::UrlFailed, why).help(format!(
                    "fix its url in {}, or upload it with mcnet upload plugins --all",
                    layout::server_file(self.name)
                ))
            };
            report.push(self.item(item).path(self.rel(pin)));
        }
    }

    /// Checks the jars in `plugins/`: unpinned, duplicated, or pinned under
    /// another name or version than their descriptor says.
    fn plugin_jars(&self, server: &Server, report: &mut Report) -> Result<(), Error> {
        let dir = format!("{}/plugins", layout::files_dir(self.name));
        let walked = walk(&self.network.path(&dir))?;
        let mut seen: HashMap<String, String> = HashMap::new();
        for file in walked.files {
            if file.rel.contains('/') || !is_jar(&file.rel) {
                continue;
            }
            let rel = format!("{dir}/{}", file.rel);
            let pinned = server
                .plugins()
                .iter()
                .find(|plugin| plugin.path.as_str() == format!("plugins/{}", file.rel));
            if pinned.is_none() {
                report.push(
                    self.item(Item::error(
                        Code::JarUnpinned,
                        "no pin names this jar, so other machines do not get it",
                    ))
                    .path(rel.clone())
                    .help("pin it with mcnet plugin add, or delete it"),
                );
            }
            let path = self.network.path(&rel);
            let bytes = std::fs::read(&path).map_err(Error::io_with("read", &path))?;
            // Its pin may have any of the names the jar gives itself.
            let known = |name: &str| match pinned {
                Some(plugin) => plugin.name.as_str() == name,
                None => server.plugin(name).is_some(),
            };
            let descriptor = match read_descriptor(&bytes, server.is_proxy(), known) {
                Ok(Some(descriptor)) => descriptor,
                Ok(None) => continue,
                Err(error) => {
                    report.push(
                        self.item(Item::error(Code::JarInvalid, error.to_string()))
                            .path(rel),
                    );
                    continue;
                }
            };
            let id = descriptor.name.to_ascii_lowercase();
            if let Some(other) = seen.get(&id) {
                report.push(
                    self.item(Item::error(
                        Code::JarDuplicate,
                        format!("plugin {} is also in {other}", descriptor.name),
                    ))
                    .path(rel.clone())
                    .help("keep one jar per plugin"),
                );
            } else {
                seen.insert(id, file.rel.clone());
            }
            if let Some(plugin) = pinned
                && (plugin.name.as_str() != descriptor.name
                    || plugin.version.as_str() != descriptor.version)
            {
                report.push(
                    self.item(Item::error(
                        Code::JarPinMismatch,
                        format!(
                            "the jar says {} {}, the pin says {} {}",
                            descriptor.name, descriptor.version, plugin.name, plugin.version
                        ),
                    ))
                    .path(rel)
                    .help("pin the jar again with mcnet plugin update"),
                );
            }
        }
        Ok(())
    }

    /// Each declared secret must be in its file and hold its placeholder.
    fn declared_secrets(&self, rules: &Rules, report: &mut Report) -> Result<(), Error> {
        let files_dir = layout::files_dir(self.name);
        let mut by_file: BTreeMap<&str, Vec<(&Source, &Secret)>> = BTreeMap::new();
        for (source, secret) in rules.secrets() {
            by_file
                .entry(secret.file.as_str())
                .or_default()
                .push((source, secret));
        }
        for (file, secrets) in by_file {
            let rel = format!("{files_dir}/{file}");
            self.network.check_path(&rel)?;
            let path = self.network.path(&rel);
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    report.push(
                        self.item(Item::error(
                            Code::SecretMissing,
                            "the file of declared secrets does not exist",
                        ))
                        .path(rel)
                        .help(format!(
                            "create it, or remove its secrets from {}",
                            secrets[0].0.file
                        )),
                    );
                    continue;
                }
                Err(error) => return Err(Error::io("read", &path, error)),
            };
            for (source, secret) in secrets {
                let at = format!("{rel} (key {})", secret.key);
                let expected = placeholder(secret.env.as_str());
                match lookup(file, &text, secret.key.as_str()) {
                    Ok(Some(value)) if value == expected => {}
                    Ok(Some(_)) => report.push(
                        self.item(Item::error(
                            Code::SecretPlaintext,
                            format!("declared secret holds a value instead of {expected}"),
                        ))
                        .path(at)
                        .help(format!(
                            "put {expected} back; mcnet run writes the value only while the server runs"
                        )),
                    ),
                    Ok(None) => report.push(
                        self.item(Item::error(
                            Code::SecretMissing,
                            "the declared secret is not in the file",
                        ))
                        .path(at)
                        .help(format!(
                            "write {}: {expected} in the file, or fix the key in {}",
                            secret.key, source.file
                        )),
                    ),
                    Err(error) => report.push(
                        self.item(Item::error(Code::SecretMissing, error.to_string()))
                            .path(at)
                            .help(format!("fix the file, or the secret in {}", source.file)),
                    ),
                }
            }
        }
        Ok(())
    }

    /// Looks for secrets in plain text in the files Git tracks: values
    /// under keys that name a secret, and the real values of declared
    /// secrets copied anywhere.
    fn plaintext_secrets(&self, rules: &Rules, report: &mut Report) -> Result<(), Error> {
        /// Configuration files are small; a bigger file is data.
        const MAX_SIZE: u64 = 1 << 20;
        let files_dir = layout::files_dir(self.name);
        let known: BTreeSet<String> = rules
            .secrets()
            .filter_map(|(_, secret)| self.env.get(secret.env.as_str()))
            .filter(|value| value.chars().count() >= 4)
            .map(str::to_owned)
            .collect();
        let declared: BTreeSet<(&str, &str)> = rules
            .secrets()
            .map(|(_, secret)| (secret.file.as_str(), secret.key.as_str()))
            .collect();
        for file in walk(&self.network.path(&files_dir))?.files {
            if file.size > MAX_SIZE
                || is_reserved(&file.rel)
                || !rules
                    .first_match(&file.rel)
                    .is_some_and(|found| found.rule.to == Destination::Git)
            {
                continue;
            }
            let path = self.network.path(&format!("{files_dir}/{}", file.rel));
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            for key in scan(&file.rel, &text, &known) {
                if declared.contains(&(file.rel.as_str(), key.as_str())) {
                    continue;
                }
                report.push(
                    self.item(Item::error(
                        Code::SecretPlaintext,
                        "possible secret in a file tracked by Git",
                    ))
                    .path(format!("{files_dir}/{} (key {key})", file.rel))
                    .help("declare it in secrets and use ${VARIABLE} instead of the value"),
                );
            }
        }
        Ok(())
    }

    /// Compares the files of the `bucket` rules with `bucket.json`.
    fn bucket_files(
        &self,
        server: &Server,
        rules: &Rules,
        report: &mut Report,
    ) -> Result<(), Error> {
        let record = layout::bucket_file(self.name);
        if let Err(error) = self.network.load_bucket_files(self.name) {
            self.invalid_file(report, &record, &error);
            return Ok(());
        }
        let stored = StoredFiles::read(self.network, server, rules)?;
        let mut pending: Vec<String> = stored.stale().map(|path| stored.rel(path)).collect();
        let (mut outdated, mut conflicts) = (Vec::new(), Vec::new());
        for file in stored.files() {
            let rel = stored.rel(file.path);
            match file.state {
                State::Same => {}
                State::New | State::Changed | State::Deleted => pending.push(rel),
                State::Outdated | State::Removed => outdated.push(rel),
                State::Conflict => conflicts.push(rel),
                State::Missing => report.push(
                    self.item(Item::info(
                        Code::FileMissing,
                        "the bucket file is not on this machine",
                    ))
                    .path(rel)
                    .help("run mcnet fetch"),
                ),
            }
        }
        for (code, files, message, help) in [
            (
                Code::NotUploaded,
                pending,
                "changed and not uploaded",
                "run mcnet upload to share the changes, then commit bucket.json",
            ),
            (
                Code::FileOutdated,
                outdated,
                "older than in the network",
                "run mcnet fetch",
            ),
            (
                Code::FileConflict,
                conflicts,
                "different here and in the network",
                "run mcnet fetch to see how to choose",
            ),
        ] {
            if files.is_empty() {
                continue;
            }
            let count = plural(files.len(), "bucket file");
            report.push(
                self.item(Item::warning(code, format!("{count} {message}")))
                    .path(match files.as_slice() {
                        [only] => only.clone(),
                        _ => record.clone(),
                    })
                    .help(help),
            );
            if files.len() > 1 {
                for file in files {
                    report.push(self.item(Item::info(code, message)).path(file));
                }
            }
        }
        Ok(())
    }

    /// Checks the two files of worlds and that each declared one was
    /// uploaded. Whether it changed since then is not checked: a world
    /// changes each time the server runs.
    fn worlds(&self, report: &mut Report) {
        let file = layout::world_rules_file(self.name);
        let rules = match self.network.load_world_rules(self.name) {
            Ok(rules) => rules,
            Err(error) => return self.invalid_file(report, &file, &error),
        };
        let uploaded = match self.network.load_worlds(self.name) {
            Ok(uploaded) => uploaded,
            Err(error) => {
                return self.invalid_file(report, &layout::worlds_file(self.name), &error);
            }
        };
        for world in rules.worlds() {
            if !uploaded.worlds().contains_key(&world.name) {
                report.push(
                    self.item(Item::warning(
                        Code::NotUploaded,
                        format!("world {} was never uploaded", world.name),
                    ))
                    .path(file.clone())
                    .help(format!(
                        "run mcnet upload world {}, then commit worlds.json",
                        world.name
                    )),
                );
            }
        }
    }

    fn gitignore(&self, rules: &Rules, report: &mut Report) {
        let rel = layout::gitignore(self.name);
        let current = std::fs::read_to_string(self.network.path(&rel))
            .is_ok_and(|text| gitignore::is_current(&text, rules));
        if !current {
            report.push(
                self.item(Item::error(
                    Code::GitignoreStale,
                    "the .gitignore does not match the rules",
                ))
                .path(rel)
                .help(format!("run mcnet rules sync --server {}", self.name)),
            );
        }
    }

    /// Finds files without a rule, rules that match nothing and rules that
    /// never decide because an earlier one always does.
    fn files(&self, server: &Server, rules: &Rules, report: &mut Report) -> Result<Groups, Error> {
        let files_dir = layout::files_dir(self.name);
        let walked = walk(&self.network.path(&files_dir))?;
        for link in &walked.links {
            report.push(
                self.item(Item::warning(
                    Code::Link,
                    "mcnet does not follow links, so it skips this one",
                ))
                .path(format!("{files_dir}/{link}"))
                .help("replace the link with a real file or folder"),
            );
        }
        let pinned: BTreeSet<&str> = server
            .runtime()
            .iter()
            .map(|pin| pin.path.as_str())
            .chain(server.plugins().iter().map(|plugin| plugin.path.as_str()))
            .collect();
        let all: Vec<_> = rules.iter().collect();
        // For each rule: how many files it matches and how many it decides.
        let mut matched = vec![0_usize; all.len()];
        let mut decided = vec![0_usize; all.len()];
        let mut groups = Groups::new();
        for file in &walked.files {
            let rel = file.rel.as_str();
            if is_reserved(rel) || pinned.contains(rel) {
                continue;
            }
            let mut first = None;
            for (position, found) in all.iter().enumerate() {
                if found.rule.path.matches(rel) {
                    matched[position] += 1;
                    first.get_or_insert(position);
                }
            }
            match first {
                Some(position) => decided[position] += 1,
                None => groups
                    .entry(group_of(rel))
                    .or_default()
                    .push(rel.to_owned()),
            }
        }
        self.rule_usage(&all, &matched, &decided, report);
        let empty = self.empty_manifests(server, rules, &walked.files, &groups, report);
        self.no_rule(server, &groups, &empty, report);
        Ok(groups)
    }

    /// Reports rules that repeat an earlier one, match no file, or never
    /// decide because an earlier rule matches all their files.
    fn rule_usage(
        &self,
        all: &[Match<'_>],
        matched: &[usize],
        decided: &[usize],
        report: &mut Report,
    ) {
        // A manifest none of whose rules matches a file (often a plugin
        // whose files are not here) gets one warning instead of one per rule.
        let mut usage: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for (position, found) in all.iter().enumerate() {
            let (rules, unused) = usage.entry(found.source.file.as_str()).or_default();
            *rules += 1;
            *unused += usize::from(matched[position] == 0);
        }
        let mut unused_manifests = BTreeSet::new();
        for (file, (rules, unused)) in usage {
            if rules < 2 || rules != unused {
                continue;
            }
            report.push(
                self.item(Item::warning(
                    Code::RuleUnused,
                    format!("none of its {rules} rules matches a file"),
                ))
                .path(file)
                .help(format!(
                    "check that the files are in {}/, or delete the manifest; run with --verbose to list the rules",
                    layout::files_dir(self.name)
                )),
            );
            unused_manifests.insert(file);
        }
        for (position, found) in all.iter().enumerate() {
            let earlier = all[..position]
                .iter()
                .find(|other| other.rule.path == found.rule.path);
            let location = format!("{} (rule {})", found.source.file, found.index + 1);
            let pattern = found.rule.path.as_str();
            if let Some(earlier) = earlier {
                report.push(
                    self.item(Item::warning(
                        Code::RuleShadowed,
                        format!(
                            "rule {pattern} repeats rule {} of {}",
                            earlier.index + 1,
                            earlier.source.file
                        ),
                    ))
                    .path(location)
                    .help("delete one of the two rules"),
                );
            } else if matched[position] == 0 {
                // Git files are in every clone, so a git rule that matches
                // nothing is worth a warning. Ignored files often do not exist
                // yet (logs, worlds), so those stay in --verbose.
                let grouped = unused_manifests.contains(found.source.file.as_str());
                let item = if grouped {
                    Item::info(Code::RuleUnused, format!("rule {pattern} matches no file"))
                } else if found.rule.to == Destination::Git {
                    Item::warning(Code::RuleUnused, format!("rule {pattern} matches no file"))
                        .help("check the pattern, or delete the rule if the file is gone")
                } else {
                    Item::info(
                        Code::RuleUnused,
                        format!("rule {pattern} matches no file yet"),
                    )
                };
                report.push(self.item(item).path(location));
            } else if decided[position] == 0 {
                // An ignore rule after its git exceptions (world*/** after
                // world*/**/paper-world.yml) decides the data a clone lacks,
                // so only a git rule that never decides is worth a warning.
                let message =
                    format!("rule {pattern} never decides: earlier rules match all its files");
                let item = if found.rule.to == Destination::Git {
                    Item::warning(Code::RuleShadowed, message)
                        .help("move it before the rules that match the same files, or delete it")
                } else {
                    Item::info(Code::RuleShadowed, message)
                };
                report.push(self.item(item).path(location));
            }
        }
    }

    /// Warns about the plugins that have a folder but no rules, unless other
    /// manifests decide all its files. Returns their folders. A plugin
    /// without a folder has nothing to decide.
    fn empty_manifests(
        &self,
        server: &Server,
        rules: &Rules,
        files: &[WalkedFile],
        groups: &Groups,
        report: &mut Report,
    ) -> BTreeSet<String> {
        let mut empty = BTreeSet::new();
        for plugin in server.plugins() {
            let manifest = layout::plugin_manifest(self.name, &plugin.name);
            let has_rules = rules
                .sources()
                .iter()
                .any(|source| source.file == manifest && !source.manifest.rules().is_empty());
            let folder = format!("plugins/{}/", plugin.name);
            let on_disk = format!("{}/{folder}", layout::files_dir(self.name));
            if has_rules || !self.network.path(&on_disk).is_dir() {
                continue;
            }
            let undecided = groups.get(&folder).map_or(0, Vec::len);
            if undecided == 0 && files.iter().any(|file| file.rel.starts_with(&folder)) {
                continue;
            }
            let message = match undecided {
                0 => "the manifest has no rules".to_owned(),
                count => format!("the manifest has no rules for {}", plural(count, "file")),
            };
            report.push(
                self.item(Item::warning(Code::ManifestEmpty, message))
                    .path(manifest)
                    .help(format!("add rules that decide what is in {on_disk}")),
            );
            empty.insert(folder);
        }
        empty
    }

    /// Reports the files without a rule, one warning per group. The folders
    /// in `reported` already have theirs.
    fn no_rule(
        &self,
        server: &Server,
        groups: &Groups,
        reported: &BTreeSet<String>,
        report: &mut Report,
    ) {
        let files_dir = layout::files_dir(self.name);
        for (folder, files) in groups {
            let path = format!("{files_dir}/{folder}");
            let manifest = owner_manifest(server, self.name, folder);
            let (message, help) = if files.len() == 1 && !folder.ends_with('/') {
                (
                    "no rule covers this file".to_owned(),
                    format!("add a rule to {manifest}"),
                )
            } else {
                (
                    format!(
                        "{} {} no rule",
                        plural(files.len(), "file"),
                        if files.len() == 1 { "has" } else { "have" }
                    ),
                    format!("add rules to {manifest}, or run with --verbose to list the files"),
                )
            };
            if !reported.contains(folder) {
                report.push(
                    self.item(Item::warning(Code::NoRule, message))
                        .path(path)
                        .help(help),
                );
            }
            // A top-level file is its own group: the warning already names it.
            if !folder.ends_with('/') {
                continue;
            }
            for file in files {
                report.push(
                    self.item(Item::info(Code::NoRule, "no rule covers this file"))
                        .path(format!("{files_dir}/{file}")),
                );
            }
        }
    }
}

/// The folder a file without a rule is reported under: `plugins/<name>/`
/// for plugin data, the top folder otherwise, and the file itself at the
/// top of `files/`.
fn group_of(rel: &str) -> String {
    let parts: Vec<&str> = rel.split('/').collect();
    match parts.as_slice() {
        ["plugins", name, _, ..] => format!("plugins/{name}/"),
        [single] => (*single).to_owned(),
        [top, ..] => format!("{top}/"),
        [] => String::new(),
    }
}

/// The manifest where rules for `folder` most likely belong: the plugin's
/// when the folder is `plugins/<name>/` of a pinned plugin.
fn owner_manifest(server: &Server, name: &ServerName, folder: &str) -> String {
    folder
        .strip_prefix("plugins/")
        .and_then(|rest| rest.strip_suffix('/'))
        .and_then(|plugin_folder| {
            server
                .plugins()
                .iter()
                .find(|plugin| plugin.name.as_str().eq_ignore_ascii_case(plugin_folder))
        })
        .map_or_else(
            || layout::rules_file(name),
            |plugin| layout::plugin_manifest(name, &plugin.name),
        )
}

/// The root `.gitignore` must keep `.env` and jars out of Git.
fn root_gitignore(network: &Network, report: &mut Report) {
    let text = std::fs::read_to_string(network.path(".gitignore")).unwrap_or_default();
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let has = |options: &[&str]| lines.iter().any(|line| options.contains(line));
    let mut missing = Vec::new();
    if !has(&[".env", "/.env", "**/.env"]) {
        missing.push(".env");
    }
    if !has(&["*.jar", "*.[jJ][aA][rR]", "**/*.jar"]) {
        missing.push("*.jar");
    }
    if !missing.is_empty() {
        report.push(
            Item::error(
                Code::RootGitignore,
                format!(
                    "the root .gitignore does not ignore {}",
                    missing.join(" and ")
                ),
            )
            .path(".gitignore")
            .help(format!(
                "add {} to .gitignore, one per line",
                missing.join(" and ")
            )),
        );
    }
}

/// Editors check `server.json` and the manifests with the schemas of the
/// network, which only `init` refreshes.
fn stale_schemas(network: &Network, report: &mut Report) {
    for (name, text) in schema::files() {
        let rel = format!("{SCHEMA}/{name}");
        let current = std::fs::read_to_string(network.path(&rel))
            .is_ok_and(|found| found.replace("\r\n", "\n") == text);
        if !current {
            let version = env!("CARGO_PKG_VERSION");
            report.push(
                Item::warning(
                    Code::SchemaStale,
                    format!("it is not the schema of mcnet {version}"),
                )
                .path(rel)
                .help("run mcnet init, or mcnet upgrade if somebody else has a newer mcnet"),
            );
        }
    }
}

/// Folders in `manifests/` that belong to no server.
fn unused_manifest_folders(network: &Network, report: &mut Report) -> Result<(), Error> {
    let servers: BTreeSet<String> = network.server_folders()?.into_iter().collect();
    for folder in folders(&network.path(MANIFESTS))? {
        if !servers.contains(&folder) {
            report.push(
                Item::warning(Code::ManifestUnused, "no server uses these manifests")
                    .path(format!("{MANIFESTS}/{folder}/"))
                    .help(format!(
                        "delete the folder, or create the server in {SERVERS}/{folder}/"
                    )),
            );
        }
    }
    Ok(())
}

/// Every declared variable should be listed in `.env.example`, so whoever
/// clones the network knows what to set.
fn env_example(network: &Network, variables: &BTreeMap<String, String>, report: &mut Report) {
    if variables.is_empty() {
        return;
    }
    let text = std::fs::read_to_string(network.path(".env.example")).unwrap_or_default();
    let listed: BTreeSet<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.strip_prefix("export ").unwrap_or(line).split_once('='))
        .map(|(key, _)| key.trim())
        .collect();
    for (variable, manifest) in variables {
        if !listed.contains(variable.as_str()) {
            report.push(
                Item::warning(
                    Code::EnvExampleMissing,
                    format!("{variable} is declared in {manifest} but missing"),
                )
                .path(".env.example")
                .help(format!("add {variable}= to .env.example")),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_files_by_folder() {
        assert_eq!(
            group_of("plugins/Essentials/userdata/a.yml"),
            "plugins/Essentials/"
        );
        assert_eq!(
            group_of("plugins/Essentials/config.yml"),
            "plugins/Essentials/"
        );
        assert_eq!(group_of("plugins/readme.txt"), "plugins/");
        assert_eq!(group_of("world/region/r.0.0.mca"), "world/");
        assert_eq!(group_of("eula.txt"), "eula.txt");
    }
}
