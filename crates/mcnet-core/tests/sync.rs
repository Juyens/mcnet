//! `sync`, what `mcnet fetch` and `mcnet run` do: a fresh clone gets
//! everything, and a clone that pulled a change gets only that change.

mod common;

use std::cell::Cell;

use mcnet_core::jar::sha256;
use mcnet_core::ops::rules::{SyncRequest as RulesRequest, sync as sync_rules};
use mcnet_core::ops::sync::{SyncRequest, sync};
use mcnet_core::ops::world::{InstallRequest, UploadWorldRequest, install, upload_world};
use mcnet_core::ops::{Always, Answer, Confirm, Prompt};
use mcnet_core::report::{Code, Level, Report};
use mcnet_core::source::{Kind, MemoryStore, Store};

use common::{Fixture, hold_lock, items};

const FILES: &str = "servers/survival/files";
const HUB: &str = "servers/survival/files/world/dimensions/minecraft/hub";
const REGIONS: &str = "servers/survival/files/plugins/Regions/hub.yml";
const RECORD: &str = "servers/survival/files/.mcnet-installed.json";
const BACKUPS: &str = "servers/survival/files/.world-backups";

/// A clone of the network: what Git has, and nothing else.
fn clone(plugins: &[(&str, &[u8])]) -> Fixture {
    let fixture = Fixture::new();
    fixture.write(&format!("{FILES}/paper.jar"), "paper");
    pin(&fixture, plugins);
    fixture.write(
        "manifests/survival/server.rules.json",
        r#"{ "manifestVersion": 1, "rules": [{ "path": "world/**", "to": "ignore" }, { "path": "plugins/**", "to": "ignore" }] }"#,
    );
    fixture.write(
        "manifests/survival/world.rules.json",
        r#"{ "worldsVersion": 1, "worlds": [
            { "name": "hub", "world": ["dimensions/minecraft/hub"], "files": ["plugins/Regions/hub.yml"] }
        ] }"#,
    );
    let rules = RulesRequest {
        server: None,
        dry_run: false,
    };
    sync_rules(&fixture.network, &rules).unwrap();
    fixture
}

fn pin(fixture: &Fixture, plugins: &[(&str, &[u8])]) {
    let plugins: Vec<_> = plugins
        .iter()
        .map(|(file, bytes)| {
            let name = file.split('-').next().unwrap();
            fixture.write(
                &format!("manifests/survival/plugins/{name}.json"),
                r#"{ "manifestVersion": 1, "rules": [] }"#,
            );
            format!(
                r#"{{ "name": "{name}", "path": "plugins/{file}", "version": "1", "sha256": "{}" }}"#,
                sha256(bytes)
            )
        })
        .collect();
    fixture.write(
        "servers/survival/server.json",
        format!(
            r#"{{ "serverVersion": 1, "name": "survival", "runtime": [{{ "path": "paper.jar", "sha256": "{}" }}], "plugins": [{}] }}"#,
            sha256(b"paper"),
            plugins.join(", ")
        ),
    );
}

fn store(jars: &[&[u8]]) -> MemoryStore {
    let store = MemoryStore::new();
    for bytes in jars {
        store.put(Kind::Jar, &sha256(bytes), bytes).unwrap();
    }
    store
}

/// Another machine builds the hub and shares it; `fixture` pulls the commit.
fn share_hub(fixture: &Fixture, store: &MemoryStore, text: &str) {
    let other = clone(&[]);
    other.write(&format!("{HUB}/region/r.0.0.mca"), text);
    other.write(REGIONS, "regions");
    let request = UploadWorldRequest {
        world: "hub".parse().unwrap(),
        server: None,
        force: false,
        dry_run: false,
    };
    upload_world(&other.network, store, &request).unwrap();
    fixture.write(
        "servers/survival/worlds.json",
        other.read("servers/survival/worlds.json"),
    );
}

fn request() -> SyncRequest {
    SyncRequest {
        server: None,
        force: false,
        keep_changed: true,
        yes: false,
        dry_run: false,
    }
}

fn up(fixture: &Fixture, store: &MemoryStore, answer: Answer) -> Report {
    sync(&fixture.network, &[store], &request(), &Always(answer)).unwrap()
}

/// Nobody should be asked.
struct Never;

impl Confirm for Never {
    fn confirm(&self, prompt: &Prompt) -> Answer {
        panic!("asked: {prompt:?}");
    }
}

fn quiet(fixture: &Fixture, store: &MemoryStore) -> Report {
    let report = sync(&fixture.network, &[store], &request(), &Never).unwrap();
    assert!(report.ok(), "{:?}", report.items());
    report
}

fn hub(fixture: &Fixture) -> String {
    fixture.read(&format!("{HUB}/region/r.0.0.mca"))
}

