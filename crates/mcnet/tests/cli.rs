//! Snapshot tests of the command line, human and JSON output.
//! Run with `TRYCMD=overwrite` to update the snapshots after a change.

#[test]
fn cli() {
    trycmd::TestCases::new()
        .register_bin("mcnet", trycmd::cargo::cargo_bin!("mcnet"))
        .case("tests/cmd/*.trycmd");
}

/// Runs mcnet in `dir` and returns its exit code and stdout.
fn mcnet(dir: &std::path::Path, args: &[&str]) -> (i32, String) {
    let output = std::process::Command::new(trycmd::cargo::cargo_bin!("mcnet"))
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

#[test]
fn a_server_goes_through_init_add_sync_validate_and_remove() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("network");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(temp.path().join("paper.jar"), b"not a real jar").unwrap();

    assert_eq!(mcnet(temp.path(), &["init", "network"]).0, 0);
    let runtime = temp.path().join("paper.jar");
    let (code, _) = mcnet(
        &root,
        &[
            "server",
            "add",
            "lobby",
            "--minecraft",
            "26.3",
            "--runtime",
            runtime.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0);
    assert!(root.join("servers/lobby/files/paper.jar").is_file());
    assert!(root.join("servers/lobby/files/.gitignore").is_file());

    let (code, stdout) = mcnet(&root, &["rules", "sync"]);
    assert_eq!((code, stdout.as_str()), (0, ""));
    let (code, stdout) = mcnet(&root, &["validate"]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.starts_with("validation passed"), "{stdout}");

    // Without a terminal and without --yes nothing is deleted.
    assert_eq!(mcnet(&root, &["server", "remove", "lobby"]).0, 1);
    assert!(root.join("servers/lobby").is_dir());
    assert_eq!(mcnet(&root, &["server", "remove", "lobby", "--yes"]).0, 0);
    assert!(!root.join("servers/lobby").exists());
    assert!(!root.join("manifests/lobby").exists());
}

/// A Bukkit plugin jar.
fn plugin_jar(name: &str, version: &str) -> Vec<u8> {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    writer
        .start_file("plugin.yml", zip::write::SimpleFileOptions::default())
        .unwrap();
    writeln!(writer, "name: {name}\nversion: {version}\nmain: a.B").unwrap();
    writer.finish().unwrap().into_inner()
}

#[test]
fn a_plugin_goes_through_add_update_and_remove() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("network");
    std::fs::write(temp.path().join("paper.jar"), b"paper").unwrap();
    std::fs::write(temp.path().join("LP-1.jar"), plugin_jar("LuckPerms", "1")).unwrap();
    std::fs::write(temp.path().join("LP-2.jar"), plugin_jar("LuckPerms", "2")).unwrap();
    assert_eq!(mcnet(temp.path(), &["init", "network"]).0, 0);
    let path = |file: &str| temp.path().join(file).to_str().unwrap().to_owned();
    let server = ["--server", "lobby"];
    assert_eq!(
        mcnet(
            &root,
            &["server", "add", "lobby", "--runtime", &path("paper.jar")]
        )
        .0,
        0
    );

    let (code, stdout) = mcnet(
        &root,
        &[&["plugin", "add", &path("LP-1.jar")][..], &server].concat(),
    );
    assert_eq!(code, 0, "{stdout}");
    assert!(root.join("servers/lobby/files/plugins/LP-1.jar").is_file());
    assert!(
        root.join("manifests/lobby/plugins/LuckPerms.json")
            .is_file()
    );

    let (code, stdout) = mcnet(
        &root,
        &[&["plugin", "update", &path("LP-2.jar")][..], &server].concat(),
    );
    assert_eq!(code, 0, "{stdout}");
    assert!(!root.join("servers/lobby/files/plugins/LP-1.jar").exists());
    assert!(root.join("servers/lobby/files/plugins/LP-2.jar").is_file());

    let (code, stdout) = mcnet(
        &root,
        &[&["plugin", "update", &path("LP-2.jar")][..], &server].concat(),
    );
    assert_eq!(
        (code, stdout.as_str()),
        (0, "LuckPerms 2 is already pinned to this jar\n")
    );

    let (code, stdout) = mcnet(&root, &["validate", "--json"]);
    assert_eq!(code, 0, "{stdout}");

    // Without a terminal and without --yes nothing is deleted.
    assert_eq!(
        mcnet(
            &root,
            &[&["plugin", "remove", "LuckPerms"][..], &server].concat()
        )
        .0,
        1
    );
    assert!(root.join("servers/lobby/files/plugins/LP-2.jar").is_file());
    let (code, _) = mcnet(
        &root,
        &[&["plugin", "remove", "LuckPerms", "--yes"][..], &server].concat(),
    );
    assert_eq!(code, 0);
    assert!(!root.join("servers/lobby/files/plugins/LP-2.jar").exists());
    assert!(!root.join("manifests/lobby/plugins/LuckPerms.json").exists());
}
