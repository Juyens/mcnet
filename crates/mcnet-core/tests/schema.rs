//! The generated schemas: their committed copies are up to date, and they
//! accept and reject the same documents as the loader.

use std::path::{Path, PathBuf};

use mcnet_core::model::{Manifest, Server, WorldRules};
use mcnet_core::schema;
use serde_json::{Value, json};

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// `schema/` in this crate holds the generated schemas so changes to them
/// show up in review. Run with `MCNET_UPDATE_SCHEMAS=1` to rewrite them.
#[test]
fn committed_schemas_are_up_to_date() {
    let update = std::env::var_os("MCNET_UPDATE_SCHEMAS").is_some();
    for (name, text) in schema::files() {
        let path = crate_dir().join("schema").join(name);
        if update {
            std::fs::write(&path, &text).unwrap();
            continue;
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            committed.replace("\r\n", "\n") == text,
            "{} is out of date, run the tests with MCNET_UPDATE_SCHEMAS=1",
            path.display()
        );
    }
}

fn validator(schema: &schemars::Schema) -> jsonschema::Validator {
    jsonschema::validator_for(schema.as_value()).unwrap()
}

fn json_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(json_files(&path));
        } else if path.extension().is_some_and(|ext| ext == "json") {
            files.push(path);
        }
    }
    files.sort();
    files
}

#[test]
fn the_example_network_follows_the_schemas() {
    let root = crate_dir().join("tests/fixtures/drimtim");
    let server = validator(&schema::server());
    let manifest = validator(&schema::manifest());
    let files = json_files(&root);
    assert_eq!(files.len(), 11);
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        if path.ends_with("server.json") {
            assert!(server.is_valid(&value), "{}", path.display());
            Server::load(&path).unwrap();
        } else {
            assert!(manifest.is_valid(&value), "{}", path.display());
            Manifest::load(&path).unwrap();
        }
    }
}

const HASH: &str = "7b1ede07ecd07adea3b6fa1f6438a4e05c9ad7884306f9f91529e702be66c425";

