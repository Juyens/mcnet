//! A network folder: finding it, its layout, and loading its servers and
//! their rules.
//!
//! Paths inside a network are relative to its root, with `/` separators.
//! They become OS paths only here and in [`crate::plan`].

use std::path::{Path, PathBuf};

use crate::Error;
use crate::model::{
    BucketFiles, LoadError, Manifest, PluginName, Rule, Secret, Server, ServerName, WorldRules,
    Worlds,
};

/// The folder of the servers.
pub const SERVERS: &str = "servers";
/// The folder of the manifests.
pub const MANIFESTS: &str = "manifests";
/// The folder of the schemas.
pub const SCHEMA: &str = "schema";
/// The file that marks the root of a network.
pub const MARKER: &str = "schema/server.schema.json";

/// The file in `files/` with the hashes of the bucket files this machine
/// last had in common with the network. It tells a file changed here from
/// one that is out of date, and never goes to Git.
pub const SYNCED: &str = ".mcnet-synced.json";

/// The file in `files/` with the plugin jars and worlds mcnet put there. It
/// never goes to Git.
pub const INSTALLED: &str = ".mcnet-installed.json";

/// Where the worlds that an install replaces go: next to the servers of a
/// deploy, or in the `files/` of a server of the network. It is not a valid
/// server name.
pub const WORLD_BACKUPS: &str = ".world-backups";

/// Paths of a network, relative to its root.
pub mod layout {
    use crate::model::{PluginName, ServerName};

    pub fn server_dir(server: &ServerName) -> String {
        format!("{}/{server}", super::SERVERS)
    }

    pub fn server_file(server: &ServerName) -> String {
        format!("{}/{server}/server.json", super::SERVERS)
    }

    /// The hashes of the server's files kept in the bucket.
    pub fn bucket_file(server: &ServerName) -> String {
        format!("{}/{server}/bucket.json", super::SERVERS)
    }

    /// The hashes of the server's worlds kept in the bucket.
    pub fn worlds_file(server: &ServerName) -> String {
        format!("{}/{server}/worlds.json", super::SERVERS)
    }

    pub fn synced_file(server: &ServerName) -> String {
        format!("{}/{server}/files/{}", super::SERVERS, super::SYNCED)
    }

    pub fn installed_file(server: &ServerName) -> String {
        format!("{}/{server}/files/{}", super::SERVERS, super::INSTALLED)
    }

    /// The folder with the server's own files, the root of every rule.
    pub fn files_dir(server: &ServerName) -> String {
        format!("{}/{server}/files", super::SERVERS)
    }

    pub fn gitignore(server: &ServerName) -> String {
        format!("{}/{server}/files/.gitignore", super::SERVERS)
    }

    pub fn manifests_dir(server: &ServerName) -> String {
        format!("{}/{server}", super::MANIFESTS)
    }

    pub fn rules_file(server: &ServerName) -> String {
        format!("{}/{server}/server.rules.json", super::MANIFESTS)
    }

    /// The worlds of the server that go to the bucket.
    pub fn world_rules_file(server: &ServerName) -> String {
        format!("{}/{server}/world.rules.json", super::MANIFESTS)
    }

    pub fn plugin_manifests_dir(server: &ServerName) -> String {
        format!("{}/{server}/plugins", super::MANIFESTS)
    }

    pub fn plugin_manifest(server: &ServerName, plugin: &PluginName) -> String {
        format!("{}/{server}/plugins/{plugin}.json", super::MANIFESTS)
    }
}

/// An open network folder.
#[derive(Debug, Clone)]
pub struct Network {
    root: PathBuf,
    env_file: PathBuf,
}

impl Network {
    /// The network at `root`, which must hold [`MARKER`].
    pub fn open(root: &Path) -> Result<Self, Error> {
        let root = std::path::absolute(root).map_err(Error::io_with("resolve", root))?;
        if root.join(MARKER).is_file() {
            Ok(Self::at(root))
        } else {
            Err(Error::NotANetwork { start: root })
        }
    }

    /// The closest network that contains `start`, going up.
    pub fn find(start: &Path) -> Result<Self, Error> {
        let start = std::path::absolute(start).map_err(Error::io_with("resolve", start))?;
        let mut dir = start.as_path();
        loop {
            if dir.join(MARKER).is_file() {
                return Ok(Self::at(dir.to_owned()));
            }
            match dir.parent() {
                Some(parent) => dir = parent,
                None => return Err(Error::NotANetwork { start }),
            }
        }
    }

    fn at(root: PathBuf) -> Self {
        let env_file = root.join(".env");
        Self { root, env_file }
    }

