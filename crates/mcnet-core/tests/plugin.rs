//! `mcnet plugin add`, `plugin update` and `plugin remove`.

mod common;

use mcnet_core::Error;
use mcnet_core::jar::sha256;
use mcnet_core::model::{Manifest, Server, Url};
use mcnet_core::ops::plugin::{
    AddRequest, RemoveRequest, UpdateRequest, add, list, remove, update,
};
use mcnet_core::ops::server;
use mcnet_core::ops::{Always, Answer};
use mcnet_core::report::{Code, Level, Report};
use mcnet_core::resolve::{
    JarSource, Options, ResolveContext, ResolveError, Resolved, Resolver, Resolvers,
};

use common::{Fixture, changes, items, jar, plugin_jar, write};

/// A network with server `survival` and no plugins.
fn fixture() -> Fixture {
    let fixture = Fixture::new();
    let runtime = fixture.outside("downloads/paper.jar");
    write(&runtime, b"paper");
    server::add(
        &fixture.network,
        &server::AddRequest {
            name: "survival".parse().unwrap(),
            runtime: vec![JarSource::File(runtime)],
            minecraft: Some("26.3".parse().unwrap()),
            proxy: false,
            loader: None,
            from: None,
            dry_run: false,
        },
        &Resolvers::new(),
    )
    .unwrap();
    fixture
}

/// Writes a jar outside the network and returns its path as a source.
fn download(fixture: &Fixture, file: &str, bytes: &[u8]) -> JarSource {
    let path = fixture.outside(&format!("downloads/{file}"));
    write(&path, bytes);
    JarSource::File(path)
}

fn add_request(source: JarSource) -> AddRequest {
    AddRequest {
        server: "survival".parse().unwrap(),
        source,
        options: Options::new(),
        name: None,
        version: None,
        dry_run: false,
    }
}

fn update_request(source: JarSource) -> UpdateRequest {
    UpdateRequest {
        server: "survival".parse().unwrap(),
        source,
        options: Options::new(),
        name: None,
        version: None,
        dry_run: false,
    }
}

fn remove_request(name: &str, yes: bool) -> RemoveRequest {
    RemoveRequest {
        server: "survival".parse().unwrap(),
        name: name.to_owned(),
        yes,
        dry_run: false,
    }
}

fn add_luckperms(fixture: &Fixture) -> Report {
    let source = download(
        fixture,
        "LuckPerms-5.5.95.jar",
        &plugin_jar("LuckPerms", "5.5.95"),
    );
    add(&fixture.network, &add_request(source), &Resolvers::new()).unwrap()
}

fn server_json(fixture: &Fixture) -> Server {
    Server::from_json(&fixture.read("servers/survival/server.json")).unwrap()
}

fn invalid(error: &Error) -> (String, Option<String>) {
    let help = error.help();
    (error.to_string(), help)
}

#[test]
fn add_copies_and_pins_the_jar_with_an_empty_manifest() {
    let fixture = fixture();
    let report = add_luckperms(&fixture);
    assert_eq!(
        changes(&report),
        [
            (
                Code::Copy,
                "servers/survival/files/plugins/LuckPerms-5.5.95.jar".to_owned()
            ),
            (Code::Pin, "servers/survival/server.json".to_owned()),
            (Code::Update, "servers/survival/server.json".to_owned()),
            (
                Code::Create,
                "manifests/survival/plugins/LuckPerms.json".to_owned()
            ),
        ]
    );
    let plugin = server_json(&fixture).plugins()[0].clone();
    assert_eq!(plugin.name.as_str(), "LuckPerms");
    assert_eq!(plugin.path.as_str(), "plugins/LuckPerms-5.5.95.jar");
    assert_eq!(plugin.version.as_str(), "5.5.95");
    assert_eq!(plugin.sha256, sha256(&plugin_jar("LuckPerms", "5.5.95")));
    assert_eq!(plugin.url, None);
    let manifest =
        Manifest::from_json(&fixture.read("manifests/survival/plugins/LuckPerms.json")).unwrap();
    assert_eq!(manifest.rules(), []);
    assert_eq!(report.data()["plugin"], "LuckPerms");
    assert_eq!(report.data()["previous"], serde_json::Value::Null);
}