#[test]
fn a_fresh_clone_gets_the_plugins_and_the_worlds() {
    let (fixture, store) = (clone(&[("A-1.jar", b"a1")]), store(&[b"a1"]));
    share_hub(&fixture, &store, "hub 1");
    let report = quiet(&fixture, &store);
    assert_eq!(items(&report, Level::Change, Code::Install).len(), 1);
    assert_eq!(fixture.read(&format!("{FILES}/plugins/A-1.jar")), "a1");
    assert_eq!(hub(&fixture), "hub 1");
    assert_eq!(fixture.read(REGIONS), "regions");
    assert!(!fixture.exists(BACKUPS));
    assert_eq!(quiet(&fixture, &store).items().len(), 0);
}

#[test]
fn files_a_plugin_wrote_first_do_not_hide_a_missing_world() {
    let (fixture, store) = (clone(&[]), store(&[]));
    share_hub(&fixture, &store, "hub 1");
    fixture.write(REGIONS, "empty");
    quiet(&fixture, &store);
    assert_eq!(hub(&fixture), "hub 1");
    assert_eq!(fixture.read(REGIONS), "regions");
}

#[test]
fn a_new_version_of_a_world_is_asked_about_once() {
    let (fixture, store) = (clone(&[]), store(&[]));
    share_hub(&fixture, &store, "hub 1");
    quiet(&fixture, &store);
    // Playing changes the files, and that alone asks nothing.
    fixture.write(&format!("{HUB}/region/r.0.0.mca"), "hub 1, played");
    assert_eq!(quiet(&fixture, &store).items().len(), 0);

    share_hub(&fixture, &store, "hub 2");
    // Without a terminal it stays, and the question waits.
    let report = up(&fixture, &store, Answer::CannotAsk);
    assert!(report.ok());
    assert_eq!(items(&report, Level::Warning, Code::FileOutdated).len(), 1);
    let report = up(&fixture, &store, Answer::No);
    assert_eq!(items(&report, Level::Warning, Code::FileOutdated).len(), 1);
    assert_eq!(hub(&fixture), "hub 1, played");
    assert_eq!(quiet(&fixture, &store).items().len(), 0);

    share_hub(&fixture, &store, "hub 3");
    let report = up(&fixture, &store, Answer::Yes);
    assert_eq!(hub(&fixture), "hub 3");
    let moved = items(&report, Level::Change, Code::Move);
    let backup = moved[0].path.clone().unwrap();
    assert!(backup.starts_with(&format!("{BACKUPS}/hub-")), "{backup}");
    assert_eq!(
        fixture.read(&format!(
            "{backup}/world/dimensions/minecraft/hub/region/r.0.0.mca"
        )),
        "hub 1, played"
    );
    assert_eq!(quiet(&fixture, &store).items().len(), 0);
}

#[test]
fn a_declined_world_can_still_be_installed_by_name() {
    let (fixture, store) = (clone(&[]), store(&[]));
    fixture.write(&format!("{HUB}/region/r.0.0.mca"), "mine");
    share_hub(&fixture, &store, "hub 1");
    up(&fixture, &store, Answer::No);
    let by_name = InstallRequest {
        world: "hub".parse().unwrap(),
        server: None,
        to: None,
        dry_run: false,
    };
    install(&fixture.network, &store, &by_name).unwrap();
    assert_eq!(hub(&fixture), "hub 1");
    assert_eq!(quiet(&fixture, &store).items().len(), 0);
}

#[test]
fn the_machine_that_shared_a_world_is_not_asked() {
    let (fixture, store) = (clone(&[]), store(&[]));
    share_hub(&fixture, &store, "hub 1");
    // Shared with an mcnet that kept no record: the same files are enough.
    fixture.write(&format!("{HUB}/region/r.0.0.mca"), "hub 1");
    fixture.write(REGIONS, "regions");
    assert_eq!(quiet(&fixture, &store).items().len(), 0);

    fixture.write(&format!("{HUB}/region/r.0.0.mca"), "hub 2");
    let request = UploadWorldRequest {
        world: "hub".parse().unwrap(),
        server: None,
        force: false,
        dry_run: false,
    };
    upload_world(&fixture.network, &store, &request).unwrap();
    fixture.write(&format!("{HUB}/region/r.0.0.mca"), "hub 2, played");
    assert_eq!(quiet(&fixture, &store).items().len(), 0);
}

#[test]
fn a_world_that_cannot_be_downloaded_is_an_error() {
    let (fixture, full) = (clone(&[]), store(&[]));
    share_hub(&fixture, &full, "hub 1");
    let report = up(&fixture, &store(&[]), Answer::Yes);
    assert!(!report.ok());
    assert!(!fixture.exists(HUB));
    // The next attempt tries again.
    quiet(&fixture, &full);
    assert_eq!(hub(&fixture), "hub 1");
}

