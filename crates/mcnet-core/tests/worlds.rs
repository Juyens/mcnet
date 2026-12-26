//! `upload world` and `world install` with a bucket in memory, and what the
//! bucket commands and `validate` say about worlds.

mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use mcnet_core::Error;
use mcnet_core::jar::sha256;
use mcnet_core::model::{Sha256, WorldName, Worlds};
use mcnet_core::ops::bucket::{PruneRequest, StatusRequest, UploadRequest, prune, status, upload};
use mcnet_core::ops::listing::{ListRequest, list};
use mcnet_core::ops::validate::{Places, ValidateRequest, validate};
use mcnet_core::ops::world::{BACKUPS, InstallRequest, UploadWorldRequest, install, upload_world};
use mcnet_core::ops::{Always, Answer};
use mcnet_core::report::{Code, Level, Report};
use mcnet_core::source::{Kind, MemoryStore, Store};

use common::{Fixture, hold_lock, items, write};

const RULES: &str = "manifests/survival/world.rules.json";
const RECORD: &str = "servers/survival/worlds.json";
const HUB: &str = "servers/survival/files/world/dimensions/minecraft/hub";
const REGIONS: &str = "servers/survival/files/plugins/Regions/worlds/hub/regions.yml";

/// A server with a hub that has its regions, a limbo and a survival world.
fn fixture() -> Fixture {
    let fixture = Fixture::new();
    server(&fixture, "survival");
    fixture.write(&format!("{HUB}/region/r.0.0.mca"), "hub 1");
    fixture.write(&format!("{HUB}/data/raids.dat"), "raids");
    fixture.write(REGIONS, "regions: {}\n");
    let world = "servers/survival/files/world";
    fixture.write(
        &format!("{world}/dimensions/minecraft/limbo/region/r.0.0.mca"),
        "limbo",
    );
    fixture.write(
        &format!("{world}/dimensions/minecraft/overworld/region/r.0.0.mca"),
        "survival",
    );
    fixture.write(&format!("{world}/session.lock"), "lock");
    fixture
}

fn server(fixture: &Fixture, name: &str) {
    fixture.write(
        &format!("servers/{name}/server.json"),
        format!(
            r#"{{ "serverVersion": 1, "name": "{name}", "runtime": [{{ "path": "paper.jar", "sha256": "{}" }}], "plugins": [] }}"#,
            sha256(b"paper")
        ),
    );
    fixture.write(&format!("servers/{name}/files/paper.jar"), "paper");
    fixture.write(
        &format!("manifests/{name}/server.rules.json"),
        r#"{ "manifestVersion": 1, "rules": [{ "path": "world/**", "to": "ignore" }] }"#,
    );
    fixture.write(
        &format!("manifests/{name}/world.rules.json"),
        r#"{ "worldsVersion": 1, "worlds": [
            { "name": "hub", "world": ["dimensions/minecraft/hub"], "files": ["plugins/Regions/worlds/hub/regions.yml"] },
            { "name": "limbo", "world": ["dimensions/minecraft/limbo"] }
        ] }"#,
    );
}

fn world(name: &str) -> WorldName {
    name.parse().unwrap()
}

fn request(name: &str) -> UploadWorldRequest {
    UploadWorldRequest {
        world: world(name),
        server: None,
        force: false,
        dry_run: false,
    }
}

fn send(fixture: &Fixture, store: &MemoryStore, name: &str) -> Report {
    upload_world(&fixture.network, store, &request(name)).unwrap()
}

fn recorded(fixture: &Fixture, name: &str) -> Option<Sha256> {
    let worlds = Worlds::load(&fixture.root().join(RECORD)).unwrap();
    worlds.worlds().get(&world(name)).cloned()
}

fn install_request(fixture: &Fixture, name: &str) -> InstallRequest {
    InstallRequest {
        world: world(name),
        server: None,
        to: Some(fixture.outside("production")),
        dry_run: false,
    }
}

