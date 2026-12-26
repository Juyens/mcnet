//! `mcnet deploy`: build servers for production from a network.
//!
//! The source is a network folder, used as is, or a Git url cloned into a
//! temporary folder. Each server becomes `<to>/<server>/` with the files
//! its rules send to `git`, those of its `bucket.json` and its pinned jars,
//! obtained by hash, and its secrets filled in with their real values. Nothing from `manifests/`
//! and no `server.json` goes to production.
//!
//! Everything is checked before anything is written: the targets, every
//! variable and every jar. A new server folder is built next to its target
//! and renamed into place; with `--overwrite` each file is replaced through
//! a temporary file. An interrupted deploy never leaves half a file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

use crate::Error;
use crate::env::Values;
use crate::jar::{read_descriptor, sha256};
use crate::lock;
use crate::model::{Destination, Secret, Server, ServerName, Sha256};
use crate::network::{Network, check_path, is_jar, is_reserved, layout, to_os_path, walk};
use crate::ops::bucket::cannot_get_file;
use crate::ops::plural;
use crate::ops::run::fill;
use crate::ops::stored::{State, StoredFiles};
use crate::plan::write_file;
use crate::report::{Code, Item, Report};
use crate::source::{LocalSource, Source, obtain_files, obtain_pins};

/// The folder of plugin jars, in a server folder.
pub(super) const PLUGINS: &str = "plugins";
/// Where `--overwrite` moves a plugin's other jars, inside `plugins/`.
pub(super) const OLD: &str = ".old";

/// The network to deploy, ready to read.
pub struct Checkout {
    network: Network,
    /// The source as the user gave it, for the report.
    source: String,
    /// How many changes a source folder has not committed.
    uncommitted: usize,
    /// The temporary clone, removed when the checkout is dropped. Declared
    /// last so that it outlives everything that points into it.
    _temp: Option<TempFolder>,
}

impl Checkout {
    /// Opens `source`: an existing folder, used as is, or else a Git url,
    /// cloned with `--depth 1` (and `--branch git_ref`) into a temporary
    /// folder with the system Git. `env_file` replaces the network's
    /// `.env`.
    pub fn open(
        source: &str,
        git_ref: Option<&str>,
        env_file: Option<PathBuf>,
    ) -> Result<Self, Error> {
        Self::open_with("git", source, git_ref, env_file)
    }

    fn open_with(
        git: &str,
        source: &str,
        git_ref: Option<&str>,
        env_file: Option<PathBuf>,
    ) -> Result<Self, Error> {
        let folder = Path::new(source);
        if folder.is_dir() {
            if git_ref.is_some() {
                return Err(Error::invalid(
                    "--ref only applies to a git url",
                    "leave out --ref, or pass the repository's url",
                ));
            }
            let network = Network::open(folder)?.with_env_file(env_file);
            let uncommitted = uncommitted(git, network.root());
            return Ok(Self {
                network,
                source: source.to_owned(),
                uncommitted,
                _temp: None,
            });
        }
        if !is_git_url(source) {
            return Err(Error::invalid(
                format!("{source} is neither a folder nor a git url"),
                "pass the network's folder, or a url such as https://github.com/owner/network.git",
            ));
        }
        check_credentials(source)?;
        if let Some(git_ref) = git_ref
            && (git_ref.is_empty() || git_ref.starts_with('-'))
        {
            return Err(Error::invalid(
                format!("invalid --ref {git_ref:?}"),
                "pass a branch or a tag",
            ));
        }
        let temp = TempFolder::new()?;
        clone(git, source, git_ref, &temp.0)?;
        let network = Network::open(&temp.0)?.with_env_file(env_file);
        Ok(Self {
            network,
            source: source.to_owned(),
            uncommitted: 0,
            _temp: Some(temp),
        })
    }

    pub fn network(&self) -> &Network {
        &self.network
    }

    /// The folder of the network: the source folder or the clone.
    pub fn root(&self) -> &Path {
        self.network.root()
    }
}

/// A folder removed when dropped.
struct TempFolder(PathBuf);

impl TempFolder {
    fn new() -> Result<Self, Error> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.subsec_nanos());
        let path = std::env::temp_dir().join(format!(
            "mcnet-deploy-{}-{nanos}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).map_err(Error::io_with("create", &path))?;
        Ok(Self(path))
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = remove_tree(&self.0);
    }
}

