//! Plugin jars: their descriptor and their hash.

use std::io::{Cursor, Read};
use std::path::Path;
use std::str::FromStr;

use sha2::{Digest, Sha256 as Hasher};

use crate::model::Sha256;

const VELOCITY: &str = "velocity-plugin.json";
const PAPER: &str = "paper-plugin.yml";
const BUKKIT: &str = "plugin.yml";
/// A descriptor is a few kilobytes; more means a broken or hostile jar.
const MAX_DESCRIPTOR: u64 = 1 << 20;

/// Which descriptor a jar carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DescriptorKind {
    Velocity,
    Paper,
    Bukkit,
}

impl DescriptorKind {
    pub fn file(self) -> &'static str {
        match self {
            DescriptorKind::Velocity => VELOCITY,
            DescriptorKind::Paper => PAPER,
            DescriptorKind::Bukkit => BUKKIT,
        }
    }
}

/// What a jar says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Descriptor {
    pub kind: DescriptorKind,
    /// The plugin name, or the plugin id for Velocity.
    pub name: String,
    pub version: String,
}

/// A jar that cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum JarError {
    #[error("not a jar: {0}")]
    NotAJar(#[source] zip::result::ZipError),
    #[error("invalid {file}: {message}")]
    Descriptor { file: &'static str, message: String },
}

/// Reads the descriptor of a jar for a server, or for a `proxy`.
///
/// A jar built for several platforms carries one descriptor for each, often
/// with different names: `InteractiveChat` for Paper is
/// `interactivechatvelocity` for Velocity. A name that is already `known`,
/// because the server pins it, wins. Otherwise it is the one the platform
/// reads: `velocity-plugin.json` in a proxy, and `paper-plugin.yml` before
/// `plugin.yml` in a server. The rest are only for jars with nothing better.
///
/// `Ok(None)` means the jar has none of them. A broken descriptor is only an
/// error when no other can be read.
pub fn read_descriptor(
    jar: &[u8],
    proxy: bool,
    known: impl Fn(&str) -> bool,
) -> Result<Option<Descriptor>, JarError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(jar)).map_err(JarError::NotAJar)?;
    let mut kinds = [
        DescriptorKind::Paper,
        DescriptorKind::Bukkit,
        DescriptorKind::Velocity,
    ];
    if proxy {
        kinds.rotate_right(1);
    }
    let mut found = Vec::new();
    let mut broken = None;
    for kind in kinds {
        match read_kind(&mut archive, kind) {
            Ok(descriptor) => found.extend(descriptor),
            Err(error) => broken = broken.or(Some(error)),
        }
    }
    let position = found.iter().position(|one| known(&one.name));
    if found.is_empty() {
        return broken.map_or(Ok(None), Err);
    }
    Ok(Some(found.swap_remove(position.unwrap_or(0))))
}

fn read_kind(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    kind: DescriptorKind,
) -> Result<Option<Descriptor>, JarError> {
    let Some(text) = read_entry(archive, kind.file())? else {
        return Ok(None);
    };
    let invalid = |message: &str| JarError::Descriptor {
        file: kind.file(),
        message: message.to_owned(),
    };
    let (name, version) = match kind {
        DescriptorKind::Velocity => {
            let value: serde_json::Value =
                serde_json::from_str(&text).map_err(|error| invalid(&error.to_string()))?;
            let field = |name: &str| value.get(name).and_then(|v| v.as_str()).map(str::to_owned);
            (field("id"), field("version"))
        }
        DescriptorKind::Paper | DescriptorKind::Bukkit => {
            let document = yaml_edit::Document::from_str(&text)
                .map_err(|error| invalid(&error.to_string()))?;
            let field = |name: &str| {
                document
                    .get(name)
                    .and_then(|node| node.as_scalar().map(yaml_edit::Scalar::as_string))
            };
            (field("name"), field("version"))
        }
    };
    let filled = |value: Option<String>, what: &str| {
        value
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| invalid(&format!("the plugin has no {what}")))
    };
    Ok(Some(Descriptor {
        kind,
        name: filled(name, "name")?,
        version: filled(version, "version")?,
    }))
}

fn read_entry(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    name: &'static str,
) -> Result<Option<String>, JarError> {
    let entry = match archive.by_name(name) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(error) => return Err(JarError::NotAJar(error)),
    };
    let mut text = String::new();
    entry
        .take(MAX_DESCRIPTOR)
        .read_to_string(&mut text)
        .map_err(|error| JarError::Descriptor {
            file: name,
            message: error.to_string(),
        })?;
    Ok(Some(text))
}

/// The SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> Sha256 {
    to_hash(Hasher::digest(bytes).as_slice())
}

