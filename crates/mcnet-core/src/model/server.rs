//! `servers/<server>/server.json`.

use std::collections::HashSet;
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::load::{Format, FormatError, LoadError, load_file};
use super::{FormatVersion, JarPath, PluginName, RelPath, ServerName, Sha256, Text, Url, present};

/// A server of the network: the files it needs to start and its plugins,
/// each pinned by hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[schemars(title = "mcnet server")]
pub struct Server {
    #[serde(
        rename = "$schema",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Text")]
    schema: Option<Text>,
    #[serde(rename = "serverVersion")]
    version: FormatVersion,
    name: ServerName,
    /// Minecraft version the server runs. A proxy has none.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Text")]
    minecraft: Option<Text>,
    /// Whether it is a proxy, such as Velocity, that connects players to other
    /// servers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    proxy: bool,
    /// Software that loads the plugins, with the name Modrinth gives it, such
    /// as paper or velocity.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Text")]
    loader: Option<Text>,
    /// Scripts that mcnet run starts the server with.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Start")]
    start: Option<Start>,
    /// Pinned files the server needs to start that are not plugins. Can be
    /// empty.
    runtime: Vec<Pin>,
    /// Pinned plugin jars. The folder in path is the jar's kind.
    plugins: Vec<Plugin>,
}

/// The script that starts the server on each system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Start {
    /// Script for Windows, such as run.bat.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "RelPath")]
    pub windows: Option<RelPath>,
    /// Script for Linux and other Unix systems, such as run.sh. It is run
    /// with sh.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "RelPath")]
    pub linux: Option<RelPath>,
}

/// A pinned file the server needs to start that is not a plugin, such as
/// the server jar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub path: RelPath,
    /// Free text, for people. mcnet does not interpret it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Text")]
    pub version: Option<Text>,
    pub sha256: Sha256,
    /// Public direct download of the file. Without it, the file is only in
    /// the bucket, or only on this machine if there is no bucket.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Url")]
    pub url: Option<Url>,
}

/// A pinned plugin jar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Plugin {
    /// Also the file name of the plugin's manifest.
    pub name: PluginName,
    pub path: JarPath,
    pub version: Text,
    pub sha256: Sha256,
    /// Public origin of the jar. Without it, the jar is only in the bucket,
    /// or only on this machine if there is no bucket.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Url")]
    pub url: Option<Url>,
}

impl Server {
    /// The `$schema` written in a new `server.json`.
    pub const SCHEMA_REF: &'static str = "../../schema/server.schema.json";

    /// A server with the given pins, checked as if it had been read.
    pub fn new(
        name: ServerName,
        minecraft: Option<Text>,
        runtime: Vec<Pin>,
        plugins: Vec<Plugin>,
    ) -> Result<Self, FormatError> {
        let server = Self {
            schema: Some(
                Self::SCHEMA_REF
                    .parse()
                    .expect("the schema ref is not empty"),
            ),
            version: FormatVersion,
            name,
            minecraft,
            proxy: false,
            loader: None,
            start: None,
            runtime,
            plugins,
        };
        server.check()?;
        Ok(server)
    }

    /// Parses the text of a `server.json`.
    pub fn from_json(text: &str) -> Result<Self, FormatError> {
        let server: Self = serde_json::from_str(text)?;
        server.check()?;
        Ok(server)
    }

    /// Reads and parses a `server.json` file.
    pub fn load(path: &Path) -> Result<Self, LoadError> {
        load_file(path, Format::Server, Self::from_json)
    }