/// Deletes a folder, read-only files included, as Git leaves its packs.
fn remove_tree(path: &Path) -> std::io::Result<()> {
    if std::fs::remove_dir_all(path).is_ok() {
        return Ok(());
    }
    for file in walk(path).map_or_default(|walk| walk.files) {
        let file = to_os_path(path, &file.rel);
        if let Ok(metadata) = std::fs::metadata(&file) {
            let mut permissions = metadata.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(&file, permissions);
        }
    }
    std::fs::remove_dir_all(path)
}

/// Whether `text` looks like a Git url: `scheme://...` or the short SSH
/// form `user@host:path`.
fn is_git_url(text: &str) -> bool {
    if text.contains("://") {
        return true;
    }
    text.split_once(':').is_some_and(|(before, after)| {
        before.contains('@') && !before.contains(['/', '\\']) && !after.is_empty()
    })
}

/// Refuses a url with a password or token in it. The url is never shown,
/// in case it holds one.
fn check_credentials(url: &str) -> Result<(), Error> {
    let (scheme, rest) = url.split_once("://").unwrap_or(("ssh", url));
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let Some((user, _)) = authority.rsplit_once('@') else {
        return Ok(());
    };
    let web = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    if user.contains(':') || (web && !user.is_empty()) {
        return Err(Error::invalid(
            "the url holds credentials",
            "remove them from the url and use a deploy key or a credential helper",
        ));
    }
    Ok(())
}

/// Clones `url` into the empty folder `into`.
fn clone(git: &str, url: &str, git_ref: Option<&str>, into: &Path) -> Result<(), Error> {
    let mut command = Command::new(git);
    command.args(["clone", "--depth", "1", "--quiet"]);
    if let Some(git_ref) = git_ref {
        command.args(["--branch", git_ref]);
    }
    command
        .arg("--")
        .arg(url)
        .arg(into)
        // Credentials come from a deploy key or a credential helper; Git
        // never stops to ask for a password.
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let output = match command.output() {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::invalid(
                "git is not installed",
                "install Git, or pass the network's folder instead of a url",
            ));
        }
        Err(error) => return Err(Error::io("run", Path::new(git), error)),
    };
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let reason = lines
        .iter()
        .find_map(|line| {
            line.strip_prefix("fatal: ")
                .or_else(|| line.strip_prefix("error: "))
        })
        .or(lines.last().copied())
        .unwrap_or("no reason given");
    Err(Error::invalid(
        format!("git clone failed: {reason}"),
        "check the url, the --ref and that this machine can read the repository",
    ))
}

/// How many changes Git sees in `folder` that are not committed; 0 when
/// it is not a repository or Git is missing.
fn uncommitted(git: &str, folder: &Path) -> usize {
    Command::new(git)
        .arg("-C")
        .arg(folder)
        .args(["status", "--porcelain", "--", "."])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map_or(0, |output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count()
        })
}

#[derive(Debug, Clone)]
pub struct DeployRequest {
    pub servers: Vec<ServerName>,
    /// The folder that holds one folder per server.
    pub to: PathBuf,
    /// Write over a folder that has content.
    pub overwrite: bool,
    pub dry_run: bool,
    /// The process environment. It wins over the `.env` for secret values.
    pub environment: Values,
}

#[derive(Debug, Serialize)]
struct DeployData {
    source: String,
    to: String,
    servers: Vec<ServerData>,
}

#[derive(Debug, Serialize)]
struct ServerData {
    server: ServerName,
    target: String,
    /// Files and jars written.
    files: usize,
    jars: usize,
    /// Declared secrets filled in; their values are never in a report.
    secrets: usize,
    /// Jars moved to `plugins/.old/`, relative to the server folder.
    moved: Vec<String>,
}

/// What a file of the server folder gets.
enum Content {
    /// The file of the network, as it is.
    Copy(PathBuf),
    /// A file with its secrets filled in.
    Filled(Vec<u8>),
}

/// One server, checked and ready to write.
struct Planned {
    server: Server,
    target: PathBuf,
    /// Whether the target has content, written over.
    over: bool,
    /// Relative to the server folder.
    files: Vec<(String, Content)>,
    /// The bucket files to write, relative to the server folder.
    stored: Vec<(String, Sha256)>,
    /// The pinned jars to write, relative to the server folder.
    jars: Vec<(String, Sha256)>,
    /// Jars to move aside: from, to and why, relative to the server folder.
    moves: Vec<(String, String, String)>,
    secrets: usize,
}

