//! `mcnet deploy`. Every value here is a fake written by the test, and the
//! Git repositories are local folders.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use mcnet_core::env::Values;
use mcnet_core::jar::sha256;
use mcnet_core::ops::deploy::{Checkout, DeployRequest, deploy};
use mcnet_core::ops::rules;
use mcnet_core::report::{Code, Level, Report};
use mcnet_core::source::{Kind, MemoryStore, Source};

use common::{Fixture, changes, hold_lock, items, plugin_jar, write};

const PAPER: &[u8] = b"paper jar";
const PROPERTIES: &str = "motd=A server\nrcon.password=${DEPLOY_TEST_RCON}\n";
const RCON: &str = "fake-production-rcon";

fn luckperms() -> Vec<u8> {
    plugin_jar("LuckPerms", "5")
}

/// Writes server `name`: `paper.jar` as its runtime, the `LuckPerms`
/// plugin, a git file with a secret when `secret`, a config folder, a world
/// and a file without a rule.
fn server(fixture: &Fixture, name: &str, secret: bool) {
    fixture.write(
        &format!("servers/{name}/server.json"),
        format!(
            r#"{{ "serverVersion": 1, "name": "{name}",
  "runtime": [{{ "path": "paper.jar", "sha256": "{}" }}],
  "plugins": [{{ "name": "LuckPerms", "path": "plugins/LuckPerms-5.jar", "version": "5", "sha256": "{}" }}] }}"#,
            sha256(PAPER),
            sha256(&luckperms())
        ),
    );
    let secrets = if secret {
        r#"{ "file": "server.properties", "key": "rcon.password", "env": "DEPLOY_TEST_RCON" }"#
    } else {
        ""
    };
    fixture.write(
        &format!("manifests/{name}/server.rules.json"),
        format!(
            r#"{{ "manifestVersion": 1,
  "rules": [{{ "path": "server.properties", "to": "git" }}, {{ "path": "config/**", "to": "git" }}, {{ "path": "world/**", "to": "ignore" }}],
  "secrets": [{secrets}] }}"#
        ),
    );
    fixture.write(
        &format!("manifests/{name}/plugins/LuckPerms.json"),
        r#"{ "manifestVersion": 1, "rules": [{ "path": "plugins/LuckPerms/config.yml", "to": "git" }] }"#,
    );
    let files = format!("servers/{name}/files");
    fixture.write(&format!("{files}/paper.jar"), PAPER);
    fixture.write(&format!("{files}/plugins/LuckPerms-5.jar"), luckperms());
    fixture.write(&format!("{files}/server.properties"), PROPERTIES);
    fixture.write(&format!("{files}/config/paper.yml"), "verbose: false\n");
    fixture.write(
        &format!("{files}/plugins/LuckPerms/config.yml"),
        "storage: h2\n",
    );
    fixture.write(&format!("{files}/plugins/LuckPerms/data.db"), "data");
    fixture.write(&format!("{files}/world/level.dat"), "world");
    fixture.write(&format!("{files}/notes.txt"), "no rule");
}

