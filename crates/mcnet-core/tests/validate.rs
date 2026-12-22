//! `mcnet validate`.

mod common;
#[path = "common/stub.rs"]
mod stub;

use std::collections::BTreeSet;

use mcnet_core::jar::sha256;
use mcnet_core::model::ServerName;
use mcnet_core::ops::rules::{SyncRequest, sync};
use mcnet_core::ops::validate::{Places, ValidateRequest, validate};
use mcnet_core::report::{Code, Item, Level, Report, Topic};
use mcnet_core::source::{Kind, MemoryStore, Store, UrlSource};

use common::{Fixture, items, plugin_jar};
use stub::Stub;

/// A clean network: server `survival` with a runtime jar with a url, the
/// `LuckPerms` plugin with a url, rules for every file and a current
/// `.gitignore`.
fn fixture() -> Fixture {
    let fixture = Fixture::new();
    let luckperms = plugin_jar("LuckPerms", "5.5.95");
    fixture.write(
        "servers/survival/server.json",
        format!(
            r#"{{
  "serverVersion": 1,
  "name": "survival",
  "runtime": [{{ "path": "paper.jar", "sha256": "{}", "url": "https://example.com/paper.jar" }}],
  "plugins": [{{ "name": "LuckPerms", "path": "plugins/LuckPerms.jar", "version": "5.5.95",
                 "sha256": "{}", "url": "https://example.com/LuckPerms.jar" }}]
}}"#,
            sha256(b"paper"),
            sha256(&luckperms)
        ),
    );
    fixture.write("servers/survival/files/paper.jar", b"paper");
    fixture.write("servers/survival/files/plugins/LuckPerms.jar", &luckperms);
    fixture.write(
        "manifests/survival/server.rules.json",
        r#"{ "manifestVersion": 1, "rules": [
            { "path": "server.properties", "to": "git" },
            { "path": "logs/**", "to": "ignore" }
        ], "secrets": [{ "file": "server.properties", "key": "rcon.password", "env": "RCON_PASSWORD" }] }"#,
    );
    fixture.write(
        "manifests/survival/plugins/LuckPerms.json",
        r#"{ "manifestVersion": 1, "rules": [{ "path": "plugins/LuckPerms/**", "to": "git" }] }"#,
    );
    fixture.write(
        "servers/survival/files/server.properties",
        "rcon.password=${RCON_PASSWORD}\n",
    );
    fixture.write(
        "servers/survival/files/plugins/LuckPerms/config.yml",
        "a: b\n",
    );
    fixture.write(".env.example", "# values\nRCON_PASSWORD=\n");
    sync_rules(&fixture);
    fixture
}

fn sync_rules(fixture: &Fixture) {
    sync(
        &fixture.network,
        &SyncRequest {
            server: None,
            dry_run: false,
        },
    )
    .unwrap();
}

fn run(fixture: &Fixture) -> Report {
    ask(fixture, &[], Places::default())
}

fn ask(fixture: &Fixture, topics: &[Topic], places: Places<'_>) -> Report {
    let request = ValidateRequest {
        server: None,
        topics: topics.iter().copied().collect(),
    };
    validate(&fixture.network, &request, places).unwrap()
}

/// The items that are not `info`, as `(level, code, path)`.
fn problems(report: &Report) -> Vec<(Level, Code, String)> {
    report
        .items()
        .iter()
        .filter(|item| item.level != Level::Info)
        .map(|item| (item.level, item.code, item.path.clone().unwrap_or_default()))
        .collect()
}

fn only(report: &Report, level: Level, code: Code) -> Item {
    let found = items(report, level, code);
    assert_eq!(found.len(), 1, "{:#?}", report.items());
    found[0].clone()
}

#[test]
fn a_clean_network_passes() {
    let fixture = fixture();
    let report = run(&fixture);
    assert_eq!(problems(&report), [], "{:#?}", report.items());
    assert!(report.ok());
    // The ignore rule for logs matches nothing yet: only an info item.
    let unused = only(&report, Level::Info, Code::RuleUnused);
    assert_eq!(
        unused.path.as_deref(),
        Some("manifests/survival/server.rules.json (rule 2)")
    );
    assert_eq!(report.data()["servers"][0], "survival");
}

