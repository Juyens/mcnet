//! The Modrinth resolver against a local stub. No test reaches Modrinth.

mod common;
#[path = "common/modrinth.rs"]
mod mr;
#[path = "common/stub.rs"]
mod stub;

use mcnet_core::model::{Server, Text};
use mcnet_core::ops::plugin::{AddRequest, UpdateRequest, add, update};
use mcnet_core::ops::server;
use mcnet_core::report::{Code, Level, Report};
use mcnet_core::resolve::{
    JarSource, ModrinthResolver, Options, ResolveContext, ResolveError, Resolved, Resolver,
    Resolvers,
};
use serde_json::{Value, json};

use common::{Fixture, changes, items, plugin_jar, write};
use stub::Stub;

const PROJECT: &str = "/project/luckperms/version";

/// A stub with `LuckPerms` 5.5.95 (release), 5.5.96 (beta) and 5.5.71.
fn modrinth() -> Stub {
    let stub = Stub::start();
    mr::serve_loaders(&stub);
    let version = |id, number, kind, day, plain: &str| {
        mr::version(
            &stub,
            id,
            number,
            kind,
            &format!("2026-0{day}-01T00:00:00Z"),
            &format!("LuckPerms-Bukkit-{plain}.jar"),
            &plugin_jar("LuckPerms", plain),
        )
    };
    let versions = Value::from(vec![
        version("new00000", "v5.5.96-bukkit", "beta", 3, "5.5.96"),
        version("kDV5uNjT", "v5.5.95-bukkit", "release", 2, "5.5.95"),
        version("old00000", "v5.5.71-bukkit", "release", 1, "5.5.71"),
    ]);
    mr::serve(&stub, PROJECT, &versions);
    stub
}

fn paper() -> Options {
    Options::from([("loader".to_owned(), "paper".to_owned())])
}

fn resolve(stub: &Stub, spec: &str) -> Result<Resolved, ResolveError> {
    ModrinthResolver::with_api(mr::api(stub)).resolve(spec, &paper(), &ResolveContext::default())
}

fn error(stub: &Stub, spec: &str) -> ResolveError {
    resolve(stub, spec).unwrap_err()
}

#[test]
fn a_version_is_found_by_number_or_id() {
    let stub = modrinth();
    for spec in [
        "luckperms@5.5.95",
        "luckperms@v5.5.95",
        "luckperms@v5.5.95-bukkit",
        "luckperms@kDV5uNjT",
    ] {
        let jar = resolve(&stub, spec).unwrap();
        assert_eq!(jar.file_name, "LuckPerms-Bukkit-5.5.95.jar", "{spec}");
        assert_eq!(jar.bytes, plugin_jar("LuckPerms", "5.5.95"));
        assert_eq!(
            jar.url.unwrap().as_str(),
            format!("{}/files/LuckPerms-Bukkit-5.5.95.jar", stub.url)
        );
    }
    let state = stub.state.lock().unwrap();
    let asked = state
        .requests
        .iter()
        .find(|request| request.contains("/project/"))
        .unwrap();
    assert!(asked.contains("loaders=%5B%22paper%22%5D"), "{asked}");
    assert!(!asked.contains("game_versions"), "{asked}");
    let agent = concat!("mcnet/", env!("CARGO_PKG_VERSION"));
    assert!(
        state.agents.iter().all(|seen| seen == agent),
        "{:?}",
        state.agents
    );
}

#[test]
fn without_a_version_the_newest_release_for_the_game_wins() {
    let stub = modrinth();
    let context = ResolveContext {
        minecraft: Some("26.3".parse::<Text>().unwrap()),
        loader: None,
    };
    let jar = ModrinthResolver::with_api(mr::api(&stub))
        .resolve("luckperms", &paper(), &context)
        .unwrap();
    // The beta is newer but not a release.
    assert_eq!(jar.file_name, "LuckPerms-Bukkit-5.5.95.jar");
    let state = stub.state.lock().unwrap();
    assert!(
        state
            .requests
            .iter()
            .any(|request| request.contains("game_versions=%5B%2226.3%22%5D"))
    );
}