/// A change to a valid document: the JSON pointer of a field and its new
/// value, or `None` to remove it. Then whether the result is valid.
type Case = (&'static str, Option<Value>, bool);

/// Every case must be accepted or rejected by both the schema and the
/// loader, so editors and mcnet never disagree on a field.
fn check_cases<T: std::fmt::Debug, E>(
    schema: &schemars::Schema,
    base: &Value,
    load: impl Fn(&str) -> Result<T, E>,
    cases: Vec<Case>,
) {
    let schema = validator(schema);
    assert!(schema.is_valid(base) && load(&base.to_string()).is_ok());
    for (pointer, change, valid) in cases {
        let mut value = base.clone();
        let (parent, field) = pointer.rsplit_once('/').unwrap();
        let parent = value.pointer_mut(parent).unwrap();
        match &change {
            Some(new) => {
                if let Ok(index) = field.parse::<usize>() {
                    parent[index] = new.clone();
                } else {
                    parent[field] = new.clone();
                }
            }
            None => {
                parent.as_object_mut().unwrap().remove(field);
            }
        }
        let case = format!("{pointer} = {change:?}");
        assert_eq!(schema.is_valid(&value), valid, "schema, {case}");
        let loaded = load(&value.to_string()).map(|_| ());
        assert_eq!(loaded.is_ok(), valid, "loader, {case}");
    }
}

#[test]
fn schema_and_loader_agree_on_servers() {
    let base = json!({
        "$schema": "../../schema/server.schema.json",
        "serverVersion": 1,
        "name": "survival",
        "minecraft": "26.3",
        "runtime": [{
            "path": "paper.jar",
            "version": "26.3-277",
            "sha256": HASH,
            "url": "https://fill.papermc.io/v3/projects/paper/paper.jar"
        }],
        "plugins": [{
            "name": "LuckPerms",
            "path": "plugins/LuckPerms.jar",
            "version": "5.5.95",
            "sha256": HASH,
            "url": "https://cdn.modrinth.com/data/x/LuckPerms.jar"
        }]
    });
    let cases = vec![
        ("/minecraft", None, true),
        ("/$schema", None, true),
        ("/runtime", Some(json!([])), true),
        ("/plugins", Some(json!([])), true),
        ("/serverVersion", Some(json!(2)), false),
        ("/minecraft", Some(Value::Null), false),
        ("/minecraft", Some(json!("")), false),
        ("/loader", Some(json!("paper")), true),
        ("/loader", Some(json!("")), false),
        ("/proxy", Some(json!(false)), true),
        ("/proxy", Some(json!("yes")), false),
        ("/name", Some(json!("Survival")), false),
        ("/name", Some(json!("aux")), false),
        ("/name", Some(json!("a".repeat(33))), false),
        ("/build", Some(json!({})), false),
        ("/runtime", None, false),
        ("/plugins", None, false),
        ("/runtime/0/sha256", Some(json!("abc")), false),
        ("/runtime/0/sha256", Some(json!(HASH.to_uppercase())), true),
        ("/runtime/0/version", None, true),
        ("/runtime/0/url", None, true),
        ("/runtime/0/url", Some(Value::Null), false),
        ("/runtime/0/url", Some(json!("")), false),
        ("/runtime/0/url", Some(json!("file:///paper.jar")), false),
        ("/runtime/0/path", Some(json!("/paper.jar")), false),
        ("/runtime/0/path", Some(json!("../paper.jar")), false),
        ("/runtime/0/path", Some(json!("a\\paper.jar")), false),
        ("/runtime/0/path", Some(json!("libs/paper.jar")), true),
        ("/plugins/0/path", Some(json!("LuckPerms.jar")), false),
        (
            "/plugins/0/path",
            Some(json!("plugins/LuckPerms.zip")),
            false,
        ),
        ("/plugins/0/path", Some(json!("plugins/a/b.jar")), false),
        (
            "/plugins/0/path",
            Some(json!("plugins/TAB v6.2.1.JAR")),
            true,
        ),
        ("/plugins/0/version", None, false),
        ("/plugins/0/url", None, true),
        ("/plugins/0/url", Some(json!("ftp://x/a.jar")), false),
        ("/plugins/0/url", Some(Value::Null), false),
        ("/plugins/0/name", Some(json!("a.b")), true),
        ("/plugins/0/name", Some(json!("a.")), false),
        ("/plugins/0/name", Some(json!("a b")), false),
        ("/plugins/0/name", Some(json!("nul")), false),
    ];
    check_cases(&schema::server(), &base, Server::from_json, cases);
}

#[test]
fn schema_and_loader_agree_on_manifests() {
    let base = json!({
        "manifestVersion": 1,
        "rules": [{ "path": "config/**", "to": "git", "note": "configuration" }],
        "secrets": [{ "file": "server.properties", "key": "rcon.password", "env": "RCON_PASSWORD" }]
    });
    let cases = vec![
        ("/secrets", None, true),
        ("/rules", Some(json!([])), true),
        ("/manifestVersion", Some(json!(0)), false),
        ("/rules", None, false),
        ("/plugin", Some(json!("A")), false),
        ("/rules/0/to", Some(json!("ignore")), true),
        ("/rules/0/to", Some(json!("backup")), false),
        ("/rules/0/category", Some(json!("config")), false),
        ("/rules/0/note", None, true),
        ("/rules/0/note", Some(json!("")), false),
        ("/rules/0/note", Some(Value::Null), false),
        (
            "/rules/0/path",
            Some(json!("world*/**/paper-world.yml")),
            true,
        ),
        ("/rules/0/path", Some(json!("logs/?.log")), true),
        (
            "/rules/0/path",
            Some(json!("plugins/TAB v6/config.yml")),
            true,
        ),
        ("/rules/0/path", Some(json!("")), false),
        ("/rules/0/path", Some(json!("/config")), false),
        ("/rules/0/path", Some(json!("config/../x")), false),
        ("/rules/0/path", Some(json!("config//x")), false),
        ("/rules/0/path", Some(json!("config/")), false),
        ("/rules/0/path", Some(json!("[ab].yml")), false),
        ("/rules/0/path", Some(json!("a\\b")), false),
        ("/rules/0/path", Some(json!("C:/x")), false),
        ("/rules/0/path", Some(json!("a\n!b")), false),
        (
            "/secrets/0/file",
            Some(json!("config/paper-global.yml")),
            true,
        ),
        ("/secrets/0/file", Some(json!("file.txt")), false),
        ("/secrets/0/file", Some(json!(".env/x.yml")), false),
        ("/secrets/0/env", Some(json!("rcon_password")), false),
        (
            "/secrets/0/env",
            Some(json!("MCNET_BUCKET_SECRET_ACCESS_KEY")),
            false,
        ),
        ("/secrets/0/key", Some(json!(" ")), false),
        ("/secrets/0/extra", Some(json!(1)), false),
    ];
    check_cases(&schema::manifest(), &base, Manifest::from_json, cases);
}

#[test]
fn schema_and_loader_agree_on_worlds() {
    let base = json!({
        "worldsVersion": 1,
        "worlds": [{
            "name": "hub",
            "world": ["dimensions/minecraft/hub"],
            "files": ["plugins/Regions/worlds/hub/regions.yml"],
            "note": "built on one machine"
        }]
    });
    let cases = vec![
        ("/worlds", Some(json!([])), true),
        ("/worlds", None, false),
        ("/worldsVersion", Some(json!(2)), false),
        ("/worlds/0/name", Some(json!("The Hub")), false),
        ("/worlds/0/name", None, false),
        ("/worlds/0/files", None, true),
        ("/worlds/0/world", None, true),
        ("/worlds/0/world/0", Some(json!("/hub")), false),
        ("/worlds/0/world/0", Some(json!("../hub")), false),
        ("/worlds/0/note", Some(Value::Null), false),
        ("/worlds/0/path", Some(json!("hub")), false),
    ];
    check_cases(&schema::worlds(), &base, WorldRules::from_json, cases);
}
