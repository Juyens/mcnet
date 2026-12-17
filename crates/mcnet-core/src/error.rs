//! The top-level error of the library.

use crate::model::LoadError;

/// A failure that stops an operation.
///
/// Problems found while working (a file without a rule, a hash mismatch)
/// are not errors: they are items of a [`crate::report::Report`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error(transparent)]
    Load(#[from] LoadError),
}

impl Error {
    /// What the user can do about the error, shown on its own `help` line.
    pub fn help(&self) -> Option<String> {
        match self {
            Error::Load(error) => Some(error.help()),
        }
    }
}
