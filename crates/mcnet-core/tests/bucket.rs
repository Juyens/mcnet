//! `status`, `upload`, `fetch`, `prune` and `validate` with a bucket in
//! memory.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, SystemTime};

use mcnet_core::Error;
use mcnet_core::jar::sha256;
use mcnet_core::model::Pin;
use mcnet_core::ops::bucket::{
    FetchRequest, PruneRequest, StatusRequest, UploadRequest, fetch, prune, status, upload,
};
use mcnet_core::ops::validate::{Places, ValidateRequest, validate};
use mcnet_core::ops::{Always, Answer};
use mcnet_core::report::{Code, Level, Report};
use mcnet_core::source::{Kind, MemoryStore, Source, SourceError, Store};

use common::{Fixture, hold_lock, items};

const PAPER: &[u8] = b"paper jar";
const PLUGIN: &[u8] = b"plugin jar";
const OLD: &[u8] = b"old jar";

fn pinned(path: &str, bytes: &[u8]) -> String {
    format!(r#"{{ "path": "{path}", "sha256": "{}" }}"#, sha256(bytes))
}

/// Writes `server.json` with a runtime jar and, when given, a plugin, and
/// their files.
fn server(fixture: &Fixture, name: &str, plugin: bool) {
    let plugins = if plugin {
        format!(
            r#"{{ "name": "A", "path": "plugins/A.jar", "version": "1", "sha256": "{}" }}"#,
            sha256(PLUGIN)
        )
    } else {
        String::new()
    };
    fixture.write(
        &format!("servers/{name}/server.json"),
        format!(
            r#"{{ "serverVersion": 1, "name": "{name}", "runtime": [{}], "plugins": [{plugins}] }}"#,
            pinned("paper.jar", PAPER)
        ),
    );
    fixture.write(&format!("servers/{name}/files/paper.jar"), PAPER);
    if plugin {
        fixture.write(&format!("servers/{name}/files/plugins/A.jar"), PLUGIN);
    }
}

fn fixture() -> Fixture {
    let fixture = Fixture::new();
    server(&fixture, "survival", true);
    fixture
}

fn delete(fixture: &Fixture, rel: &str) {
    std::fs::remove_file(fixture.root().join(rel)).unwrap();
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

fn changes(report: &Report) -> usize {
    report.count(Level::Change)
}

#[test]
fn upload_sends_each_jar_once_and_skips_those_present() {
    let fixture = fixture();
    server(&fixture, "lobby", false);
    let store = MemoryStore::new();
    let report = upload(&fixture.network, &store, &upload_request()).unwrap();
    assert!(report.ok());
    assert_eq!(changes(&report), 2);
    assert!(
        store.contains(Kind::Jar, &sha256(PAPER)) && store.contains(Kind::Jar, &sha256(PLUGIN))
    );

    let report = upload(&fixture.network, &store, &upload_request()).unwrap();
    assert_eq!(changes(&report), 0);
    let mut request = upload_request();
    request.force = true;
    let report = upload(&fixture.network, &store, &request).unwrap();
    assert_eq!(changes(&report), 2);
}

#[test]
fn upload_of_one_server_takes_only_its_jars() {
    let fixture = fixture();
    server(&fixture, "lobby", false);
    let store = MemoryStore::new();
    let mut request = upload_request();
    request.server = Some("lobby".parse().unwrap());
    upload(&fixture.network, &store, &request).unwrap();
    assert_eq!(store.len(), 1);
}

#[test]
fn upload_uses_a_copy_in_another_server() {
    let fixture = fixture();
    server(&fixture, "lobby", false);
    delete(&fixture, "servers/survival/files/paper.jar");
    let store = MemoryStore::new();
    let mut request = upload_request();
    request.server = Some("survival".parse().unwrap());
    let report = upload(&fixture.network, &store, &request).unwrap();
    assert!(report.ok());
    assert_eq!(store.len(), 2);
}

#[test]
fn upload_sends_nothing_when_a_jar_is_missing_unless_skipped() {
    let fixture = fixture();
    delete(&fixture, "servers/survival/files/plugins/A.jar");
    let store = MemoryStore::new();
    let report = upload(&fixture.network, &store, &upload_request()).unwrap();
    assert!(!report.ok());
    assert_eq!(items(&report, Level::Error, Code::JarMissing).len(), 1);
    assert!(store.is_empty());

    let mut request = upload_request();
    request.skip = true;
    let report = upload(&fixture.network, &store, &request).unwrap();
    assert!(report.ok());
    assert_eq!(items(&report, Level::Warning, Code::JarMissing).len(), 1);
    assert_eq!(store.len(), 1);
}

#[test]
fn upload_leaves_out_the_jars_with_a_url_unless_asked() {
    let fixture = fixture();
    let rel = "servers/survival/server.json";
    let text = std::fs::read_to_string(fixture.root().join(rel)).unwrap();
    let public =
        pinned("paper.jar", PAPER).replace(" }", r#", "url": "https://example.com/p.jar" }"#);
    fixture.write(rel, text.replace(&pinned("paper.jar", PAPER), &public));
    // A public jar that is not on this machine does not stop the upload.
    delete(&fixture, "servers/survival/files/paper.jar");
    let store = MemoryStore::new();
    let report = upload(&fixture.network, &store, &upload_request()).unwrap();
    assert!(report.ok());
    assert_eq!(changes(&report), 1);
    assert!(
        store.contains(Kind::Jar, &sha256(PLUGIN)) && !store.contains(Kind::Jar, &sha256(PAPER))
    );

    // Another server pins the same jar without a url, so it needs the bucket.
    server(&fixture, "lobby", false);
    upload(&fixture.network, &store, &upload_request()).unwrap();
    assert!(store.contains(Kind::Jar, &sha256(PAPER)));
}

#[test]
fn upload_takes_the_jars_with_a_url_when_asked() {
    let fixture = fixture();
    let rel = "servers/survival/server.json";
    let text = std::fs::read_to_string(fixture.root().join(rel)).unwrap();
    let public =
        pinned("paper.jar", PAPER).replace(" }", r#", "url": "https://example.com/p.jar" }"#);
    fixture.write(rel, text.replace(&pinned("paper.jar", PAPER), &public));
    let store = MemoryStore::new();
    let mut request = upload_request();
    request.all_jars = true;
    let report = upload(&fixture.network, &store, &request).unwrap();
    assert_eq!(changes(&report), 2);
    assert!(store.contains(Kind::Jar, &sha256(PAPER)));
}

#[test]
fn a_dry_run_upload_stores_nothing() {
    let fixture = fixture();
    let store = MemoryStore::new();
    let mut request = upload_request();
    request.dry_run = true;
    let report = upload(&fixture.network, &store, &request).unwrap();
    assert_eq!(changes(&report), 2);
    assert!(store.is_empty());
}

#[test]
fn a_bucket_that_cannot_be_listed_stops_upload() {
    let fixture = fixture();
    let store = MemoryStore::new();
    store.fail_with("no network");
    let error = upload(&fixture.network, &store, &upload_request()).unwrap_err();
    assert_eq!(error.to_string(), "no network");
}

fn fetch_request() -> FetchRequest {
    FetchRequest {
        server: None,
        force: false,
        dry_run: false,
    }
}

/// A url source that serves fixed bytes for every pin.
struct Fixed(&'static [u8]);

impl Source for Fixed {
    fn name(&self) -> &'static str {
        "the url"
    }

    fn fetch(&self, _: &Pin) -> Result<Option<Vec<u8>>, SourceError> {
        Ok(Some(self.0.to_vec()))
    }
}

fn filled_store() -> MemoryStore {
    let store = MemoryStore::new();
    store.put(Kind::Jar, &sha256(PAPER), PAPER).unwrap();
    store.put(Kind::Jar, &sha256(PLUGIN), PLUGIN).unwrap();
    store
}

#[test]
fn fetch_restores_missing_and_changed_files() {
    let fixture = fixture();
    delete(&fixture, "servers/survival/files/paper.jar");
    fixture.write("servers/survival/files/plugins/A.jar", "changed");
    let store = filled_store();
    let report = fetch(&fixture.network, &[&store], &fetch_request()).unwrap();
    assert!(report.ok());
    assert_eq!(changes(&report), 2);
    assert_eq!(
        fixture.read("servers/survival/files/paper.jar"),
        "paper jar"
    );
    assert_eq!(
        fixture.read("servers/survival/files/plugins/A.jar"),
        "plugin jar"
    );
    let report = fetch(&fixture.network, &[&store], &fetch_request()).unwrap();
    assert_eq!(changes(&report), 0);
}

#[test]
fn fetch_copies_from_another_server_without_a_bucket() {
    let fixture = fixture();
    server(&fixture, "lobby", false);
    delete(&fixture, "servers/survival/files/paper.jar");
    let report = fetch(&fixture.network, &[], &fetch_request()).unwrap();
    assert_eq!(changes(&report), 1);
    let message = report.items()[0].message.as_deref().unwrap();
    assert!(message.ends_with("from this machine"), "{message}");
}

#[test]
fn a_wrong_file_from_a_source_moves_on_to_the_next() {
    let fixture = fixture();
    delete(&fixture, "servers/survival/files/paper.jar");
    let wrong = MemoryStore::new();
    wrong.insert_at(Kind::Jar, sha256(PAPER), b"other", SystemTime::now());
    let right = Fixed(PAPER);
    let report = fetch(&fixture.network, &[&wrong, &right], &fetch_request()).unwrap();
    assert!(report.ok());
    assert_eq!(items(&report, Level::Warning, Code::SourceFailed).len(), 1);
    assert_eq!(
        fixture.read("servers/survival/files/paper.jar"),
        "paper jar"
    );
}

#[test]
fn nothing_is_written_when_one_jar_cannot_be_obtained() {
    let fixture = fixture();
    delete(&fixture, "servers/survival/files/paper.jar");
    delete(&fixture, "servers/survival/files/plugins/A.jar");
    let store = MemoryStore::new();
    store.put(Kind::Jar, &sha256(PAPER), PAPER).unwrap();
    let report = fetch(&fixture.network, &[&store], &fetch_request()).unwrap();
    assert!(!report.ok());
    let missing = items(&report, Level::Error, Code::JarMissing);
    assert_eq!(
        missing[0].path.as_deref(),
        Some("servers/survival/files/plugins/A.jar")
    );
    assert_eq!(changes(&report), 0);
    assert!(!fixture.exists("servers/survival/files/paper.jar"));
}

#[test]
fn a_dry_run_fetch_writes_nothing() {
    let fixture = fixture();
    delete(&fixture, "servers/survival/files/paper.jar");
    let mut request = fetch_request();
    request.dry_run = true;
    let store = filled_store();
    let report = fetch(&fixture.network, &[&store], &request).unwrap();
    assert_eq!(changes(&report), 1);
    assert!(!fixture.exists("servers/survival/files/paper.jar"));
}

#[test]
fn fetch_refuses_a_running_server_unless_forced() {
    let fixture = fixture();
    delete(&fixture, "servers/survival/files/paper.jar");
    fixture.write("servers/survival/files/world/session.lock", "x");
    let Some(_held) = hold_lock(
        &fixture
            .root()
            .join("servers/survival/files/world/session.lock"),
    ) else {
        return;
    };
    let store = filled_store();
    let error = fetch(&fixture.network, &[&store], &fetch_request()).unwrap_err();
    assert!(error.to_string().contains("is running"), "{error}");
    let mut request = fetch_request();
    request.force = true;
    assert!(fetch(&fixture.network, &[&store], &request).unwrap().ok());
}

const DAY: Duration = Duration::from_hours(24);

fn prune_request() -> PruneRequest {
    PruneRequest {
        min_age: DAY,
        yes: false,
        dry_run: false,
    }
}

/// A store with the pinned jars, an old unused one and a new unused one.
fn store_with_unused() -> MemoryStore {
    let store = filled_store();
    store.insert_at(Kind::Jar, sha256(OLD), OLD, SystemTime::now() - 3 * DAY);
    store.put(Kind::Jar, &sha256(b"new"), b"new").unwrap();
    store
}

#[test]
fn prune_deletes_old_unused_jars_only() {
    let fixture = fixture();
    let store = store_with_unused();
    let report = prune(
        &fixture.network,
        &store,
        &prune_request(),
        &Always(Answer::Yes),
    )
    .unwrap();
    assert!(report.ok());
    assert_eq!(changes(&report), 1);
    assert!(!store.contains(Kind::Jar, &sha256(OLD)));
    assert_eq!(store.len(), 3);
    assert_eq!(items(&report, Level::Info, Code::JarYoung).len(), 1);

    let mut request = prune_request();
    request.min_age = Duration::ZERO;
    prune(&fixture.network, &store, &request, &Always(Answer::Yes)).unwrap();
    assert_eq!(store.len(), 2);
}

#[test]
fn prune_asks_before_deleting() {
    let fixture = fixture();
    let store = store_with_unused();
    let error = prune(
        &fixture.network,
        &store,
        &prune_request(),
        &Always(Answer::No),
    )
    .unwrap_err();
    assert!(matches!(error, Error::Cancelled));
    let error = prune(
        &fixture.network,
        &store,
        &prune_request(),
        &Always(Answer::CannotAsk),
    )
    .unwrap_err();
    assert!(matches!(error, Error::NeedsConfirmation { .. }));
    let mut request = prune_request();
    request.dry_run = true;
    let report = prune(
        &fixture.network,
        &store,
        &request,
        &Always(Answer::CannotAsk),
    )
    .unwrap();
    assert_eq!(changes(&report), 1);
    assert_eq!(store.len(), 4);
}

#[test]
fn prune_refuses_to_guess_what_is_used() {
    let fixture = fixture();
    fixture.write("servers/broken/server.json", "{}");
    let store = store_with_unused();
    let mut request = prune_request();
    request.yes = true;
    assert!(prune(&fixture.network, &store, &request, &Always(Answer::Yes)).is_err());
    let empty = Fixture::new();
    let error = prune(&empty.network, &store, &request, &Always(Answer::Yes)).unwrap_err();
    assert!(error.to_string().contains("empty the bucket"), "{error}");
    assert_eq!(store.len(), 4);
}

fn status_request(dry_run: bool) -> StatusRequest {
    StatusRequest {
        bucket: "jars".to_owned(),
        endpoint: "https://example.com".to_owned(),
        prefix: None,
        dry_run,
    }
}

#[test]
fn status_leaves_the_bucket_as_it_was() {
    let (fixture, store) = (fixture(), filled_store());
    let (report, found) = status(&fixture.network, &store, &status_request(false)).unwrap();
    assert!(report.ok());
    assert_eq!(codes(&report), BTreeMap::new());
    assert_eq!((found.write, found.delete), (Some(true), Some(true)));
    assert_eq!(
        (found.objects, found.unused, found.missing),
        (2, Some(0), Some(0))
    );
    assert_eq!(store.len(), 2);
    let (_, dry) = status(&fixture.network, &store, &status_request(true)).unwrap();
    assert_eq!((dry.write, dry.delete), (None, None));
}

#[test]
fn status_says_what_nobody_uses_and_what_is_missing() {
    let (fixture, store) = (fixture(), store_with_unused());
    let hash = sha256(b"model");
    fixture.write(
        "servers/survival/bucket.json",
        format!(r#"{{ "bucketVersion": 1, "files": {{ "models/a.bin": "{hash}" }} }}"#),
    );
    let (report, found) = status(&fixture.network, &store, &status_request(true)).unwrap();
    let unused = items(&report, Level::Warning, Code::BucketUnused);
    assert_eq!(
        unused[0].message.as_deref(),
        Some("no server uses 2 files of the bucket (10 B)")
    );
    let missing = items(&report, Level::Error, Code::FileNotInBucket);
    assert_eq!(
        missing[0].path.as_deref(),
        Some("servers/survival/files/models/a.bin")
    );
    assert_eq!((found.unused, found.missing), (Some(2), Some(1)));
    assert_eq!(report.data()["unused"], 2);

    // A server that cannot be read does not hide whether the bucket works.
    fixture.write("servers/broken/server.json", "{}");
    let (report, found) = status(&fixture.network, &store, &status_request(true)).unwrap();
    assert!(report.ok());
    assert_eq!(items(&report, Level::Warning, Code::InvalidFile).len(), 1);
    assert_eq!(found.unused, None);
}

fn validation(fixture: &Fixture, bucket: Option<&dyn Store>) -> Report {
    let request = ValidateRequest {
        server: None,
        topics: BTreeSet::new(),
    };
    let places = Places { bucket, urls: None };
    validate(&fixture.network, &request, places).unwrap()
}

fn codes(report: &Report) -> BTreeMap<&'static str, usize> {
    let mut codes = BTreeMap::new();
    for item in report.items() {
        if matches!(item.level, Level::Error | Level::Warning) {
            *codes.entry(item.code.as_str()).or_insert(0) += 1;
        }
    }
    codes
}

#[test]
fn validate_counts_jars_in_the_bucket_as_kept() {
    let fixture = fixture();
    fixture.write(
        "manifests/survival/server.rules.json",
        r#"{ "manifestVersion": 1, "rules": [] }"#,
    );
    fixture.write(
        "manifests/survival/plugins/A.json",
        r#"{ "manifestVersion": 1, "rules": [] }"#,
    );
    // Neither Paper nor the plugin has a url.
    let without = codes(&validation(&fixture, None));
    assert_eq!(without.get("jar-no-url"), Some(&2));
    let store = filled_store();
    let with = codes(&validation(&fixture, Some(&store)));
    assert_eq!(with.get("jar-no-url"), None);

    store.delete(Kind::Jar, &sha256(PLUGIN)).unwrap();
    let report = validation(&fixture, Some(&store));
    let left = items(&report, Level::Warning, Code::JarNoUrl);
    assert_eq!(left.len(), 1);
    assert_eq!(
        left[0].message.as_deref(),
        Some("it has no url and is not in the bucket")
    );
}

#[test]
fn validate_reports_a_bucket_it_cannot_list() {
    let fixture = fixture();
    let store = filled_store();
    store.fail_with("no network");
    let report = validation(&fixture, Some(&store));
    assert_eq!(items(&report, Level::Warning, Code::SourceFailed).len(), 1);
    assert_eq!(codes(&report).get("jar-no-url"), Some(&2));
}