/// Builds each requested server in `<to>/<server>/`. `remote` are the
/// sources of jars after the network's own files: the bucket and urls.
pub fn deploy(
    checkout: &Checkout,
    remote: &[&dyn Source],
    request: &DeployRequest,
) -> Result<Report, Error> {
    let network = &checkout.network;
    let mut report = Report::new("deploy").dry_run(request.dry_run);
    if checkout.uncommitted > 0 {
        report.push(
            Item::warning(
                Code::Uncommitted,
                format!(
                    "{} not committed in {}",
                    plural(checkout.uncommitted, "change"),
                    checkout.source
                ),
            )
            .help("commit them, or deploy from the repository's url"),
        );
    }
    let mut names: Vec<&ServerName> = Vec::new();
    for name in &request.servers {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() {
        return Err(Error::invalid(
            "no server to deploy",
            "pass --server <name>",
        ));
    }

    // The targets first: the cheapest checks.
    let mut planned = Vec::new();
    for name in names {
        let server = network.load_server(name)?;
        let target = request.to.join(name.as_str());
        let over = check_target(&target, request.overwrite)?;
        planned.push(Planned {
            server,
            target,
            over,
            files: Vec::new(),
            stored: Vec::new(),
            jars: Vec::new(),
            moves: Vec::new(),
            secrets: 0,
        });
    }

    // Every variable of every deployed server, before reading any file.
    let values = Values::load(network.env_file())?.overridden_by(&request.environment);
    let mut all_rules = Vec::new();
    let mut needed = BTreeSet::new();
    for server in &planned {
        let rules = network.load_rules(&server.server)?;
        needed.extend(rules.secrets().map(|(_, secret)| secret.env.to_string()));
        all_rules.push(rules);
    }
    let missing = values.missing(needed.iter().map(String::as_str));
    if !missing.is_empty() {
        let env_file = network.env_file();
        let place = if env_file.is_file() {
            format!("{} or the environment", shown(env_file))
        } else {
            "the environment".to_owned()
        };
        return Err(Error::invalid(
            format!("no value for {} in {place}", missing.join(", ")),
            "pass the production .env with --env, or set the variables in the environment",
        ));
    }

    for (server, rules) in planned.iter_mut().zip(&all_rules) {
        plan_files(network, server, rules, &values)?;
    }
    // Both report everything they miss before the deploy stops.
    let jars = plan_jars(network, &mut planned, remote, &mut report)?;
    let stored = plan_stored(network, &mut planned, &all_rules, remote, &mut report)?;
    let (Some(jars), Some(stored)) = (jars, stored) else {
        return Ok(report);
    };
    for server in &mut planned {
        if server.over {
            plan_moves(server)?;
        }
    }

    let mut writes = Vec::new();
    for server in &planned {
        writes.push(to_write(server, &jars, &stored)?);
    }
    if !request.dry_run {
        write_servers(&request.to, &planned, &writes)?;
    }
    let data = planned
        .iter()
        .zip(&writes)
        .map(|(server, files)| report_server(&mut report, server, files))
        .collect();
    report
        .set_data(&DeployData {
            source: checkout.source.clone(),
            to: shown(&request.to),
            servers: data,
        })
        .expect("deploy data always serializes");
    Ok(report)
}

/// Writes every planned server. New folders are built aside, all of them,
/// before any is placed; folders with content are written over.
fn write_servers(to: &Path, planned: &[Planned], writes: &[Vec<Write>]) -> Result<(), Error> {
    let mut staged = Staged::default();
    std::fs::create_dir_all(to).map_err(Error::io_with("create", to))?;
    for (server, files) in planned.iter().zip(writes) {
        if !server.over {
            let staging = to.join(format!(".{}.mcnet-partial", server.server.name()));
            if staging.exists() {
                remove_tree(&staging).map_err(Error::io_with("delete", &staging))?;
            }
            staged.0.push(staging.clone());
            write_all(&staging, files)?;
        }
    }
    for (server, files) in planned.iter().zip(writes) {
        if server.over {
            write_all(&server.target, files)?;
            move_aside(server)?;
        }
    }
    for (staging, server) in staged.take().iter().zip(planned.iter().filter(|s| !s.over)) {
        place(staging, &server.target)?;
    }
    Ok(())
}

/// The items and data of one deployed server.
fn report_server(report: &mut Report, server: &Planned, files: &[Write]) -> ServerData {
    let name = server.server.name();
    let target = shown(&server.target);
    let file_count = files.iter().filter(|file| !file.jar).count();
    let jar_count = files.len() - file_count;
    for file in files {
        let path = format!("{target}/{}", file.rel);
        let message = match &file.from {
            Some(from) => format!("{} from {from}", file.rel),
            None => file.rel.clone(),
        };
        report.push(
            Item::info(Code::Write, message)
                .server(name.clone())
                .path(path),
        );
    }
    for (from, to, why) in &server.moves {
        report.push(
            Item::change(Code::Move, format!("{target}/{from}"))
                .server(name.clone())
                .message(format!("{from} to {to}: {why}")),
        );
    }
    let counts = format!(
        "{} and {}",
        plural(file_count, "file"),
        plural(jar_count, "jar")
    );
    if !server.over {
        report.push(
            Item::change(Code::Deploy, target.clone())
                .server(name.clone())
                .message(format!("{name} to {target} ({counts})")),
        );
    } else if files.is_empty() && server.moves.is_empty() {
        report.push(
            Item::info(Code::Deploy, format!("{name} in {target} is up to date"))
                .server(name.clone())
                .path(target.clone()),
        );
    } else {
        report.push(
            Item::change(Code::Deploy, target.clone())
                .server(name.clone())
                .message(format!("{name} over {target} ({counts} written)")),
        );
    }
    ServerData {
        server: name.clone(),
        target,
        files: file_count,
        jars: jar_count,
        secrets: server.secrets,
        moved: server.moves.iter().map(|(from, ..)| from.clone()).collect(),
    }
}

/// Whether `target` has content, which only `--overwrite` writes over.
/// Refuses a file, a folder with content without `--overwrite`, and a
/// running server.
fn check_target(target: &Path, overwrite: bool) -> Result<bool, Error> {
    let metadata = match std::fs::symlink_metadata(target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(Error::io("read", target, error)),
    };
    if !metadata.is_dir() {
        return Err(Error::invalid(
            format!("{} is not a folder", shown(target)),
            "pass --to a folder that holds one folder per server",
        ));
    }
    let empty = std::fs::read_dir(target)
        .map_err(Error::io_with("read", target))?
        .next()
        .is_none();
    if empty {
        return Ok(false);
    }
    if !overwrite {
        return Err(Error::invalid(
            format!("{} is not empty", shown(target)),
            "deploy to an empty folder, or pass --overwrite to write over it",
        ));
    }
    if let Some(held) = lock::running_in(target)? {
        return Err(Error::invalid(
            format!(
                "the server in {} is running: {held} is locked",
                shown(target)
            ),
            "stop the server first",
        ));
    }
    Ok(true)
}

/// The `git` files of the server, with the declared secrets filled in.
fn plan_files(
    network: &Network,
    planned: &mut Planned,
    rules: &crate::network::Rules,
    values: &Values,
) -> Result<(), Error> {
    let name = planned.server.name().clone();
    let files_rel = layout::files_dir(&name);
    let files_dir = network.path(&files_rel);
    let git: Vec<String> = walk(&files_dir)?
        .files
        .into_iter()
        .map(|file| file.rel)
        .filter(|rel| {
            !is_reserved(rel)
                && rules
                    .first_match(rel)
                    .is_some_and(|found| found.rule.to == Destination::Git)
        })
        .collect();
    let mut by_file: BTreeMap<&str, Vec<Secret>> = BTreeMap::new();
    for (source, secret) in rules.secrets() {
        if !git.iter().any(|rel| rel == secret.file.as_str()) {
            return Err(Error::invalid(
                format!(
                    "{files_rel}/{} has declared secrets but is not a git file",
                    secret.file
                ),
                format!(
                    "give it a git rule, or remove its secrets from {}",
                    source.file
                ),
            ));
        }
        by_file
            .entry(secret.file.as_str())
            .or_default()
            .push(secret.clone());
    }
    for rel in &git {
        let path = to_os_path(&files_dir, rel);
        let content = match by_file.get(rel.as_str()) {
            Some(secrets) => {
                let text = std::fs::read_to_string(&path).map_err(Error::io_with("read", &path))?;
                planned.secrets += secrets.len();
                Content::Filled(fill(rel, &text, secrets, Some(values))?.into_bytes())
            }
            None => Content::Copy(path),
        };
        planned.files.push((rel.clone(), content));
    }
    Ok(())
}

/// The sources of jars: the network's own files, then `remote`.
fn local_source(network: &Network, planned: &[Planned]) -> LocalSource {
    let mut local = LocalSource::new();
    for server in planned {
        let files = layout::files_dir(server.server.name());
        for pin in server.server.pins() {
            local.add(
                pin.sha256.clone(),
                network.path(&format!("{files}/{}", pin.path)),
            );
        }
    }
    local
}

/// The jars or bucket files by hash, with their source.
type Jars = BTreeMap<Sha256, (Vec<u8>, String)>;

/// Obtains every pinned jar a target does not already hold, each one once.
/// Each one missing is an error item, and then there are no jars.
fn plan_jars(
    network: &Network,
    planned: &mut [Planned],
    remote: &[&dyn Source],
    report: &mut Report,
) -> Result<Option<Jars>, Error> {
    let local = local_source(network, planned);
    let mut sources: Vec<&dyn Source> = vec![&local];
    sources.extend_from_slice(remote);
    let mut wanted = Vec::new();
    for server in planned.iter_mut() {
        let name = server.server.name().clone();
        for pin in server.server.pins() {
            let rel = pin.path.to_string();
            check_path(&server.target, &rel)?;
            if server.over && holds(&to_os_path(&server.target, &rel), &pin.sha256)? {
                continue;
            }
            let at = format!("{}/{rel}", layout::files_dir(&name));
            server.jars.push((rel, pin.sha256.clone()));
            wanted.push((name.clone(), at, pin));
        }
    }
    let mut all = obtain_pins(&sources, wanted.iter().map(|(_, _, pin)| pin));
    let mut jars = Jars::new();
    let mut complete = true;
    for (name, at, pin) in &wanted {
        if jars.contains_key(&pin.sha256) {
            continue;
        }
        let place = |item: Item| item.server(name.clone()).path(at.clone());
        let obtained = all.get_mut(&pin.sha256).expect("every pin was asked for");
        if let Some(found) = obtained.found.take() {
            for problem in obtained.problems.drain(..) {
                report.push(place(Item::warning(Code::SourceFailed, problem)));
            }
            jars.insert(pin.sha256.clone(), found);
        } else {
            complete = false;
            let why = if obtained.problems.is_empty() {
                String::new()
            } else {
                format!(": {}", obtained.problems.join("; "))
            };
            report.push(
                place(Item::error(
                    Code::JarMissing,
                    format!("cannot get the pinned file{why}"),
                ))
                .help("upload it from a machine that has it, or give the pin a url"),
            );
        }
    }
    Ok(complete.then_some(jars))
}

/// Obtains every file of each `bucket.json` that a target does not already
/// hold. What is deployed is what the network records: changes not uploaded
/// only get a warning.
fn plan_stored(
    network: &Network,
    planned: &mut [Planned],
    rules: &[crate::network::Rules],
    remote: &[&dyn Source],
    report: &mut Report,
) -> Result<Option<Jars>, Error> {
    let mut servers = Vec::new();
    let mut local = LocalSource::new();
    for (server, rules) in planned.iter().zip(rules) {
        let stored = StoredFiles::read(network, &server.server, rules)?;
        for file in stored.files() {
            if let Some(hash) = file.recorded {
                local.add(hash.clone(), network.path(&stored.rel(file.path)));
            }
        }
        servers.push(stored);
    }
    let mut sources: Vec<&dyn Source> = vec![&local];
    sources.extend_from_slice(remote);
    let mut wanted = Vec::new();
    for (server, stored) in planned.iter_mut().zip(&servers) {
        report.extend(not_uploaded(stored));
        for file in stored.files() {
            let Some(hash) = file.recorded else {
                continue;
            };
            check_path(&server.target, file.path)?;
            if server.over && holds(&to_os_path(&server.target, file.path), hash)? {
                continue;
            }
            server.stored.push((file.path.to_owned(), hash.clone()));
            wanted.push((stored, file.path, hash));
        }
    }
    let mut all = obtain_files(&sources, wanted.iter().map(|(_, _, hash)| *hash));
    let mut found = Jars::new();
    let mut complete = true;
    for (stored, path, hash) in wanted {
        if found.contains_key(hash) {
            continue;
        }
        let place = |item: Item| item.server(stored.server().clone()).path(stored.rel(path));
        let obtained = all.get_mut(hash).expect("every file was asked for");
        if let Some(bytes) = obtained.found.take() {
            for problem in obtained.problems.drain(..) {
                report.push(place(Item::warning(Code::SourceFailed, problem)));
            }
            found.insert(hash.clone(), bytes);
        } else {
            complete = false;
            report.push(place(cannot_get_file(&obtained.problems)));
        }
    }
    Ok(complete.then_some(found))
}

/// A warning when a source folder has changes to bucket files that are not
/// uploaded, which are not deployed.
fn not_uploaded(stored: &StoredFiles) -> Option<Item> {
    let changed = stored
        .files()
        .filter(|file| {
            matches!(
                file.state,
                State::New | State::Changed | State::Deleted | State::Conflict
            )
        })
        .count();
    (changed > 0).then(|| {
        Item::warning(
            Code::NotUploaded,
            format!(
                "{} changed and not uploaded: the network's version is deployed",
                plural(changed, "bucket file")
            ),
        )
        .server(stored.server().clone())
        .path(layout::bucket_file(stored.server()))
        .help("run mcnet upload first to deploy the changes")
    })
}

/// Whether `path` holds the bytes with this hash.
fn holds(path: &Path, hash: &Sha256) -> Result<bool, Error> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(&sha256(&bytes) == hash),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::io("read", path, error)),
    }
}