#[test]
fn what_cannot_be_resolved_says_why() {
    let stub = modrinth();
    let missing = error(&stub, "luckperms@9.9");
    assert_eq!(missing.message, "luckperms has no version 9.9 for paper");
    assert_eq!(
        missing.help.as_deref(),
        Some("some versions are v5.5.96-bukkit, v5.5.95-bukkit, v5.5.71-bukkit")
    );
    assert_eq!(
        error(&stub, "nothing@1").message,
        "Modrinth has no project nothing"
    );
    for spec in ["", "@1", "luckperms@", "..@1"] {
        assert!(
            error(&stub, spec)
                .message
                .ends_with("does not name a project"),
            "{spec}"
        );
    }
    let resolver = ModrinthResolver::with_api(mr::api(&stub));
    let context = ResolveContext::default();
    let no_loader = resolver
        .resolve("luckperms@5.5.95", &Options::new(), &context)
        .unwrap_err();
    assert_eq!(no_loader.message, "needs --loader");
    let context = ResolveContext {
        minecraft: None,
        loader: Some("paper".parse().unwrap()),
    };
    assert!(
        resolver
            .resolve("luckperms", &Options::new(), &context)
            .is_ok()
    );
    let wrong = Options::from([("loader".to_owned(), "papre".to_owned())]);
    let unknown = resolver
        .resolve("luckperms@5.5.95", &wrong, &context)
        .unwrap_err();
    assert_eq!(unknown.message, "Modrinth has no loader papre");
    // Only loaders of plugins are suggested.
    assert_eq!(
        unknown.help.as_deref(),
        Some("use one of bukkit, paper, velocity")
    );
}

#[test]
fn two_versions_with_one_number_need_the_full_name() {
    let stub = modrinth();
    let version = |id, number| {
        mr::version(
            &stub,
            id,
            number,
            "release",
            "2026-01-01T00:00:00Z",
            "a.jar",
            b"a",
        )
    };
    let versions = Value::from(vec![
        version("one", "1.0-bukkit"),
        version("two", "1.0-paper"),
    ]);
    mr::serve(&stub, PROJECT, &versions);
    let error = error(&stub, "luckperms@1.0");
    assert_eq!(
        error.message,
        "luckperms has several versions 1.0 for paper"
    );
    assert_eq!(
        error.help.as_deref(),
        Some("write one of them in full: 1.0-bukkit, 1.0-paper")
    );
    assert!(resolve(&stub, "luckperms@1.0-paper").is_ok());
}

#[test]
fn a_download_must_match_the_hash_and_stay_in_plugins() {
    let stub = modrinth();
    stub.state
        .lock()
        .unwrap()
        .files
        .insert("LuckPerms-Bukkit-5.5.95.jar".to_owned(), b"other".to_vec());
    assert_eq!(
        error(&stub, "luckperms@5.5.95").message,
        "LuckPerms-Bukkit-5.5.95.jar does not match the hash Modrinth gives"
    );
    let mut version = mr::version(
        &stub,
        "x",
        "1",
        "release",
        "2026-01-01T00:00:00Z",
        "a.jar",
        b"a",
    );
    version["files"][0]["filename"] = json!("../../evil.jar");
    mr::serve(&stub, PROJECT, &Value::from(vec![version]));
    assert_eq!(error(&stub, "luckperms@1").message, "version 1 has no jar");
}

#[test]
fn a_local_jar_is_identified_by_its_hash() {
    let stub = modrinth();
    let jar = plugin_jar("LuckPerms", "5.5.95");
    let version = mr::version(
        &stub,
        "k",
        "1",
        "release",
        "2026-01-01T00:00:00Z",
        "lp.jar",
        &jar,
    );
    mr::serve(
        &stub,
        &format!("/version_file/{}", mr::sha512(&jar)),
        &version,
    );
    let resolver = ModrinthResolver::with_api(mr::api(&stub));
    assert_eq!(
        resolver.identify(&jar).unwrap().unwrap().as_str(),
        format!("{}/files/lp.jar", stub.url)
    );
    assert_eq!(resolver.identify(b"unknown").unwrap(), None);
    assert!(
        stub.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .any(|request| request.ends_with("?algorithm=sha512"))
    );
}

#[test]
fn an_unreachable_api_is_an_error() {
    // Nothing listens on port 1.
    let resolver = ModrinthResolver::with_api("http://127.0.0.1:1/v2");
    let error = resolver.identify(b"jar").unwrap_err();
    assert!(
        error.message.starts_with("cannot reach Modrinth"),
        "{}",
        error.message
    );
}

/// A network with server `survival` on Minecraft 26.3 and no plugins.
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

fn resolvers(api: String) -> Resolvers {
    Resolvers::new().with(Box::new(ModrinthResolver::with_api(api)))
}

fn local(fixture: &Fixture, file: &str, bytes: &[u8]) -> JarSource {
    let path = fixture.outside(&format!("downloads/{file}"));
    write(&path, bytes);
    JarSource::File(path)
}

fn add_request(source: JarSource, options: Options) -> AddRequest {
    AddRequest {
        server: "survival".parse().unwrap(),
        source,
        options,
        name: None,
        version: None,
        dry_run: false,
    }
}

fn update_request(source: JarSource, options: Options) -> UpdateRequest {
    UpdateRequest {
        server: "survival".parse().unwrap(),
        source,
        options,
        name: None,
        version: None,
        dry_run: false,
    }
}

fn pinned_url(fixture: &Fixture) -> Option<String> {
    let server = Server::from_json(&fixture.read("servers/survival/server.json")).unwrap();
    server.plugins()[0]
        .url
        .as_ref()
        .map(|url| url.as_str().to_owned())
}

