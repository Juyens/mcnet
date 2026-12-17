//! A store in memory, for tests.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use super::{Object, Source, SourceError, Store, StoreError};
use crate::model::{Pin, Sha256};

#[derive(Debug, Default)]
struct State {
    jars: BTreeMap<Sha256, (Vec<u8>, SystemTime)>,
    broken: Option<String>,
}

/// A [`Store`] that keeps the jars in memory.
#[derive(Debug, Default)]
pub struct MemoryStore {
    state: Mutex<State>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn working(&self) -> Result<MutexGuard<'_, State>, SourceError> {
        let state = self.state();
        match &state.broken {
            Some(message) => Err(SourceError::new(message.clone())),
            None => Ok(state),
        }
    }

    /// Stores `bytes` under `sha256` as if uploaded at `modified`, also
    /// when the hash is wrong.
    pub fn insert_at(&self, sha256: Sha256, bytes: &[u8], modified: SystemTime) {
        self.state().jars.insert(sha256, (bytes.to_vec(), modified));
    }

    /// Makes every later call fail with `message`.
    pub fn fail_with(&self, message: &str) {
        self.state().broken = Some(message.to_owned());
    }

    pub fn contains(&self, sha256: &Sha256) -> bool {
        self.state().jars.contains_key(sha256)
    }

    pub fn len(&self) -> usize {
        self.state().jars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Source for MemoryStore {
    fn name(&self) -> &'static str {
        "the bucket"
    }

    fn fetch(&self, pin: &Pin) -> Result<Option<Vec<u8>>, SourceError> {
        Ok(self
            .working()?
            .jars
            .get(&pin.sha256)
            .map(|(bytes, _)| bytes.clone()))
    }
}

impl Store for MemoryStore {
    fn put(&self, sha256: &Sha256, bytes: &[u8]) -> Result<(), StoreError> {
        self.working()?
            .jars
            .insert(sha256.clone(), (bytes.to_vec(), SystemTime::now()));
        Ok(())
    }

    fn delete(&self, sha256: &Sha256) -> Result<(), StoreError> {
        self.working()?.jars.remove(sha256);
        Ok(())
    }

    fn list(&self) -> Result<Vec<Object>, StoreError> {
        Ok(self
            .working()?
            .jars
            .iter()
            .map(|(sha256, (bytes, modified))| Object {
                sha256: sha256.clone(),
                size: bytes.len() as u64,
                modified: Some(*modified),
            })
            .collect())
    }
}