/// The jars in the target's `plugins/` whose descriptor names a pinned
/// plugin but that are not its pinned jar: they move to `plugins/.old/`.
fn plan_moves(planned: &mut Planned) -> Result<(), Error> {
    let dir = planned.target.join(PLUGINS);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(Error::io("read", &dir, error)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(Error::io_with("read", &dir))?;
        let is_file = entry
            .file_type()
            .map_err(Error::io_with("read", &entry.path()))?
            .is_file();
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_file && is_jar(&name) {
            names.push(name);
        }
    }
    names.sort();
    let mut taken = BTreeSet::new();
    for name in names {
        let rel = format!("{PLUGINS}/{name}");
        let plugins = planned.server.plugins();
        if plugins
            .iter()
            .any(|plugin| plugin.path.as_str().eq_ignore_ascii_case(&rel))
        {
            continue;
        }
        let path = dir.join(&name);
        let bytes = std::fs::read(&path).map_err(Error::io_with("read", &path))?;
        let known = |name: &str| planned.server.plugin(name).is_some();
        let Ok(Some(descriptor)) = read_descriptor(&bytes, planned.server.is_proxy(), known) else {
            continue;
        };
        let Some(plugin) = plugins
            .iter()
            .find(|plugin| plugin.name.as_str().eq_ignore_ascii_case(&descriptor.name))
        else {
            continue;
        };
        let to = free_name(&dir.join(OLD), &name, &mut taken);
        planned.moves.push((
            rel,
            format!("{PLUGINS}/{OLD}/{to}"),
            format!("{} is pinned to {}", plugin.name, plugin.path),
        ));
    }
    Ok(())
}

