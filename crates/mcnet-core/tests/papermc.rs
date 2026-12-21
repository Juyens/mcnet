//! Server jars from the PaperMC API, against a local stub.

mod common;
#[path = "common/stub.rs"]
mod stub;

use mcnet_core::jar::sha256;
use mcnet_core::ops::server::{AddRequest, add};
use mcnet_core::resolve::{
    JarSource, Options, PaperMcResolver, ResolveContext, ResolveError, Resolved, Resolver,
    Resolvers,
};
use serde_json::{Value, json};

use common::Fixture;
use stub::Stub;

fn answer(stub: &Stub, path: &str, body: &Value) {
    let mut state = stub.state.lock().unwrap();
    let path = format!("/v2/projects{path}");
    state.api.insert(path, body.to_string().into_bytes());
}

/// A build whose jar the stub serves; its bytes are its name.
fn build(stub: &Stub, project: &str, version: &str, id: u64, channel: &str) -> Value {
    let name = format!("{project}-{version}-{id}.jar");
    let bytes = name.clone().into_bytes();
    let hash = sha256(&bytes);
    stub.state.lock().unwrap().files.insert(name.clone(), bytes);
    json!({
        "id": id,
        "time": "2026-10-25T11:18:00Z",
        "channel": channel,
        "commits": [],
        "downloads": { "server:default": {
            "name": name,
            "checksums": { "sha256": hash.to_string() },
            "size": 1,
            "url": format!("{}/files/{name}", stub.url),
        } },
    })
}

/// Paper 26.4 with only an alpha, 26.3 with two stable builds, and Velocity
/// with a newest version that is a beta.
fn papermc() -> Stub {
    let stub = Stub::start();
    let versions = |ids: &[&str]| {
        let ids = ids
            .iter()
            .map(|id| json!({ "version": { "id": id }, "builds": [1] }));
        json!({ "versions": ids.collect::<Vec<_>>() })
    };
    let projects = ["paper", "velocity"].map(|id| json!({ "project": { "id": id } }));
    answer(&stub, "", &json!({ "projects": projects }));
    answer(&stub, "/paper/versions", &versions(&["26.4", "26.3"]));
    let alpha = build(&stub, "paper", "26.4", 9, "ALPHA");
    answer(&stub, "/paper/versions/26.4/builds", &json!([alpha]));
    let builds = [(12, "BETA"), (11, "STABLE"), (10, "STABLE")]
        .map(|(id, channel)| build(&stub, "paper", "26.3", id, channel));
    answer(&stub, "/paper/versions/26.3/builds", &json!(builds));
    let newest = versions(&["4.4.2-SNAPSHOT", "4.4.1"]);
    answer(&stub, "/velocity/versions", &newest);
    let beta = build(&stub, "velocity", "4.4.2-SNAPSHOT", 2, "BETA");
    answer(
        &stub,
        "/velocity/versions/4.4.2-SNAPSHOT/builds",
        &json!([beta]),
    );
    let stable = build(&stub, "velocity", "4.4.1", 1, "STABLE");
    answer(&stub, "/velocity/versions/4.4.1/builds", &json!([stable]));
    stub
}

fn resolver(stub: &Stub) -> PaperMcResolver {
    PaperMcResolver::with_api(format!("{}/v2", stub.url))
}

fn resolve(stub: &Stub, spec: &str, minecraft: Option<&str>) -> Result<Resolved, ResolveError> {
    let context = ResolveContext {
        minecraft: minecraft.map(|version| version.parse().unwrap()),
        loader: None,
    };
    resolver(stub).resolve(spec, &Options::new(), &context)
}

#[test]
fn the_newest_stable_build_of_the_version_wins() {
    let stub = papermc();
    for (spec, minecraft) in [("paper", Some("26.3")), ("paper@26.3", Some("26.4"))] {
        let jar = resolve(&stub, spec, minecraft).unwrap();
        assert_eq!(jar.file_name, "paper-26.3-11.jar");
        assert_eq!(jar.bytes, b"paper-26.3-11.jar");
        assert_eq!(jar.version.unwrap().as_str(), "26.3-11");
        assert_eq!(jar.loader.unwrap().as_str(), "paper");
        assert!(
            jar.url
                .unwrap()
                .as_str()
                .ends_with("/files/paper-26.3-11.jar")
        );
    }
    // Without a version, the newest one that has a stable build.
    let jar = resolve(&stub, "velocity", None).unwrap();
    assert_eq!(jar.file_name, "velocity-4.4.1-1.jar");
    // PaperMC wants to know who asks.
    let state = stub.state.lock().unwrap();
    assert!(state.agents.iter().all(|agent| agent.contains("https://")));
}

#[test]
fn what_papermc_does_not_have_is_explained() {
    let stub = papermc();
    let error = |spec, minecraft| {
        let error = resolve(&stub, spec, minecraft).unwrap_err();
        (error.message, error.help.unwrap_or_default())
    };
    let (message, help) = error("papre", Some("26.3"));
    assert_eq!(message, "PaperMC has no project papre");
    assert_eq!(help, "it has paper, velocity");
    let (message, _) = error("paper", Some("26.4"));
    assert_eq!(message, "paper 26.4 has no stable build yet");
    let (message, help) = error("velocity", Some("26.3"));
    assert_eq!(message, "velocity has no version 26.3");
    assert!(help.contains("4.4.1") && help.contains("--proxy"), "{help}");
    for spec in ["", "@26.3", "paper@", ".."] {
        let (message, _) = error(spec, None);
        assert!(message.ends_with("does not name a project"), "{message}");
    }
}

#[test]
fn a_jar_with_another_hash_is_refused() {
    let stub = papermc();
    let files = [("paper-26.3-11.jar".to_owned(), b"other".to_vec())];
    stub.state.lock().unwrap().files.extend(files);
    let error = resolve(&stub, "paper", Some("26.3")).unwrap_err();
    assert!(error.message.contains("does not match the hash"), "{error}");
}

#[test]
fn a_server_is_created_with_what_papermc_says() {
    let (stub, fixture) = (papermc(), Fixture::new());
    let resolvers = Resolvers::new().with(Box::new(resolver(&stub)));
    let create = |name: &str, minecraft: Option<&str>, source: &str| {
        let request = AddRequest {
            name: name.parse().unwrap(),
            runtime: vec![JarSource::parse(source)],
            minecraft: minecraft.map(|version| version.parse().unwrap()),
            proxy: minecraft.is_none(),
            loader: None,
            from: None,
            dry_run: false,
        };
        add(&fixture.network, &request, &resolvers).unwrap();
        fixture.network.load_server(&request.name).unwrap()
    };
    let lobby = create("lobby", Some("26.3"), "papermc:paper");
    assert_eq!(lobby.loader().unwrap().as_str(), "paper");
    let pin = &lobby.runtime()[0];
    assert_eq!(pin.path.as_str(), "paper-26.3-11.jar");
    assert_eq!(pin.version.as_ref().unwrap().as_str(), "26.3-11");
    assert!(pin.url.is_some());
    assert_eq!(
        fixture.read("servers/lobby/files/paper-26.3-11.jar"),
        "paper-26.3-11.jar"
    );
    let proxy = create("proxy", None, "papermc:velocity");
    assert!(proxy.is_proxy());
    assert_eq!(proxy.loader().unwrap().as_str(), "velocity");
}
