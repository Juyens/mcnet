//! The files of the `bucket` rules, compared on three sides.
//!
//! A pinned jar never changes, but these files do: whoever edits a model
//! has a file that differs from `bucket.json`, and so does whoever has not
//! fetched yet. The hashes this machine last had in common with the network
//! ([`crate::network::SYNCED`]) tell one from the other, so neither `fetch`
//! nor `upload` overwrites somebody's work.

use std::collections::{BTreeMap, BTreeSet};

use crate::Error;
use crate::jar::sha256_file;
use crate::model::{BucketFiles, Destination, RelPath, Server, ServerName, Sha256};
use crate::network::{Network, Rules, is_reserved, layout, walk};
use crate::plan::write_file;

/// How a file here compares with `bucket.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    /// The same on both sides.
    Same,
    /// Only here, and never uploaded.
    New,
    /// Changed here since the last upload or fetch.
    Changed,
    /// Deleted here since the last upload or fetch.
    Deleted,
    /// Not here yet.
    Missing,
    /// Changed in the network, not here.
    Outdated,
    /// Taken out of the network, still here as it was.
    Removed,
    /// Different on both sides, with nothing to tell which one is newer.
    Conflict,
}

fn state(
    local: Option<&Sha256>,
    synced: Option<&Sha256>,
    recorded: Option<&Sha256>,
) -> Option<State> {
    Some(match (local, recorded) {
        (None, None) => return None,
        (Some(local), Some(recorded)) if local == recorded => State::Same,
        (Some(_), Some(_)) if synced == local => State::Outdated,
        (Some(_), Some(_)) if synced == recorded => State::Changed,
        (Some(_), Some(_)) => State::Conflict,
        (Some(_), None) if synced == local => State::Removed,
        (Some(_), None) => State::New,
        (None, Some(_)) if synced == recorded => State::Deleted,
        (None, Some(_)) => State::Missing,
    })
}

/// One file of a `bucket` rule.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StoredFile<'a> {
    /// Relative to `files/`.
    pub path: &'a str,
    pub state: State,
    pub local: Option<&'a Sha256>,
    pub recorded: Option<&'a Sha256>,
}

type Hashes = BTreeMap<RelPath, Sha256>;

/// The bucket files of one server.
#[derive(Debug)]
pub(crate) struct StoredFiles {
    server: ServerName,
    local: Hashes,
    synced: Hashes,
    recorded: Hashes,
    /// Recorded files that no `bucket` rule decides any more.
    stale: Vec<RelPath>,
}

impl StoredFiles {
    /// Reads the hashes, and computes those of the files here.
    pub fn read(network: &Network, server: &Server, rules: &Rules) -> Result<Self, Error> {
        let name = server.name();
        let mut stored = Self {
            server: name.clone(),
            local: Hashes::new(),
            synced: Hashes::new(),
            recorded: Hashes::new(),
            stale: Vec::new(),
        };
        let pinned: BTreeSet<String> = server.pins().map(|pin| pin.path.to_string()).collect();
        let decided = |path: &str| {
            !is_reserved(path)
                && !pinned.contains(path)
                && rules
                    .first_match(path)
                    .is_some_and(|found| found.rule.to == Destination::Bucket)
        };
        for (path, sha256) in network.load_bucket_files(name)?.files() {
            if decided(path.as_str()) {
                network.check_path(&stored.rel(path.as_str()))?;
                stored.recorded.insert(path.clone(), sha256.clone());
            } else {
                stored.stale.push(path.clone());
            }
        }
        if !rules
            .iter()
            .any(|found| found.rule.to == Destination::Bucket)
        {
            return Ok(stored);
        }
        let files = layout::files_dir(name);
        let walked = walk(&network.path(&files))?.files;
        let hashing = crate::progress::task(
            "Reading",
            format!("bucket files of {name}"),
            Some(walked.len()),
        );
        for file in walked {
            hashing.add(1);
            if !decided(&file.rel) {
                continue;
            }
            let path: RelPath = file.rel.parse().map_err(|error| {
                Error::invalid(
                    format!("cannot keep {files}/{} in the bucket: {error}", file.rel),
                    "rename the file",
                )
            })?;
            let full = network.path(&stored.rel(&file.rel));
            let sha256 = sha256_file(&full).map_err(Error::io_with("read", &full))?;
            stored.local.insert(path, sha256);
        }
        // Without it, or damaged, every difference is a conflict: safe.
        if let Ok(synced) = BucketFiles::load(&network.path(&layout::synced_file(name))) {
            stored.synced = synced
                .files()
                .iter()
                .filter(|(path, _)| decided(path.as_str()))
                .map(|(path, sha256)| (path.clone(), sha256.clone()))
                .collect();
        }
        Ok(stored)
    }

