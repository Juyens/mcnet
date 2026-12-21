//! `manifests/<server>/server.rules.json` and the plugin manifests,
//! `manifests/<server>/plugins/<name>.json`. Both have the same format.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::load::{Format, FormatError, LoadError, load_file};
use super::{EnvVar, FormatVersion, SecretFile, SecretKey, Text, present};
use crate::pattern::Pattern;

/// The rules and secrets of the server itself or of one plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[schemars(title = "mcnet manifest")]
pub struct Manifest {
    #[serde(
        rename = "$schema",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Text")]
    schema: Option<Text>,
    #[serde(rename = "manifestVersion")]
    version: FormatVersion,
    /// The first rule that matches a file decides where it goes.
    rules: Vec<Rule>,
    /// Values kept out of Git as ${VARIABLE} placeholders.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    secrets: Vec<Secret>,
}

/// Sends the files that match `path` to a destination.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub path: Pattern,
    pub to: Destination,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Text")]
    pub note: Option<Text>,
}

/// Where the files of a rule go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Destination {
    /// Part of the server's description, versioned in Git.
    Git,
    /// Belongs to the running server: worlds, logs, plugin data.
    Ignore,
    /// Part of the server's description, kept in the bucket and out of
    /// Git, such as purchased models. mcnet upload records its hashes in
    /// bucket.json.
    Bucket,
}

impl Destination {
    pub fn as_str(self) -> &'static str {
        match self {
            Destination::Git => "git",
            Destination::Ignore => "ignore",
            Destination::Bucket => "bucket",
        }
    }
}

/// A value in a file that is kept out of Git: the file holds
/// `${VARIABLE}` and the real value comes from the environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Secret {
    pub file: SecretFile,
    pub key: SecretKey,
    pub env: EnvVar,
}

impl Manifest {
    /// The `$schema` written in a new `server.rules.json`.
    pub const SERVER_SCHEMA_REF: &'static str = "../../schema/manifest.schema.json";
    /// The `$schema` written in a new plugin manifest, one folder deeper.
    pub const PLUGIN_SCHEMA_REF: &'static str = "../../../schema/manifest.schema.json";

    /// A manifest with the given rules and secrets, checked as if it had
    /// been read. `schema_ref` is one of the `*_SCHEMA_REF` constants.
    pub fn new(
        schema_ref: &str,
        rules: Vec<Rule>,
        secrets: Vec<Secret>,
    ) -> Result<Self, FormatError> {
        let manifest = Self {
            schema: schema_ref.parse().ok(),
            version: FormatVersion,
            rules,
            secrets,
        };
        manifest.check()?;
        Ok(manifest)
    }

    /// Parses the text of a manifest.
    pub fn from_json(text: &str) -> Result<Self, FormatError> {
        let manifest: Self = serde_json::from_str(text)?;
        manifest.check()?;
        Ok(manifest)
    }

