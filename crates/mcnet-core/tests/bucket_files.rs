//! The files of `bucket` rules, shared between two machines through a bucket
//! in memory and a `bucket.json` that Git would carry.

mod common;

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use mcnet_core::env::Values;
use mcnet_core::jar::sha256;
use mcnet_core::model::{Pin, Sha256};
use mcnet_core::ops::bucket::{FetchRequest, PruneRequest, UploadRequest, fetch, prune, upload};
use mcnet_core::ops::deploy::{Checkout, DeployRequest, deploy};
use mcnet_core::ops::run::{RunRequest, run};
use mcnet_core::ops::validate::{Places, ValidateRequest, validate};
use mcnet_core::ops::{Always, Answer, plugin, rules, server};
use mcnet_core::report::{Code, Level, Report};
use mcnet_core::resolve::{JarSource, Resolvers};
use mcnet_core::source::{Kind, MemoryStore, Object, Source, SourceError, Store};

use common::{Fixture, items, plugin_jar, write};

const RECORD: &str = "servers/survival/bucket.json";
const DEMON: &str = "servers/survival/files/plugins/Models/models/demon knight.bbmodel";
const STEVE: &str = "servers/survival/files/plugins/Models/models/steve.bbmodel";
const RULES: &str = r#"{ "manifestVersion": 1, "rules": [
  { "path": "plugins/Models/config.yml", "to": "git" },
  { "path": "plugins/Models/models/**", "to": "bucket" },
  { "path": "plugins/Models/**", "to": "ignore" }
] }"#;

/// A machine with the network cloned: the plugin and its rules, no models.
fn machine() -> Fixture {
    let fixture = Fixture::new();
    let jar = plugin_jar("Models", "1");
    fixture.write(
        "servers/survival/server.json",
        format!(
            r#"{{ "serverVersion": 1, "name": "survival", "runtime": [], "plugins": [{{ "name": "Models", "path": "plugins/Models.jar", "version": "1", "sha256": "{}" }}] }}"#,
            sha256(&jar)
        ),
    );
    fixture.write("servers/survival/files/plugins/Models.jar", jar);
    fixture.write("servers/survival/files/plugins/Models/config.yml", "a: 1\n");
    fixture.write("servers/survival/files/plugins/Models/cache.db", "cache");
    fixture.write(
        "manifests/survival/server.rules.json",
        r#"{ "manifestVersion": 1, "rules": [] }"#,
    );
    fixture.write("manifests/survival/plugins/Models.json", RULES);
    rules::sync(
        &fixture.network,
        &rules::SyncRequest {
            server: None,
            dry_run: false,
        },
    )
    .unwrap();
    fixture
}

/// `machine`, with two models.
fn author() -> Fixture {
    let fixture = machine();
    fixture.write(DEMON, "demon 1");
    fixture.write(STEVE, "steve 1");
    fixture
}

fn send(fixture: &Fixture, store: &MemoryStore) -> Report {
    upload(&fixture.network, store, &upload_request()).unwrap()
}

fn upload_request() -> UploadRequest {
    UploadRequest {
        server: None,
        force: false,
        skip: false,
        all_jars: false,
        files: true,
        dry_run: false,
    }
}

fn get(fixture: &Fixture, store: &MemoryStore) -> Report {
    fetch(&fixture.network, &[store], &fetch_request()).unwrap()
}

fn fetch_request() -> FetchRequest {
    FetchRequest {
        server: None,
        force: false,
        dry_run: false,
    }
}

/// What a commit, a push and a pull do with `bucket.json`.
fn pull(from: &Fixture, to: &Fixture) {
    to.write(RECORD, from.read(RECORD));
}

/// Two machines that have the same models.
fn shared() -> (Fixture, Fixture, MemoryStore) {
    let (author, other, store) = (author(), machine(), MemoryStore::new());
    assert!(send(&author, &store).ok());
    pull(&author, &other);
    assert!(get(&other, &store).ok());
    (author, other, store)
}

fn remove(fixture: &Fixture, rel: &str) {
    std::fs::remove_file(fixture.root().join(rel)).unwrap();
}

fn codes(report: &Report, level: Level) -> Vec<&'static str> {
    report
        .items()
        .iter()
        .filter(|item| item.level == level)
        .map(|item| item.code.as_str())
        .collect()
}

