//! The formats of a network: `server.json`, `server.rules.json`, the plugin
//! manifests and `bucket.json`, all at version 1.

mod bucket_files;
mod load;
mod manifest;
mod server;
mod values;
mod version;

pub use bucket_files::BucketFiles;
pub use load::{Format, FormatError, LoadError};
pub use manifest::{Destination, Manifest, Rule, Secret};
pub use server::{Pin, Plugin, Server};
pub use values::{
    EnvVar, InvalidValue, JarPath, PluginName, RelPath, SecretFile, SecretKey, ServerName, Sha256,
    Text, Url,
};
pub use version::FormatVersion;

pub(crate) use values::{Check, check_rel_path};

/// Deserializes a field that may be left out but, when present, must hold
/// a value: `null` is rejected, as the schema does.
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}