/// `name`, or `<stem>.<n>.jar`, so that nothing in `dir` is overwritten.
pub(super) fn free_name(dir: &Path, name: &str, taken: &mut BTreeSet<String>) -> String {
    let stem = &name[..name.len() - 4];
    let extension = &name[name.len() - 4..];
    let mut candidate = name.to_owned();
    let mut n = 1;
    while taken.contains(&candidate.to_ascii_lowercase()) || dir.join(&candidate).exists() {
        candidate = format!("{stem}.{n}{extension}");
        n += 1;
    }
    taken.insert(candidate.to_ascii_lowercase());
    candidate
}

/// A file to write in a server folder.
struct Write {
    /// Relative to the server folder.
    rel: String,
    bytes: Vec<u8>,
    jar: bool,
    /// The source of a jar or bucket file.
    from: Option<String>,
}

/// The files of a server to write: all of them for a new folder, and only
/// those that differ when writing over one.
fn to_write(planned: &Planned, jars: &Jars, stored: &Jars) -> Result<Vec<Write>, Error> {
    let mut writes = Vec::new();
    for (rel, content) in &planned.files {
        let bytes = match content {
            Content::Copy(path) => std::fs::read(path).map_err(Error::io_with("read", path))?,
            Content::Filled(bytes) => bytes.clone(),
        };
        if planned.over {
            let target = to_os_path(&planned.target, rel);
            match std::fs::read(&target) {
                Ok(existing) if existing == bytes => continue,
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(Error::io("read", &target, error)),
            }
        }
        writes.push(Write {
            rel: rel.clone(),
            bytes,
            jar: false,
            from: None,
        });
    }
    for (files, contents, jar) in [
        (&planned.stored, stored, false),
        (&planned.jars, jars, true),
    ] {
        for (rel, hash) in files {
            let (bytes, from) = &contents[hash];
            writes.push(Write {
                rel: rel.clone(),
                bytes: bytes.clone(),
                jar,
                from: Some(from.clone()),
            });
        }
    }
    Ok(writes)
}

