//! `mcnet rules sync` and `rules explain`.

mod common;

use mcnet_core::model::{Destination, ServerName};
use mcnet_core::network::Owner;
use mcnet_core::ops::rules::{ExplainRequest, Reason, SyncRequest, explain, sync};
use mcnet_core::ops::server::{AddRequest, add};
use mcnet_core::report::{Code, Level};
use mcnet_core::resolve::{JarSource, Resolvers};

use common::{Fixture, changes, items, write};

fn name(text: &str) -> ServerName {
    text.parse().unwrap()
}

/// A network with server `survival`: rules for `config/**` and the
/// `LuckPerms` plugin.
fn fixture() -> Fixture {
    let fixture = Fixture::new();
    let runtime = fixture.outside("paper.jar");
    write(&runtime, b"paper");
    add(
        &fixture.network,
        &AddRequest {
            name: name("survival"),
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
    let server = fixture.read("servers/survival/server.json").replace(
        "\"plugins\": []",
        &format!(
            r#""plugins": [{{ "name": "LuckPerms", "path": "plugins/LuckPerms.jar", "version": "1", "sha256": "{}" }}]"#,
            "a".repeat(64)
        ),
    );
    fixture.write("servers/survival/server.json", server);
    fixture.write(
        "manifests/survival/server.rules.json",
        r#"{ "manifestVersion": 1, "rules": [
            { "path": "config/**", "to": "git" },
            { "path": "logs/**", "to": "ignore" }
        ] }"#,
    );
    fixture.write(
        "manifests/survival/plugins/LuckPerms.json",
        r#"{ "manifestVersion": 1, "rules": [
            { "path": "plugins/LuckPerms/config.yml", "to": "git", "note": "configuration" },
            { "path": "plugins/LuckPerms/**", "to": "ignore" }
        ] }"#,
    );
    fixture
}

fn sync_all(fixture: &Fixture, dry_run: bool) -> mcnet_core::report::Report {
    sync(
        &fixture.network,
        &SyncRequest {
            server: None,
            dry_run,
        },
    )
    .unwrap()
}

#[test]
fn sync_regenerates_the_gitignore() {
    let fixture = fixture();
    let report = sync_all(&fixture, true);
    assert_eq!(
        changes(&report),
        [(Code::Update, "servers/survival/files/.gitignore".to_owned())]
    );
    assert!(
        !fixture
            .read("servers/survival/files/.gitignore")
            .contains("LuckPerms")
    );

    sync_all(&fixture, false);
    let text = fixture.read("servers/survival/files/.gitignore");
    assert!(
        text.contains(
            "/plugins/LuckPerms/**\n!/plugins/LuckPerms/config.yml\n/logs/**\n!/config/**\n"
        ),
        "{text}"
    );
    assert_eq!(changes(&sync_all(&fixture, false)), []);
    assert_eq!(sync_all(&fixture, false).data()["servers"][0], "survival");
}

#[test]
fn sync_needs_an_existing_server_and_valid_manifests() {
    let fixture = fixture();
    let error = sync(
        &fixture.network,
        &SyncRequest {
            server: Some(name("hub")),
            dry_run: false,
        },
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "there is no server hub");
    fixture.write("manifests/survival/plugins/LuckPerms.json", "{");
    let error = sync_all_result(&fixture).unwrap_err();
    assert!(error.to_string().contains("LuckPerms.json"), "{error}");
}

fn sync_all_result(fixture: &Fixture) -> Result<mcnet_core::report::Report, mcnet_core::Error> {
    sync(
        &fixture.network,
        &SyncRequest {
            server: None,
            dry_run: false,
        },
    )
}

fn explain_path(
    fixture: &Fixture,
    path: &str,
) -> (
    mcnet_core::report::Report,
    mcnet_core::ops::rules::Explanation,
) {
    explain(
        &fixture.network,
        &ExplainRequest {
            server: name("survival"),
            path: path.to_owned(),
        },
    )
    .unwrap()
}

#[test]
fn explain_names_the_rule_and_its_manifest() {
    let fixture = fixture();
    sync_all(&fixture, false);
    let (report, explanation) = explain_path(&fixture, "plugins\\LuckPerms\\config.yml");
    assert!(report.items().is_empty(), "{:?}", report.items());
    assert_eq!(explanation.destination, Destination::Git);
    assert_eq!(explanation.reason, Reason::Rule);
    assert_eq!(
        explanation.manifest.as_deref(),
        Some("manifests/survival/plugins/LuckPerms.json")
    );
    assert_eq!(
        explanation.owner,
        Some(Owner::Plugin("LuckPerms".parse().unwrap()))
    );
    assert_eq!(explanation.position, Some(1));
    assert_eq!(report.data()["rule"]["note"], "configuration");
    assert_eq!(report.data()["owner"]["kind"], "plugin");

    let (_, explanation) =
        explain_path(&fixture, "servers/survival/files/plugins/LuckPerms/data.db");
    assert_eq!(explanation.destination, Destination::Ignore);
    assert_eq!(explanation.position, Some(2));
}

#[test]
fn explain_paths_without_a_rule_and_managed_paths() {
    let fixture = fixture();
    sync_all(&fixture, false);
    let (report, explanation) = explain_path(&fixture, "eula.txt");
    assert_eq!(explanation.reason, Reason::NoRule);
    assert_eq!(explanation.destination, Destination::Ignore);
    assert_eq!(items(&report, Level::Warning, Code::NoRule).len(), 1);
    for (path, destination, reason) in [
        ("plugins/LuckPerms.jar", Destination::Ignore, Reason::Jar),
        (".gitignore", Destination::Git, Reason::Gitignore),
        ("config/.env", Destination::Ignore, Reason::Env),
    ] {
        let (_, explanation) = explain_path(&fixture, path);
        assert_eq!(
            (explanation.destination, explanation.reason),
            (destination, reason),
            "{path}"
        );
    }
}

#[test]
fn explain_warns_about_a_stale_gitignore() {
    let fixture = fixture();
    let (report, _) = explain_path(&fixture, "config/a.yml");
    let stale = items(&report, Level::Warning, Code::GitignoreStale);
    assert_eq!(stale.len(), 1);
    assert_eq!(
        stale[0].help.as_deref(),
        Some("run mcnet rules sync --server survival")
    );
    assert!(report.ok());
}