#[test]
fn plugins_that_left_the_network_are_moved_away() {
    let store = store(&[b"a1", b"a2", b"b1"]);
    let fixture = clone(&[("A-1.jar", b"a1"), ("B-1.jar", b"b1")]);
    quiet(&fixture, &store);
    fixture.write(&format!("{FILES}/plugins/Mine-1.jar"), "by hand");
    // A pull updates A and removes B.
    pin(&fixture, &[("A-2.jar", b"a2")]);
    let report = quiet(&fixture, &store);
    assert_eq!(items(&report, Level::Change, Code::Move).len(), 2);
    for (path, here) in [
        ("A-1.jar", false),
        ("B-1.jar", false),
        (".old/A-1.jar", true),
        (".old/B-1.jar", true),
        ("A-2.jar", true),
        ("Mine-1.jar", true),
    ] {
        assert_eq!(
            fixture.exists(&format!("{FILES}/plugins/{path}")),
            here,
            "{path}"
        );
    }
    assert_eq!(quiet(&fixture, &store).items().len(), 0);
}

#[test]
fn a_jar_with_the_same_name_is_replaced_only_if_nobody_changed_it() {
    let store = store(&[b"one", b"two", b"three"]);
    let fixture = clone(&[("A-1.jar", b"one")]);
    let path = format!("{FILES}/plugins/A-1.jar");
    quiet(&fixture, &store);
    pin(&fixture, &[("A-1.jar", b"two")]);
    quiet(&fixture, &store);
    assert_eq!(fixture.read(&path), "two");

    fixture.write(&path, "my build");
    let report = up(&fixture, &store, Answer::Yes);
    assert_eq!(items(&report, Level::Error, Code::JarHashMismatch).len(), 1);
    assert_eq!(fixture.read(&path), "my build");
    // mcnet fetch does take the network's.
    let mut fetch = request();
    fetch.keep_changed = false;
    assert!(
        sync(&fixture.network, &[&store], &fetch, &Never)
            .unwrap()
            .ok()
    );
    assert_eq!(fixture.read(&path), "two");
}

#[test]
fn a_dry_run_changes_nothing_and_asks_nothing() {
    let (fixture, store) = (clone(&[("A-1.jar", b"a1")]), store(&[b"a1"]));
    share_hub(&fixture, &store, "hub 1");
    let mut dry = request();
    dry.dry_run = true;
    let report = sync(&fixture.network, &[&store], &dry, &Never).unwrap();
    assert_eq!(report.count(Level::Change), 2);
    assert!(!fixture.exists(HUB) && !fixture.exists(RECORD));
    assert!(!fixture.exists(&format!("{FILES}/plugins/A-1.jar")));

    quiet(&fixture, &store);
    let record = fixture.read(RECORD);
    share_hub(&fixture, &store, "hub 2");
    pin(&fixture, &[]);
    let report = sync(&fixture.network, &[&store], &dry, &Never).unwrap();
    assert_eq!(items(&report, Level::Change, Code::Move).len(), 1);
    assert_eq!(items(&report, Level::Warning, Code::FileOutdated).len(), 1);
    assert_eq!(hub(&fixture), "hub 1");
    assert_eq!(fixture.read(RECORD), record);
}

#[test]
fn a_running_server_keeps_its_world() {
    let (fixture, store) = (clone(&[]), store(&[]));
    share_hub(&fixture, &store, "hub 1");
    quiet(&fixture, &store);
    fixture.write(&format!("{FILES}/world/session.lock"), "lock");
    share_hub(&fixture, &store, "hub 2");
    let Some(_held) = hold_lock(&fixture.root().join(format!("{FILES}/world/session.lock"))) else {
        return;
    };
    let mut forced = request();
    let error = sync(&fixture.network, &[&store], &forced, &Never).unwrap_err();
    assert!(error.to_string().contains("is running"), "{error}");
    forced.force = true;
    let report = sync(&fixture.network, &[&store], &forced, &Never).unwrap();
    assert_eq!(report.count(Level::Warning), 1);
    assert_eq!(hub(&fixture), "hub 1");
}

#[test]
fn yes_replaces_without_asking() {
    let (fixture, store) = (clone(&[]), store(&[]));
    fixture.write(&format!("{HUB}/region/r.0.0.mca"), "mine");
    share_hub(&fixture, &store, "hub 1");
    let mut yes = request();
    yes.yes = true;
    assert!(
        sync(&fixture.network, &[&store], &yes, &Never)
            .unwrap()
            .ok()
    );
    assert_eq!(hub(&fixture), "hub 1");
}

#[test]
fn each_world_gets_its_own_question() {
    struct Count(Cell<usize>);
    impl Confirm for Count {
        fn confirm(&self, _: &Prompt) -> Answer {
            self.0.set(self.0.get() + 1);
            Answer::No
        }
    }
    let (fixture, store) = (clone(&[]), store(&[]));
    fixture.write(&format!("{HUB}/region/r.0.0.mca"), "mine");
    share_hub(&fixture, &store, "hub 1");
    let count = Count(Cell::new(0));
    sync(&fixture.network, &[&store], &request(), &count).unwrap();
    sync(&fixture.network, &[&store], &request(), &count).unwrap();
    assert_eq!(count.0.get(), 1);
}
