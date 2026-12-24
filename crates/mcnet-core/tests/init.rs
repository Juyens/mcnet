//! `mcnet init`.

mod common;

use mcnet_core::network::{MARKER, Network};
use mcnet_core::ops::init::{ENV_EXAMPLE, GITATTRIBUTES, InitRequest, ROOT_GITIGNORE, init};
use mcnet_core::report::Code;

use common::changes;

#[test]
fn creates_the_layout() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("net");
    let report = init(&InitRequest {
        folder: root.clone(),
        dry_run: false,
    })
    .unwrap();
    assert_eq!(
        changes(&report),
        [
            (Code::Create, "servers/.gitkeep".to_owned()),
            (Code::Create, "manifests/.gitkeep".to_owned()),
            (Code::Create, "schema/server.schema.json".to_owned()),
            (Code::Create, "schema/manifest.schema.json".to_owned()),
            (Code::Create, "schema/worlds.schema.json".to_owned()),
            (Code::Create, ".gitignore".to_owned()),
            (Code::Create, ".gitattributes".to_owned()),
            (Code::Create, ".env.example".to_owned()),
        ]
    );
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).unwrap();
    assert_eq!(read(".gitignore"), ROOT_GITIGNORE);
    assert_eq!(read(".gitattributes"), GITATTRIBUTES);
    assert_eq!(read(".env.example"), ENV_EXAMPLE);
    assert!(!root.join(".env").exists());
    assert!(root.join(MARKER).is_file());
    Network::open(&root).unwrap();
}

#[test]
fn running_again_keeps_files_and_refreshes_schemas() {
    let dir = tempfile::tempdir().unwrap();
    let request = InitRequest {
        folder: dir.path().to_owned(),
        dry_run: false,
    };
    init(&request).unwrap();
    std::fs::write(dir.path().join(".gitignore"), "custom\n").unwrap();
    std::fs::write(dir.path().join(MARKER), "{}").unwrap();
    let report = init(&request).unwrap();
    assert_eq!(
        changes(&report),
        [(Code::Update, "schema/server.schema.json".to_owned())]
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".gitignore")).unwrap(),
        "custom\n"
    );
    assert_eq!(init(&request).unwrap().items(), []);
}

#[test]
fn a_dry_run_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("net");
    let report = init(&InitRequest {
        folder: root.clone(),
        dry_run: true,
    })
    .unwrap();
    assert!(report.is_dry_run());
    assert_eq!(changes(&report).len(), 8);
    assert!(!root.exists());
}

#[test]
fn refuses_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, "x").unwrap();
    let error = init(&InitRequest {
        folder: file,
        dry_run: false,
    })
    .unwrap_err();
    assert!(
        error.to_string().ends_with("is a file, not a folder"),
        "{error}"
    );
}