fn write_all(dir: &Path, files: &[Write]) -> Result<(), Error> {
    for file in files {
        write_file(&to_os_path(dir, &file.rel), &file.bytes)?;
    }
    Ok(())
}

fn move_aside(planned: &Planned) -> Result<(), Error> {
    for (from, to, _) in &planned.moves {
        let from = to_os_path(&planned.target, from);
        let to = to_os_path(&planned.target, to);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(Error::io_with("create", parent))?;
        }
        std::fs::rename(&from, &to).map_err(Error::io_with("move", &from))?;
    }
    Ok(())
}

/// Puts a built folder in place of the missing or empty `target`.
fn place(staging: &Path, target: &Path) -> Result<(), Error> {
    if !target.exists() {
        return std::fs::rename(staging, target).map_err(Error::io_with("move", staging));
    }
    // An empty folder that may be a mount point: move what it gets in.
    let entries = std::fs::read_dir(staging).map_err(Error::io_with("read", staging))?;
    for entry in entries {
        let entry = entry.map_err(Error::io_with("read", staging))?;
        let from = entry.path();
        std::fs::rename(&from, target.join(entry.file_name()))
            .map_err(Error::io_with("move", &from))?;
    }
    std::fs::remove_dir(staging).map_err(Error::io_with("delete", staging))
}