/// Production, whose world folder has another name and an older hub.
fn production(fixture: &Fixture) -> PathBuf {
    let server = fixture.outside("production/survival");
    write(&server.join("server.properties"), "level-name=main\n");
    let hub = server.join("main/dimensions/minecraft/hub");
    write(&hub.join("region/r.0.0.mca"), "hub 0");
    write(&hub.join("region/r.9.9.mca"), "only in the old one");
    write(
        &server.join("main/dimensions/minecraft/overworld/region/r.0.0.mca"),
        "bases of the players",
    );
    write(&server.join("main/session.lock"), "lock");
    server
}

fn text(path: PathBuf) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn message(error: &Error) -> String {
    format!("{error} | {}", error.help().unwrap_or_default())
}

#[test]
fn upload_sends_only_the_declared_paths_and_records_the_hash() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    let report = send(&fixture, &store, "hub");
    assert_eq!(items(&report, Level::Change, Code::Upload).len(), 1);
    let hash = recorded(&fixture, "hub").unwrap();
    assert!(store.contains(Kind::World, &hash));
    assert_eq!(store.len(), 1);
    let zip = mcnet_core::source::Source::fetch_world(&store, &hash)
        .unwrap()
        .unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
    let names: Vec<_> = (0..archive.len())
        .map(|at| archive.by_index(at).unwrap().name().unwrap().into_owned())
        .collect();
    assert_eq!(
        names,
        [
            "files/plugins/Regions/worlds/hub/regions.yml",
            "world/dimensions/minecraft/hub/data/raids.dat",
            "world/dimensions/minecraft/hub/region/r.0.0.mca",
        ]
    );
}

#[test]
fn an_unchanged_world_is_uploaded_once() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    send(&fixture, &store, "hub");
    let first = recorded(&fixture, "hub");
    assert_eq!(send(&fixture, &store, "hub").count(Level::Change), 0);
    let mut again = request("hub");
    again.force = true;
    let report = upload_world(&fixture.network, &store, &again).unwrap();
    assert_eq!(items(&report, Level::Change, Code::Upload).len(), 1);
    assert_eq!(recorded(&fixture, "hub"), first);

    fixture.write(&format!("{HUB}/region/r.0.0.mca"), "hub 2");
    send(&fixture, &store, "limbo");
    send(&fixture, &store, "hub");
    assert_ne!(recorded(&fixture, "hub"), first);
    assert!(recorded(&fixture, "limbo").is_some());
    assert_eq!(store.len(), 3);
}

#[test]
fn a_dry_or_failed_upload_records_nothing() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    let mut dry = request("hub");
    dry.dry_run = true;
    let report = upload_world(&fixture.network, &store, &dry).unwrap();
    assert_eq!(report.count(Level::Change), 2);
    assert!(store.is_empty() && !fixture.exists(RECORD));
    store.fail_with("no network");
    assert!(upload_world(&fixture.network, &store, &request("hub")).is_err());
    assert!(!fixture.exists(RECORD));
}

#[test]
fn a_running_server_is_not_uploaded() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    let lock = fixture
        .root()
        .join("servers/survival/files/world/session.lock");
    let Some(_held) = hold_lock(&lock) else {
        return;
    };
    let error = upload_world(&fixture.network, &store, &request("hub")).unwrap_err();
    assert!(message(&error).contains("is running"), "{error}");
    assert!(store.is_empty());
}

#[test]
fn a_world_must_be_declared_and_exist() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    let fails = |name: &str| {
        let error = upload_world(&fixture.network, &store, &request(name)).unwrap_err();
        message(&error)
    };
    let error = fails("overworld");
    assert!(error.contains("no world overworld is declared"), "{error}");
    assert!(error.contains("hub, limbo"), "{error}");

    std::fs::remove_file(fixture.root().join(REGIONS)).unwrap();
    let error = fails("hub");
    assert!(error.contains("has nothing in"), "{error}");
    assert!(error.contains("regions.yml"), "{error}");

    // Nothing goes up as an empty world either.
    fixture.write(
        "servers/survival/files/server.properties",
        "level-name=other\n",
    );
    assert!(fails("limbo").contains("files/other/dimensions"));
    assert!(store.is_empty());
}