#[test]
fn a_dry_run_changes_nothing() {
    let fixture = fixture();
    let before = fixture.read("servers/survival/server.json");
    let source = download(&fixture, "LuckPerms.jar", &plugin_jar("LuckPerms", "1"));
    let mut request = add_request(source);
    request.dry_run = true;
    let report = add(&fixture.network, &request, &Resolvers::new()).unwrap();
    assert_eq!(report.count(Level::Change), 4);
    assert_eq!(fixture.read("servers/survival/server.json"), before);
    assert!(!fixture.exists("servers/survival/files/plugins/LuckPerms.jar"));
    assert!(!fixture.exists("manifests/survival/plugins/LuckPerms.json"));
}

#[test]
fn add_refuses_a_plugin_already_on_the_server() {
    let fixture = fixture();
    add_luckperms(&fixture);
    let source = download(&fixture, "lp.jar", &plugin_jar("luckperms", "5.5.96"));
    let error = add(&fixture.network, &add_request(source), &Resolvers::new()).unwrap_err();
    let (message, help) = invalid(&error);
    assert_eq!(message, "plugin LuckPerms is already on server survival");
    assert!(help.unwrap().starts_with("use mcnet plugin update "));
}

#[test]
fn add_refuses_a_second_copy_of_a_plugin_in_plugins() {
    let fixture = fixture();
    fixture.write(
        "servers/survival/files/plugins/old-luckperms.jar",
        plugin_jar("LuckPerms", "5.0"),
    );
    let source = download(
        &fixture,
        "LuckPerms.jar",
        &plugin_jar("LuckPerms", "5.5.95"),
    );
    let error = add(&fixture.network, &add_request(source), &Resolvers::new()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "servers/survival/files/plugins/old-luckperms.jar is also plugin LuckPerms"
    );
}

#[test]
fn add_refuses_another_file_with_the_same_name() {
    let fixture = fixture();
    fixture.write("servers/survival/files/plugins/LuckPerms.jar", b"other");
    let source = download(
        &fixture,
        "LuckPerms.jar",
        &plugin_jar("LuckPerms", "5.5.95"),
    );
    let error = add(&fixture.network, &add_request(source), &Resolvers::new()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "servers/survival/files/plugins/LuckPerms.jar already exists"
    );
}

#[test]
fn add_adopts_a_jar_already_in_place() {
    let fixture = fixture();
    fixture.write(
        "servers/survival/files/plugins/LuckPerms.jar",
        plugin_jar("LuckPerms", "5.5.95"),
    );
    let source = JarSource::File(
        fixture
            .root()
            .join("servers/survival/files/plugins/LuckPerms.jar"),
    );
    let report = add(&fixture.network, &add_request(source), &Resolvers::new()).unwrap();
    assert_eq!(items(&report, Level::Change, Code::Copy).len(), 0);
    assert_eq!(server_json(&fixture).plugins().len(), 1);
}

#[test]
fn add_keeps_a_manifest_already_there_and_its_rules() {
    let fixture = fixture();
    fixture.write(
        "manifests/survival/plugins/LuckPerms.json",
        r#"{ "manifestVersion": 1, "rules": [{ "path": "plugins/LuckPerms/config.yml", "to": "git" }] }"#,
    );
    let report = add_luckperms(&fixture);
    let kept = &items(&report, Level::Info, Code::ManifestUnused)[0];
    assert_eq!(
        kept.message.as_deref(),
        Some("kept the manifest that was already there, with 1 rule")
    );
    assert!(
        changes(&report).contains(&(Code::Update, "servers/survival/files/.gitignore".to_owned()))
    );
    assert!(
        fixture
            .read("servers/survival/files/.gitignore")
            .contains("!/plugins/LuckPerms/config.yml")
    );
}

