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
