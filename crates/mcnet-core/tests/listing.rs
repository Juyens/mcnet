//! `bucket list` with a bucket in memory.

mod common;

use std::collections::BTreeMap;

use mcnet_core::jar::sha256;
use mcnet_core::ops::listing::{Group, ListRequest, Listing, list, stored_size};
use mcnet_core::source::{Kind, MemoryStore, Store};

use common::Fixture;

const RULES: &str = r#"{ "manifestVersion": 1, "rules": [
  { "path": "models/**", "to": "bucket" },
  { "path": "pack.zip", "to": "bucket" }
] }"#;

/// Writes a server that pins `jars` and records `files`, by path and bytes.
fn server(fixture: &Fixture, name: &str, jars: &[(&str, &str)], files: &[(&str, &str)]) {
    let pins: Vec<_> = jars
        .iter()
        .map(|(path, bytes)| {
            let hash = sha256(bytes.as_bytes());
            format!(r#"{{ "path": "{path}", "sha256": "{hash}" }}"#)
        })
        .collect();
    fixture.write(
        &format!("servers/{name}/server.json"),
        format!(
            r#"{{ "serverVersion": 1, "name": "{name}", "runtime": [{}], "plugins": [] }}"#,
            pins.join(", ")
        ),
    );
    fixture.write(&format!("manifests/{name}/server.rules.json"), RULES);
    let files: BTreeMap<_, _> = files
        .iter()
        .map(|(path, bytes)| (path, sha256(bytes.as_bytes()).to_string()))
        .collect();
    let record = serde_json::json!({ "bucketVersion": 1, "files": files });
    fixture.write(&format!("servers/{name}/bucket.json"), record.to_string());
}

fn store(jars: &[&str], files: &[&str]) -> MemoryStore {
    let store = MemoryStore::new();
    for (kind, objects) in [(Kind::Jar, jars), (Kind::File, files)] {
        for bytes in objects {
            let bytes = bytes.as_bytes();
            store.put(kind, &sha256(bytes), bytes).unwrap();
        }
    }
    store
}

/// Two servers with the same Paper, and a store that lacks `gone.jar`.
fn network() -> (Fixture, MemoryStore) {
    let fixture = Fixture::new();
    server(
        &fixture,
        "hub",
        &[("paper.jar", "paper jar")],
        &[("models/hub.bbmodel", "hub!")],
    );
    server(
        &fixture,
        "survival",
        &[("paper.jar", "paper jar"), ("gone.jar", "gone")],
        &[
            ("models/mobs/demon.bbmodel", "demon 1"),
            ("models/mobs/copy.bbmodel", "demon 1"),
            ("models/steve.bbmodel", "steve"),
            ("pack.zip", "a big pack"),
        ],
    );
    let store = store(
        &["paper jar", "old jar"],
        &["hub!", "demon 1", "steve", "a big pack", "old"],
    );
    (fixture, store)
}

fn listing(server: Option<&str>, path: Option<&str>) -> Listing {
    let (fixture, store) = network();
    let request = ListRequest {
        server: server.map(|name| name.parse().unwrap()),
        path: path.map(str::to_owned),
    };
    list(&fixture.network, &store, &request).unwrap().1
}

fn lines(groups: &[Group]) -> Vec<(&str, usize, u64)> {
    groups
        .iter()
        .map(|group| (group.name.as_str(), group.count, group.size))
        .collect()
}

#[test]
fn everything_has_the_name_the_network_gives_it() {
    let listing = listing(None, None);
    // The jar both servers pin is one entry; the one not uploaded is none.
    assert_eq!(listing.jars.len(), 1);
    assert_eq!(listing.jars[0].path, "paper.jar");
    assert_eq!(listing.jars[0].servers.len(), 2);
    // Two equal models are stored once, so they count once in the size.
    assert_eq!(
        lines(&listing.by_rule()),
        [("models/**", 4, 16), ("pack.zip", 1, 10)]
    );
    assert_eq!(stored_size(&listing.files), 26);
    let unused = listing.unused.unwrap();
    assert_eq!(
        unused.iter().map(|object| object.size).collect::<Vec<_>>(),
        [7, 3]
    );
    assert_eq!(unused[0].key, Kind::Jar.key(&sha256(b"old jar")));
}

#[test]
fn a_folder_opens_one_level() {
    let models = [("mobs/", 2, 7), ("steve.bbmodel", 1, 5)];
    for path in [
        "models",
        "models/",
        "./models/**",
        ".\\models",
        "servers/survival/files/models",
        "servers\\survival\\files\\models\\",
    ] {
        let listing = listing(Some("survival"), Some(path));
        assert_eq!(listing.path.as_deref(), Some("models"), "{path}");
        assert_eq!(lines(&listing.by_folder()), models, "{path}");
        assert!(listing.unused.is_none());
    }
    // The prefix says which server it is.
    let hub = listing(None, Some("servers/hub/files/models"));
    assert_eq!(lines(&hub.by_folder()), [("hub.bbmodel", 1, 4)]);
    let file = listing(None, Some("models/steve.bbmodel"));
    assert_eq!(lines(&file.by_folder()), [("models/steve.bbmodel", 1, 5)]);
}

#[test]
fn one_server_leaves_out_the_others() {
    let listing = listing(Some("hub"), None);
    assert_eq!(listing.jars.len(), 1);
    assert_eq!(listing.jars[0].servers.len(), 1);
    assert_eq!(lines(&listing.by_rule()), [("models/**", 1, 4)]);
    // Unused by one server does not mean unused.
    assert!(listing.unused.is_none());
}

#[test]
fn a_folder_with_nothing_is_an_error() {
    let (fixture, store) = network();
    // `model` is not a folder: only the start of the name of one.
    for path in ["model", "plugins", "../x"] {
        let request = ListRequest {
            server: None,
            path: Some(path.to_owned()),
        };
        assert!(list(&fixture.network, &store, &request).is_err(), "{path}");
    }
}

#[test]
fn a_file_whose_rule_is_gone_is_still_in_use() {
    let (fixture, store) = network();
    fixture.write(
        "manifests/hub/server.rules.json",
        r#"{ "manifestVersion": 1, "rules": [] }"#,
    );
    let request = ListRequest::default();
    let (report, listing) = list(&fixture.network, &store, &request).unwrap();
    assert!(report.ok());
    let groups = listing.by_rule();
    assert!(groups.iter().any(|group| group.name == "no bucket rule"));
    assert_eq!(listing.unused.unwrap().len(), 2);
    assert_eq!(report.data()["files"].as_array().unwrap().len(), 5);
}
