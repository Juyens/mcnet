//! `manifests/<server>/world.rules.json`, the worlds that can be uploaded,
//! and `servers/<server>/worlds.json`, the hashes of the uploaded ones.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::load::{Format, FormatError, LoadError, load_file};
use super::{FormatVersion, RelPath, Sha256, Text, WorldName, present};

/// The worlds of a server that go to the bucket. A world that is not here
/// is never uploaded or replaced.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[schemars(title = "mcnet worlds")]
pub struct WorldRules {
    #[serde(
        rename = "$schema",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Text")]
    schema: Option<Text>,
    #[serde(rename = "worldsVersion")]
    version: FormatVersion,
    worlds: Vec<World>,
}

/// A world and everything that travels with it. Each path is a folder or a
/// file, and installing the world replaces it whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct World {
    pub name: WorldName,
    /// Paths inside the folder that level-name gives in server.properties,
    /// such as dimensions/minecraft/hub.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub world: Vec<RelPath>,
    /// Other paths of the world, relative to files/, such as the
    /// regions of a plugin.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<RelPath>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Text")]
    pub note: Option<Text>,
}

impl WorldRules {
    /// Parses the text of a `world.rules.json`.
    pub fn from_json(text: &str) -> Result<Self, FormatError> {
        let rules: Self = serde_json::from_str(text)?;
        rules.check()?;
        Ok(rules)
    }

    /// Reads and parses a `world.rules.json` file.
    pub fn load(path: &Path) -> Result<Self, LoadError> {
        load_file(path, Format::WorldRules, Self::from_json)
    }

    pub fn worlds(&self) -> &[World] {
        &self.worlds
    }

    pub fn get(&self, name: &WorldName) -> Option<&World> {
        self.worlds.iter().find(|world| &world.name == name)
    }

    /// Rejects what would make installing one world replace another.
    fn check(&self) -> Result<(), FormatError> {
        let mut names = HashSet::new();
        for world in &self.worlds {
            if !names.insert(&world.name) {
                let message = format!("duplicate world {}", world.name);
                return Err(FormatError::Invalid(message));
            }
            if world.world.is_empty() && world.files.is_empty() {
                let message = format!("world {} has no paths in world or files", world.name);
                return Err(FormatError::Invalid(message));
            }
        }
        let lists: [fn(&World) -> &[RelPath]; 2] = [|world| &world.world, |world| &world.files];
        for list in lists {
            let paths: Vec<_> = self.worlds.iter().flat_map(list).collect();
            for (at, path) in paths.iter().enumerate() {
                let inside = |other: &&&RelPath| is_within(path, other) || is_within(other, path);
                if let Some(other) = paths[..at].iter().find(inside) {
                    let message = format!("{path} and {other} are declared twice or overlap");
                    return Err(FormatError::Invalid(message));
                }
            }
        }
        Ok(())
    }
}

/// Whether `path` is `folder` or is inside it, also on Windows, where case
/// does not matter.
fn is_within(path: &RelPath, folder: &RelPath) -> bool {
    let (path, folder) = (path.as_str().to_lowercase(), folder.as_str().to_lowercase());
    path.strip_prefix(&folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The hash of the zip of each uploaded world. mcnet upload world writes
/// it, and Git carries it to production.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Worlds {
    #[serde(rename = "worldsVersion")]
    version: FormatVersion,
    worlds: BTreeMap<WorldName, Sha256>,
}

impl Worlds {
    pub fn new(worlds: BTreeMap<WorldName, Sha256>) -> Self {
        Self {
            version: FormatVersion,
            worlds,
        }
    }

    /// Reads and parses a `worlds.json` file.
    pub fn load(path: &Path) -> Result<Self, LoadError> {
        load_file(path, Format::Worlds, |text| Ok(serde_json::from_str(text)?))
    }

    /// The text of the file, with each world on one line.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).expect("hashes always serialize");
        text.push('\n');
        text
    }

    pub fn worlds(&self) -> &BTreeMap<WorldName, Sha256> {
        &self.worlds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(worlds: &str) -> Result<WorldRules, FormatError> {
        WorldRules::from_json(&format!(
            r#"{{ "worldsVersion": 1, "worlds": [{worlds}] }}"#
        ))
    }

    #[test]
    fn worlds_may_share_a_parent_folder() {
        let rules = rules(
            r#"{ "name": "hub", "world": ["dimensions/minecraft/hub"], "files": ["plugins/WG/hub.yml"] },
               { "name": "hub2", "world": ["dimensions/minecraft/hub2"] }"#,
        )
        .unwrap();
        assert_eq!(rules.worlds().len(), 2);
        let hub = rules.get(&"hub".parse().unwrap()).unwrap();
        assert_eq!(hub.files[0].as_str(), "plugins/WG/hub.yml");
    }

    #[test]
    fn rejects_worlds_that_would_replace_each_other() {
        for (worlds, message) in [
            (
                r#"{ "name": "a", "world": ["x"] }, { "name": "a", "world": ["y"] }"#,
                "duplicate world a",
            ),
            (r#"{ "name": "a" }"#, "has no paths"),
            (
                r#"{ "name": "a", "world": ["x"] }, { "name": "b", "world": ["X/y"] }"#,
                "overlap",
            ),
            (r#"{ "name": "a", "files": ["x/y", "x"] }"#, "overlap"),
            (r#"{ "name": "a", "world": ["../x"] }"#, "invalid path"),
            (r#"{ "name": "A b", "world": ["x"] }"#, "invalid world name"),
        ] {
            let error = rules(worlds).unwrap_err().to_string();
            assert!(error.contains(message), "{error}");
        }
    }
}
