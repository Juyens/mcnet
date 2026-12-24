//! Reading the formats from text and from files.

use std::fmt;
use std::path::{Path, PathBuf};

/// The kind of file being read, used to point at its schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// `servers/<server>/server.json`.
    Server,
    /// `manifests/<server>/server.rules.json` or a plugin manifest.
    Manifest,
    /// `servers/<server>/bucket.json`, which mcnet writes itself.
    BucketFiles,
    /// `manifests/<server>/world.rules.json`.
    WorldRules,
    /// `servers/<server>/worlds.json`, which mcnet writes itself.
    Worlds,
}

impl Format {
    /// The schema file name, as written in a network's `schema/` folder.
    /// `None` for a file people do not write.
    pub fn schema_file(self) -> Option<&'static str> {
        match self {
            Format::Server => Some(crate::schema::SERVER_FILE),
            Format::Manifest => Some(crate::schema::MANIFEST_FILE),
            Format::WorldRules => Some(crate::schema::WORLDS_FILE),
            Format::BucketFiles | Format::Worlds => None,
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Format::Server => "server",
            Format::Manifest => "manifest",
            Format::BucketFiles => "bucket files",
            Format::WorldRules => "world rules",
            Format::Worlds => "worlds",
        })
    }
}

/// Text that is not a valid document of its format.
#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    /// Invalid JSON, or JSON that does not fit the format. The message
    /// carries the line and column.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// Valid fields that do not fit together, such as two plugins with the
    /// same name.
    #[error("{0}")]
    Invalid(String),
}

/// A file that cannot be read or is not a valid document of its format.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("cannot read {}", path.display())]
    Read {
        path: PathBuf,
        format: Format,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid {}: {source}", path.display())]
    Invalid {
        path: PathBuf,
        format: Format,
        #[source]
        source: FormatError,
    },
}

impl LoadError {
    pub fn path(&self) -> &Path {
        match self {
            LoadError::Read { path, .. } | LoadError::Invalid { path, .. } => path,
        }
    }

    pub fn format(&self) -> Format {
        match self {
            LoadError::Read { format, .. } | LoadError::Invalid { format, .. } => *format,
        }
    }

    /// What the user can do about the error.
    pub fn help(&self) -> String {
        match self {
            LoadError::Read { .. } => "check that the file exists and can be read".to_owned(),
            LoadError::Invalid { format, .. } => match format.schema_file() {
                Some(schema) => {
                    format!("fix the file so it follows the {format} format in schema/{schema}")
                }
                None => "restore it from Git; only mcnet writes this file".to_owned(),
            },
        }
    }
}

/// Reads a file and parses it with `parse`, adding the path to any error.
pub(super) fn load_file<T>(
    path: &Path,
    format: Format,
    parse: impl FnOnce(&str) -> Result<T, FormatError>,
) -> Result<T, LoadError> {
    let text = std::fs::read_to_string(path).map_err(|source| LoadError::Read {
        path: path.to_owned(),
        format,
        source,
    })?;
    // Some Windows editors start UTF-8 files with a byte order mark.
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    parse(text).map_err(|source| LoadError::Invalid {
        path: path.to_owned(),
        format,
        source,
    })
}