    /// The text of the `server.json`, indented by two spaces.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).expect("a server always serializes");
        text.push('\n');
        text
    }

    pub fn name(&self) -> &ServerName {
        &self.name
    }

    pub fn minecraft(&self) -> Option<&Text> {
        self.minecraft.as_ref()
    }

    pub fn is_proxy(&self) -> bool {
        self.proxy
    }

    /// The same server as a proxy, or not, checked again.
    pub fn with_proxy(mut self, proxy: bool) -> Result<Self, FormatError> {
        self.proxy = proxy;
        self.check()?;
        Ok(self)
    }

    pub fn loader(&self) -> Option<&Text> {
        self.loader.as_ref()
    }

    /// The same server with another loader.
    #[must_use]
    pub fn with_loader(mut self, loader: Option<Text>) -> Self {
        self.loader = loader;
        self
    }

    /// The script that starts the server on this system, when it is set.
    pub fn start_script(&self) -> Option<&RelPath> {
        let start = self.start.as_ref()?;
        if cfg!(windows) {
            start.windows.as_ref()
        } else {
            start.linux.as_ref()
        }
    }

    pub fn runtime(&self) -> &[Pin] {
        &self.runtime
    }

    /// Every pinned file, the runtime first and then the plugins.
    pub fn pins(&self) -> impl Iterator<Item = Pin> + '_ {
        let plugins = self.plugins.iter().map(|plugin| Pin {
            path: plugin
                .path
                .as_str()
                .parse()
                .expect("a jar path is a relative path"),
            version: Some(plugin.version.clone()),
            sha256: plugin.sha256.clone(),
            url: plugin.url.clone(),
        });
        self.runtime.iter().cloned().chain(plugins)
    }

    pub fn plugins(&self) -> &[Plugin] {
        &self.plugins
    }

    /// The same server with other startup files, checked again.
    pub fn with_runtime(mut self, runtime: Vec<Pin>) -> Result<Self, FormatError> {
        self.runtime = runtime;
        self.check()?;
        Ok(self)
    }

    /// The same server with another Minecraft version, checked again.
    pub fn with_minecraft(mut self, minecraft: Option<Text>) -> Result<Self, FormatError> {
        self.minecraft = minecraft;
        self.check()?;
        Ok(self)
    }

    /// The same server with other plugins, checked again.
    pub fn with_plugins(mut self, plugins: Vec<Plugin>) -> Result<Self, FormatError> {
        self.plugins = plugins;
        self.check()?;
        Ok(self)
    }

    /// The plugin with this name, compared without case.
    pub fn plugin(&self, name: &str) -> Option<&Plugin> {
        self.plugins
            .iter()
            .find(|plugin| plugin.name.as_str().eq_ignore_ascii_case(name))
    }

    /// Rejects two plugins with the same name, or two pins of the same
    /// file. Both compare without case, as Windows does with file names.
    fn check(&self) -> Result<(), FormatError> {
        if self.proxy && self.minecraft.is_some() {
            return Err(FormatError::Invalid(
                "a proxy has no minecraft version".to_owned(),
            ));
        }
        let mut names = HashSet::new();
        for plugin in &self.plugins {
            if !names.insert(plugin.name.as_str().to_ascii_lowercase()) {
                return Err(FormatError::Invalid(format!(
                    "duplicate plugin name \"{}\"",
                    plugin.name
                )));
            }
        }
        let mut paths = HashSet::new();
        let pinned = self.runtime.iter().map(|pin| pin.path.as_str());
        for path in pinned.chain(self.plugins.iter().map(|plugin| plugin.path.as_str())) {
            if !paths.insert(path.to_lowercase()) {
                return Err(FormatError::Invalid(format!(
                    "duplicate pinned file \"{path}\""
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "7b1ede07ecd07adea3b6fa1f6438a4e05c9ad7884306f9f91529e702be66c425";

    fn server_json(plugins: &str) -> String {
        format!(
            r#"{{
  "$schema": "../../schema/server.schema.json",
  "serverVersion": 1,
  "name": "survival",
  "minecraft": "26.3",
  "runtime": [{{ "path": "paper.jar", "version": "26.3-277", "sha256": "{HASH}", "url": "https://fill.papermc.io/paper.jar" }}],
  "plugins": [{plugins}]
}}"#
        )
    }

    fn plugin(name: &str, path: &str) -> String {
        format!(r#"{{ "name": "{name}", "path": "{path}", "version": "1.0", "sha256": "{HASH}" }}"#)
    }

    #[test]
    fn reads_and_writes_a_server() {
        let text = server_json(&plugin("LuckPerms", "plugins/LuckPerms.jar"));
        let server = Server::from_json(&text).unwrap();
        assert_eq!(server.name().as_str(), "survival");
        assert_eq!(server.minecraft().unwrap().as_str(), "26.3");
        assert_eq!(server.runtime()[0].path.as_str(), "paper.jar");
        assert_eq!(
            server.runtime()[0].url.as_ref().unwrap().as_str(),
            "https://fill.papermc.io/paper.jar"
        );
        assert_eq!(server.plugin("luckperms").unwrap().version.as_str(), "1.0");
        assert_eq!(Server::from_json(&server.to_json()).unwrap(), server);
    }

    #[test]
    fn optional_fields_may_be_left_out_but_not_null() {
        let minimal = format!(
            r#"{{ "serverVersion": 1, "name": "proxy", "runtime": [{{ "path": "velocity.jar", "sha256": "{HASH}" }}], "plugins": [] }}"#
        );
        let server = Server::from_json(&minimal).unwrap();
        assert!(server.minecraft().is_none() && server.loader().is_none());
        assert!(!server.to_json().contains("minecraft"));
        assert!(!server.to_json().contains("loader"));
        assert!(!server.to_json().contains("\"proxy\":"));
        let velocity = server
            .with_loader(Some("velocity".parse().unwrap()))
            .with_proxy(true)
            .unwrap();
        assert_eq!(Server::from_json(&velocity.to_json()).unwrap(), velocity);
        let null = minimal.replace(r#""plugins""#, r#""minecraft": null, "plugins""#);
        assert!(Server::from_json(&null).is_err());
        let both = null.replace("null", r#""26.3", "proxy": true"#);
        let error = Server::from_json(&both).unwrap_err().to_string();
        assert!(error.contains("a proxy has no minecraft"), "{error}");
    }

    #[test]
    fn each_system_has_its_start_script() {
        let with = |start: &str| {
            let text = server_json("").replace(r#""runtime""#, &format!("{start}, \"runtime\""));
            Server::from_json(&text)
        };
        let server = with(r#""start": { "windows": "go.bat", "linux": "bin/go.sh" }"#).unwrap();
        let script = if cfg!(windows) { "go.bat" } else { "bin/go.sh" };
        assert_eq!(server.start_script().unwrap().as_str(), script);
        assert_eq!(Server::from_json(&server.to_json()).unwrap(), server);
        assert!(with(r#""start": {}"#).unwrap().start_script().is_none());
        for wrong in [
            r#""start": "go.bat""#,
            r#""start": { "windows": "../go.bat" }"#,
            r#""start": { "macos": "go.sh" }"#,
        ] {
            assert!(with(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn rejects_invalid_servers() {
        let good = plugin("A", "plugins/A.jar");
        for (text, message) in [
            (
                server_json(&format!("{good}, {}", plugin("a", "plugins/B.jar"))),
                "duplicate plugin name \"a\"",
            ),
            (
                server_json(&format!("{good}, {}", plugin("B", "plugins/a.JAR"))),
                "duplicate pinned file \"plugins/a.JAR\"",
            ),
            (
                server_json(&good).replace(r#""serverVersion": 1"#, r#""serverVersion": 2"#),
                "unsupported format version 2, this mcnet reads version 1",
            ),
            (
                server_json(&good).replace(r#""runtime""#, r#""build": {}, "runtime""#),
                "unknown field `build`",
            ),
            (
                server_json(&good).replace("survival", "Survival"),
                "invalid server name \"Survival\"",
            ),
            (server_json(&plugin("A", "A.jar")), "use plugins/<file>.jar"),
            ("{".to_owned(), "EOF while parsing an object"),
            (
                format!("{} {{}}", server_json(&good)),
                "trailing characters",
            ),
        ] {
            let error = Server::from_json(&text).unwrap_err().to_string();
            assert!(
                error.contains(message),
                "{error:?} should contain {message:?}"
            );
        }
    }

    #[test]
    fn new_checks_like_reading() {
        let name: ServerName = "hub".parse().unwrap();
        let pin = |path: &str| Pin {
            path: path.parse().unwrap(),
            version: None,
            sha256: HASH.parse().unwrap(),
            url: None,
        };
        let server = Server::new(name.clone(), None, vec![pin("velocity.jar")], vec![]).unwrap();
        assert!(server.to_json().contains(Server::SCHEMA_REF));
        let duplicate = Server::new(name, None, vec![pin("a.jar"), pin("A.jar")], vec![]);
        assert!(duplicate.is_err());
    }
}
