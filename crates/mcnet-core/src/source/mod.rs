//! Where the bytes of a pinned jar or of a bucket file come from.
//!
//! A [`Source`] may hold them; a [`Store`] is a source mcnet can also
//! write to. The core knows the sources only through these traits and
//! checks the hash of what they return once, in [`obtain`],
//! [`obtain_file`] and [`obtain_world`].

mod bucket;
mod local;
mod memory;
mod transfer;
mod url;

use std::time::SystemTime;

pub use bucket::{BucketConfig, BucketStore};
pub use local::LocalSource;
pub use memory::MemoryStore;
pub(crate) use transfer::{obtain_files, obtain_pins, transfer};
pub use url::{Probe, UrlSource};

use crate::jar::sha256;
use crate::model::{Pin, Sha256};

/// A source or store that could not answer.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct SourceError {
    pub message: String,
    pub help: Option<String>,
}

impl SourceError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            help: None,
        }
    }

    #[must_use]
    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }
}

/// The error of a [`Store`].
pub type StoreError = SourceError;

/// A place that may hold the bytes of a pinned jar or of a bucket file.
/// Several threads ask it at once.
pub trait Source: Sync {
    /// For messages, such as `"the bucket"`.
    fn name(&self) -> &str;

    /// The bytes of the pin, or `None` when this source does not have it.
    fn fetch(&self, pin: &Pin) -> Result<Option<Vec<u8>>, SourceError>;

    /// The bytes of a bucket file, or `None` when this source does not have
    /// it, as those that only know public jars.
    fn fetch_file(&self, _sha256: &Sha256) -> Result<Option<Vec<u8>>, SourceError> {
        Ok(None)
    }

    /// The zip of a world, or `None` when this source does not have it.
    fn fetch_world(&self, _sha256: &Sha256) -> Result<Option<Vec<u8>>, SourceError> {
        Ok(None)
    }
}

/// What an object of a store is. They are kept apart: `prune` knows which
/// hashes of each kind are in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// A file pinned in a `server.json`.
    Jar,
    /// A file a `bucket` rule keeps out of Git, listed in a `bucket.json`.
    File,
    /// The zip of a world, listed in a `worlds.json`.
    World,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Jar, Self::File, Self::World];

    /// The key of an object in a bucket.
    pub fn key(self, sha256: &Sha256) -> String {
        let (prefix, suffix) = self.affixes();
        format!("{prefix}{sha256}{suffix}")
    }

    pub(crate) fn affixes(self) -> (&'static str, &'static str) {
        match self {
            Kind::Jar => ("jars/", ".jar"),
            Kind::File => ("files/", ""),
            Kind::World => ("worlds/", ".zip"),
        }
    }
}

/// An object in a store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    pub sha256: Sha256,
    pub size: u64,
    /// When it was uploaded, when the store says.
    pub modified: Option<SystemTime>,
}

/// A source mcnet can also write to. Objects are kept by their SHA-256.
pub trait Store: Source {
    fn put(&self, kind: Kind, sha256: &Sha256, bytes: &[u8]) -> Result<(), StoreError>;

    fn delete(&self, kind: Kind, sha256: &Sha256) -> Result<(), StoreError>;

    /// Every object of one kind.
    fn list(&self, kind: Kind) -> Result<Vec<Object>, StoreError>;
}

/// The result of asking several sources for a pin.
#[derive(Debug)]
pub struct Obtained {
    /// The bytes, matching the pin, and the source that had them.
    pub found: Option<(Vec<u8>, String)>,
    /// What went wrong with sources that did not deliver.
    pub problems: Vec<String>,
}

/// Asks `sources` in order for the pin and returns the first bytes whose
/// hash matches it. A source that fails or delivers other bytes is noted
/// and the next one is tried.
pub fn obtain(sources: &[&dyn Source], pin: &Pin) -> Obtained {
    ask(sources, &pin.sha256, |source| source.fetch(pin))
}

/// Like [`obtain`], for a bucket file.
pub fn obtain_file(sources: &[&dyn Source], hash: &Sha256) -> Obtained {
    ask(sources, hash, |source| source.fetch_file(hash))
}

/// Like [`obtain`], for the zip of a world.
pub fn obtain_world(sources: &[&dyn Source], hash: &Sha256) -> Obtained {
    ask(sources, hash, |source| source.fetch_world(hash))
}

fn ask(
    sources: &[&dyn Source],
    hash: &Sha256,
    fetch: impl Fn(&dyn Source) -> Result<Option<Vec<u8>>, SourceError>,
) -> Obtained {
    let mut problems = Vec::new();
    for source in sources {
        match fetch(*source) {
            Ok(None) => {}
            Ok(Some(bytes)) if &sha256(&bytes) == hash => {
                return Obtained {
                    found: Some((bytes, source.name().to_owned())),
                    problems,
                };
            }
            Ok(Some(_)) => problems.push(format!(
                "{} holds bytes that do not match the pin",
                source.name()
            )),
            Err(error) => problems.push(format!("{}: {error}", source.name())),
        }
    }
    Obtained {
        found: None,
        problems,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn pin(bytes: &[u8]) -> Pin {
        Pin {
            path: "plugins/A.jar".parse().unwrap(),
            version: None,
            sha256: sha256(bytes),
            url: None,
        }
    }

    struct Fixed(&'static str, Result<Option<&'static [u8]>, &'static str>);

    impl Source for Fixed {
        fn name(&self) -> &str {
            self.0
        }

        fn fetch(&self, _: &Pin) -> Result<Option<Vec<u8>>, SourceError> {
            self.1
                .map(|found| found.map(<[u8]>::to_vec))
                .map_err(SourceError::new)
        }
    }

    #[test]
    fn the_first_matching_bytes_win() {
        let empty = Fixed("empty", Ok(None));
        let broken = Fixed("broken", Err("no network"));
        let wrong = Fixed("wrong", Ok(Some(b"other")));
        let good = Fixed("good", Ok(Some(b"jar")));
        let never = Fixed("never", Err("not asked"));
        let obtained = obtain(&[&empty, &broken, &wrong, &good, &never], &pin(b"jar"));
        assert_eq!(obtained.found, Some((b"jar".to_vec(), "good".to_owned())));
        assert_eq!(
            obtained.problems,
            [
                "broken: no network",
                "wrong holds bytes that do not match the pin"
            ]
        );
        let none = obtain(&[&empty], &pin(b"jar"));
        assert!(none.found.is_none());
    }
}
