//! `servers/<server>/bucket.json`: the files of a server kept in the bucket.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::load::{Format, FormatError, LoadError, load_file};
use super::{FormatVersion, RelPath, Sha256};

/// The hash of each file that a `bucket` rule keeps out of Git. mcnet
/// upload writes it, and Git carries it to the other machines.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BucketFiles {
    #[serde(rename = "bucketVersion")]
    version: FormatVersion,
    /// By path relative to `files/`, sorted so that changes are easy to
    /// review and to merge.
    files: BTreeMap<RelPath, Sha256>,
}

impl BucketFiles {
    pub fn new(files: BTreeMap<RelPath, Sha256>) -> Self {
        Self {
            version: FormatVersion,
            files,
        }
    }

    /// Parses the text of a `bucket.json`.
    pub fn from_json(text: &str) -> Result<Self, FormatError> {
        let files: Self = serde_json::from_str(text)?;
        files.check()?;
        Ok(files)
    }

    /// Reads and parses a `bucket.json` file.
    pub fn load(path: &Path) -> Result<Self, LoadError> {
        load_file(path, Format::BucketFiles, Self::from_json)
    }

    /// The text of the file, with each entry on one line.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).expect("hashes always serialize");
        text.push('\n');
        text
    }

    pub fn files(&self) -> &BTreeMap<RelPath, Sha256> {
        &self.files
    }

    /// Rejects two paths that are the same file on Windows.
    fn check(&self) -> Result<(), FormatError> {
        let mut seen = HashSet::new();
        for path in self.files.keys() {
            if !seen.insert(path.as_str().to_lowercase()) {
                return Err(FormatError::Invalid(format!("duplicate file {path}")));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_one_file_per_line() {
        let hash = "a".repeat(64);
        let files = BTreeMap::from([
            ("b.bin".parse().unwrap(), hash.parse().unwrap()),
            ("a/b c.bin".parse().unwrap(), hash.parse().unwrap()),
        ]);
        let text = BucketFiles::new(files.clone()).to_json();
        assert_eq!(
            text,
            format!(
                "{{\n  \"bucketVersion\": 1,\n  \"files\": {{\n    \"a/b c.bin\": \"{hash}\",\n    \"b.bin\": \"{hash}\"\n  }}\n}}\n"
            )
        );
        assert_eq!(BucketFiles::from_json(&text).unwrap().files(), &files);
    }

    #[test]
    fn rejects_paths_outside_and_repeated() {
        let hash = "a".repeat(64);
        for (files, message) in [
            (format!(r#""../x": "{hash}""#), "invalid"),
            (r#""x": "short""#.to_owned(), "invalid"),
            (format!(r#""x": "{hash}", "X": "{hash}""#), "duplicate file"),
        ] {
            let text = format!(r#"{{ "bucketVersion": 1, "files": {{ {files} }} }}"#);
            let error = BucketFiles::from_json(&text).unwrap_err().to_string();
            assert!(error.contains(message), "{error}");
        }
    }
}