#[test]
fn a_file_that_a_deploy_writes_cannot_be_part_of_a_world() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    fixture.write(
        "manifests/survival/server.rules.json",
        r#"{ "manifestVersion": 1, "rules": [
            { "path": "plugins/Regions/**", "to": "git" },
            { "path": "world/**", "to": "ignore" }
        ] }"#,
    );
    let error = upload_world(&fixture.network, &store, &request("hub")).unwrap_err();
    assert!(message(&error).contains("already goes to git"), "{error}");
}

#[test]
fn two_servers_with_the_same_world_need_a_name() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    server(&fixture, "creative");
    fixture.write(
        "servers/creative/files/world/dimensions/minecraft/limbo/a",
        "creative",
    );
    let mut limbo = request("limbo");
    let error = upload_world(&fixture.network, &store, &limbo).unwrap_err();
    assert!(message(&error).contains("creative, survival"), "{error}");
    limbo.server = Some("creative".parse().unwrap());
    upload_world(&fixture.network, &store, &limbo).unwrap();
    assert!(fixture.exists("servers/creative/worlds.json"));
    assert!(!fixture.exists(RECORD));
}

#[test]
fn install_replaces_the_world_whole_and_keeps_the_previous_one() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    send(&fixture, &store, "hub");
    let server = production(&fixture);
    let report = install(&fixture.network, &store, &install_request(&fixture, "hub")).unwrap();
    assert_eq!(items(&report, Level::Change, Code::Install).len(), 1);

    let hub = server.join("main/dimensions/minecraft/hub");
    assert_eq!(text(hub.join("region/r.0.0.mca")), "hub 1");
    // A chunk of the old hub would stand in the middle of the new one.
    assert!(!hub.join("region/r.9.9.mca").exists());
    assert_eq!(
        text(server.join("plugins/Regions/worlds/hub/regions.yml")),
        "regions: {}\n"
    );
    assert_eq!(
        text(server.join("main/dimensions/minecraft/overworld/region/r.0.0.mca")),
        "bases of the players"
    );
    let moved = items(&report, Level::Change, Code::Move);
    let backup = moved[0].path.clone().unwrap();
    assert!(backup.starts_with(&format!("{BACKUPS}/survival/hub-")));
    let backup = fixture.outside("production").join(backup);
    assert_eq!(
        text(backup.join("main/dimensions/minecraft/hub/region/r.9.9.mca")),
        "only in the old one"
    );
    let left: Vec<_> = std::fs::read_dir(&server)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with(".mcnet"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_world_that_was_not_there_needs_no_backup() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    send(&fixture, &store, "limbo");
    let server = production(&fixture);
    let report = install(
        &fixture.network,
        &store,
        &install_request(&fixture, "limbo"),
    )
    .unwrap();
    assert_eq!(items(&report, Level::Change, Code::Move).len(), 0);
    assert!(!fixture.outside("production").join(BACKUPS).exists());
    let limbo = server.join("main/dimensions/minecraft/limbo/region/r.0.0.mca");
    assert_eq!(text(limbo), "limbo");
}

#[test]
fn install_changes_nothing_when_something_is_wrong() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    let server = production(&fixture);
    let hub = server.join("main/dimensions/minecraft/hub/region/r.0.0.mca");
    let fails = |store: &MemoryStore| {
        let request = install_request(&fixture, "hub");
        let error = install(&fixture.network, store, &request).unwrap_err();
        assert_eq!(text(hub.clone()), "hub 0");
        assert!(!fixture.outside("production").join(BACKUPS).exists());
        message(&error)
    };
    assert!(fails(&store).contains("never uploaded"));
    send(&fixture, &store, "hub");
    assert!(fails(&MemoryStore::new()).contains("does not have it"));

    let hash = recorded(&fixture, "hub").unwrap();
    let damaged = MemoryStore::new();
    damaged.insert_at(Kind::World, hash, b"other", std::time::SystemTime::now());
    assert!(fails(&damaged).contains("do not match"));

    // Declared after the upload, so the zip has nothing for it.
    let rules = fixture.read(RULES);
    fixture.write(
        RULES,
        rules.replace(
            r#""files": ["#,
            r#""files": ["plugins/Holograms/hub.yml", "#,
        ),
    );
    assert!(fails(&store).contains("has nothing in files/plugins/Holograms"));
    fixture.write(RULES, rules);

    if let Some(_held) = hold_lock(&server.join("main/session.lock")) {
        assert!(fails(&store).contains("is running"));
    }
}

