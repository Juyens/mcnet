//! The bucket and url sources against a local stub. The keys are fakes.

#[path = "common/stub.rs"]
mod stub;

use std::time::{Duration, UNIX_EPOCH};

use mcnet_core::env::Values;
use mcnet_core::jar::sha256;
use mcnet_core::model::Pin;
use mcnet_core::network::Network;
use mcnet_core::ops::bucket::{StatusRequest, status};
use mcnet_core::source::{BucketConfig, BucketStore, Kind, Source, Store, UrlSource};

use stub::{ACCESS_KEY, SECRET_KEY, Stub};

fn pin(bytes: &[u8], url: Option<&str>) -> Pin {
    Pin {
        path: "plugins/A.jar".parse().unwrap(),
        version: None,
        sha256: sha256(bytes),
        url: url.map(|url| url.parse().unwrap()),
    }
}

fn store(variables: &[(&str, String)]) -> BucketStore {
    let mut values = Values::new();
    for (key, value) in variables {
        values.insert(*key, value.clone());
    }
    BucketStore::new(BucketConfig::from_values(&values).unwrap().unwrap()).unwrap()
}

#[test]
fn a_bucket_stores_lists_and_deletes_jars() {
    let stub = Stub::start();
    let store = store(&stub.variables());
    let jars: [&[u8]; 3] = [b"one", b"two two", b"three"];
    for bytes in jars {
        store.put(Kind::Jar, &sha256(bytes), bytes).unwrap();
    }
    // Keys mcnet does not write are not jars.
    stub.state
        .lock()
        .unwrap()
        .objects
        .insert("jars/readme.txt".to_owned(), b"x".to_vec());
    let key = Kind::Jar.key(&sha256(b"one"));
    assert!(stub.state.lock().unwrap().objects.contains_key(&key));

    let mut listed = store.list(Kind::Jar).unwrap();
    listed.sort_by_key(|object| object.size);
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[2].size, 7);
    assert_eq!(
        listed[0].modified,
        Some(UNIX_EPOCH + Duration::from_secs(1_577_934_245))
    );

    assert_eq!(
        store.fetch(&pin(b"two two", None)).unwrap().as_deref(),
        Some(&b"two two"[..])
    );
    assert_eq!(store.fetch(&pin(b"absent", None)).unwrap(), None);
    store.delete(Kind::Jar, &sha256(b"one")).unwrap();
    assert!(!stub.state.lock().unwrap().objects.contains_key(&key));
}

#[test]
fn a_bucket_keeps_files_apart_from_jars() {
    let stub = Stub::start();
    let store = store(&stub.variables());
    let hash = sha256(b"model");
    store.put(Kind::File, &hash, b"model").unwrap();
    assert!(
        stub.state
            .lock()
            .unwrap()
            .objects
            .contains_key(&format!("files/{hash}"))
    );
    assert_eq!(store.fetch(&pin(b"model", None)).unwrap(), None);
    assert_eq!(
        store.fetch_file(&hash).unwrap().as_deref(),
        Some(&b"model"[..])
    );
    assert_eq!(store.list(Kind::Jar).unwrap().len(), 0);
    assert_eq!(store.list(Kind::File).unwrap()[0].sha256, hash);
    store.delete(Kind::File, &hash).unwrap();
    assert_eq!(store.list(Kind::File).unwrap().len(), 0);
}

#[test]
fn status_writes_and_removes_a_test_object() {
    let stub = Stub::start();
    let store = store(&stub.variables());
    let request = StatusRequest {
        bucket: "my-jars".to_owned(),
        endpoint: stub.url.clone(),
        prefix: None,
        dry_run: false,
    };
    let temp = tempfile::tempdir().unwrap();
    let init = mcnet_core::ops::init::InitRequest {
        folder: temp.path().to_owned(),
        dry_run: false,
    };
    mcnet_core::ops::init::init(&init).unwrap();
    let network = Network::open(temp.path()).unwrap();
    let (report, found) = status(&network, &store, &request).unwrap();
    assert!(report.ok());
    assert_eq!(found.delete, Some(true));
    let state = stub.state.lock().unwrap();
    assert!(state.objects.is_empty());
    assert!(state.requests.iter().any(|r| r.starts_with("PUT ")));
    assert!(state.requests.iter().any(|r| r.starts_with("DELETE ")));
}

#[test]
fn refused_keys_are_explained_without_them() {
    let stub = Stub::start();
    let mut variables = stub.variables();
    variables[2].1 = "wrong-access".to_owned();
    let error = store(&variables).list(Kind::Jar).unwrap_err();
    assert_eq!(
        error.to_string(),
        "cannot list the bucket: the bucket answered 403 InvalidAccessKeyId"
    );
    let help = error.help.clone().unwrap();
    assert!(help.contains("MCNET_BUCKET_ACCESS_KEY_ID"), "{help}");
    for secret in [ACCESS_KEY, SECRET_KEY, "wrong-access"] {
        assert!(!format!("{error}{help}").contains(secret));
    }
}

#[test]
fn a_missing_bucket_is_an_error_not_a_missing_jar() {
    let stub = Stub::start();
    let mut variables = stub.variables();
    variables[1].1 = "other-bucket".to_owned();
    let error = store(&variables).fetch(&pin(b"one", None)).unwrap_err();
    assert!(error.to_string().contains("404 NoSuchBucket"), "{error}");
}

#[test]
fn an_unreachable_endpoint_is_explained() {
    let stub = Stub::start();
    let mut variables = stub.variables();
    // Nothing listens on port 1.
    variables[0].1 = "http://127.0.0.1:1".to_owned();
    let error = store(&variables).list(Kind::Jar).unwrap_err();
    assert!(error.help.unwrap().contains("MCNET_BUCKET_ENDPOINT"));
}

#[test]
fn a_url_is_downloaded_and_a_missing_one_says_so() {
    let stub = Stub::start();
    stub.state
        .lock()
        .unwrap()
        .files
        .insert("a.jar".to_owned(), b"from the url".to_vec());
    let url = format!("{}/files/a.jar", stub.url);
    let source = UrlSource::new();
    assert_eq!(
        source.fetch(&pin(b"x", Some(&url))).unwrap().as_deref(),
        Some(&b"from the url"[..])
    );
    assert_eq!(source.fetch(&pin(b"x", None)).unwrap(), None);
    let missing = format!("{}/files/b.jar", stub.url);
    let error = source.fetch(&pin(b"x", Some(&missing))).unwrap_err();
    assert_eq!(error.to_string(), format!("{missing} answered 404"));
}

#[test]
fn a_prefix_keeps_each_network_apart() {
    let stub = Stub::start();
    let mut variables = stub.variables().to_vec();
    variables.push(("MCNET_BUCKET_PREFIX", "drimtim/".to_owned()));
    let mine = store(&variables);
    let others = store(&stub.variables());
    mine.put(Kind::Jar, &sha256(b"mine"), b"mine").unwrap();
    others
        .put(Kind::Jar, &sha256(b"theirs"), b"theirs")
        .unwrap();
    let key = format!("drimtim/{}", Kind::Jar.key(&sha256(b"mine")));
    assert!(stub.state.lock().unwrap().objects.contains_key(&key));
    let listed = mine.list(Kind::Jar).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].sha256, sha256(b"mine"));
    assert_eq!(mine.fetch(&pin(b"theirs", None)).unwrap(), None);
    mine.delete(Kind::Jar, &sha256(b"mine")).unwrap();
    assert_eq!(mine.list(Kind::Jar).unwrap().len(), 0);
}