#[test]
fn an_upload_of_only_jars_leaves_the_files() {
    let (author, store) = (author(), MemoryStore::new());
    let mut request = upload_request();
    request.files = false;
    let report = upload(&author.network, &store, &request).unwrap();
    assert_eq!(codes(&report, Level::Change), ["upload"]);
    assert_eq!(store.list(Kind::File).unwrap().len(), 0);
    assert!(!author.exists(RECORD));
}

#[test]
fn uploaded_files_reach_another_machine() {
    let (author, other, store) = (author(), machine(), MemoryStore::new());
    let report = send(&author, &store);
    assert_eq!(
        codes(&report, Level::Change),
        ["upload", "upload", "upload", "create"]
    );
    assert!(store.contains(Kind::File, &sha256(b"demon 1")));
    assert!(!store.contains(Kind::Jar, &sha256(b"demon 1")));
    // Only the files of the bucket rule: neither the config nor the cache.
    assert_eq!(
        author.read(RECORD),
        format!(
            "{{\n  \"bucketVersion\": 1,\n  \"files\": {{\n    \"plugins/Models/models/demon knight.bbmodel\": \"{}\",\n    \"plugins/Models/models/steve.bbmodel\": \"{}\"\n  }}\n}}\n",
            sha256(b"demon 1"),
            sha256(b"steve 1")
        )
    );
    assert_eq!(codes(&send(&author, &store), Level::Change).len(), 0);

    pull(&author, &other);
    let report = get(&other, &store);
    assert_eq!(codes(&report, Level::Change), ["fetch", "fetch"]);
    assert_eq!(other.read(DEMON), "demon 1");
    assert_eq!(get(&other, &store).items().len(), 0);
}