/// The SHA-256 of the file at `path`, read in chunks.
pub fn sha256_file(path: &Path) -> std::io::Result<Sha256> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Hasher::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(to_hash(hasher.finalize().as_slice()))
}

fn to_hash(digest: &[u8]) -> Sha256 {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(64);
    for byte in digest {
        let _ = write!(text, "{byte:02x}");
    }
    text.parse().expect("a digest is 64 hex digits")
}

/// Builds jars in memory for tests.
#[cfg(test)]
pub mod testing {
    use std::io::Write;

    /// A jar holding the given files.
    pub fn jar(files: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, text) in files {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(text.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    /// A Bukkit plugin jar.
    pub fn plugin(name: &str, version: &str) -> Vec<u8> {
        jar(&[(
            "plugin.yml",
            &format!("name: {name}\nversion: {version}\nmain: a.B\n"),
        )])
    }
}

#[cfg(test)]
mod tests {
    use super::testing::jar;
    use super::*;

    /// Reads a jar for a server that pins nothing.
    fn read_descriptor(jar: &[u8]) -> Result<Option<Descriptor>, JarError> {
        super::read_descriptor(jar, false, |_| false)
    }

    #[test]
    fn reads_each_descriptor() {
        let bukkit = jar(&[("plugin.yml", "name: LuckPerms\nversion: 5.5.95\n")]);
        let descriptor = read_descriptor(&bukkit).unwrap().unwrap();
        assert_eq!(descriptor.kind, DescriptorKind::Bukkit);
        assert_eq!(
            (descriptor.name.as_str(), descriptor.version.as_str()),
            ("LuckPerms", "5.5.95")
        );

        let paper = jar(&[("paper-plugin.yml", "name: 'Tab'\nversion: \"6.2.1\"\n")]);
        let descriptor = read_descriptor(&paper).unwrap().unwrap();
        assert_eq!(descriptor.kind, DescriptorKind::Paper);
        assert_eq!(
            (descriptor.name.as_str(), descriptor.version.as_str()),
            ("Tab", "6.2.1")
        );

        let velocity = jar(&[(
            "velocity-plugin.json",
            r#"{"id":"skinsrestorer","name":"SkinsRestorer","version":"15.12.7"}"#,
        )]);
        let descriptor = read_descriptor(&velocity).unwrap().unwrap();
        assert_eq!(descriptor.kind, DescriptorKind::Velocity);
        assert_eq!(descriptor.name, "skinsrestorer");
    }

    #[test]
    fn numeric_versions_keep_their_text() {
        let bukkit = jar(&[("plugin.yml", "name: A\nversion: 1.10\n")]);
        assert_eq!(read_descriptor(&bukkit).unwrap().unwrap().version, "1.10");
    }

    #[test]
    fn a_jar_for_several_platforms_has_the_name_of_the_one_it_runs_on() {
        let both = jar(&[
            ("plugin.yml", "name: InteractiveChat\nversion: 1\n"),
            (
                "velocity-plugin.json",
                r#"{"id":"interactivechatvelocity","version":"1.0"}"#,
            ),
        ]);
        let name = |proxy, known: &str| {
            let found = super::read_descriptor(&both, proxy, |name| name == known);
            found.unwrap().unwrap().name
        };
        assert_eq!(name(false, ""), "InteractiveChat");
        assert_eq!(name(true, ""), "interactivechatvelocity");
        // A server that already pins it by the other name keeps it.
        assert_eq!(
            name(false, "interactivechatvelocity"),
            "interactivechatvelocity"
        );
    }

    #[test]
    fn a_broken_descriptor_does_not_hide_a_good_one() {
        let jar = jar(&[
            ("paper-plugin.yml", "name: A\n"),
            ("plugin.yml", "name: A\nversion: 1\n"),
        ]);
        let descriptor = read_descriptor(&jar).unwrap().unwrap();
        assert_eq!(descriptor.kind, DescriptorKind::Bukkit);
    }

    #[test]
    fn missing_and_broken_descriptors() {
        assert_eq!(read_descriptor(&jar(&[("a.txt", "x")])).unwrap(), None);
        assert!(matches!(
            read_descriptor(b"not a zip"),
            Err(JarError::NotAJar(_))
        ));
        let no_version = jar(&[("plugin.yml", "name: A\n")]);
        let error = read_descriptor(&no_version).unwrap_err().to_string();
        assert_eq!(error, "invalid plugin.yml: the plugin has no version");
        let bad_json = jar(&[("velocity-plugin.json", "{")]);
        assert!(read_descriptor(&bad_json).is_err());
    }

    #[test]
    fn hashes_bytes_and_files() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(sha256(b"").as_str(), empty);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jar");
        std::fs::write(&path, b"abc").unwrap();
        assert_eq!(sha256_file(&path).unwrap(), sha256(b"abc"));
    }
}