#[test]
fn a_jar_without_a_descriptor_needs_a_name_and_a_version() {
    let fixture = fixture();
    let source = download(&fixture, "premium.jar", &jar(&[("a.class", "")]));
    let error = add(
        &fixture.network,
        &add_request(source.clone()),
        &Resolvers::new(),
    )
    .unwrap_err();
    assert_eq!(
        invalid(&error),
        (
            "premium.jar has no name in a plugin.yml, paper-plugin.yml or velocity-plugin.json"
                .to_owned(),
            Some("pass --name <name>".to_owned())
        )
    );
    let mut request = add_request(source);
    request.name = Some("Premium".parse().unwrap());
    request.version = Some("1.0".parse().unwrap());
    add(&fixture.network, &request, &Resolvers::new()).unwrap();
    let plugin = server_json(&fixture).plugins()[0].clone();
    assert_eq!(
        (plugin.name.as_str(), plugin.version.as_str()),
        ("Premium", "1.0")
    );
}

#[test]
fn flags_may_not_contradict_the_descriptor() {
    let fixture = fixture();
    let source = download(
        &fixture,
        "LuckPerms.jar",
        &plugin_jar("LuckPerms", "5.5.95"),
    );
    let mut request = add_request(source);
    request.version = Some("6.0".parse().unwrap());
    let error = add(&fixture.network, &request, &Resolvers::new()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "LuckPerms.jar says its version is 5.5.95, not 6.0"
    );
}

#[test]
fn add_refuses_a_file_that_is_not_a_jar() {
    let fixture = fixture();
    let source = download(&fixture, "LuckPerms.zip", &plugin_jar("LuckPerms", "1"));
    let error = add(&fixture.network, &add_request(source), &Resolvers::new()).unwrap_err();
    assert_eq!(error.to_string(), "LuckPerms.zip is not a .jar file");
    let source = download(&fixture, "broken.jar", b"not a zip");
    let error = add(&fixture.network, &add_request(source), &Resolvers::new()).unwrap_err();
    assert!(error.to_string().starts_with("cannot read broken.jar: "));
}

/// A resolver that serves one `LuckPerms` jar and knows its url.
struct Fake;

impl Resolver for Fake {
    fn scheme(&self) -> &'static str {
        "fake"
    }

    fn options(&self) -> &[&str] {
        &["loader"]
    }

    fn resolve(
        &self,
        spec: &str,
        options: &Options,
        context: &ResolveContext,
    ) -> Result<Resolved, ResolveError> {
        if spec != "luckperms" {
            return Err(ResolveError {
                message: format!("no project {spec}"),
                help: Some("check the name".to_owned()),
            });
        }
        assert_eq!(options["loader"], "paper");
        assert_eq!(context.minecraft.as_ref().unwrap().as_str(), "26.3");
        Ok(Resolved {
            file_name: "LuckPerms-Bukkit-5.5.96.jar".to_owned(),
            bytes: plugin_jar("LuckPerms", "5.5.96"),
            url: Some(fake_url()),
            version: None,
            loader: None,
        })
    }

    fn identify(&self, jar: &[u8]) -> Result<Option<Url>, ResolveError> {
        Ok((jar == plugin_jar("LuckPerms", "5.5.95")).then(fake_url))
    }
}

fn fake_url() -> Url {
    "https://example.com/LuckPerms.jar".parse().unwrap()
}

#[test]
fn a_scheme_goes_to_its_resolver() {
    let fixture = fixture();
    let resolvers = Resolvers::new().with(Box::new(Fake));
    let mut request = add_request(JarSource::parse("fake:luckperms"));
    request
        .options
        .insert("loader".to_owned(), "paper".to_owned());
    add(&fixture.network, &request, &resolvers).unwrap();
    let plugin = server_json(&fixture).plugins()[0].clone();
    assert_eq!(plugin.path.as_str(), "plugins/LuckPerms-Bukkit-5.5.96.jar");
    assert_eq!(plugin.url, Some(fake_url()));

    let error = add(
        &fixture.network,
        &add_request(JarSource::parse("fake:nothing")),
        &resolvers,
    )
    .unwrap_err();
    assert_eq!(
        invalid(&error),
        (
            "fake: no project nothing".to_owned(),
            Some("check the name".to_owned())
        )
    );
}

