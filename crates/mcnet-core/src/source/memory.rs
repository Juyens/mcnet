//! A store in memory, for tests.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use super::{Kind, Object, Source, SourceError, Store, StoreError};
use crate::model::{Pin, Sha256};

#[derive(Debug, Default)]
struct State {
    objects: BTreeMap<(Kind, Sha256), (Vec<u8>, SystemTime)>,
    broken: Option<String>,
}

/// A [`Store`] that keeps everything in memory.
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
    pub fn insert_at(&self, kind: Kind, sha256: Sha256, bytes: &[u8], modified: SystemTime) {
        self.state()
            .objects
            .insert((kind, sha256), (bytes.to_vec(), modified));
    }

    /// Makes every later call fail with `message`.
    pub fn fail_with(&self, message: &str) {
        self.state().broken = Some(message.to_owned());
    }

    pub fn contains(&self, kind: Kind, sha256: &Sha256) -> bool {
        self.state().objects.contains_key(&(kind, sha256.clone()))
    }

    fn get(&self, kind: Kind, sha256: &Sha256) -> Result<Option<Vec<u8>>, SourceError> {
        Ok(self
            .working()?
            .objects
            .get(&(kind, sha256.clone()))
            .map(|(bytes, _)| bytes.clone()))
    }

    pub fn len(&self) -> usize {
        self.state().objects.len()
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
        self.get(Kind::Jar, &pin.sha256)
    }

    fn fetch_file(&self, sha256: &Sha256) -> Result<Option<Vec<u8>>, SourceError> {
        self.get(Kind::File, sha256)
    }

    fn fetch_world(&self, sha256: &Sha256) -> Result<Option<Vec<u8>>, SourceError> {
        self.get(Kind::World, sha256)
    }
}

impl Store for MemoryStore {
    fn put(&self, kind: Kind, sha256: &Sha256, bytes: &[u8]) -> Result<(), StoreError> {
        self.working()?
            .objects
            .insert((kind, sha256.clone()), (bytes.to_vec(), SystemTime::now()));
        Ok(())
    }

    fn delete(&self, kind: Kind, sha256: &Sha256) -> Result<(), StoreError> {
        self.working()?.objects.remove(&(kind, sha256.clone()));
        Ok(())
    }

    fn list(&self, kind: Kind) -> Result<Vec<Object>, StoreError> {
        Ok(self
            .working()?
            .objects
            .iter()
            .filter(|((of, _), _)| *of == kind)
            .map(|((_, sha256), (bytes, modified))| Object {
                sha256: sha256.clone(),
                size: bytes.len() as u64,
                modified: Some(*modified),
            })
            .collect())
    }
}
