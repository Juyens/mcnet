//! Where the bytes of a pinned jar come from.
//!
//! A [`Source`] may hold a jar; a [`Store`] is a source mcnet can also
//! write to. The core knows the sources only through these traits and
//! checks the hash of what they return once, in [`obtain`].

mod bucket;
mod local;
mod memory;
mod url;

use std::time::SystemTime;

pub use bucket::{BucketConfig, BucketStore};
pub use local::LocalSource;
pub use memory::MemoryStore;
pub use url::UrlSource;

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

/// A place that may hold the bytes of a pinned jar.
pub trait Source {
    /// For messages, such as `"the bucket"`.
    fn name(&self) -> &str;

    /// The bytes of the pin, or `None` when this source does not have it.
    fn fetch(&self, pin: &Pin) -> Result<Option<Vec<u8>>, SourceError>;
}

/// A jar in a store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    pub sha256: Sha256,
    pub size: u64,
    /// When it was uploaded, when the store says.
    pub modified: Option<SystemTime>,
}

/// A source mcnet can also write to. Jars are kept by their SHA-256.
pub trait Store: Source {
    fn put(&self, sha256: &Sha256, bytes: &[u8]) -> Result<(), StoreError>;

    fn delete(&self, sha256: &Sha256) -> Result<(), StoreError>;

    /// Every jar in the store.
    fn list(&self) -> Result<Vec<Object>, StoreError>;
}

/// The key of a jar in a bucket.
pub fn jar_key(sha256: &Sha256) -> String {
    format!("jars/{sha256}.jar")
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
    let mut problems = Vec::new();
    for source in sources {
        match source.fetch(pin) {
            Ok(None) => {}
            Ok(Some(bytes)) if sha256(&bytes) == pin.sha256 => {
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
