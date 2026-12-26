//! Snapshot tests of the command line, human and JSON output.
//! Run with `TRYCMD=overwrite` to update the snapshots after a change.

#[path = "../../mcnet-core/tests/common/modrinth.rs"]
mod mr;
#[path = "../../mcnet-core/tests/common/stub.rs"]
mod stub;

/// Where mcnet looks for Modrinth unless a test starts a stub: nothing
/// listens there, so no test reaches the real API.
const NO_MODRINTH: (&str, &str) = ("MCNET_MODRINTH_API", "http://127.0.0.1:1/v2");

#[test]
fn cli() {
    trycmd::TestCases::new()
        .env(NO_MODRINTH.0, NO_MODRINTH.1)
        .register_bin("mcnet", trycmd::cargo::cargo_bin!("mcnet"))
        .case("tests/cmd/*.trycmd");
}

/// Runs mcnet in `dir` and returns its exit code and stdout.
fn mcnet(dir: &std::path::Path, args: &[&str]) -> (i32, String) {
    mcnet_with(NO_MODRINTH.1, dir, args)
}

/// `mcnet` with the Modrinth API at `api`.
fn mcnet_with(api: &str, dir: &std::path::Path, args: &[&str]) -> (i32, String) {
    let output = std::process::Command::new(trycmd::cargo::cargo_bin!("mcnet"))
        .args(args)
        .env(NO_MODRINTH.0, api)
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
    assert!(stdout.starts_with("Rules    "), "{stdout}");
    assert!(stdout.contains("\nJars     ok"), "{stdout}");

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
            &[
                "server",
                "add",
                "lobby",
                "--minecraft",
                "26.3",
                "--runtime",
                &path("paper.jar")
            ]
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

#[test]
fn a_plugin_comes_from_modrinth_and_keeps_its_url() {
    let stub = stub::Stub::start();
    mr::serve_loaders(&stub);
    let jar = plugin_jar("LuckPerms", "1");
    let version = mr::version(
        &stub,
        "k",
        "1",
        "release",
        "2026-01-01T00:00:00Z",
        "LP-1.jar",
        &jar,
    );
    mr::serve(
        &stub,
        "/project/luckperms/version",
        &serde_json::Value::from(vec![version.clone()]),
    );
    mr::serve(
        &stub,
        &format!("/version_file/{}", mr::sha512(&jar)),
        &version,
    );
    let api = mr::api(&stub);

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("network");
    std::fs::write(temp.path().join("paper.jar"), b"paper").unwrap();
    std::fs::write(temp.path().join("LP-1.jar"), &jar).unwrap();
    assert_eq!(mcnet(temp.path(), &["init", "network"]).0, 0);
    let runtime = temp.path().join("paper.jar");
    let runtime = runtime.to_str().unwrap();
    let local = temp.path().join("LP-1.jar");
    let local = local.to_str().unwrap();
    for server in ["lobby", "survival"] {
        let args = [
            "server",
            "add",
            server,
            "--minecraft",
            "26.3",
            "--runtime",
            runtime,
        ];
        assert_eq!(mcnet(&root, &args).0, 0);
    }
    let url = format!("{}/files/LP-1.jar", stub.url);
    let pinned = |server: &str| {
        std::fs::read_to_string(root.join(format!("servers/{server}/server.json"))).unwrap()
    };

    let add = [
        "plugin",
        "add",
        "modrinth:luckperms@1",
        "--loader",
        "paper",
        "--server",
        "lobby",
    ];
    let (code, stdout) = mcnet_with(&api, &root, &add);
    assert_eq!(code, 0, "{stdout}");
    assert!(root.join("servers/lobby/files/plugins/LP-1.jar").is_file());
    assert!(pinned("lobby").contains(&url));

    let add = ["plugin", "add", local, "--server", "survival"];
    let (code, stdout) = mcnet_with(&api, &root, &add);
    assert_eq!(code, 0, "{stdout}");
    assert!(pinned("survival").contains(&url));
}

/// Runs mcnet in `dir` and returns its exit code, stdout and stderr.
fn mcnet_all(dir: &std::path::Path, args: &[&str]) -> (i32, String, String) {
    let output = std::process::Command::new(trycmd::cargo::cargo_bin!("mcnet"))
        .args(args)
        .env(NO_MODRINTH.0, NO_MODRINTH.1)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// A command that prints a file and ends with `code`.
fn show_and_exit(file: &str, code: u8) -> Vec<String> {
    if cfg!(windows) {
        ["cmd", "/c", &format!("type {file} & exit {code}")]
            .map(str::to_owned)
            .to_vec()
    } else {
        ["sh", "-c", &format!("cat {file}; exit {code}")]
            .map(str::to_owned)
            .to_vec()
    }
}

#[test]
fn run_fills_in_secrets_and_passes_the_exit_code_through() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("network");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(temp.path().join("paper.jar"), b"not a real jar").unwrap();
    assert_eq!(mcnet(temp.path(), &["init", "network"]).0, 0);
    let runtime = temp.path().join("paper.jar");
    let add = [
        "server",
        "add",
        "lobby",
        "--minecraft",
        "26.3",
        "--runtime",
        runtime.to_str().unwrap(),
    ];
    assert_eq!(mcnet(&root, &add).0, 0);
    std::fs::write(
        root.join("manifests/lobby/server.rules.json"),
        r#"{ "manifestVersion": 1,
  "rules": [{ "path": "server.properties", "to": "git" }],
  "secrets": [{ "file": "server.properties", "key": "rcon.password", "env": "CLI_TEST_RCON" }] }"#,
    )
    .unwrap();
    let properties = "motd=Lobby\nrcon.password=${CLI_TEST_RCON}\n";
    std::fs::write(
        root.join("servers/lobby/files/server.properties"),
        properties,
    )
    .unwrap();
    std::fs::write(root.join(".env"), "CLI_TEST_RCON=fake-cli-value\n").unwrap();
    std::fs::write(
        root.join(".env.example"),
        "# Secret values for mcnet run.\nCLI_TEST_RCON=\n",
    )
    .unwrap();
    assert_eq!(mcnet(&root, &["rules", "sync"]).0, 0);

    let mut args = vec!["run", "--server", "lobby", "--"];
    let command = show_and_exit("server.properties", 3);
    args.extend(command.iter().map(String::as_str));
    let (code, stdout, stderr) = mcnet_all(&root, &args);
    assert_eq!(code, 3, "{stderr}");
    // The server saw the value; the file holds the placeholder again.
    assert!(stdout.contains("rcon.password=fake-cli-value"), "{stdout}");
    assert!(stderr.contains("Running"), "{stderr}");
    assert!(!stderr.contains("fake-cli-value"), "{stderr}");
    let after =
        std::fs::read_to_string(root.join("servers/lobby/files/server.properties")).unwrap();
    assert_eq!(after, properties);

    // With --json, the server's output goes to stderr and stdout is JSON.
    let mut args = vec!["--json", "run", "--server", "lobby", "--"];
    let command = show_and_exit("server.properties", 0);
    args.extend(command.iter().map(String::as_str));
    let (code, stdout, stderr) = mcnet_all(&root, &args);
    assert_eq!(code, 0, "{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["data"]["exitCode"], 0);
    assert!(stderr.contains("rcon.password=fake-cli-value"));
    assert!(!stdout.contains("fake-cli-value"));

    // A command that cannot start leaves the placeholder too.
    let (code, _, stderr) = mcnet_all(
        &root,
        &["run", "--server", "lobby", "--", "./missing-start"],
    );
    assert_eq!(code, 1);
    assert!(stderr.contains("cannot start"), "{stderr}");
    let after =
        std::fs::read_to_string(root.join("servers/lobby/files/server.properties")).unwrap();
    assert_eq!(after, properties);

    // A missing variable stops it before the server starts.
    std::fs::write(root.join(".env"), "OTHER=x\n").unwrap();
    let (code, _, stderr) = mcnet_all(
        &root,
        &["run", "--server", "lobby", "--", "./missing-start"],
    );
    assert_eq!(code, 1);
    assert!(
        stderr.contains("no value for CLI_TEST_RCON in .env"),
        "{stderr}"
    );
}

#[test]
fn jars_go_to_the_bucket_and_come_back() {
    let stub = stub::Stub::start();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("network");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(temp.path().join("paper.jar"), b"not a real jar").unwrap();
    assert_eq!(mcnet(temp.path(), &["init", "network"]).0, 0);
    let runtime = temp.path().join("paper.jar");
    let add = [
        "server",
        "add",
        "lobby",
        "--minecraft",
        "26.3",
        "--runtime",
        runtime.to_str().unwrap(),
    ];
    assert_eq!(mcnet(&root, &add).0, 0);
    let jar = root.join("servers/lobby/files/paper.jar");

    // Without a bucket, the bucket commands say so.
    for command in [
        &["upload"][..],
        &["bucket", "list"],
        &["bucket", "status"],
        &["bucket", "prune"],
    ] {
        let (code, _, stderr) = mcnet_all(&root, command);
        assert_eq!(code, 1, "{command:?}");
        assert!(stderr.contains("no bucket is configured"), "{stderr}");
    }

    let mut env = String::new();
    for (name, value) in stub.variables() {
        env.push_str(name);
        env.push('=');
        env.push_str(&value);
        env.push('\n');
    }
    std::fs::write(root.join(".env"), env).unwrap();
    let (code, stdout, stderr) = mcnet_all(&root, &["bucket", "status"]);
    assert_eq!(code, 0, "{stderr}");
    for line in [
        "Bucket    my-jars\n",
        "Read      ok\n",
        "Write     ok\n",
        "Delete    ok\n",
    ] {
        assert!(stdout.contains(line), "{stdout}");
    }

    let (code, _, stderr) = mcnet_all(&root, &["upload"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("Uploaded servers/lobby/files/paper.jar"),
        "{stderr}"
    );
    assert!(!stderr.contains(stub::SECRET_KEY));
    assert_eq!(mcnet(&root, &["upload"]).1, "nothing to upload\n");
    let (code, stdout, stderr) = mcnet_all(&root, &["validate", "--sources"]);
    assert_eq!((code, stdout.as_str()), (0, "Sources  ok\n"), "{stderr}");

    std::fs::remove_file(&jar).unwrap();
    let (code, _, stderr) = mcnet_all(&root, &["fetch"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("from the bucket"), "{stderr}");
    assert_eq!(std::fs::read(&jar).unwrap(), b"not a real jar");

    // Every jar is pinned, so nothing is deleted; an unused one is.
    assert_eq!(
        mcnet(&root, &["bucket", "prune", "--yes"]).1,
        "nothing to prune\n"
    );
    assert_eq!(
        mcnet(&root, &["bucket", "list"]).1,
        "bucket my-jars: 14 B\n\nJars: 1 file, 14 B\n  14 B  paper.jar\n"
    );
    let unused = format!("jars/{}.jar", "a".repeat(64));
    stub.state
        .lock()
        .unwrap()
        .objects
        .insert(unused.clone(), b"old".to_vec());
    let (_, stdout, _) = mcnet_all(&root, &["bucket", "list"]);
    assert!(
        stdout.ends_with("\nUnused: 1 file, 3 B (delete with mcnet bucket prune)\n"),
        "{stdout}"
    );
    let (_, stdout, _) = mcnet_all(&root, &["bucket", "list", "--verbose"]);
    assert!(stdout.contains(&unused), "{stdout}");
    let (code, _, stderr) = mcnet_all(&root, &["bucket", "prune"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("needs confirmation"), "{stderr}");
    let (code, _, stderr) = mcnet_all(&root, &["bucket", "prune", "--yes"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("Deleted"), "{stderr}");
    assert!(!stub.state.lock().unwrap().objects.contains_key(&unused));
}

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(["-c", "user.name=test", "-c", "user.email=test@example.com"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// The hub built here replaces the one of production.
#[test]
fn a_world_goes_to_production_through_the_bucket() {
    let stub = stub::Stub::start();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("network");
    std::fs::write(temp.path().join("paper.jar"), b"paper").unwrap();
    assert_eq!(mcnet(temp.path(), &["init", "network"]).0, 0);
    let runtime = temp.path().join("paper.jar");
    let mut add = vec!["server", "add", "survival", "--minecraft", "26.3"];
    add.extend(["--runtime", runtime.to_str().unwrap()]);
    assert_eq!(mcnet(&root, &add).0, 0);
    let env = stub
        .variables()
        .map(|(name, value)| format!("{name}={value}"));
    std::fs::write(root.join(".env"), env.join("\n")).unwrap();
    let write = |path: &std::path::Path, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        &root.join("manifests/survival/world.rules.json"),
        r#"{ "worldsVersion": 1, "worlds": [{ "name": "hub", "world": ["dimensions/minecraft/hub"] }] }"#,
    );
    let region = "world/dimensions/minecraft/hub/region/r.0.0.mca";
    write(&root.join("servers/survival/files").join(region), "new hub");
    let production = temp.path().join("production");
    write(&production.join("survival").join(region), "old hub");

    let (code, _, stderr) = mcnet_all(&root, &["upload", "world", "hub"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("Uploaded world hub of survival (1 file, "),
        "{stderr}"
    );
    assert!(
        stderr.contains("Created servers/survival/worlds.json"),
        "{stderr}"
    );
    assert_eq!(
        mcnet(&root, &["upload", "world", "hub"]).1,
        "the bucket already has this world\n"
    );
    let (_, stdout, _) = mcnet_all(&root, &["bucket", "list"]);
    assert!(stdout.contains("\nWorlds: 1 file, "), "{stdout}");

    let mut install = vec!["world", "install", "hub"];
    install.extend(["--to", production.to_str().unwrap()]);
    let (code, _, stderr) = mcnet_all(&root, &install);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("Installed world hub in survival from the bucket (1 file)"),
        "{stderr}"
    );
    let installed = std::fs::read(production.join("survival").join(region)).unwrap();
    assert_eq!(installed, b"new hub");
    assert!(production.join(".world-backups/survival").is_dir());
}

/// Two clones of a network share a model that never enters Git.
#[test]
fn bucket_files_travel_between_clones() {
    let stub = stub::Stub::start();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("network");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(temp.path().join("paper.jar"), b"not a real jar").unwrap();
    assert_eq!(mcnet(temp.path(), &["init", "network"]).0, 0);
    let runtime = temp.path().join("paper.jar");
    let add = [
        "server",
        "add",
        "lobby",
        "--minecraft",
        "26.3",
        "--runtime",
        runtime.to_str().unwrap(),
    ];
    assert_eq!(mcnet(&root, &add).0, 0);
    std::fs::write(
        root.join("manifests/lobby/server.rules.json"),
        r#"{ "manifestVersion": 1, "rules": [{ "path": "models/**", "to": "bucket" }] }"#,
    )
    .unwrap();
    assert_eq!(mcnet(&root, &["rules", "sync"]).0, 0);
    let model = "servers/lobby/files/models/demon.bbmodel";
    std::fs::create_dir(root.join("servers/lobby/files/models")).unwrap();
    std::fs::write(root.join(model), b"a purchased model").unwrap();
    let mut env = String::new();
    for (name, value) in stub.variables() {
        env.push_str(name);
        env.push('=');
        env.push_str(&value);
        env.push('\n');
    }
    std::fs::write(root.join(".env"), &env).unwrap();

    let (code, _, stderr) = mcnet_all(&root, &["upload"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains(&format!("Uploaded {model}")), "{stderr}");
    assert!(
        stderr.contains("Created servers/lobby/bucket.json"),
        "{stderr}"
    );
    git(&root, &["init", "--quiet"]);
    git(&root, &["add", "--all"]);
    git(&root, &["commit", "--quiet", "--message", "Network"]);
    let tracked = git(&root, &["ls-files"]);
    assert!(tracked.contains("servers/lobby/bucket.json"), "{tracked}");
    assert!(!tracked.contains("demon"), "{tracked}");
    assert!(!tracked.contains("mcnet-synced"), "{tracked}");

    git(temp.path(), &["clone", "--quiet", "network", "clone"]);
    let clone = temp.path().join("clone");
    std::fs::write(clone.join(".env"), &env).unwrap();
    // The start script needs both, so run has to bring them first.
    let (script, text) = if cfg!(windows) {
        (
            "run.bat",
            "@echo off\r\ntype paper.jar models\\demon.bbmodel\r\n",
        )
    } else {
        ("run.sh", "cat paper.jar models/demon.bbmodel\n")
    };
    let script = clone.join("servers/lobby/files").join(script);
    let (code, _, stderr) = mcnet_all(&clone, &["run"]);
    assert_eq!(code, 1);
    assert!(
        stderr.contains("nothing says how to start lobby"),
        "{stderr}"
    );
    std::fs::remove_file(clone.join(model)).unwrap();
    std::fs::write(&script, text).unwrap();
    let (code, stdout, stderr) = mcnet_all(&clone, &["run"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("a purchased model"), "{stdout} {stderr}");
    assert!(stderr.contains(&format!("Fetched {model}")), "{stderr}");
    let (code, stdout, _) = mcnet_all(&clone, &["--json", "run"]);
    assert_eq!(code, 0);
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["data"]["server"], "lobby");
    std::fs::remove_file(script).unwrap();

    // Any other name works once server.json says it.
    let server = clone.join("servers/lobby/server.json");
    let before = std::fs::read_to_string(&server).unwrap();
    let named = before.replacen(
        "\"runtime\"",
        r#""start": { "windows": "bin/open it.bat", "linux": "bin/open it.sh" }, "runtime""#,
        1,
    );
    std::fs::write(&server, named).unwrap();
    let (code, _, stderr) = mcnet_all(&clone, &["run"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("correct start in"), "{stderr}");
    let bin = clone.join("servers/lobby/files/bin");
    std::fs::create_dir(&bin).unwrap();
    let name = if cfg!(windows) {
        "open it.bat"
    } else {
        "open it.sh"
    };
    std::fs::write(bin.join(name), text).unwrap();
    let (code, stdout, stderr) = mcnet_all(&clone, &["run"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("a purchased model"), "{stdout} {stderr}");
    std::fs::remove_dir_all(bin).unwrap();
    std::fs::write(server, before).unwrap();
    assert_eq!(
        std::fs::read(clone.join(model)).unwrap(),
        b"a purchased model"
    );
    assert_eq!(mcnet(&clone, &["upload"]).1, "nothing to upload\n");
    assert_eq!(git(&clone, &["status", "--short"]), "");
    let (code, _, stderr) = mcnet_all(&clone, &["validate"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        mcnet(&clone, &["bucket", "prune", "--yes"]).1,
        "nothing to prune\n"
    );
}

#[test]
fn deploy_builds_a_server_with_production_values() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("network");
    std::fs::write(temp.path().join("paper.jar"), b"paper").unwrap();
    assert_eq!(mcnet(temp.path(), &["init", "network"]).0, 0);
    let runtime = temp.path().join("paper.jar");
    let add = [
        "server",
        "add",
        "lobby",
        "--minecraft",
        "26.3",
        "--runtime",
        runtime.to_str().unwrap(),
    ];
    assert_eq!(mcnet(&root, &add).0, 0);
    std::fs::write(
        root.join("manifests/lobby/server.rules.json"),
        r#"{ "manifestVersion": 1,
  "rules": [{ "path": "server.properties", "to": "git" }],
  "secrets": [{ "file": "server.properties", "key": "rcon.password", "env": "CLI_DEPLOY_RCON" }] }"#,
    )
    .unwrap();
    std::fs::write(
        root.join("servers/lobby/files/server.properties"),
        "rcon.password=${CLI_DEPLOY_RCON}\n",
    )
    .unwrap();
    std::fs::write(root.join(".env"), "CLI_DEPLOY_RCON=fake-development\n").unwrap();
    let production_env = temp.path().join("production.env");
    std::fs::write(&production_env, "CLI_DEPLOY_RCON=fake-production\n").unwrap();
    let to = temp.path().join("srv");
    let deploy = |extra: &[&str], environment: Option<&str>| {
        let mut command = std::process::Command::new(trycmd::cargo::cargo_bin!("mcnet"));
        command
            .args(["deploy", root.to_str().unwrap(), "--server", "lobby"])
            .args(["--to", to.to_str().unwrap()])
            .args(extra)
            .env(NO_MODRINTH.0, NO_MODRINTH.1)
            .env_remove("CLI_DEPLOY_RCON")
            .current_dir(temp.path())
            .stdin(std::process::Stdio::null());
        if let Some(value) = environment {
            command.env("CLI_DEPLOY_RCON", value);
        }
        let output = command.output().unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    let deployed = || std::fs::read_to_string(to.join("lobby/server.properties")).unwrap();

    let env = ["--env", production_env.to_str().unwrap()];
    let (code, stderr) = deploy(&env, None);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("Deployed lobby to "), "{stderr}");
    assert!(!stderr.contains("fake-"), "{stderr}");
    assert_eq!(deployed(), "rcon.password=fake-production\n");
    assert!(to.join("lobby/paper.jar").is_file());

    let (code, stderr) = deploy(&env, Some("fake-environment"));
    assert_eq!(code, 1);
    assert!(stderr.contains("is not empty"), "{stderr}");
    let overwrite = [env[0], env[1], "--overwrite"];
    let (code, stderr) = deploy(&overwrite, Some("fake-environment"));
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("fake-"), "{stderr}");
    assert_eq!(deployed(), "rcon.password=fake-environment\n");

    let (code, stderr) = deploy(&["--network", "x", "--overwrite"], None);
    assert_eq!(code, 1);
    assert!(stderr.contains("deploy takes the network as its first argument"));
}

/// A copy of mcnet that asks `stub` for releases, so that an upgrade never
/// replaces the binary under test.
fn upgrade(stub: &stub::Stub, program: &std::path::Path, args: &[&str]) -> (i32, String, String) {
    let output = std::process::Command::new(program)
        .arg("upgrade")
        .args(args)
        .env("MCNET_RELEASES_API", format!("{}/v2", stub.url))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// Serves a release whose programs are `bytes`, listed with `digest`.
fn serve_release(stub: &stub::Stub, tag: &str, bytes: &[u8], digest: &str) {
    let assets: Vec<_> = ["mcnet-x86_64-linux", "mcnet-x86_64-windows.exe"]
        .into_iter()
        .map(|name| {
            let mut state = stub.state.lock().unwrap();
            state.files.insert(name.to_owned(), bytes.to_vec());
            serde_json::json!({
                "name": name,
                "digest": digest,
                "browser_download_url": format!("{}/files/{name}", stub.url),
            })
        })
        .collect();
    let release = serde_json::json!({ "tag_name": tag, "assets": assets });
    mr::serve(stub, "/releases/latest", &release);
}

#[test]
fn upgrade_replaces_the_program_with_a_newer_release() {
    let temp = tempfile::tempdir().unwrap();
    let program = temp.path().join("mcnet.exe");
    std::fs::copy(trycmd::cargo::cargo_bin!("mcnet"), &program).unwrap();
    let original = std::fs::read(&program).unwrap();
    let new = b"the next mcnet";
    let digest = format!("sha256:{}", mcnet_core::jar::sha256(new));
    let stub = stub::Stub::start();

    // The same version, or an older one, changes nothing.
    for tag in [concat!("v", env!("CARGO_PKG_VERSION")), "v0.0.1"] {
        serve_release(&stub, tag, new, &digest);
        let (code, stdout, stderr) = upgrade(&stub, &program, &[]);
        assert_eq!(code, 0, "{stderr}");
        assert!(stdout.ends_with("is the latest version\n"), "{stdout}");
    }

    serve_release(&stub, "v99.0.0", new, &digest);
    let (code, _, stderr) = upgrade(&stub, &program, &["--dry-run"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("Would update"), "{stderr}");
    assert_eq!(std::fs::read(&program).unwrap(), original);

    serve_release(&stub, "v99.0.0", new, &format!("sha256:{}", "0".repeat(64)));
    let (code, _, stderr) = upgrade(&stub, &program, &[]);
    assert_eq!(code, 1);
    assert!(stderr.contains("does not match the SHA-256"), "{stderr}");
    assert_eq!(std::fs::read(&program).unwrap(), original);

    serve_release(&stub, "v99.0.0", new, &digest);
    let (code, _, stderr) = upgrade(&stub, &program, &[]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("to 99.0.0"), "{stderr}");
    assert_eq!(std::fs::read(&program).unwrap(), new);
}