    pub fn server(&self) -> &ServerName {
        &self.server
    }

    /// `path` relative to the root of the network.
    pub fn rel(&self, path: &str) -> String {
        format!("{}/{path}", layout::files_dir(&self.server))
    }

    /// Every file, here or recorded, sorted.
    pub fn files(&self) -> impl Iterator<Item = StoredFile<'_>> {
        let paths: BTreeSet<&RelPath> = self.local.keys().chain(self.recorded.keys()).collect();
        paths.into_iter().filter_map(|path| {
            let (local, recorded) = (self.local.get(path), self.recorded.get(path));
            Some(StoredFile {
                path: path.as_str(),
                state: state(local, self.synced.get(path), recorded)?,
                local,
                recorded,
            })
        })
    }

    /// Recorded files that no `bucket` rule decides any more.
    pub fn stale(&self) -> impl Iterator<Item = &str> {
        self.stale.iter().map(RelPath::as_str)
    }

    /// The new `bucket.json`, or `None` when it stays the same.
    pub fn updated<'a>(
        &self,
        uploaded: impl Iterator<Item = (&'a str, &'a Sha256)>,
        dropped: &[&str],
    ) -> Option<BucketFiles> {
        let mut files = self.recorded.clone();
        files.retain(|path, _| !dropped.contains(&path.as_str()));
        files.extend(owned(uploaded));
        (files != self.recorded || !self.stale.is_empty()).then(|| BucketFiles::new(files))
    }

    /// Remembers what this machine now has in common with the network:
    /// `exchanged`, just uploaded or fetched, and what already was the same.
    pub fn save_synced<'a>(
        &self,
        network: &Network,
        exchanged: impl Iterator<Item = (&'a str, &'a Sha256)>,
    ) -> Result<(), Error> {
        let mut synced = self.synced.clone();
        for file in self.files() {
            match file.state {
                State::Same => synced.extend(owned(file.recorded.map(|hash| (file.path, hash)))),
                State::Deleted => synced.retain(|path, _| path.as_str() != file.path),
                _ => {}
            }
        }
        // Gone on both sides: nothing to remember.
        synced.retain(|path, _| self.local.contains_key(path) || self.recorded.contains_key(path));
        synced.extend(owned(exchanged));
        if synced == self.synced {
            return Ok(());
        }
        let path = network.path(&layout::synced_file(&self.server));
        write_file(&path, BucketFiles::new(synced).to_json().as_bytes())
    }
}

fn owned<'a>(
    files: impl IntoIterator<Item = (&'a str, &'a Sha256)>,
) -> impl Iterator<Item = (RelPath, Sha256)> {
    files.into_iter().map(|(path, hash)| {
        let path = path.parse().expect("it was a relative path");
        (path, hash.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_sides_decide_the_state() {
        let hash = |c: &str| -> Sha256 { c.repeat(64).parse().unwrap() };
        let (a, b, c) = (hash("a"), hash("b"), hash("c"));
        for (local, synced, recorded, want) in [
            (None, None, None, None),
            (None, Some(&a), None, None),
            (Some(&a), None, Some(&a), Some(State::Same)),
            (Some(&a), Some(&b), Some(&a), Some(State::Same)),
            (Some(&a), None, None, Some(State::New)),
            (Some(&b), Some(&a), None, Some(State::New)),
            (Some(&a), Some(&a), None, Some(State::Removed)),
            (Some(&b), Some(&a), Some(&a), Some(State::Changed)),
            (Some(&a), Some(&a), Some(&b), Some(State::Outdated)),
            (Some(&a), None, Some(&b), Some(State::Conflict)),
            (Some(&b), Some(&a), Some(&c), Some(State::Conflict)),
            (None, None, Some(&a), Some(State::Missing)),
            (None, Some(&a), Some(&b), Some(State::Missing)),
            (None, Some(&a), Some(&a), Some(State::Deleted)),
        ] {
            assert_eq!(
                state(local, synced, recorded),
                want,
                "{local:?} {synced:?} {recorded:?}"
            );
        }
    }
}
