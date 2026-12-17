//! Jars already on this machine, such as the same plugin in another server.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::{Source, SourceError};
use crate::model::{Pin, Sha256};

/// The files of the network that are pinned with each hash.
#[derive(Debug, Default)]
pub struct LocalSource {
    files: BTreeMap<Sha256, Vec<PathBuf>>,
}

impl LocalSource {
    pub fn new() -> Self {
        Self::default()
    }

    /// Says that `path` should hold the jar with this hash.
    pub fn add(&mut self, sha256: Sha256, path: PathBuf) {
        self.files.entry(sha256).or_default().push(path);
    }
}

impl Source for LocalSource {
    fn name(&self) -> &'static str {
        "this machine"
    }

    fn fetch(&self, pin: &Pin) -> Result<Option<Vec<u8>>, SourceError> {
        for path in self.files.get(&pin.sha256).into_iter().flatten() {
            match std::fs::read(path) {
                Ok(bytes) if crate::jar::sha256(&bytes) == pin.sha256 => return Ok(Some(bytes)),
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(SourceError::new(format!(
                        "cannot read {}: {error}",
                        path.display()
                    )));
                }
            }
        }
        Ok(None)
    }
}