/// Folders being built; removed if the deploy stops before placing them.
#[derive(Default)]
struct Staged(Vec<PathBuf>);

impl Staged {
    fn take(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.0)
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = remove_tree(path);
        }
    }
}

/// A path as the user reads it, with `/` separators.
fn shown(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_urls_and_folders() {
        for url in [
            "https://github.com/owner/network.git",
            "ssh://git@github.com/owner/network.git",
            "file:///C:/repos/network.git",
            "git@github.com:owner/network.git",
        ] {
            assert!(is_git_url(url), "{url}");
        }
        for text in ["network", r"C:\network", "./a:b", "host:path", "a@b:"] {
            assert!(!is_git_url(text), "{text}");
        }
    }

    #[test]
    fn credentials_in_a_url_are_refused() {
        for url in [
            "https://ghp_token@github.com/owner/network.git",
            "https://user:token@github.com/owner/network.git",
            "ssh://git:secret@host/network.git",
            "user:secret@host:network.git",
        ] {
            let error = check_credentials(url).unwrap_err();
            assert_eq!(error.to_string(), "the url holds credentials", "{url}");
        }
        for url in [
            "https://github.com/owner/network.git",
            "ssh://git@github.com/owner/network.git",
            "git@github.com:owner/network.git",
            "https://github.com/owner/a@b.git",
        ] {
            assert!(check_credentials(url).is_ok(), "{url}");
        }
    }

    #[test]
    fn without_git_a_url_says_so() {
        let error = Checkout::open_with(
            "mcnet-no-such-git",
            "https://example.invalid/network.git",
            None,
            None,
        )
        .err()
        .unwrap();
        assert_eq!(error.to_string(), "git is not installed");
    }

    #[test]
    fn names_in_old_never_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("LP.jar"), b"x").unwrap();
        let mut taken = BTreeSet::new();
        assert_eq!(free_name(dir.path(), "LP.jar", &mut taken), "LP.1.jar");
        assert_eq!(free_name(dir.path(), "LP.jar", &mut taken), "LP.2.jar");
        assert_eq!(free_name(dir.path(), "Other.JAR", &mut taken), "Other.JAR");
    }
}
