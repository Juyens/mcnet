//! JSON schemas of the formats, generated from the model.
//!
//! A network keeps copies in its `schema/` folder so editors can check the
//! files while they are written.

use schemars::generate::SchemaSettings;
use schemars::transform::RecursiveTransform;
use schemars::{JsonSchema, Schema};

use crate::model::{Manifest, Server, WorldRules};

/// The file name of the `server.json` schema.
pub const SERVER_FILE: &str = "server.schema.json";
/// The file name of the manifest schema.
pub const MANIFEST_FILE: &str = "manifest.schema.json";
/// The file name of the `world.rules.json` schema.
pub const WORLDS_FILE: &str = "worlds.schema.json";

/// The schema of `server.json`.
pub fn server() -> Schema {
    generate::<Server>()
}

/// The schema of `server.rules.json` and the plugin manifests.
pub fn manifest() -> Schema {
    generate::<Manifest>()
}

/// The schema of `world.rules.json`.
pub fn worlds() -> Schema {
    generate::<WorldRules>()
}

/// Every schema with its file name and text, as written to `schema/`.
pub fn files() -> [(&'static str, String); 3] {
    [
        (SERVER_FILE, to_text(&server())),
        (MANIFEST_FILE, to_text(&manifest())),
        (WORLDS_FILE, to_text(&worlds())),
    ]
}

fn generate<T: JsonSchema>() -> Schema {
    SchemaSettings::draft2020_12()
        .with_transform(RecursiveTransform(join_description_lines))
        .into_generator()
        .into_root_schema_for::<T>()
}

/// Doc comments wrap at the source width; editors show a description as
/// one paragraph, so the line breaks go.
fn join_description_lines(schema: &mut Schema) {
    if let Some(serde_json::Value::String(text)) = schema.get_mut("description") {
        *text = text.replace('\n', " ");
    }
}

fn to_text(schema: &Schema) -> String {
    let mut text = serde_json::to_string_pretty(schema).expect("a schema always serializes");
    text.push('\n');
    text
}