/// `survival`, with a secret, and `lobby`, without; the `.env` holds the
/// secret's value.
fn fixture() -> Fixture {
    let fixture = Fixture::new();
    server(&fixture, "survival", true);
    server(&fixture, "lobby", false);
    fixture.write(".env", format!("DEPLOY_TEST_RCON={RCON}\n"));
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

fn checkout(fixture: &Fixture) -> Checkout {
    Checkout::open(fixture.root().to_str().unwrap(), None, None).unwrap()
}

fn request(fixture: &Fixture, servers: &[&str]) -> DeployRequest {
    DeployRequest {
        servers: servers.iter().map(|name| name.parse().unwrap()).collect(),
        to: fixture.outside("production"),
        overwrite: false,
        dry_run: false,
        environment: Values::new(),
    }
}

fn run(fixture: &Fixture, request: &DeployRequest) -> Report {
    deploy(&checkout(fixture), &[], request).unwrap()
}

fn production(fixture: &Fixture, rel: &str) -> PathBuf {
    fixture.outside(&format!("production/{rel}"))
}

fn read(fixture: &Fixture, rel: &str) -> String {
    std::fs::read_to_string(production(fixture, rel)).unwrap()
}

/// The files under `dir`, relative and sorted.
fn tree(dir: &Path) -> Vec<String> {
    mcnet_core::network::walk(dir)
        .unwrap()
        .files
        .into_iter()
        .map(|file| file.rel)
        .collect()
}

#[test]
fn a_server_gets_its_git_files_jars_and_secret_values() {
    let fixture = fixture();
    let report = run(&fixture, &request(&fixture, &["survival"]));
    assert!(report.ok(), "{report:?}");
    assert_eq!(
        tree(&fixture.outside("production")),
        [
            "survival/config/paper.yml",
            "survival/paper.jar",
            "survival/plugins/LuckPerms-5.jar",
            "survival/plugins/LuckPerms/config.yml",
            "survival/server.properties",
        ]
    );
    assert!(!production(&fixture, "survival/.gitignore").exists());
    assert_eq!(
        read(&fixture, "survival/server.properties"),
        format!("motd=A server\nrcon.password={RCON}\n")
    );
    assert_eq!(
        std::fs::read(production(&fixture, "survival/paper.jar")).unwrap(),
        PAPER
    );
    // The network keeps its placeholder, and no value reaches the report.
    assert_eq!(
        fixture.read("servers/survival/files/server.properties"),
        PROPERTIES
    );
    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains(RCON));
    let deployed = items(&report, Level::Change, Code::Deploy);
    assert_eq!(
        deployed[0].message.as_deref().unwrap(),
        format!(
            "survival to {}/survival (3 files and 2 jars)",
            fixture
                .outside("production")
                .display()
                .to_string()
                .replace('\\', "/")
        )
    );
    assert_eq!(report.data()["servers"][0]["secrets"], 1);
    assert!(!production(&fixture, ".survival.mcnet-partial").exists());
}

#[test]
fn the_environment_wins_and_only_deployed_servers_need_values() {
    let fixture = fixture();
    let mut request = request(&fixture, &["survival"]);
    request
        .environment
        .insert("DEPLOY_TEST_RCON", "fake-from-environment");
    run(&fixture, &request);
    assert!(read(&fixture, "survival/server.properties").contains("fake-from-environment"));

    std::fs::remove_dir_all(fixture.outside("production")).unwrap();
    std::fs::remove_file(fixture.root().join(".env")).unwrap();
    let error = deploy(
        &checkout(&fixture),
        &[],
        &self::request(&fixture, &["survival"]),
    )
    .err()
    .unwrap();
    assert_eq!(
        error.to_string(),
        "no value for DEPLOY_TEST_RCON in the environment"
    );
    let report = run(&fixture, &self::request(&fixture, &["lobby"]));
    assert!(report.ok());
    assert!(production(&fixture, "lobby/server.properties").is_file());
}

#[test]
fn a_missing_value_writes_nothing() {
    let fixture = fixture();
    fixture.write(".env", "OTHER=1\n");
    let error = deploy(
        &checkout(&fixture),
        &[],
        &request(&fixture, &["lobby", "survival"]),
    )
    .err()
    .unwrap();
    assert!(
        error
            .to_string()
            .starts_with("no value for DEPLOY_TEST_RCON in "),
        "{error}"
    );
    assert!(!fixture.outside("production").exists());
}

#[test]
fn a_jar_no_source_has_writes_nothing() {
    let fixture = fixture();
    std::fs::remove_file(fixture.root().join("servers/survival/files/paper.jar")).unwrap();
    std::fs::remove_file(fixture.root().join("servers/lobby/files/paper.jar")).unwrap();
    let report = run(&fixture, &request(&fixture, &["survival"]));
    assert!(!report.ok());
    let missing = items(&report, Level::Error, Code::JarMissing);
    assert_eq!(
        missing[0].path.as_deref(),
        Some("servers/survival/files/paper.jar")
    );
    assert!(!fixture.outside("production").exists());

    let store = MemoryStore::new();
    store.insert_at(Kind::Jar, sha256(PAPER), PAPER, SystemTime::now());
    let sources: [&dyn Source; 1] = [&store];
    let report = deploy(
        &checkout(&fixture),
        &sources,
        &request(&fixture, &["survival", "lobby"]),
    )
    .unwrap();
    assert!(report.ok());
    let written: Vec<_> = items(&report, Level::Info, Code::Write)
        .iter()
        .filter_map(|item| item.message.clone())
        .collect();
    assert!(written.contains(&"paper.jar from the bucket".to_owned()));
    assert!(written.contains(&"plugins/LuckPerms-5.jar from this machine".to_owned()));
}