#[test]
fn the_files_stay_out_of_git() {
    let (author, _, _) = shared();
    let text = author.read("servers/survival/files/.gitignore");
    assert!(
        text.contains(
            "
/plugins/Models/models/**
"
        ),
        "{text}"
    );
    assert!(text.contains("\n.mcnet-synced.json\n"), "{text}");
}

#[test]
fn a_change_replaces_the_file_only_where_nobody_changed_it() {
    let (author, other, store) = shared();
    author.write(DEMON, "demon 2");
    other.write(STEVE, "steve of other");
    assert_eq!(
        codes(&send(&author, &store), Level::Change),
        ["upload", "update"]
    );

    // Before the pull, the other machine has nothing to fetch.
    let report = get(&other, &store);
    assert_eq!(codes(&report, Level::Warning), ["not-uploaded"]);
    pull(&author, &other);
    let report = get(&other, &store);
    assert_eq!(codes(&report, Level::Change), ["fetch"]);
    assert_eq!(codes(&report, Level::Warning), ["not-uploaded"]);
    assert_eq!(other.read(DEMON), "demon 2");
    assert_eq!(other.read(STEVE), "steve of other");
}

#[test]
fn an_old_file_does_not_replace_a_newer_one() {
    let (author, other, store) = shared();
    author.write(DEMON, "demon 2");
    send(&author, &store);
    pull(&author, &other);
    let record = other.read(RECORD);

    let report = send(&other, &store);
    assert_eq!(codes(&report, Level::Error), ["file-outdated"]);
    assert_eq!(other.read(RECORD), record);
    // Skipping uploads the rest and leaves the newer hash alone.
    other.write(STEVE, "steve 2");
    let mut request = upload_request();
    request.skip = true;
    let report = upload(&other.network, &store, &request).unwrap();
    assert!(report.ok());
    let record = other.read(RECORD);
    assert!(record.contains(sha256(b"demon 2").as_str()), "{record}");
    assert!(record.contains(sha256(b"steve 2").as_str()), "{record}");
}

#[test]
fn a_file_changed_on_both_sides_waits_for_a_choice() {
    let (author, other, store) = shared();
    author.write(DEMON, "demon of author");
    send(&author, &store);
    other.write(DEMON, "demon of other");
    pull(&author, &other);

    assert_eq!(
        codes(&get(&other, &store), Level::Warning),
        ["file-conflict"]
    );
    assert_eq!(other.read(DEMON), "demon of other");
    assert_eq!(
        codes(&send(&other, &store), Level::Error),
        ["file-conflict"]
    );

    // Deleting it takes the network's.
    remove(&other, DEMON);
    assert!(get(&other, &store).ok());
    assert_eq!(other.read(DEMON), "demon of author");

    // --force keeps this machine's.
    other.write(DEMON, "demon of other");
    author.write(DEMON, "demon 3");
    send(&author, &store);
    pull(&author, &other);
    let mut request = upload_request();
    request.force = true;
    assert!(upload(&other.network, &store, &request).unwrap().ok());
    let record = other.read(RECORD);
    assert!(
        record.contains(sha256(b"demon of other").as_str()),
        "{record}"
    );
}

#[test]
fn a_deleted_file_leaves_the_network_and_then_the_bucket() {
    let (author, other, store) = shared();
    remove(&author, STEVE);
    let report = send(&author, &store);
    assert_eq!(codes(&report, Level::Change), ["unpin", "update"]);
    assert!(!author.read(RECORD).contains("steve"));

    pull(&author, &other);
    let report = get(&other, &store);
    assert_eq!(codes(&report, Level::Warning), ["file-outdated"]);
    assert_eq!(other.read(STEVE), "steve 1");
    // It does not come back by accident.
    assert_eq!(
        codes(&send(&other, &store), Level::Error),
        ["file-outdated"]
    );
}

#[test]
fn prune_keeps_the_recorded_files() {
    let (author, _, store) = shared();
    let old = SystemTime::now() - Duration::from_hours(72);
    store.insert_at(Kind::File, sha256(b"demon 0"), b"demon 0", old);
    store.insert_at(Kind::File, sha256(b"demon 1"), b"demon 1", old);
    // The same bytes as a jar nobody pins are another object.
    store.insert_at(Kind::Jar, sha256(b"demon 1"), b"demon 1", old);
    let jar = plugin_jar("Models", "1");
    store.put(Kind::Jar, &sha256(&jar), &jar).unwrap();
    let request = PruneRequest {
        min_age: Duration::from_hours(24),
        yes: false,
        dry_run: false,
    };
    let report = prune(&author.network, &store, &request, &Always(Answer::Yes)).unwrap();
    assert_eq!(codes(&report, Level::Change), ["delete", "delete"]);
    assert!(!store.contains(Kind::File, &sha256(b"demon 0")));
    assert!(!store.contains(Kind::Jar, &sha256(b"demon 1")));
    assert!(store.contains(Kind::File, &sha256(b"demon 1")));
    assert!(store.contains(Kind::File, &sha256(b"steve 1")));
}

/// A bucket that refuses one object.
struct Refuses(MemoryStore, Sha256);

impl Source for Refuses {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn fetch(&self, pin: &Pin) -> Result<Option<Vec<u8>>, SourceError> {
        self.0.fetch(pin)
    }
}

impl Store for Refuses {
    fn put(&self, kind: Kind, sha256: &Sha256, bytes: &[u8]) -> Result<(), SourceError> {
        if *sha256 == self.1 {
            return Err(SourceError::new("refused"));
        }
        self.0.put(kind, sha256, bytes)
    }

    fn delete(&self, kind: Kind, sha256: &Sha256) -> Result<(), SourceError> {
        self.0.delete(kind, sha256)
    }

    fn list(&self, kind: Kind) -> Result<Vec<Object>, SourceError> {
        self.0.list(kind)
    }
}

#[test]
fn an_upload_that_stops_halfway_reports_what_it_sent() {
    let author = author();
    let store = Refuses(MemoryStore::new(), sha256(b"steve 1"));
    let report = upload(&author.network, &store, &upload_request()).unwrap();
    let errors = items(&report, Level::Error, Code::Failed);
    assert_eq!(errors.len(), 1);
    // The jar, and the other model unless the refusal came first.
    let sent = report.count(Level::Change);
    assert!((1..=2).contains(&sent), "{sent}");
    assert_eq!(store.0.len(), sent);
    assert!(!author.root().join(RECORD).exists());

    // The next upload sends only what is left, and records everything.
    let report = send(&author, &store.0);
    assert!(report.ok());
    assert_eq!(store.0.len(), 3);
    assert!(author.root().join(RECORD).exists());
}

#[test]
fn many_files_arrive_each_with_its_own_bytes() {
    let (author, other, store) = (author(), machine(), MemoryStore::new());
    let models = "servers/survival/files/plugins/Models/models";
    for number in 0..200 {
        // Every other one repeats the bytes of the one before.
        let bytes = format!("model {}", number / 2);
        author.write(&format!("{models}/{number:03}.bbmodel"), bytes);
    }
    let report = send(&author, &store);
    assert!(report.ok());
    // The jar, the two models of `author` and the hundred different ones.
    assert_eq!(store.len(), 103);
    let sent: Vec<_> = report
        .items()
        .iter()
        .filter(|item| item.code == Code::Upload)
        .filter_map(|item| item.path.clone())
        .filter(|path| path.starts_with(models))
        .collect();
    assert!(sent.is_sorted(), "{sent:?}");

    pull(&author, &other);
    assert!(get(&other, &store).ok());
    for number in 0..200 {
        let rel = format!("{models}/{number:03}.bbmodel");
        assert_eq!(other.read(&rel), format!("model {}", number / 2));
    }
}

#[test]
fn a_failed_or_dry_upload_records_nothing() {
    let fixture = author();
    let store = MemoryStore::new();
    let mut request = upload_request();
    request.dry_run = true;
    let report = upload(&fixture.network, &store, &request).unwrap();
    assert_eq!(
        codes(&report, Level::Change),
        ["upload", "upload", "upload", "create"]
    );
    assert!(store.is_empty());
    assert!(!fixture.exists(RECORD));

    store.fail_with("no network");
    assert!(upload(&fixture.network, &store, &upload_request()).is_err());
    assert!(!fixture.exists(RECORD));
    assert!(!fixture.exists("servers/survival/files/.mcnet-synced.json"));
}

#[test]
fn fetch_writes_nothing_when_a_file_is_missing() {
    let (author, other, store) = (author(), machine(), MemoryStore::new());
    send(&author, &store);
    store.delete(Kind::File, &sha256(b"steve 1")).unwrap();
    pull(&author, &other);
    let report = get(&other, &store);
    let missing = items(&report, Level::Error, Code::FileMissing);
    assert_eq!(missing[0].path.as_deref(), Some(STEVE));
    assert_eq!(codes(&report, Level::Change).len(), 0);
    assert!(!other.exists(DEMON));

    // Bytes that do not match the hash are never written.
    store.insert_at(
        Kind::File,
        sha256(b"steve 1"),
        b"something else",
        SystemTime::now(),
    );
    assert!(!get(&other, &store).ok());
    assert!(!other.exists(STEVE));
}

#[test]
fn a_rule_that_stops_sending_files_to_the_bucket_drops_them() {
    let (author, _, store) = shared();
    author.write(
        "manifests/survival/plugins/Models.json",
        RULES.replace("models/**", "models/d*"),
    );
    let report = send(&author, &store);
    assert_eq!(codes(&report, Level::Change), ["unpin", "update"]);
    let record = author.read(RECORD);
    assert!(record.contains("demon") && !record.contains("steve"));
}

#[test]
fn unreadable_rules_never_empty_the_record() {
    let (author, _, store) = shared();
    let record = author.read(RECORD);
    author.write("manifests/survival/plugins/Models.json", "{");
    assert!(upload(&author.network, &store, &upload_request()).is_err());
    assert_eq!(author.read(RECORD), record);
}

fn check(fixture: &Fixture) -> Report {
    let request = ValidateRequest {
        server: None,
        topics: BTreeSet::new(),
    };
    validate(&fixture.network, &request, Places::default()).unwrap()
}

#[test]
fn validate_tells_what_to_do_with_each_file() {
    let (author, other, store) = shared();
    let count = |fixture: &Fixture, level, code| items(&check(fixture), level, code).len();
    for code in [
        Code::NotUploaded,
        Code::FileOutdated,
        Code::FileConflict,
        Code::FileMissing,
        Code::InvalidFile,
    ] {
        assert_eq!(count(&author, Level::Warning, code), 0, "{code:?}");
    }
    author.write(DEMON, "demon 2");
    assert_eq!(count(&author, Level::Warning, Code::NotUploaded), 1);
    send(&author, &store);
    assert_eq!(count(&author, Level::Warning, Code::NotUploaded), 0);
    pull(&author, &other);
    assert_eq!(count(&other, Level::Warning, Code::FileOutdated), 1);
    other.write(DEMON, "demon of other");
    assert_eq!(count(&other, Level::Warning, Code::FileConflict), 1);
    remove(&other, DEMON);
    assert_eq!(count(&other, Level::Info, Code::FileMissing), 1);

    author.write(RECORD, r#"{ "bucketVersion": 1 }"#);
    assert_eq!(count(&author, Level::Error, Code::InvalidFile), 1);
}

fn run_server(fixture: &Fixture, allow_missing: bool) -> Report {
    let request = RunRequest {
        server: "survival".parse().unwrap(),
        command: "./start.sh".to_owned(),
        allow_missing,
        force: false,
        dry_run: true,
        environment: Values::new(),
    };
    run(&fixture.network, &request, |_| Ok(0)).unwrap().report
}

#[test]
fn run_needs_the_files_and_accepts_changed_ones() {
    let (author, other, store) = (author(), machine(), MemoryStore::new());
    send(&author, &store);
    pull(&author, &other);
    let report = run_server(&other, false);
    assert_eq!(items(&report, Level::Error, Code::FileMissing).len(), 2);
    assert!(run_server(&other, true).ok());
    get(&other, &store);
    assert!(run_server(&other, false).ok());
    // Trying a change is what running it here is for.
    other.write(DEMON, "demon of other");
    assert!(run_server(&other, false).ok());
    author.write(STEVE, "steve 2");
    send(&author, &store);
    pull(&author, &other);
    let report = run_server(&other, false);
    assert_eq!(items(&report, Level::Error, Code::FileOutdated).len(), 1);
}

fn deploy_from(fixture: &Fixture, store: &MemoryStore, overwrite: bool) -> Report {
    let checkout = Checkout::open(fixture.root().to_str().unwrap(), None, None).unwrap();
    let request = DeployRequest {
        servers: vec!["survival".parse().unwrap()],
        to: fixture.outside("production"),
        overwrite,
        dry_run: false,
        environment: Values::new(),
    };
    deploy(&checkout, &[store], &request).unwrap()
}

#[test]
fn deploy_writes_the_recorded_files() {
    let (author, other, store) = (author(), machine(), MemoryStore::new());
    send(&author, &store);
    pull(&author, &other);
    let target = |fixture: &Fixture, file: &str| {
        std::fs::read_to_string(
            fixture.outside(&format!("production/survival/plugins/Models/{file}")),
        )
    };
    // A clean clone takes them from the bucket.
    assert!(deploy_from(&other, &store, false).ok());
    assert_eq!(
        target(&other, "models/demon knight.bbmodel").unwrap(),
        "demon 1"
    );
    assert!(target(&other, "cache.db").is_err());

    // A change not uploaded is not deployed, and is said.
    author.write(DEMON, "demon 2");
    let report = deploy_from(&author, &store, false);
    assert!(report.ok());
    assert_eq!(items(&report, Level::Warning, Code::NotUploaded).len(), 1);
    assert_eq!(
        target(&author, "models/demon knight.bbmodel").unwrap(),
        "demon 1"
    );
    send(&author, &store);
    assert!(deploy_from(&author, &store, true).ok());
    assert_eq!(
        target(&author, "models/demon knight.bbmodel").unwrap(),
        "demon 2"
    );

    let empty = MemoryStore::new();
    let clean = machine();
    pull(&author, &clean);
    let report = deploy_from(&clean, &empty, false);
    assert_eq!(items(&report, Level::Error, Code::FileMissing).len(), 2);
    assert!(!clean.outside("production/survival").exists());
}

#[test]
fn a_copied_server_fetches_the_files_from_this_machine() {
    let (author, _, _) = shared();
    let runtime = author.outside("downloads/paper.jar");
    write(&runtime, b"paper");
    server::add(
        &author.network,
        &server::AddRequest {
            name: "events".parse().unwrap(),
            runtime: vec![JarSource::File(runtime)],
            // The server of `machine` says no version.
            minecraft: Some("26.3".parse().unwrap()),
            proxy: false,
            loader: None,
            from: Some("survival".parse().unwrap()),
            dry_run: false,
        },
        &Resolvers::new(),
    )
    .unwrap();
    assert_eq!(
        author.read("servers/events/bucket.json"),
        author.read(RECORD)
    );
    let report = fetch(&author.network, &[], &fetch_request()).unwrap();
    assert_eq!(codes(&report, Level::Change), ["fetch", "fetch"]);
    assert_eq!(
        author.read("servers/events/files/plugins/Models/models/steve.bbmodel"),
        "steve 1"
    );
}

#[test]
fn removing_the_plugin_drops_its_files() {
    let (author, _, _) = shared();
    plugin::remove(
        &author.network,
        &plugin::RemoveRequest {
            server: "survival".parse().unwrap(),
            name: "Models".to_owned(),
            yes: true,
            dry_run: false,
        },
        &Always(Answer::Yes),
    )
    .unwrap();
    assert!(!author.exists(STEVE));
    assert!(author.read(RECORD).contains("\"files\": {}"));
}
