//! The `.env` file: the values of secrets and settings on this machine.
//!
//! Values are never printed or put in an error message; only variable
//! names and line numbers are.

use std::collections::BTreeMap;
use std::path::Path;

use crate::Error;

/// Variables mcnet keeps for itself, such as the bucket credentials. They
/// never reach the server process.
pub const RESERVED_PREFIX: &str = "MCNET_";

/// Variable names and their values.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Values(BTreeMap<String, String>);

impl std::fmt::Debug for Values {
    /// Shows the names only, so a value never ends up in a log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl Values {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads `file`; a missing file has no values.
    pub fn load(file: &Path) -> Result<Self, Error> {
        match std::fs::read_to_string(file) {
            Ok(text) => Self::parse(&text).map_err(|line| {
                Error::invalid(
                    format!("line {line} of {} is not KEY=value", file.display()),
                    "fix that line; values are never shown",
                )
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::new()),
            Err(error) => Err(Error::io("read", file, error)),
        }
    }

    /// Reads `KEY=value` lines. Blank lines and lines starting with `#` are
    /// skipped, `export ` before a key is allowed, and a value may be
    /// wrapped in single or double quotes. A failure gives the line number.
    pub fn parse(text: &str) -> Result<Self, usize> {
        let mut values = BTreeMap::new();
        // Windows PowerShell 5.1 writes UTF-8 with a byte order mark.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let line = line.strip_prefix("export ").unwrap_or(line);
            let Some((key, value)) = line.split_once('=') else {
                return Err(index + 1);
            };
            let key = key.trim();
            if !is_key(key) {
                return Err(index + 1);
            }
            values.insert(key.to_owned(), unquote(value.trim()).to_owned());
        }
        Ok(Self(values))
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    /// Sets `key`, replacing a value already there.
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.0.insert(key.into(), value.into());
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    /// These values, with `overrides` winning: the process environment
    /// over the `.env`.
    #[must_use]
    pub fn overridden_by(mut self, overrides: &Values) -> Self {
        for (key, value) in overrides.iter() {
            self.insert(key, value);
        }
        self
    }

    /// The names in `keys` without a value, sorted.
    pub fn missing<'a>(&self, keys: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
        let mut missing: Vec<&str> = keys
            .into_iter()
            .filter(|key| self.get(key).is_none_or(|value| value.trim().is_empty()))
            .collect();
        missing.sort_unstable();
        missing.dedup();
        missing
    }
}

fn is_key(key: &str) -> bool {
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn unquote(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2 {
        let (first, last) = (bytes[0], bytes[bytes.len() - 1]);
        if (first == b'"' || first == b'\'') && first == last {
            return &value[1..value.len() - 1];
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comments_exports_and_quotes() {
        let values = Values::parse(
            "\u{feff}# a comment\n\nA=1\nexport B = two words \nC=\"x=y\"\nD='q'\nE=\nF=\"\n",
        )
        .unwrap();
        assert_eq!(values.get("A"), Some("1"));
        assert_eq!(values.get("B"), Some("two words"));
        assert_eq!(values.get("C"), Some("x=y"));
        assert_eq!(values.get("D"), Some("q"));
        assert_eq!(values.get("E"), Some(""));
        assert_eq!(values.get("F"), Some("\""));
        assert_eq!(values.get("G"), None);
    }

    #[test]
    fn bad_lines_give_their_number() {
        assert_eq!(Values::parse("A=1\nnot a pair\n"), Err(2));
        assert_eq!(Values::parse("1A=1\n"), Err(1));
        assert_eq!(Values::parse("A B=1\n"), Err(1));
    }

    #[test]
    fn missing_counts_blank_values_and_sorts() {
        let values = Values::parse("A=1\nB= \n").unwrap();
        assert_eq!(values.missing(["C", "A", "B", "C"]), ["B", "C"]);
    }

    #[test]
    fn overrides_win_and_debug_hides_values() {
        let file = Values::parse("A=file\nB=file\n").unwrap();
        let mut process = Values::new();
        process.insert("A", "process");
        let values = file.overridden_by(&process);
        assert_eq!(values.get("A"), Some("process"));
        assert_eq!(values.get("B"), Some("file"));
        assert_eq!(format!("{values:?}"), r#"{"A", "B"}"#);
    }

    #[test]
    fn a_missing_file_has_no_values() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Values::load(&dir.path().join(".env")).unwrap(),
            Values::new()
        );
        std::fs::write(dir.path().join(".env"), "SECRET=hunter22\nbroken\n").unwrap();
        let error = Values::load(&dir.path().join(".env")).unwrap_err();
        assert!(error.to_string().starts_with("line 2 of "));
        assert!(!error.to_string().contains("hunter22"));
    }
}
