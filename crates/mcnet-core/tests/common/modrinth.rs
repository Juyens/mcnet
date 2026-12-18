//! Answers of the Modrinth API for the stub, with the fields and naming
//! the real API uses.

use std::fmt::Write as _;

use serde_json::{Value, json};
use sha2::{Digest, Sha512};

use super::stub::Stub;

pub fn sha512(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(128);
    for byte in Sha512::digest(bytes) {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

/// A version whose one jar the stub serves at `/files/<file_name>`.
pub fn version(
    stub: &Stub,
    id: &str,
    number: &str,
    kind: &str,
    published: &str,
    file_name: &str,
    bytes: &[u8],
) -> Value {
    stub.state
        .lock()
        .unwrap()
        .files
        .insert(file_name.to_owned(), bytes.to_vec());
    json!({
        "id": id,
        "project_id": "Vebnzrzj",
        "name": number,
        "version_number": number,
        "version_type": kind,
        "loaders": ["bukkit", "paper", "spigot"],
        "game_versions": ["26.3"],
        "date_published": published,
        "files": [{
            "hashes": { "sha1": "0", "sha512": sha512(bytes) },
            "url": format!("{}/files/{file_name}", stub.url),
            "filename": file_name,
            "primary": true,
            "size": bytes.len(),
        }],
    })
}

/// Serves `json` at `/v2<path>`.
pub fn serve(stub: &Stub, path: &str, json: &Value) {
    stub.state
        .lock()
        .unwrap()
        .api
        .insert(format!("/v2{path}"), json.to_string().into_bytes());
}

/// The loader list, with the loaders mcnet's tests use.
pub fn serve_loaders(stub: &Stub) {
    let loaders: Vec<_> = [
        ("bukkit", "plugin"),
        ("paper", "plugin"),
        ("velocity", "plugin"),
        ("fabric", "mod"),
    ]
    .iter()
    .map(
        |(name, kind)| json!({ "icon": "<svg/>", "name": name, "supported_project_types": [kind] }),
    )
    .collect();
    serve(stub, "/tag/loader", &Value::from(loaders));
}

/// The base address of the API, for the resolver.
pub fn api(stub: &Stub) -> String {
    format!("{}/v2", stub.url)
}