#[test]
fn a_resolver_gives_a_local_jar_its_url() {
    let fixture = fixture();
    let source = download(
        &fixture,
        "LuckPerms-5.5.95.jar",
        &plugin_jar("LuckPerms", "5.5.95"),
    );
    let resolvers = Resolvers::new().with(Box::new(Fake));
    add(&fixture.network, &add_request(source), &resolvers).unwrap();
    assert_eq!(server_json(&fixture).plugins()[0].url, Some(fake_url()));
}

#[test]
fn unknown_schemes_and_options_are_refused() {
    let fixture = fixture();
    let error = add(
        &fixture.network,
        &add_request(JarSource::parse("modrinth:luckperms")),
        &Resolvers::new(),
    )
    .unwrap_err();
    assert_eq!(
        invalid(&error),
        (
            "unknown source modrinth:".to_owned(),
            Some("pass the path of a jar file".to_owned())
        )
    );

    let resolvers = Resolvers::new().with(Box::new(Fake));
    let mut request = add_request(JarSource::parse("fake:luckperms"));
    request.options.insert("game".to_owned(), "x".to_owned());
    let error = add(&fixture.network, &request, &resolvers).unwrap_err();
    assert_eq!(error.to_string(), "fake: does not take --game");

    let source = download(&fixture, "LuckPerms.jar", &plugin_jar("LuckPerms", "1"));
    let mut request = add_request(source);
    request
        .options
        .insert("loader".to_owned(), "paper".to_owned());
    let error = add(&fixture.network, &request, &resolvers).unwrap_err();
    assert_eq!(
        error.to_string(),
        "--loader only applies to a scheme:spec source"
    );
}

#[test]
fn update_replaces_the_jar_and_keeps_the_manifest() {
    let fixture = fixture();
    add_luckperms(&fixture);
    fixture.write(
        "manifests/survival/plugins/LuckPerms.json",
        r#"{ "manifestVersion": 1, "rules": [{ "path": "plugins/LuckPerms/**", "to": "git" }] }"#,
    );
    let manifest = fixture.read("manifests/survival/plugins/LuckPerms.json");
    let source = download(
        &fixture,
        "LuckPerms-5.5.96.jar",
        &plugin_jar("LuckPerms", "5.5.96"),
    );
    let report = update(&fixture.network, &update_request(source), &Resolvers::new()).unwrap();
    assert_eq!(
        changes(&report),
        [
            (
                Code::Copy,
                "servers/survival/files/plugins/LuckPerms-5.5.96.jar".to_owned()
            ),
            (
                Code::Delete,
                "servers/survival/files/plugins/LuckPerms-5.5.95.jar".to_owned()
            ),
            (Code::Pin, "servers/survival/server.json".to_owned()),
            (Code::Update, "servers/survival/server.json".to_owned()),
        ]
    );
    let pins = &items(&report, Level::Change, Code::Pin)[0];
    assert_eq!(
        pins.message.as_deref(),
        Some("LuckPerms 5.5.96 in servers/survival/server.json (was 5.5.95)")
    );
    assert!(!fixture.exists("servers/survival/files/plugins/LuckPerms-5.5.95.jar"));
    let plugin = server_json(&fixture).plugins()[0].clone();
    assert_eq!(plugin.path.as_str(), "plugins/LuckPerms-5.5.96.jar");
    assert_eq!(plugin.version.as_str(), "5.5.96");
    assert_eq!(
        fixture.read("manifests/survival/plugins/LuckPerms.json"),
        manifest
    );
    assert_eq!(report.data()["previous"]["version"], "5.5.95");
}

#[test]
fn update_of_the_same_jar_changes_nothing() {
    let fixture = fixture();
    add_luckperms(&fixture);
    let source = download(
        &fixture,
        "LuckPerms-5.5.95.jar",
        &plugin_jar("LuckPerms", "5.5.95"),
    );
    let report = update(&fixture.network, &update_request(source), &Resolvers::new()).unwrap();
    assert_eq!(changes(&report), []);
    assert_eq!(
        items(&report, Level::Info, Code::Pin)[0].message.as_deref(),
        Some("LuckPerms 5.5.95 is already pinned to this jar")
    );
}