#[test]
fn files_without_a_rule_are_grouped_by_folder() {
    let fixture = fixture();
    for file in [
        "world/level.dat",
        "world/region/r.0.0.mca",
        "eula.txt",
        "plugins/Other/a.yml",
    ] {
        fixture.write(&format!("servers/survival/files/{file}"), "x");
    }
    let report = run(&fixture);
    let warnings: Vec<_> = items(&report, Level::Warning, Code::NoRule)
        .into_iter()
        .map(|item| (item.path.clone().unwrap(), item.message.clone().unwrap()))
        .collect();
    assert_eq!(
        warnings,
        [
            (
                "servers/survival/files/eula.txt".to_owned(),
                "no rule covers this file".to_owned()
            ),
            (
                "servers/survival/files/plugins/Other/".to_owned(),
                "1 file has no rule".to_owned()
            ),
            (
                "servers/survival/files/world/".to_owned(),
                "2 files have no rule".to_owned()
            ),
        ]
    );
    // eula.txt is named by its warning, so only the files inside folders get an info item.
    assert_eq!(items(&report, Level::Info, Code::NoRule).len(), 3);
    assert_eq!(
        report.data()["noRule"]["survival"]["world/"],
        serde_json::json!(["world/level.dat", "world/region/r.0.0.mca"])
    );
    assert!(report.ok());
}

#[test]
fn the_help_points_at_the_plugin_manifest() {
    let fixture = fixture();
    fixture.write(
        "manifests/survival/plugins/LuckPerms.json",
        r#"{ "manifestVersion": 1, "rules": [{ "path": "plugins/LuckPerms/config.yml", "to": "git" }] }"#,
    );
    fixture.write("servers/survival/files/plugins/LuckPerms/data/a.db", "x");
    sync_rules(&fixture);
    let item = only(&run(&fixture), Level::Warning, Code::NoRule);
    assert_eq!(
        item.help.as_deref(),
        Some(
            "add rules to manifests/survival/plugins/LuckPerms.json, or run with --verbose to list the files"
        )
    );
}

#[test]
fn a_manifest_whose_rules_all_match_nothing_gets_one_warning() {
    let fixture = fixture();
    fixture.write(
        "manifests/survival/plugins/LuckPerms.json",
        r#"{ "manifestVersion": 1, "rules": [
            { "path": "plugins/LuckPerms/a.yml", "to": "git" },
            { "path": "plugins/LuckPerms/b.yml", "to": "git" }
        ] }"#,
    );
    std::fs::remove_file(
        fixture
            .root()
            .join("servers/survival/files/plugins/LuckPerms/config.yml"),
    )
    .unwrap();
    sync_rules(&fixture);
    let report = run(&fixture);
    let warning = only(&report, Level::Warning, Code::RuleUnused);
    assert_eq!(
        warning.path.as_deref(),
        Some("manifests/survival/plugins/LuckPerms.json")
    );
    assert_eq!(
        warning.message.as_deref(),
        Some("none of its 2 rules matches a file")
    );
    assert_eq!(items(&report, Level::Info, Code::RuleUnused).len(), 3);
}

#[test]
fn unused_and_shadowed_rules() {
    let fixture = fixture();
    fixture.write(
        "manifests/survival/server.rules.json",
        r#"{ "manifestVersion": 1, "rules": [
            { "path": "server.properties", "to": "git" },
            { "path": "*.properties", "to": "ignore" },
            { "path": "bukkit.yml", "to": "git" },
            { "path": "server.properties", "to": "ignore" },
            { "path": "server.*", "to": "git" }
        ] }"#,
    );
    sync_rules(&fixture);
    let report = run(&fixture);
    let unused = only(&report, Level::Warning, Code::RuleUnused);
    assert_eq!(
        unused.message.as_deref(),
        Some("rule bukkit.yml matches no file")
    );
    let shadowed: Vec<_> = items(&report, Level::Warning, Code::RuleShadowed)
        .into_iter()
        .map(|item| item.message.clone().unwrap())
        .collect();
    assert_eq!(
        shadowed,
        [
            "rule server.properties repeats rule 1 of manifests/survival/server.rules.json",
            "rule server.* never decides: earlier rules match all its files",
        ]
    );
    // An ignore rule that never decides may be for data a clone lacks.
    let info = only(&report, Level::Info, Code::RuleShadowed);
    assert_eq!(
        info.message.as_deref(),
        Some("rule *.properties never decides: earlier rules match all its files")
    );
}

