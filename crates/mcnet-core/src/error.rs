//! The top-level error of the library.

use std::path::{Path, PathBuf};

use crate::jar::JarError;
use crate::model::LoadError;
use crate::source::SourceError;

/// A failure that stops an operation.
///
/// Problems found while working (a file without a rule, a hash mismatch)
/// are not errors: they are items of a [`crate::report::Report`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error(transparent)]
    Load(#[from] LoadError),

    #[error(transparent)]
    Jar(#[from] JarError),

    #[error(transparent)]
    Source(#[from] SourceError),

    #[error("{} is not inside a network", start.display())]
    NotANetwork { start: PathBuf },

    #[error("cannot {action} {}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// A request that cannot be done as asked.
    #[error("{message}")]
    Invalid {
        message: String,
        help: Option<String>,
    },

    #[error("cancelled, nothing was changed")]
    Cancelled,

    #[error("{action} needs confirmation")]
    NeedsConfirmation { action: String },
}

impl Error {
    /// A request that cannot be done as asked, with what to do about it.
    pub fn invalid(message: impl Into<String>, help: impl Into<String>) -> Self {
        Error::Invalid {
            message: message.into(),
            help: Some(help.into()),
        }
    }

    /// An I/O failure on `path`; `action` is a verb such as `"read"`.
    pub fn io(action: &'static str, path: &Path, source: std::io::Error) -> Self {
        Error::Io {
            action,
            path: path.to_owned(),
            source,
        }
    }

    /// A closure for `map_err` that wraps an I/O failure on `path`.
    pub(crate) fn io_with(
        action: &'static str,
        path: &Path,
    ) -> impl FnOnce(std::io::Error) -> Self {
        move |source| Error::io(action, path, source)
    }

    /// What the user can do about the error, shown on its own `help` line.
    pub fn help(&self) -> Option<String> {
        match self {
            Error::Load(error) => Some(error.help()),
            Error::Jar(_) => Some("check that the file is a plugin jar".to_owned()),
            Error::Source(error) => error.help.clone(),
            Error::NotANetwork { .. } => {
                Some("run mcnet init to create a network, or pass --network <folder>".to_owned())
            }
            Error::Io { .. } => Some("check the path and its permissions".to_owned()),
            Error::Invalid { help, .. } => help.clone(),
            Error::Cancelled => None,
            Error::NeedsConfirmation { .. } => {
                Some("run it in a terminal to answer, or pass --yes".to_owned())
            }
        }
    }
}