#[test]
fn update_needs_the_plugin_on_the_server() {
    let fixture = fixture();
    let source = download(&fixture, "LuckPerms.jar", &plugin_jar("LuckPerms", "1"));
    let error = update(&fixture.network, &update_request(source), &Resolvers::new()).unwrap_err();
    let (message, help) = invalid(&error);
    assert_eq!(message, "plugin LuckPerms is not on server survival");
    assert!(help.unwrap().starts_with("use mcnet plugin add "));
}

#[test]
fn update_refuses_a_jar_that_renames_the_plugin() {
    let fixture = fixture();
    add_luckperms(&fixture);
    let source = download(&fixture, "lp.jar", &plugin_jar("luckperms", "5.5.96"));
    let error = update(&fixture.network, &update_request(source), &Resolvers::new()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the jar names itself luckperms, the pin says LuckPerms"
    );
}

#[test]
fn update_may_change_only_the_case_of_the_file_name() {
    let fixture = fixture();
    let source = download(
        &fixture,
        "luckperms.jar",
        &plugin_jar("LuckPerms", "5.5.95"),
    );
    add(&fixture.network, &add_request(source), &Resolvers::new()).unwrap();
    let source = download(
        &fixture,
        "LuckPerms.jar",
        &plugin_jar("LuckPerms", "5.5.96"),
    );
    update(&fixture.network, &update_request(source), &Resolvers::new()).unwrap();
    let names: Vec<_> = std::fs::read_dir(fixture.root().join("servers/survival/files/plugins"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["LuckPerms.jar"]);
    assert_eq!(
        std::fs::read(
            fixture
                .root()
                .join("servers/survival/files/plugins/LuckPerms.jar")
        )
        .unwrap(),
        plugin_jar("LuckPerms", "5.5.96")
    );
}

/// `LuckPerms` with rules for its config and data, files of its own, a data
/// folder, a file another rule owns, and a file no rule decides.
fn fixture_with_data() -> Fixture {
    let fixture = fixture();
    add_luckperms(&fixture);
    fixture.write(
        "manifests/survival/server.rules.json",
        r#"{ "manifestVersion": 1, "rules": [{ "path": "plugins/LuckPerms/shared.yml", "to": "git" }] }"#,
    );
    fixture.write(
        "manifests/survival/plugins/LuckPerms.json",
        r#"{ "manifestVersion": 1, "rules": [
            { "path": "plugins/LuckPerms/*.yml", "to": "git" },
            { "path": "plugins/LuckPerms/data/**", "to": "ignore" },
            { "path": "luckperms.log", "to": "ignore" }
        ] }"#,
    );
    for file in [
        "plugins/LuckPerms/config.yml",
        "plugins/LuckPerms/shared.yml",
        "plugins/LuckPerms/notes.txt",
        "plugins/LuckPerms/data/a.db",
        "plugins/LuckPerms/data/users/b.db",
        "luckperms.log",
    ] {
        fixture.write(&format!("servers/survival/files/{file}"), "1234");
    }
    fixture
}