#[test]
fn a_stale_gitignore_is_an_error() {
    let fixture = fixture();
    fixture.write("servers/survival/files/.gitignore", "*\n");
    let report = run(&fixture);
    let item = only(&report, Level::Error, Code::GitignoreStale);
    assert_eq!(
        item.path.as_deref(),
        Some("servers/survival/files/.gitignore")
    );
    assert!(!report.ok());
    std::fs::remove_file(fixture.root().join("servers/survival/files/.gitignore")).unwrap();
    only(&run(&fixture), Level::Error, Code::GitignoreStale);
}

#[test]
fn pins_are_checked_against_the_files() {
    let fixture = fixture();
    fixture.write("servers/survival/files/paper.jar", b"changed");
    let report = run(&fixture);
    let item = only(&report, Level::Error, Code::JarHashMismatch);
    assert_eq!(
        item.path.as_deref(),
        Some("servers/survival/files/paper.jar")
    );

    std::fs::remove_file(fixture.root().join("servers/survival/files/paper.jar")).unwrap();
    let report = run(&fixture);
    assert!(report.ok());
    only(&report, Level::Info, Code::JarMissing);
}

#[test]
fn each_pin_without_a_url_is_a_warning() {
    let fixture = fixture();
    let text = fixture.read("servers/survival/server.json");
    let text = text
        .replace(r#", "url": "https://example.com/paper.jar""#, "")
        .replace(r#", "url": "https://example.com/LuckPerms.jar""#, "");
    fixture.write("servers/survival/server.json", text);
    let report = run(&fixture);
    let warnings = items(&report, Level::Warning, Code::JarNoUrl);
    assert_eq!(warnings.len(), 2);
    assert_eq!(warnings[0].message.as_deref(), Some("it has no url"));
    assert_eq!(
        warnings[1].path.as_deref(),
        Some("servers/survival/files/plugins/LuckPerms.jar")
    );
}

/// Changes the urls of the fixture.
fn set_urls(fixture: &Fixture, paper: &str, luckperms: &str) {
    let text = fixture
        .read("servers/survival/server.json")
        .replace("https://example.com/paper.jar", paper)
        .replace("https://example.com/LuckPerms.jar", luckperms);
    fixture.write("servers/survival/server.json", text);
}

#[test]
fn a_url_that_does_not_work_is_a_warning_unless_the_bucket_has_the_jar() {
    let (fixture, stub, urls) = (fixture(), Stub::start(), UrlSource::new());
    let served = |name: &str| format!("{}/files/{name}", stub.url);
    set_urls(&fixture, &served("paper.jar"), &served("gone.jar"));
    let files = [("paper.jar".to_owned(), b"paper".to_vec())];
    stub.state.lock().unwrap().files.extend(files);
    let places = Places {
        bucket: None,
        urls: Some(&urls),
    };
    let item = only(
        &ask(&fixture, &[Topic::Sources], places),
        Level::Warning,
        Code::UrlFailed,
    );
    assert_eq!(item.message.as_deref(), Some("its url answered 404"));
    assert_eq!(
        item.path.as_deref(),
        Some("servers/survival/files/plugins/LuckPerms.jar")
    );

    let bucket = MemoryStore::new();
    let jar = plugin_jar("LuckPerms", "5.5.95");
    bucket.put(Kind::Jar, &sha256(&jar), &jar).unwrap();
    let places = Places {
        bucket: Some(&bucket),
        ..places
    };
    let report = ask(&fixture, &[Topic::Sources], places);
    assert_eq!(problems(&report), []);
    only(&report, Level::Info, Code::UrlFailed);
}

#[test]
fn without_a_connection_the_urls_are_one_warning() {
    let (fixture, urls) = (fixture(), UrlSource::new());
    // A port that was free a moment ago: nobody listens there.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let nobody = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    set_urls(&fixture, &format!("{nobody}/a"), &format!("{nobody}/b"));
    let places = Places {
        bucket: None,
        urls: Some(&urls),
    };
    let item = only(&ask(&fixture, &[], places), Level::Warning, Code::UrlFailed);
    let message = item.message.unwrap();
    assert!(message.starts_with("cannot check 2 urls: "), "{message}");
}

#[test]
fn each_question_answers_only_its_own() {
    let fixture = fixture();
    fixture.write("servers/survival/files/eula.txt", "x");
    fixture.write("servers/survival/files/paper.jar", b"changed");
    fixture.write("servers/survival/files/.gitignore", "*\n");
    let text = fixture
        .read("servers/survival/server.json")
        .replace(r#", "url": "https://example.com/paper.jar""#, "");
    fixture.write("servers/survival/server.json", text);
    let codes = |topics: &[Topic]| -> Vec<_> {
        let report = ask(&fixture, topics, Places::default());
        let found = problems(&report).into_iter();
        found.map(|(_, code, _)| code).collect()
    };
    assert_eq!(codes(&[Topic::Rules]), [Code::NoRule]);
    assert_eq!(codes(&[Topic::Sources]), [Code::JarNoUrl]);
    assert_eq!(codes(&[Topic::Jars]), [Code::JarHashMismatch]);
    assert_eq!(codes(&[Topic::Git]), [Code::GitignoreStale]);
    let all = [
        Code::NoRule,
        Code::JarNoUrl,
        Code::JarHashMismatch,
        Code::GitignoreStale,
    ];
    assert_eq!(codes(&[]), all);
    assert_eq!(codes(&[Topic::Git, Topic::Rules]), [all[0], all[3]]);
    let report = run(&fixture);
    assert_eq!(report.items().last().unwrap().topic, Some(Topic::Git));
}

#[test]
fn an_empty_manifest_is_a_warning_when_the_plugin_has_a_folder() {
    let fixture = fixture();
    let manifest = "manifests/survival/plugins/LuckPerms.json";
    fixture.write(manifest, r#"{ "manifestVersion": 1, "rules": [] }"#);
    sync_rules(&fixture);
    let report = run(&fixture);
    let item = only(&report, Level::Warning, Code::ManifestEmpty);
    assert_eq!(item.path.as_deref(), Some(manifest));
    assert_eq!(
        item.message.as_deref(),
        Some("the manifest has no rules for 1 file")
    );
    // The same problem is not told twice.
    assert_eq!(items(&report, Level::Warning, Code::NoRule).len(), 0);
    assert_eq!(items(&report, Level::Info, Code::NoRule).len(), 1);

    let folder = fixture
        .root()
        .join("servers/survival/files/plugins/LuckPerms");
    std::fs::remove_dir_all(folder).unwrap();
    assert_eq!(problems(&run(&fixture)), []);
}

#[test]
fn jars_in_plugins_are_checked() {
    let fixture = fixture();
    fixture.write(
        "servers/survival/files/plugins/LuckPerms-old.jar",
        plugin_jar("luckperms", "5.0"),
    );
    fixture.write("servers/survival/files/plugins/Broken.jar", b"not a zip");
    let report = run(&fixture);
    let unpinned: Vec<_> = items(&report, Level::Error, Code::JarUnpinned)
        .into_iter()
        .map(|item| item.path.clone().unwrap())
        .collect();
    assert_eq!(
        unpinned,
        [
            "servers/survival/files/plugins/Broken.jar",
            "servers/survival/files/plugins/LuckPerms-old.jar",
        ]
    );
    only(&report, Level::Error, Code::JarInvalid);
    let duplicate = only(&report, Level::Error, Code::JarDuplicate);
    assert_eq!(
        duplicate.message.as_deref(),
        Some("plugin LuckPerms is also in LuckPerms-old.jar")
    );

    let fixture = self::fixture();
    let other = plugin_jar("LuckPerms", "5.6.0");
    fixture.write("servers/survival/files/plugins/LuckPerms.jar", &other);
    let text = fixture.read("servers/survival/server.json").replace(
        &sha256(&plugin_jar("LuckPerms", "5.5.95")).to_string(),
        sha256(&other).as_ref(),
    );
    fixture.write("servers/survival/server.json", text);
    let item = only(&run(&fixture), Level::Error, Code::JarPinMismatch);
    assert_eq!(
        item.message.as_deref(),
        Some("the jar says LuckPerms 5.6.0, the pin says LuckPerms 5.5.95")
    );
}

#[test]
fn broken_and_missing_files_are_reported_and_validation_goes_on() {
    let fixture = fixture();
    fixture.write(
        "manifests/survival/plugins/LuckPerms.json",
        r#"{ "manifestVersion": 1, "rules": [], "category": 1 }"#,
    );
    fixture.write("servers/hub/server.json", "{");
    fixture.write(
        "manifests/old/server.rules.json",
        r#"{ "manifestVersion": 1, "rules": [] }"#,
    );
    fixture.write(
        "manifests/survival/plugins/Removed.json",
        r#"{ "manifestVersion": 1, "rules": [] }"#,
    );
    std::fs::create_dir_all(fixture.root().join("servers/Bad Name")).unwrap();
    let report = run(&fixture);
    let invalid: Vec<_> = items(&report, Level::Error, Code::InvalidFile)
        .into_iter()
        .map(|item| (item.path.clone().unwrap(), item.message.clone().unwrap()))
        .collect();
    assert_eq!(invalid.len(), 3, "{invalid:#?}");
    assert_eq!(invalid[0].0, "servers/Bad Name/");
    assert_eq!(invalid[1].0, "servers/hub/server.json");
    assert!(
        invalid[1].1.starts_with("EOF while parsing"),
        "{}",
        invalid[1].1
    );
    assert_eq!(invalid[2].0, "manifests/survival/plugins/LuckPerms.json");
    assert!(
        invalid[2].1.contains("unknown field `category`"),
        "{}",
        invalid[2].1
    );
    let unused: Vec<_> = items(&report, Level::Warning, Code::ManifestUnused)
        .into_iter()
        .map(|item| item.path.clone().unwrap())
        .collect();
    assert_eq!(
        unused,
        ["manifests/old/", "manifests/survival/plugins/Removed.json"]
    );
    // Without all the manifests, the .gitignore cannot be checked.
    assert_eq!(
        items(&report, Level::Error, Code::GitignoreStale),
        Vec::<&Item>::new()
    );

    std::fs::remove_file(
        fixture
            .root()
            .join("manifests/survival/plugins/LuckPerms.json"),
    )
    .unwrap();
    let report = run(&fixture);
    let missing = only(&report, Level::Error, Code::ManifestMissing);
    assert_eq!(
        missing.path.as_deref(),
        Some("manifests/survival/plugins/LuckPerms.json")
    );
}

#[test]
fn one_server_skips_the_network_checks() {
    let fixture = fixture();
    fixture.write("manifests/old/server.rules.json", "{}");
    let survival: ServerName = "survival".parse().unwrap();
    let report = validate(
        &fixture.network,
        &ValidateRequest {
            server: Some(survival),
            topics: BTreeSet::new(),
        },
        Places::default(),
    )
    .unwrap();
    assert_eq!(
        items(&report, Level::Warning, Code::ManifestUnused),
        Vec::<&Item>::new()
    );
    let error = validate(
        &fixture.network,
        &ValidateRequest {
            server: Some("hub".parse().unwrap()),
            topics: BTreeSet::new(),
        },
        Places::default(),
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "there is no server hub");
}

#[test]
fn a_schema_of_another_mcnet_is_a_warning() {
    let fixture = fixture();
    let schema = "schema/server.schema.json";
    // Only the line endings differ.
    let text = fixture.read(schema).replace('\n', "\r\n");
    fixture.write(schema, &text);
    assert_eq!(problems(&run(&fixture)), []);
    fixture.write(schema, text.replace("loader", "lodaer"));
    let item = only(&run(&fixture), Level::Warning, Code::SchemaStale);
    assert_eq!(item.path.as_deref(), Some(schema));
}

#[test]
fn root_files_are_checked() {
    let fixture = fixture();
    fixture.write(".gitignore", ".env\n");
    fixture.write(".env.example", "OTHER=\n");
    let report = run(&fixture);
    let item = only(&report, Level::Error, Code::RootGitignore);
    assert_eq!(
        item.message.as_deref(),
        Some("the root .gitignore does not ignore *.jar")
    );
    let item = only(&report, Level::Warning, Code::EnvExampleMissing);
    assert_eq!(
        item.message.as_deref(),
        Some("RCON_PASSWORD is declared in manifests/survival/server.rules.json but missing")
    );
}

#[test]
fn a_declared_secret_must_hold_its_placeholder() {
    let fixture = fixture();
    fixture.write(
        "servers/survival/files/server.properties",
        "rcon.password=fake-left-value\n",
    );
    let item = only(&run(&fixture), Level::Error, Code::SecretPlaintext);
    assert_eq!(
        item.path.as_deref(),
        Some("servers/survival/files/server.properties (key rcon.password)")
    );
    assert_eq!(
        item.message.as_deref(),
        Some("declared secret holds a value instead of ${RCON_PASSWORD}")
    );
}

#[test]
fn a_declared_secret_must_be_in_its_file() {
    let fixture = fixture();
    fixture.write("servers/survival/files/server.properties", "motd=x\n");
    let item = only(&run(&fixture), Level::Error, Code::SecretMissing);
    assert_eq!(
        item.message.as_deref(),
        Some("the declared secret is not in the file")
    );
    std::fs::remove_file(
        fixture
            .root()
            .join("servers/survival/files/server.properties"),
    )
    .unwrap();
    let item = only(&run(&fixture), Level::Error, Code::SecretMissing);
    assert_eq!(
        item.path.as_deref(),
        Some("servers/survival/files/server.properties")
    );
}

#[test]
fn plaintext_secrets_in_git_files_are_errors() {
    let fixture = fixture();
    fixture.write(
        "servers/survival/files/plugins/LuckPerms/config.yml",
        "data:\n  password: fake-db-pass\n  username: steve\n",
    );
    // Ignored files and translations are not looked at.
    fixture.write(
        "servers/survival/files/logs/latest.yml",
        "password: fake-db-pass\n",
    );
    fixture.write(
        "servers/survival/files/plugins/LuckPerms/lang/en.yml",
        "wrong-password: '&cWrong password'\npassword: fake-message\n",
    );
    sync_rules(&fixture);
    let item = only(&run(&fixture), Level::Error, Code::SecretPlaintext);
    assert_eq!(
        item.path.as_deref(),
        Some("servers/survival/files/plugins/LuckPerms/config.yml (key data.password)")
    );
    assert_eq!(
        item.help.as_deref(),
        Some("declare it in secrets and use ${VARIABLE} instead of the value")
    );
}

#[test]
fn a_declared_value_copied_elsewhere_is_found() {
    let fixture = fixture();
    fixture.write(".env", "RCON_PASSWORD=fake-copied-value\n");
    fixture.write(
        "servers/survival/files/plugins/LuckPerms/config.yml",
        "remote:\n  login: fake-copied-value\n",
    );
    let report = run(&fixture);
    let item = only(&report, Level::Error, Code::SecretPlaintext);
    assert_eq!(
        item.path.as_deref(),
        Some("servers/survival/files/plugins/LuckPerms/config.yml (key remote.login)")
    );
    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("fake-copied-value"));
}
