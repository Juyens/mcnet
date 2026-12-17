//! Loading the formats from files.

use mcnet_core::Error;
use mcnet_core::model::{Destination, Format, LoadError, Manifest, Server};

#[test]
fn loads_the_example_network() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/drimtim");
    let server = Server::load(&root.join("servers/survival/server.json")).unwrap();
    assert_eq!(server.name().as_str(), "survival");
    assert_eq!(server.plugins().len(), 9);
    assert_eq!(
        server.plugin("tab").unwrap().path.as_str(),
        "plugins/TAB v6.2.1.jar"
    );

    let rules = Manifest::load(&root.join("manifests/survival/server.rules.json")).unwrap();
    let to = |path| rules.first_match(path).map(|rule| rule.to);
    assert_eq!(to("world/paper-world.yml"), Some(Destination::Git));
    assert_eq!(to("world/session.lock"), Some(Destination::Ignore));
    assert_eq!(
        to("world_nether/DIM-1/region/r.0.0.mca"),
        Some(Destination::Ignore)
    );
    assert_eq!(to("config/paper-global.yml"), Some(Destination::Git));
    assert_eq!(to("plugins/LuckPerms/config.yml"), None);
    assert_eq!(
        rules.secrets()[0].env.as_str(),
        "SURVIVAL_MANAGEMENT_SECRET"
    );

    for plugin in server.plugins() {
        let path = root.join(format!("manifests/survival/plugins/{}.json", plugin.name));
        Manifest::load(&path).unwrap();
    }
}

#[test]
fn a_missing_file_says_what_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.json");
    let error = Server::load(&path).unwrap_err();
    assert!(matches!(error, LoadError::Read { .. }));
    assert_eq!(error.path(), path);
    assert!(error.to_string().starts_with("cannot read "));
    let error = Error::from(error);
    assert_eq!(
        error.help().as_deref(),
        Some("check that the file exists and can be read")
    );
}

#[test]
fn an_invalid_file_names_the_line_and_the_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.rules.json");
    std::fs::write(
        &path,
        "{\n  \"manifestVersion\": 1,\n  \"rules\": [{ \"path\": \"a\", \"to\": \"backup\" }]\n}\n",
    )
    .unwrap();
    let error = Manifest::load(&path).unwrap_err();
    assert_eq!(error.format(), Format::Manifest);
    let message = error.to_string();
    assert!(message.starts_with("invalid "), "{message}");
    assert!(message.contains("unknown variant `backup`"), "{message}");
    assert!(message.contains("line 3"), "{message}");
    assert_eq!(
        error.help(),
        "fix the file so it follows the manifest format in schema/manifest.schema.json"
    );
}

#[test]
fn a_byte_order_mark_is_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.rules.json");
    std::fs::write(&path, "\u{feff}{ \"manifestVersion\": 1, \"rules\": [] }").unwrap();
    assert_eq!(Manifest::load(&path).unwrap().rules(), []);
}
