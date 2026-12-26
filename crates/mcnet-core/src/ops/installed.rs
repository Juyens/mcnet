//! What mcnet put in a server's `files/` on this machine.
//!
//! A jar or a world alone does not say where it came from. This record tells
//! a jar left by an earlier version of the network from one somebody added by
//! hand, and a world that is out of date from one that was already offered.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::model::{FormatVersion, JarPath, ServerName, Sha256, WorldName};
use crate::network::{Network, layout};
use crate::plan::write_file;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Installed {
    #[serde(rename = "installedVersion")]
    version: FormatVersion,
    /// The plugin jars that were in place after the last fetch.
    #[serde(default)]
    pub jars: BTreeMap<JarPath, Sha256>,
    /// The version of each world that was last installed, uploaded or
    /// declined here.
    #[serde(default)]
    pub worlds: BTreeMap<WorldName, Sha256>,
}

impl Installed {
    /// Without the file, or with a damaged one, nothing is known: every jar
    /// stays and every different world is asked about.
    pub fn load(network: &Network, server: &ServerName) -> Self {
        std::fs::read_to_string(network.path(&layout::installed_file(server)))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, network: &Network, server: &ServerName) -> Result<(), Error> {
        if *self == Self::load(network, server) {
            return Ok(());
        }
        let mut text = serde_json::to_string_pretty(self).expect("hashes always serialize");
        text.push('\n');
        write_file(
            &network.path(&layout::installed_file(server)),
            text.as_bytes(),
        )
    }
}