#[test]
fn remove_deletes_what_the_plugin_owns_by_its_rules() {
    let fixture = fixture_with_data();
    let report = remove(
        &fixture.network,
        &remove_request("luckperms", true),
        &Always(Answer::No),
    )
    .unwrap();
    assert_eq!(
        changes(&report),
        [
            (
                Code::Delete,
                "servers/survival/files/plugins/LuckPerms-5.5.95.jar".to_owned()
            ),
            (
                Code::Delete,
                "servers/survival/files/luckperms.log".to_owned()
            ),
            (
                Code::Delete,
                "servers/survival/files/plugins/LuckPerms/config.yml".to_owned()
            ),
            (
                Code::Delete,
                "servers/survival/files/plugins/LuckPerms/data".to_owned()
            ),
            (
                Code::Delete,
                "manifests/survival/plugins/LuckPerms.json".to_owned()
            ),
            (Code::Unpin, "servers/survival/server.json".to_owned()),
            (Code::Update, "servers/survival/server.json".to_owned()),
            (Code::Update, "servers/survival/files/.gitignore".to_owned()),
        ]
    );
    let data = &items(&report, Level::Change, Code::Delete)[3];
    assert_eq!(
        data.message.as_deref(),
        Some("servers/survival/files/plugins/LuckPerms/data/ (2 files, 8 B)")
    );
    assert_eq!(server_json(&fixture).plugins(), []);
    for gone in [
        "servers/survival/files/luckperms.log",
        "servers/survival/files/plugins/LuckPerms/config.yml",
        "servers/survival/files/plugins/LuckPerms/data",
        "manifests/survival/plugins/LuckPerms.json",
    ] {
        assert!(!fixture.exists(gone), "{gone}");
    }
    // The server's rule owns shared.yml; no rule decides notes.txt.
    assert!(fixture.exists("servers/survival/files/plugins/LuckPerms/shared.yml"));
    assert!(fixture.exists("servers/survival/files/plugins/LuckPerms/notes.txt"));
    let left = &items(&report, Level::Warning, Code::NoRule)[0];
    assert_eq!(
        left.message.as_deref(),
        Some("2 files stay: no rule of manifests/survival/plugins/LuckPerms.json decides them")
    );
    assert!(
        !fixture
            .read("servers/survival/files/.gitignore")
            .contains("LuckPerms/*.yml")
    );
}

#[test]
fn remove_asks_first() {
    let fixture = fixture_with_data();
    let error = remove(
        &fixture.network,
        &remove_request("LuckPerms", false),
        &Always(Answer::CannotAsk),
    )
    .unwrap_err();
    assert!(matches!(error, Error::NeedsConfirmation { .. }));
    let error = remove(
        &fixture.network,
        &remove_request("LuckPerms", false),
        &Always(Answer::No),
    )
    .unwrap_err();
    assert!(matches!(error, Error::Cancelled));
    assert_eq!(server_json(&fixture).plugins().len(), 1);
    assert!(fixture.exists("servers/survival/files/plugins/LuckPerms/data/a.db"));

    remove(
        &fixture.network,
        &remove_request("LuckPerms", false),
        &Always(Answer::Yes),
    )
    .unwrap();
    assert_eq!(server_json(&fixture).plugins(), []);
}

#[test]
fn remove_shows_what_it_will_delete() {
    struct Record(std::cell::RefCell<Vec<String>>);
    impl mcnet_core::ops::Confirm for Record {
        fn confirm(&self, prompt: &mcnet_core::ops::Prompt) -> Answer {
            self.0.replace(prompt.details.clone());
            Answer::No
        }
    }
    let fixture = fixture_with_data();
    let record = Record(std::cell::RefCell::default());
    let _ = remove(
        &fixture.network,
        &remove_request("LuckPerms", false),
        &record,
    );
    assert_eq!(
        record.0.into_inner(),
        [
            "servers/survival/files/plugins/LuckPerms-5.5.95.jar",
            "servers/survival/files/luckperms.log",
            "servers/survival/files/plugins/LuckPerms/config.yml",
            "servers/survival/files/plugins/LuckPerms/data/ (2 files, 8 B)",
            "manifests/survival/plugins/LuckPerms.json",
        ]
    );
}

#[test]
fn remove_in_a_dry_run_deletes_nothing() {
    let fixture = fixture_with_data();
    let mut request = remove_request("LuckPerms", false);
    request.dry_run = true;
    let report = remove(&fixture.network, &request, &Always(Answer::CannotAsk)).unwrap();
    assert!(report.is_dry_run());
    assert_eq!(server_json(&fixture).plugins().len(), 1);
    assert!(fixture.exists("servers/survival/files/plugins/LuckPerms/data/a.db"));
}

#[test]
fn remove_needs_a_plugin_on_the_server() {
    let fixture = fixture();
    let error = remove(
        &fixture.network,
        &remove_request("LuckPerms", true),
        &Always(Answer::Yes),
    )
    .unwrap_err();
    assert_eq!(
        invalid(&error),
        (
            "there is no plugin LuckPerms on server survival".to_owned(),
            Some("the plugins are listed in servers/survival/server.json".to_owned())
        )
    );
}