    /// Uses `env_file` instead of the network's `.env`.
    #[must_use]
    pub fn with_env_file(mut self, env_file: Option<PathBuf>) -> Self {
        if let Some(env_file) = env_file {
            self.env_file = env_file;
        }
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The `.env` with the values of secrets and settings.
    pub fn env_file(&self) -> &Path {
        &self.env_file
    }

    /// The OS path of `rel`, a path relative to the root.
    pub fn path(&self, rel: &str) -> PathBuf {
        to_os_path(&self.root, rel)
    }

    /// Checks that `rel` can be read or written without following a link
    /// out of the network.
    pub fn check_path(&self, rel: &str) -> Result<(), Error> {
        check_path(&self.root, rel)
    }

    /// The names of the folders in `servers/`, sorted, valid or not.
    pub fn server_folders(&self) -> Result<Vec<String>, Error> {
        folders(&self.path(SERVERS))
    }

    /// The servers an operation works on: `server` alone, or every server.
    pub fn select(&self, server: Option<&ServerName>) -> Result<Vec<ServerName>, Error> {
        if let Some(server) = server {
            if !self.path(&layout::server_dir(server)).is_dir() {
                return Err(Error::invalid(
                    format!("there is no server {server}"),
                    format!("check the name; the servers are the folders in {SERVERS}/"),
                ));
            }
            return Ok(vec![server.clone()]);
        }
        self.server_folders()?
            .into_iter()
            .map(|folder| {
                folder.parse().map_err(|error| {
                    Error::invalid(
                        format!("invalid server folder {SERVERS}/{folder}: {error}"),
                        "rename the folder or move it out of servers/",
                    )
                })
            })
            .collect()
    }

    /// Reads `servers/<server>/server.json` and checks it names its folder.
    pub fn load_server(&self, server: &ServerName) -> Result<Server, Error> {
        let rel = layout::server_file(server);
        self.check_path(&rel)?;
        let loaded = Server::load(&self.path(&rel))?;
        if loaded.name() != server {
            return Err(Error::invalid(
                format!(
                    "{rel} names server {} but is in folder {server}",
                    loaded.name()
                ),
                "make the name in server.json match its folder",
            ));
        }
        Ok(loaded)
    }

    /// Reads one manifest of a server.
    pub fn load_manifest(&self, rel: &str) -> Result<Manifest, Error> {
        self.check_path(rel)?;
        Ok(Manifest::load(&self.path(rel))?)
    }

    /// Reads `servers/<server>/bucket.json`; empty when it does not exist.
    pub fn load_bucket_files(&self, server: &ServerName) -> Result<BucketFiles, Error> {
        let rel = layout::bucket_file(server);
        self.check_path(&rel)?;
        let path = self.path(&rel);
        if !path.exists() {
            return Ok(BucketFiles::default());
        }
        Ok(BucketFiles::load(&path)?)
    }

    /// Reads `manifests/<server>/world.rules.json`; empty when it does not
    /// exist.
    pub fn load_world_rules(&self, server: &ServerName) -> Result<WorldRules, Error> {
        let rel = layout::world_rules_file(server);
        self.check_path(&rel)?;
        let path = self.path(&rel);
        if !path.exists() {
            return Ok(WorldRules::default());
        }
        Ok(WorldRules::load(&path)?)
    }

    /// Reads `servers/<server>/worlds.json`; empty when it does not exist.
    pub fn load_worlds(&self, server: &ServerName) -> Result<Worlds, Error> {
        let rel = layout::worlds_file(server);
        self.check_path(&rel)?;
        let path = self.path(&rel);
        if !path.exists() {
            return Ok(Worlds::default());
        }
        Ok(Worlds::load(&path)?)
    }

    /// Reads the server's rules: `server.rules.json`, then the manifest of
    /// each plugin in `server.json` order.
    pub fn load_rules(&self, server: &Server) -> Result<Rules, Error> {
        let mut sources = Vec::new();
        for owner in Owner::all(server) {
            let file = owner.manifest(server.name());
            let manifest = self.load_manifest(&file)?;
            sources.push(Source {
                owner,
                file,
                manifest,
            });
        }
        Ok(Rules::new(sources))
    }
}

/// Who a manifest belongs to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "name")]
pub enum Owner {
    /// The server itself: `server.rules.json`.
    Server,
    Plugin(PluginName),
}

impl Owner {
    /// The server, then each plugin in `server.json` order.
    pub fn all(server: &Server) -> Vec<Owner> {
        std::iter::once(Owner::Server)
            .chain(
                server
                    .plugins()
                    .iter()
                    .map(|plugin| Owner::Plugin(plugin.name.clone())),
            )
            .collect()
    }