    /// Reads and parses a manifest file.
    pub fn load(path: &Path) -> Result<Self, LoadError> {
        load_file(path, Format::Manifest, Self::from_json)
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn secrets(&self) -> &[Secret] {
        &self.secrets
    }

    /// The first rule that matches `path`, relative to `files/`.
    pub fn first_match(&self, path: &str) -> Option<&Rule> {
        self.rules.iter().find(|rule| rule.path.matches(path))
    }

    /// The text of the manifest, with each rule and secret on one line so
    /// changes are easy to review.
    pub fn to_json(&self) -> String {
        let mut text = String::from("{\n");
        if let Some(schema) = &self.schema {
            let _ = writeln!(text, "  \"$schema\": {},", quote(schema.as_str()));
        }
        let _ = writeln!(text, "  \"manifestVersion\": {},", FormatVersion::NUMBER);
        let rules: Vec<String> = self
            .rules
            .iter()
            .map(|rule| {
                inline(&[
                    ("path", Some(rule.path.as_str())),
                    ("to", Some(rule.to.as_str())),
                    ("note", rule.note.as_ref().map(Text::as_str)),
                ])
            })
            .collect();
        text.push_str("  \"rules\": ");
        text.push_str(&array(&rules));
        if !self.secrets.is_empty() {
            let secrets: Vec<String> = self
                .secrets
                .iter()
                .map(|secret| {
                    inline(&[
                        ("file", Some(secret.file.as_str())),
                        ("key", Some(secret.key.as_str())),
                        ("env", Some(secret.env.as_str())),
                    ])
                })
                .collect();
            text.push_str(",\n  \"secrets\": ");
            text.push_str(&array(&secrets));
        }
        text.push_str("\n}\n");
        text
    }

    /// Rejects a secret declared twice. File names compare without case,
    /// as Windows does.
    fn check(&self) -> Result<(), FormatError> {
        let mut seen = HashSet::new();
        for secret in &self.secrets {
            let id = (secret.file.as_str().to_lowercase(), secret.key.as_str());
            if !seen.insert(id) {
                return Err(FormatError::Invalid(format!(
                    "duplicate secret \"{}\" in {}",
                    secret.key, secret.file
                )));
            }
        }
        Ok(())
    }
}

fn quote(value: &str) -> String {
    serde_json::to_string(value).expect("a string always serializes")
}

fn inline(fields: &[(&str, Option<&str>)]) -> String {
    let fields: Vec<String> = fields
        .iter()
        .filter_map(|(name, value)| value.map(|value| format!("\"{name}\": {}", quote(value))))
        .collect();
    format!("{{ {} }}", fields.join(", "))
}

fn array(lines: &[String]) -> String {
    if lines.is_empty() {
        "[]".to_owned()
    } else {
        format!("[\n    {}\n  ]", lines.join(",\n    "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(path: &str, to: Destination) -> Rule {
        Rule {
            path: path.parse().unwrap(),
            to,
            note: None,
        }
    }

    /// Port of `TestSaveWritesOneRulePerLine` in the Go version.
    #[test]
    fn writes_one_rule_per_line() {
        let mut quoted = rule("plugins/DiscordSRV/**", Destination::Git);
        quoted.note = Some(r#"say "hi""#.parse().unwrap());
        let manifest = Manifest::new(
            Manifest::PLUGIN_SCHEMA_REF,
            vec![
                rule(
                    "plugins/DiscordSRV/linkedaccounts.json",
                    Destination::Ignore,
                ),
                quoted,
            ],
            vec![Secret {
                file: "plugins/DiscordSRV/config.yml".parse().unwrap(),
                key: "BotToken".parse().unwrap(),
                env: "DISCORDSRV_BOT_TOKEN".parse().unwrap(),
            }],
        )
        .unwrap();
        let text = manifest.to_json();
        assert_eq!(
            text,
            r#"{
  "$schema": "../../../schema/manifest.schema.json",
  "manifestVersion": 1,
  "rules": [
    { "path": "plugins/DiscordSRV/linkedaccounts.json", "to": "ignore" },
    { "path": "plugins/DiscordSRV/**", "to": "git", "note": "say \"hi\"" }
  ],
  "secrets": [
    { "file": "plugins/DiscordSRV/config.yml", "key": "BotToken", "env": "DISCORDSRV_BOT_TOKEN" }
  ]
}
"#
        );
        assert_eq!(Manifest::from_json(&text).unwrap(), manifest);
    }

    #[test]
    fn writes_an_empty_manifest() {
        let manifest = Manifest::new(Manifest::SERVER_SCHEMA_REF, vec![], vec![]).unwrap();
        assert_eq!(
            manifest.to_json(),
            "{\n  \"$schema\": \"../../schema/manifest.schema.json\",\n  \"manifestVersion\": 1,\n  \"rules\": []\n}\n"
        );
    }

    #[test]
    fn the_first_matching_rule_wins() {
        let manifest = Manifest::from_json(
            r#"{ "manifestVersion": 1, "rules": [
                { "path": "world*/**/paper-world.yml", "to": "git" },
                { "path": "world*/**", "to": "ignore" },
                { "path": "**/*.yml", "to": "git" }
            ] }"#,
        )
        .unwrap();
        let to = |path| manifest.first_match(path).map(|rule| rule.to);
        assert_eq!(to("world/paper-world.yml"), Some(Destination::Git));
        assert_eq!(to("world_nether/level.dat"), Some(Destination::Ignore));
        assert_eq!(to("world/data.yml"), Some(Destination::Ignore));
        assert_eq!(to("config/a.yml"), Some(Destination::Git));
        assert_eq!(to("server.properties"), None);
    }

    /// Port of `TestBadRulesAndSecrets` and `TestSchemaRejectsUnknownRuleFields`
    /// in the Go version, plus the fields this version removed.
    #[test]
    fn rejects_invalid_manifests() {
        let secret = |file: &str| {
            format!(
                r#"{{ "manifestVersion": 1, "rules": [], "secrets": [{{ "file": "{file}", "key": "x", "env": "Y" }}] }}"#
            )
        };
        let rule =
            |fields: &str| format!(r#"{{ "manifestVersion": 1, "rules": [{{ {fields} }}] }}"#);
        let duplicate = r#"{ "manifestVersion": 1, "rules": [], "secrets": [
            { "file": "a.yml", "key": "k", "env": "A" }, { "file": "A.yml", "key": "k", "env": "B" }
        ] }"#;
        for (text, message) in [
            (
                rule(r#""path": "../file", "to": "git""#),
                "invalid rule path",
            ),
            (
                rule(r#""path": "*.txt", "to": "other""#),
                "unknown variant `other`",
            ),
            (rule(r#""path": "a\n!b", "to": "git""#), "invalid rule path"),
            (
                rule(r#""path": "a", "to": "backup""#),
                "unknown variant `backup`",
            ),
            (
                rule(r#""path": "a", "to": "git", "category": "config""#),
                "unknown field `category`",
            ),
            (
                rule(r#""path": "a", "to": "git", "extra": 1"#),
                "unknown field `extra`",
            ),
            (
                rule(r#""path": "a", "to": "git", "note": """#),
                "invalid text",
            ),
            (secret("../x.yml"), "invalid secret file"),
            (secret("file.txt"), "invalid secret file"),
            (secret("C:/x.yml"), "invalid secret file"),
            (secret("a\\\\b.json"), "invalid secret file"),
            (duplicate.to_owned(), "duplicate secret \"k\" in A.yml"),
            (
                r#"{ "manifestVersion": 1, "plugin": "A", "rules": [] }"#.to_owned(),
                "unknown field `plugin`",
            ),
            (
                r#"{ "manifestVersion": 1, "rulesVerifiedFor": "1", "rules": [] }"#.to_owned(),
                "unknown field `rulesVerifiedFor`",
            ),
            (
                r#"{ "manifestVersion": 1 }"#.to_owned(),
                "missing field `rules`",
            ),
        ] {
            let error = Manifest::from_json(&text).unwrap_err().to_string();
            assert!(
                error.contains(message),
                "{error:?} should contain {message:?}"
            );
        }
    }
}