#[test]
fn a_target_with_content_needs_overwrite() {
    let fixture = fixture();
    write(&production(&fixture, "survival/world/level.dat"), "prod");
    let error = deploy(&checkout(&fixture), &[], &request(&fixture, &["survival"]))
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        format!(
            "{}/survival is not empty",
            fixture
                .outside("production")
                .display()
                .to_string()
                .replace('\\', "/")
        )
    );
    assert_eq!(
        tree(&fixture.outside("production")),
        ["survival/world/level.dat"]
    );

    // An empty folder is fine.
    std::fs::create_dir_all(production(&fixture, "lobby")).unwrap();
    assert!(run(&fixture, &request(&fixture, &["lobby"])).ok());
    assert!(production(&fixture, "lobby/paper.jar").is_file());
}

#[test]
fn overwrite_writes_over_deletes_nothing_and_moves_old_jars() {
    let fixture = fixture();
    run(&fixture, &request(&fixture, &["survival"]));
    write(
        &production(&fixture, "survival/server.properties"),
        "changed",
    );
    write(
        &production(&fixture, "survival/world/level.dat"),
        "prod world",
    );
    write(
        &production(&fixture, "survival/plugins/Other.jar"),
        plugin_jar("Other", "1"),
    );
    let old = plugin_jar("LuckPerms", "4");
    write(
        &production(&fixture, "survival/plugins/LuckPerms-4.jar"),
        &old,
    );
    write(
        &production(&fixture, "survival/plugins/.old/LuckPerms-4.jar"),
        b"older",
    );

    let mut request = request(&fixture, &["survival"]);
    request.overwrite = true;
    let report = run(&fixture, &request);
    assert!(report.ok(), "{report:?}");
    assert!(read(&fixture, "survival/server.properties").contains(RCON));
    assert_eq!(read(&fixture, "survival/world/level.dat"), "prod world");
    assert!(production(&fixture, "survival/plugins/Other.jar").is_file());
    assert!(!production(&fixture, "survival/plugins/LuckPerms-4.jar").exists());
    assert_eq!(
        std::fs::read(production(
            &fixture,
            "survival/plugins/.old/LuckPerms-4.1.jar"
        ))
        .unwrap(),
        old
    );
    let moved = items(&report, Level::Change, Code::Move);
    assert_eq!(
        moved[0].message.as_deref(),
        Some(
            "plugins/LuckPerms-4.jar to plugins/.old/LuckPerms-4.1.jar: LuckPerms is pinned to plugins/LuckPerms-5.jar"
        )
    );
    let deployed = items(&report, Level::Change, Code::Deploy);
    assert!(
        deployed[0]
            .message
            .as_deref()
            .unwrap()
            .ends_with("(1 file and 0 jars written)")
    );

    // Again: nothing to write.
    let report = run(&fixture, &request);
    assert!(changes(&report).is_empty(), "{:?}", changes(&report));
    assert_eq!(items(&report, Level::Info, Code::Deploy).len(), 1);
}

#[test]
fn overwrite_refuses_a_running_server() {
    let fixture = fixture();
    let lock = production(&fixture, "survival/world/session.lock");
    write(&lock, "");
    let Some(_held) = hold_lock(&lock) else {
        return;
    };
    let mut request = request(&fixture, &["survival"]);
    request.overwrite = true;
    let error = deploy(&checkout(&fixture), &[], &request).err().unwrap();
    assert!(
        error
            .to_string()
            .ends_with("is running: world/session.lock is locked")
    );
}

#[test]
fn a_dry_run_writes_nothing() {
    let fixture = fixture();
    let mut request = request(&fixture, &["survival", "lobby"]);
    request.dry_run = true;
    let report = run(&fixture, &request);
    assert!(report.ok());
    assert_eq!(items(&report, Level::Change, Code::Deploy).len(), 2);
    assert!(!fixture.outside("production").exists());
}

#[test]
fn a_secret_in_a_file_that_is_not_deployed_is_refused() {
    let fixture = fixture();
    fixture.write(
        "manifests/lobby/server.rules.json",
        r#"{ "manifestVersion": 1, "rules": [],
  "secrets": [{ "file": "server.properties", "key": "rcon.password", "env": "DEPLOY_TEST_RCON" }] }"#,
    );
    let error = deploy(&checkout(&fixture), &[], &request(&fixture, &["lobby"]))
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        "servers/lobby/files/server.properties has declared secrets but is not a git file"
    );
    assert!(!fixture.outside("production").exists());
}