    /// The manifest file of this owner, relative to the root.
    pub fn manifest(&self, server: &ServerName) -> String {
        match self {
            Owner::Server => layout::rules_file(server),
            Owner::Plugin(plugin) => layout::plugin_manifest(server, plugin),
        }
    }
}

/// One manifest of a server.
#[derive(Debug, Clone)]
pub struct Source {
    pub owner: Owner,
    /// The manifest file, relative to the root.
    pub file: String,
    pub manifest: Manifest,
}

/// The rule that decides a file.
#[derive(Debug, Clone, Copy)]
pub struct Match<'a> {
    pub source: &'a Source,
    /// The position of the rule in its manifest, from 0.
    pub index: usize,
    pub rule: &'a Rule,
}

/// All the rules of a server, in the order they are tried.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    sources: Vec<Source>,
}

impl Rules {
    pub fn new(sources: Vec<Source>) -> Self {
        Self { sources }
    }

    pub fn sources(&self) -> &[Source] {
        &self.sources
    }

    /// Every rule in order: `server.rules.json` first, then the plugins.
    pub fn iter(&self) -> impl Iterator<Item = Match<'_>> {
        self.sources.iter().flat_map(|source| {
            source
                .manifest
                .rules()
                .iter()
                .enumerate()
                .map(move |(index, rule)| Match {
                    source,
                    index,
                    rule,
                })
        })
    }

    /// The first rule that matches `path`, relative to `files/`.
    pub fn first_match(&self, path: &str) -> Option<Match<'_>> {
        self.iter().find(|found| found.rule.path.matches(path))
    }

    /// Every declared secret with the manifest that declares it.
    pub fn secrets(&self) -> impl Iterator<Item = (&Source, &Secret)> {
        self.sources.iter().flat_map(|source| {
            source
                .manifest
                .secrets()
                .iter()
                .map(move |secret| (source, secret))
        })
    }
}

/// Whether a path is one mcnet manages itself and no rule decides: the
/// generated `.gitignore`, jars, `.env` files and its own files.
pub fn is_reserved(path: &str) -> bool {
    path == ".gitignore"
        || path.split('/').any(|part| {
            let part = part.to_ascii_lowercase();
            part == ".env" || part == ".git" || is_internal(&part)
        })
        || is_jar(path)
}

/// Whether a lowercase file name is one mcnet writes for itself.
pub(crate) fn is_internal(name: &str) -> bool {
    name == SYNCED || name == INSTALLED || name == WORLD_BACKUPS || name.starts_with(".mcnet-tmp-")
}

/// Whether the file name ends in `.jar`, in any case.
pub fn is_jar(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".jar")
}

pub(crate) fn to_os_path(root: &Path, rel: &str) -> PathBuf {
    let mut path = root.to_owned();
    path.extend(rel.split('/').filter(|part| !part.is_empty()));
    path
}

/// Checks that no part of `rel` below `root` is a link, that its folders
/// are folders and that the path itself, when it exists, is a file or a
/// folder. mcnet never follows a link, so it never reads or writes outside
/// the network.
pub(crate) fn check_path(root: &Path, rel: &str) -> Result<(), Error> {
    let mut current = root.to_owned();
    let parts: Vec<&str> = rel.split('/').filter(|part| !part.is_empty()).collect();
    for (position, part) in parts.iter().enumerate() {
        if matches!(*part, "." | "..") {
            return Err(unsafe_path(rel, "it leaves its folder"));
        }
        current.push(part);
        let metadata = match std::fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(Error::io("read", &current, error)),
        };
        if metadata.file_type().is_symlink() {
            return Err(unsafe_path(rel, "it goes through a link"));
        }
        let last = position + 1 == parts.len();
        if !last && !metadata.is_dir() {
            return Err(unsafe_path(rel, "a part of it is a file, not a folder"));
        }
    }
    Ok(())
}

fn unsafe_path(rel: &str, reason: &str) -> Error {
    Error::invalid(
        format!("unsafe path {rel}: {reason}"),
        "mcnet never follows links; replace the link with a real folder or file",
    )
}

/// The names of the folders in `dir`, sorted; none when it does not exist.
pub(crate) fn folders(dir: &Path) -> Result<Vec<String>, Error> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Error::io("read", dir, error)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(Error::io_with("read", dir))?;
        let kind = entry
            .file_type()
            .map_err(Error::io_with("read", &entry.path()))?;
        if kind.is_dir() || kind.is_symlink() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    names.sort();
    Ok(names)
}

