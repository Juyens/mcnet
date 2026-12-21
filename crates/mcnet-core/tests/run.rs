//! `mcnet run`. Every value here is a fake written by the test.

mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};

use mcnet_core::Error;
use mcnet_core::env::Values;
use mcnet_core::ops::run::{Launch, RunRequest, run};
use mcnet_core::ops::{rules, server};
use mcnet_core::report::{Code, Level};
use mcnet_core::resolve::{JarSource, Resolvers};

use common::{Fixture, hold_lock, items, write};

const PROPERTIES: &str = "motd=A server\r\nrcon.password=${RUN_TEST_RCON}\r\n";
const PAPER: &str = "# Paper\nproxies:\n  velocity:\n    enabled: true # keep me\n    secret: '${RUN_TEST_VELOCITY}'\n";
const RCON: &str = "fake-rcon-value";
const VELOCITY: &str = "fake: velocity #value";

/// Server `survival` with two files of secrets and a `.env` with their
/// values, a setting and an mcnet credential.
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
    fixture.write(
        "manifests/survival/server.rules.json",
        r#"{ "manifestVersion": 1,
  "rules": [{ "path": "server.properties", "to": "git" }, { "path": "config/**", "to": "git" }],
  "secrets": [
    { "file": "server.properties", "key": "rcon.password", "env": "RUN_TEST_RCON" },
    { "file": "config/paper-global.yml", "key": "proxies.velocity.secret", "env": "RUN_TEST_VELOCITY" }
  ] }"#,
    );
    fixture.write("servers/survival/files/server.properties", PROPERTIES);
    fixture.write("servers/survival/files/config/paper-global.yml", PAPER);
    fixture.write(
        ".env",
        format!(
            "RUN_TEST_RCON={RCON}\nRUN_TEST_VELOCITY=\"{VELOCITY}\"\nMEMORY=2G\nMCNET_BUCKET_SECRET=fake-key\nSHADOWED=from-env-file\n"
        ),
    );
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

fn request() -> RunRequest {
    let mut environment = Values::new();
    environment.insert("SHADOWED", "from-process");
    RunRequest {
        server: "survival".parse().unwrap(),
        command: "./start.sh".to_owned(),
        allow_missing: false,
        force: false,
        dry_run: false,
        environment,
    }
}

fn properties(fixture: &Fixture) -> String {
    fixture.read("servers/survival/files/server.properties")
}

fn paper(fixture: &Fixture) -> String {
    fixture.read("servers/survival/files/config/paper-global.yml")
}

fn assert_restored(fixture: &Fixture) {
    assert_eq!(properties(fixture), PROPERTIES);
    // Byte for byte: the quotes around the placeholder stay too.
    assert_eq!(paper(fixture), PAPER);
}

#[test]
fn values_are_there_while_the_server_runs_and_gone_after() {
    let fixture = fixture();
    let mut seen = None;
    let outcome = run(&fixture.network, &request(), |launch: &Launch<'_>| {
        assert!(launch.dir.ends_with("servers/survival/files"));
        seen = Some((properties(&fixture), paper(&fixture), launch.env.clone()));
        Ok(7)
    })
    .unwrap();
    assert_eq!(outcome.code, Some(7));
    let (during_properties, during_paper, env) = seen.unwrap();
    assert!(during_properties.contains("rcon.password=fake-rcon-value\r\n"));
    assert!(during_paper.contains("enabled: true # keep me\n"));
    assert!(during_paper.contains(VELOCITY.split(':').next().unwrap()));
    // The .env reaches the process, except mcnet's own variables and
    // those the process environment already sets.
    let names: Vec<_> = env.iter().map(|(key, _)| key.as_str()).collect();
    assert_eq!(names, ["MEMORY", "RUN_TEST_RCON", "RUN_TEST_VELOCITY"]);
    assert_restored(&fixture);
    assert_eq!(
        items(&outcome.report, Level::Change, Code::Run)[0]
            .message
            .as_deref(),
        Some("./start.sh in servers/survival/files/")
    );
}

#[test]
fn the_process_environment_wins_for_secret_values() {
    let fixture = fixture();
    let mut request = request();
    request
        .environment
        .insert("RUN_TEST_RCON", "from-process-env");
    run(&fixture.network, &request, |_: &Launch<'_>| {
        assert!(properties(&fixture).contains("rcon.password=from-process-env"));
        Ok(0)
    })
    .unwrap();
    assert_restored(&fixture);
}

#[test]
fn placeholders_come_back_when_the_server_fails_to_start() {
    let fixture = fixture();
    let outcome = run(&fixture.network, &request(), |_: &Launch<'_>| {
        Err(Error::invalid(
            "cannot start ./start.sh",
            "check the command",
        ))
    })
    .unwrap();
    assert_eq!(outcome.code, None);
    assert!(!outcome.report.ok());
    assert_eq!(
        items(&outcome.report, Level::Error, Code::Failed)[0]
            .message
            .as_deref(),
        Some("cannot start ./start.sh")
    );
    assert_restored(&fixture);
}

#[test]
fn placeholders_come_back_after_a_panic() {
    let fixture = fixture();
    let result = catch_unwind(AssertUnwindSafe(|| {
        run(&fixture.network, &request(), |_: &Launch<'_>| {
            panic!("the caller broke");
        })
    }));
    assert!(result.is_err());
    assert_restored(&fixture);
}