fn data_url(report: &Report) -> &Value {
    &report.data()["url"]
}

#[test]
fn plugin_add_and_update_take_jars_from_modrinth() {
    let stub = modrinth();
    let fixture = fixture();
    let resolvers = resolvers(mr::api(&stub));
    let source = JarSource::parse("modrinth:luckperms@5.5.71");
    add(&fixture.network, &add_request(source, paper()), &resolvers).unwrap();
    assert!(fixture.exists("servers/survival/files/plugins/LuckPerms-Bukkit-5.5.71.jar"));
    assert_eq!(
        pinned_url(&fixture).unwrap(),
        format!("{}/files/LuckPerms-Bukkit-5.5.71.jar", stub.url)
    );

    let source = JarSource::parse("modrinth:luckperms@5.5.95");
    update(
        &fixture.network,
        &update_request(source, paper()),
        &resolvers,
    )
    .unwrap();
    assert!(!fixture.exists("servers/survival/files/plugins/LuckPerms-Bukkit-5.5.71.jar"));
    assert_eq!(
        pinned_url(&fixture).unwrap(),
        format!("{}/files/LuckPerms-Bukkit-5.5.95.jar", stub.url)
    );
    // Resolved jars are not looked up by hash again.
    assert!(
        !stub
            .state
            .lock()
            .unwrap()
            .requests
            .iter()
            .any(|request| request.contains("/version_file/"))
    );
}

#[test]
fn a_local_jar_modrinth_knows_gets_its_url() {
    let stub = modrinth();
    let fixture = fixture();
    let jar = plugin_jar("LuckPerms", "5.5.95");
    let source = local(&fixture, "LuckPerms-Bukkit-5.5.95.jar", &jar);

    // Added while Modrinth does not know it.
    let resolvers = resolvers(mr::api(&stub));
    add(
        &fixture.network,
        &add_request(source.clone(), Options::new()),
        &resolvers,
    )
    .unwrap();
    assert_eq!(pinned_url(&fixture), None);

    // The same jar again adds the url and changes nothing else.
    let version = mr::version(
        &stub,
        "k",
        "1",
        "release",
        "2026-01-01T00:00:00Z",
        "lp.jar",
        &jar,
    );
    mr::serve(
        &stub,
        &format!("/version_file/{}", mr::sha512(&jar)),
        &version,
    );
    let report = update(
        &fixture.network,
        &update_request(source.clone(), Options::new()),
        &resolvers,
    )
    .unwrap();
    assert_eq!(changes(&report).len(), 2, "{:?}", changes(&report));
    let url = format!("{}/files/lp.jar", stub.url);
    assert_eq!(pinned_url(&fixture).unwrap(), url);
    assert_eq!(data_url(&report), &json!(url));

    // With the url pinned, the same jar is not looked up.
    let asked = stub.state.lock().unwrap().requests.len();
    let report = update(
        &fixture.network,
        &update_request(source, Options::new()),
        &resolvers,
    )
    .unwrap();
    assert_eq!(changes(&report).len(), 0);
    assert_eq!(stub.state.lock().unwrap().requests.len(), asked);
    assert_eq!(pinned_url(&fixture).unwrap(), url);
}

#[test]
fn a_lookup_that_fails_warns_and_pins_without_url() {
    let fixture = fixture();
    let resolvers = resolvers("http://127.0.0.1:1/v2".to_owned());
    let jar = plugin_jar("LuckPerms", "5.5.95");
    let source = local(&fixture, "LuckPerms-Bukkit-5.5.95.jar", &jar);
    let report = add(
        &fixture.network,
        &add_request(source, Options::new()),
        &resolvers,
    )
    .unwrap();
    assert!(report.ok());
    let warning = items(&report, Level::Warning, Code::JarNoUrl);
    assert!(
        warning[0]
            .message
            .as_deref()
            .unwrap()
            .starts_with("modrinth: cannot look up the url: cannot reach Modrinth")
    );
    assert_eq!(pinned_url(&fixture), None);
}

#[test]
fn a_local_jar_takes_no_loader_and_an_error_names_modrinth() {
    let stub = modrinth();
    let fixture = fixture();
    let resolvers = resolvers(mr::api(&stub));
    let source = local(&fixture, "a.jar", &plugin_jar("A", "1"));
    let error = add(&fixture.network, &add_request(source, paper()), &resolvers).unwrap_err();
    assert_eq!(
        error.to_string(),
        "--loader only applies to a scheme:spec source"
    );
    let source = JarSource::parse("modrinth:nothing@1");
    let error = add(&fixture.network, &add_request(source, paper()), &resolvers).unwrap_err();
    assert_eq!(
        error.to_string(),
        "modrinth: Modrinth has no project nothing"
    );
}