#[test]
fn a_dry_install_checks_the_zip_while_the_server_runs() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    send(&fixture, &store, "hub");
    let server = production(&fixture);
    let _held = hold_lock(&server.join("main/session.lock"));
    let mut dry = install_request(&fixture, "hub");
    dry.dry_run = true;
    let report = install(&fixture.network, &store, &dry).unwrap();
    assert_eq!(items(&report, Level::Change, Code::Install).len(), 1);
    assert_eq!(
        text(server.join("main/dimensions/minecraft/hub/region/r.0.0.mca")),
        "hub 0"
    );
    let empty = MemoryStore::new();
    assert!(install(&fixture.network, &empty, &dry).is_err());
}

#[test]
fn prune_deletes_only_the_worlds_no_server_uses() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    upload(
        &fixture.network,
        &store,
        &UploadRequest {
            server: None,
            force: false,
            skip: false,
            all_jars: false,
            files: true,
            dry_run: false,
        },
    )
    .unwrap();
    send(&fixture, &store, "hub");
    let old = recorded(&fixture, "hub").unwrap();
    fixture.write(&format!("{HUB}/region/r.0.0.mca"), "hub 2");
    send(&fixture, &store, "hub");
    let new = recorded(&fixture, "hub").unwrap();
    let (_, listing) = list(&fixture.network, &store, &ListRequest::default()).unwrap();
    assert_eq!(listing.worlds.len(), 1);
    assert_eq!(listing.worlds[0].path, "hub");
    assert_eq!(listing.unused.unwrap().len(), 1);

    let request = PruneRequest {
        min_age: Duration::ZERO,
        yes: true,
        dry_run: false,
    };
    prune(&fixture.network, &store, &request, &Always(Answer::No)).unwrap();
    assert!(store.contains(Kind::World, &new) && !store.contains(Kind::World, &old));
    assert!(store.contains(Kind::Jar, &sha256(b"paper")));

    let bucket = StatusRequest {
        bucket: "b".to_owned(),
        endpoint: "e".to_owned(),
        prefix: None,
        dry_run: true,
    };
    let (_, found) = status(&fixture.network, &store, &bucket).unwrap();
    assert_eq!((found.unused, found.missing), (Some(0), Some(0)));
    store.delete(Kind::World, &new).unwrap();
    let (report, found) = status(&fixture.network, &store, &bucket).unwrap();
    assert_eq!(found.missing, Some(1));
    assert_eq!(items(&report, Level::Error, Code::FileNotInBucket).len(), 1);
}

#[test]
fn validate_says_which_worlds_were_never_uploaded() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    let check = || {
        let request = ValidateRequest {
            server: None,
            topics: BTreeSet::new(),
        };
        validate(&fixture.network, &request, Places::default()).unwrap()
    };
    send(&fixture, &store, "hub");
    let report = check();
    let pending = items(&report, Level::Warning, Code::NotUploaded);
    assert_eq!(pending.len(), 1);
    assert!(pending[0].message.as_ref().unwrap().contains("limbo"));

    fixture.write(RULES, r#"{ "worldsVersion": 1 }"#);
    let report = check();
    let invalid = items(&report, Level::Error, Code::InvalidFile);
    assert_eq!(invalid[0].path.as_deref(), Some(RULES));
}

#[test]
fn a_world_no_longer_declared_leaves_the_record() {
    let (fixture, store) = (fixture(), MemoryStore::new());
    send(&fixture, &store, "hub");
    send(&fixture, &store, "limbo");
    fixture.write(
        RULES,
        r#"{ "worldsVersion": 1, "worlds": [{ "name": "limbo", "world": ["dimensions/minecraft/limbo"] }] }"#,
    );
    send(&fixture, &store, "limbo");
    assert!(recorded(&fixture, "hub").is_none());
    assert!(recorded(&fixture, "limbo").is_some());
}