/// Runs Git in `dir` with a fake identity.
fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=mcnet test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(status.status.success(), "{status:?}");
}

fn file_url(path: &Path) -> String {
    let path = path.to_str().unwrap().replace('\\', "/");
    if path.starts_with('/') {
        format!("file://{path}")
    } else {
        format!("file:///{path}")
    }
}

/// The fixture committed and tagged `v1`, with `survival` changed after
/// the tag, and a bare clone of it as the remote.
fn repository(fixture: &Fixture) -> String {
    git(fixture.root(), &["init", "--quiet"]);
    git(fixture.root(), &["add", "."]);
    git(fixture.root(), &["commit", "--quiet", "-m", "first"]);
    git(fixture.root(), &["tag", "v1"]);
    fixture.write("servers/survival/files/config/paper.yml", "verbose: true\n");
    git(fixture.root(), &["commit", "--quiet", "-am", "second"]);
    let bare = fixture.outside("remote.git");
    git(
        fixture.dir.path(),
        &[
            "clone",
            "--quiet",
            "--bare",
            "network",
            bare.to_str().unwrap(),
        ],
    );
    file_url(&bare)
}

#[test]
fn a_git_url_is_cloned_and_removed() {
    let fixture = fixture();
    let url = repository(&fixture);
    let checkout = Checkout::open(&url, None, Some(fixture.root().join(".env"))).unwrap();
    assert_ne!(checkout.root(), fixture.root());
    let clone = checkout.root().to_owned();
    // Jars and the .env never go to Git: the jars come from the bucket.
    assert!(!clone.join(".env").exists());
    assert!(!clone.join("servers/survival/files/paper.jar").exists());
    let store = MemoryStore::new();
    for jar in [PAPER.to_vec(), luckperms()] {
        store.insert_at(Kind::Jar, sha256(&jar), &jar, SystemTime::now());
    }
    let sources: [&dyn Source; 1] = [&store];
    let report = deploy(&checkout, &sources, &request(&fixture, &["survival"])).unwrap();
    assert!(report.ok(), "{report:?}");
    assert_eq!(
        read(&fixture, "survival/config/paper.yml"),
        "verbose: true\n"
    );
    assert!(read(&fixture, "survival/server.properties").contains(RCON));
    assert_eq!(report.data()["source"], url);
    drop(checkout);
    assert!(!clone.exists());
}

#[test]
fn a_ref_picks_the_tag_and_an_unknown_one_fails() {
    let fixture = fixture();
    let url = repository(&fixture);
    let checkout = Checkout::open(&url, Some("v1"), None).unwrap();
    assert_eq!(
        std::fs::read_to_string(
            checkout
                .root()
                .join("servers/survival/files/config/paper.yml")
        )
        .unwrap(),
        "verbose: false\n"
    );
    let error = Checkout::open(&url, Some("no-such-ref"), None)
        .err()
        .unwrap();
    assert!(
        error.to_string().starts_with("git clone failed: "),
        "{error}"
    );
    let error = Checkout::open(&url, Some("--upload-pack=x"), None)
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "invalid --ref \"--upload-pack=x\"");
}

#[test]
fn a_folder_is_used_as_it_is_and_warns_about_changes() {
    let fixture = fixture();
    repository(&fixture);
    let report = run(&fixture, &request(&fixture, &["lobby"]));
    assert_eq!(items(&report, Level::Warning, Code::Uncommitted).len(), 0);

    fixture.write("servers/lobby/files/config/paper.yml", "verbose: maybe\n");
    let mut request = request(&fixture, &["lobby"]);
    request.overwrite = true;
    let report = run(&fixture, &request);
    let warning = items(&report, Level::Warning, Code::Uncommitted);
    assert!(
        warning[0]
            .message
            .as_deref()
            .unwrap()
            .starts_with("1 change not committed in "),
        "{warning:?}"
    );
    // Used as it is: the change is deployed.
    assert_eq!(read(&fixture, "lobby/config/paper.yml"), "verbose: maybe\n");

    let error = Checkout::open(fixture.root().to_str().unwrap(), Some("v1"), None)
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "--ref only applies to a git url");
    let error = Checkout::open("no-such-folder", None, None).err().unwrap();
    assert_eq!(
        error.to_string(),
        "no-such-folder is neither a folder nor a git url"
    );
}