/// A file found by [`walk`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkedFile {
    /// Relative to the folder walked, with `/` separators.
    pub rel: String,
    pub size: u64,
}

/// Every regular file under `dir`, sorted. Links are not followed: they are
/// returned in `links` instead. Folders named `.git` are skipped.
pub fn walk(dir: &Path) -> Result<Walk, Error> {
    let mut walk = Walk::default();
    walk_into(dir, "", &mut walk)?;
    walk.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    walk.links.sort();
    Ok(walk)
}

/// The result of [`walk`].
#[derive(Debug, Clone, Default)]
pub struct Walk {
    pub files: Vec<WalkedFile>,
    /// Links and other entries that are neither files nor folders.
    pub links: Vec<String>,
}

impl Walk {
    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }
}

fn walk_into(dir: &Path, prefix: &str, walk: &mut Walk) -> Result<(), Error> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && prefix.is_empty() => {
            return Ok(());
        }
        Err(error) => return Err(Error::io("read", dir, error)),
    };
    for entry in entries {
        let entry = entry.map_err(Error::io_with("read", dir))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let metadata = std::fs::symlink_metadata(entry.path())
            .map_err(Error::io_with("read", &entry.path()))?;
        if metadata.is_dir() {
            if !name.eq_ignore_ascii_case(".git") {
                walk_into(&entry.path(), &rel, walk)?;
            }
        } else if metadata.is_file() {
            walk.files.push(WalkedFile {
                rel,
                size: metadata.len(),
            });
        } else {
            walk.links.push(rel);
        }
    }
    Ok(())
}

/// A load error as text without the network root, for report items.
pub(crate) fn describe(error: &Error, root: &Path) -> String {
    let text = match error {
        Error::Load(LoadError::Invalid { source, .. }) => return source.to_string(),
        Error::Load(LoadError::Read { source, .. }) => {
            return format!("cannot read the file: {source}");
        }
        other => other.to_string(),
    };
    let prefix = format!("{}{}", root.display(), std::path::MAIN_SEPARATOR);
    text.replace(&prefix, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_network_upwards() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("net");
        std::fs::create_dir_all(root.join("schema")).unwrap();
        std::fs::write(root.join(MARKER), "{}").unwrap();
        let deep = root.join("servers/a/files/config");
        std::fs::create_dir_all(&deep).unwrap();
        let found = Network::find(&deep).unwrap();
        assert_eq!(found.root(), std::path::absolute(&root).unwrap());
        assert_eq!(found.env_file(), found.root().join(".env"));
        assert!(Network::open(&deep).is_err());
        assert!(matches!(
            Network::find(dir.path()),
            Err(Error::NotANetwork { .. })
        ));
        let custom = found.with_env_file(Some(PathBuf::from("prod.env")));
        assert_eq!(custom.env_file(), Path::new("prod.env"));
    }

    #[test]
    fn reserved_paths() {
        for path in [
            ".gitignore",
            "plugins/A.jar",
            "paper.JAR",
            ".env",
            "a/.env",
            ".mcnet-tmp-1",
            ".mcnet-installed.json",
            ".world-backups/hub-1/world/a.mca",
            ".git/config",
        ] {
            assert!(is_reserved(path), "{path}");
        }
        for path in ["config/.gitignore", "jar", ".jar.yml", "a/.envrc"] {
            assert!(!is_reserved(path), "{path}");
        }
    }

    #[test]
    fn check_path_refuses_files_in_the_way() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("file"), "x").unwrap();
        assert!(check_path(dir.path(), "file").is_ok());
        assert!(check_path(dir.path(), "missing/a/b").is_ok());
        assert!(check_path(dir.path(), "file/inside").is_err());
        assert!(check_path(dir.path(), "../x").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn check_path_refuses_links() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("real")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("link")).unwrap();
        assert!(check_path(dir.path(), "link/a").is_err());
        let walked = walk(dir.path()).unwrap();
        assert_eq!(walked.links, ["link"]);
    }

    #[test]
    fn walks_files_sorted_without_git() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["b.txt", "a/c.yml", "a/b/d.yml", ".git/HEAD"] {
            let path = to_os_path(dir.path(), file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "12").unwrap();
        }
        let walked = walk(dir.path()).unwrap();
        let names: Vec<_> = walked.files.iter().map(|file| file.rel.as_str()).collect();
        assert_eq!(names, ["a/b/d.yml", "a/c.yml", "b.txt"]);
        assert_eq!(walked.total_size(), 6);
        assert_eq!(walk(&dir.path().join("missing")).unwrap().files, []);
    }
}