/// A real process that is killed before it ends.
#[test]
fn placeholders_come_back_when_the_server_is_killed() {
    let fixture = fixture();
    let outcome = run(&fixture.network, &request(), |launch: &Launch<'_>| {
        let mut command = if cfg!(windows) {
            let mut command = std::process::Command::new("cmd");
            command.args(["/c", "ping -n 30 127.0.0.1 > nul"]);
            command
        } else {
            let mut command = std::process::Command::new("sleep");
            command.arg("30");
            command
        };
        let mut child = command.current_dir(&launch.dir).spawn().unwrap();
        child.kill().unwrap();
        let status = child.wait().unwrap();
        assert!(!status.success());
        Ok(status.code().unwrap_or(137))
    })
    .unwrap();
    assert_ne!(outcome.code, Some(0));
    assert_restored(&fixture);
}

#[test]
fn values_left_by_a_killed_mcnet_are_cleaned_first() {
    let fixture = fixture();
    // As if mcnet had been killed while the server ran.
    fixture.write(
        "servers/survival/files/server.properties",
        "motd=A server\r\nrcon.password=stale-value\r\n",
    );
    run(&fixture.network, &request(), |_: &Launch<'_>| {
        assert!(properties(&fixture).contains("rcon.password=fake-rcon-value"));
        Ok(0)
    })
    .unwrap();
    assert_restored(&fixture);
}

#[test]
fn changes_the_server_made_while_running_stay() {
    let fixture = fixture();
    run(&fixture.network, &request(), |_: &Launch<'_>| {
        // The server rewrites its file: another value and a new key.
        let text = properties(&fixture).replace("A server", "Edited") + "max-players=50\r\n";
        fixture.write("servers/survival/files/server.properties", text);
        Ok(0)
    })
    .unwrap();
    assert_eq!(
        properties(&fixture),
        "motd=Edited\r\nrcon.password=${RUN_TEST_RCON}\r\nmax-players=50\r\n"
    );
}

#[test]
fn a_key_the_server_removed_is_reported_and_other_files_are_restored() {
    let fixture = fixture();
    let outcome = run(&fixture.network, &request(), |_: &Launch<'_>| {
        fixture.write(
            "servers/survival/files/server.properties",
            "motd=A server\n",
        );
        Ok(0)
    })
    .unwrap();
    let problem = &items(&outcome.report, Level::Error, Code::SecretPlaintext)[0];
    assert_eq!(
        problem.path.as_deref(),
        Some("servers/survival/files/server.properties")
    );
    assert!(!outcome.report.ok());
    assert_eq!(paper(&fixture), PAPER);
}

#[test]
fn a_missing_variable_stops_it_before_anything_changes() {
    let fixture = fixture();
    fixture.write(".env", "RUN_TEST_VELOCITY=x\n");
    let error = run(&fixture.network, &request(), |_: &Launch<'_>| {
        unreachable!("the server must not start")
    })
    .unwrap_err();
    assert_eq!(error.to_string(), "no value for RUN_TEST_RCON in .env");
    assert_eq!(properties(&fixture), PROPERTIES);
}

#[test]
fn pinned_files_must_be_in_place_unless_allowed() {
    let fixture = fixture();
    fixture.write("servers/survival/files/paper.jar", b"changed");
    let outcome = run(&fixture.network, &request(), |_: &Launch<'_>| {
        unreachable!("the server must not start")
    })
    .unwrap();
    assert!(!outcome.report.ok());
    assert_eq!(outcome.code, None);
    let item = &items(&outcome.report, Level::Error, Code::JarHashMismatch)[0];
    assert_eq!(
        item.path.as_deref(),
        Some("servers/survival/files/paper.jar")
    );
    assert_eq!(outcome.report.count(Level::Change), 0);
    let mut request = request();
    request.allow_missing = true;
    let outcome = run(&fixture.network, &request, |_: &Launch<'_>| Ok(0)).unwrap();
    assert_eq!(
        items(&outcome.report, Level::Warning, Code::JarHashMismatch).len(),
        1
    );
}

#[test]
fn a_running_server_is_refused_unless_forced() {
    let fixture = fixture();
    fixture.write("servers/survival/files/world/session.lock", "x");
    let Some(_held) = hold_lock(
        &fixture
            .root()
            .join("servers/survival/files/world/session.lock"),
    ) else {
        return;
    };
    let error = run(&fixture.network, &request(), |_: &Launch<'_>| {
        unreachable!("the server must not start")
    })
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "server survival is running: servers/survival/files/world/session.lock is locked"
    );
    let mut request = request();
    request.force = true;
    run(&fixture.network, &request, |_: &Launch<'_>| Ok(0)).unwrap();
}

#[test]
fn a_dry_run_checks_but_writes_and_starts_nothing() {
    let fixture = fixture();
    let mut request = request();
    request.dry_run = true;
    let outcome = run(&fixture.network, &request, |_: &Launch<'_>| {
        unreachable!("the server must not start")
    })
    .unwrap();
    assert_eq!(outcome.code, None);
    assert_eq!(outcome.report.count(Level::Change), 1);
    assert_eq!(properties(&fixture), PROPERTIES);
}

#[test]
fn values_never_reach_the_report() {
    let fixture = fixture();
    let outcome = run(&fixture.network, &request(), |_: &Launch<'_>| {
        fixture.write("servers/survival/files/server.properties", "motd=x\n");
        Ok(0)
    })
    .unwrap();
    let json = serde_json::to_string(&outcome.report).unwrap();
    for value in [RCON, VELOCITY, "fake-key", "2G"] {
        assert!(!json.contains(value), "{value}");
    }
}