#[test]
fn plugin_commands_refuse_a_running_server() {
    let fixture = fixture();
    add_luckperms(&fixture);
    fixture.write("servers/survival/files/world/session.lock", "x");
    let Some(_held) = common::hold_lock(
        &fixture
            .root()
            .join("servers/survival/files/world/session.lock"),
    ) else {
        return;
    };
    let running = "server survival is running: servers/survival/files/world/session.lock is locked";
    let source = download(&fixture, "Other.jar", &plugin_jar("Other", "1"));
    let error = add(&fixture.network, &add_request(source), &Resolvers::new()).unwrap_err();
    assert_eq!(error.to_string(), running);
    let source = download(&fixture, "LP.jar", &plugin_jar("LuckPerms", "6"));
    let error = update(&fixture.network, &update_request(source), &Resolvers::new()).unwrap_err();
    assert_eq!(error.to_string(), running);
    let error = remove(
        &fixture.network,
        &remove_request("LuckPerms", true),
        &Always(Answer::Yes),
    )
    .unwrap_err();
    assert_eq!(error.to_string(), running);
}

#[test]
fn list_gives_the_plugins_by_name_and_skips_a_broken_server() {
    let fixture = fixture();
    for name in ["vault", "LuckPerms"] {
        let source = download(&fixture, &format!("{name}.jar"), &plugin_jar(name, "1"));
        add(&fixture.network, &add_request(source), &Resolvers::new()).unwrap();
    }
    let survival = "survival".parse().unwrap();
    let (report, plugins) = list(&fixture.network, Some(&survival)).unwrap();
    assert!(report.ok());
    let names: Vec<_> = plugins.iter().map(|plugin| plugin.name.as_str()).collect();
    assert_eq!(names, ["LuckPerms", "vault"]);
    assert_eq!(plugins[0].url, None);
    assert_eq!(report.data()["plugins"][1]["path"], "plugins/vault.jar");

    fixture.write("servers/broken/server.json", "{");
    let (report, plugins) = list(&fixture.network, None).unwrap();
    assert_eq!(plugins.len(), 2);
    assert_eq!(items(&report, Level::Error, Code::InvalidFile).len(), 1);
    assert!(list(&fixture.network, Some(&"hub".parse().unwrap())).is_err());
}

#[test]
fn a_plugin_pinned_by_its_velocity_name_keeps_it() {
    let both = |version: &str| {
        let velocity = format!(r#"{{ "id": "chatvelocity", "version": "{version}" }}"#);
        let bukkit = format!("name: Chat\nversion: {version}\nmain: a.B\n");
        jar(&[
            ("plugin.yml", bukkit.as_str()),
            ("velocity-plugin.json", velocity.as_str()),
        ])
    };
    let fixture = fixture();
    let source = download(&fixture, "Chat.jar", &both("1"));
    add(&fixture.network, &add_request(source), &Resolvers::new()).unwrap();
    let survival = "survival".parse().unwrap();
    let pinned = || list(&fixture.network, Some(&survival)).unwrap().1;
    assert_eq!(pinned()[0].name.as_str(), "Chat");

    // As mcnet 0.6.0 and older named it.
    for (from, to) in [
        (
            "servers/survival/server.json",
            "servers/survival/server.json",
        ),
        (
            "manifests/survival/plugins/Chat.json",
            "manifests/survival/plugins/chatvelocity.json",
        ),
    ] {
        let text = fixture.read(from).replace("\"Chat\"", "\"chatvelocity\"");
        fixture.write(to, text);
    }
    let source = download(&fixture, "Chat.jar", &both("2"));
    update(&fixture.network, &update_request(source), &Resolvers::new()).unwrap();
    let plugins = pinned();
    assert_eq!(plugins.len(), 1);
    assert_eq!(plugins[0].name.as_str(), "chatvelocity");
    assert_eq!(plugins[0].version.as_str(), "2");
}
