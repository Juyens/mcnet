//! The daily question about a newer release, against a local stub.

#[path = "common/stub.rs"]
mod stub;

use std::path::Path;
use std::time::{Duration, SystemTime};

use mcnet_core::ops::newer::newer;
use mcnet_core::ops::upgrade::Releases;

use stub::Stub;

const LATEST: &str = "/v2/releases/latest";
const HOUR: Duration = Duration::from_hours(1);

fn publish(stub: &Stub, tag: &str) {
    let answer = format!(r#"{{ "tag_name": "{tag}", "assets": [] }}"#);
    let mut state = stub.state.lock().unwrap();
    state.api.insert(LATEST.to_owned(), answer.into_bytes());
}

fn asked(stub: &Stub) -> usize {
    stub.state.lock().unwrap().requests.len()
}

fn ask(stub: &Stub, file: &Path, current: &str, now: SystemTime) -> Option<String> {
    newer(
        &Releases::with_api(&format!("{}/v2", stub.url)),
        file,
        current,
        now,
    )
}

#[test]
fn github_is_asked_once_a_day() {
    let (stub, temp) = (Stub::start(), tempfile::tempdir().unwrap());
    let file = temp.path().join("mcnet/latest.json");
    let now = SystemTime::now();
    publish(&stub, "v0.4.0");
    assert_eq!(ask(&stub, &file, "0.3.1", now).as_deref(), Some("0.4.0"));
    // The answer is remembered, and stops mattering after the upgrade.
    publish(&stub, "v0.5.0");
    let later = now + 23 * HOUR;
    assert_eq!(ask(&stub, &file, "0.3.1", later).as_deref(), Some("0.4.0"));
    assert_eq!(ask(&stub, &file, "0.4.0", later), None);
    assert_eq!(asked(&stub), 1);
    let tomorrow = now + 25 * HOUR;
    assert_eq!(
        ask(&stub, &file, "0.4.0", tomorrow).as_deref(),
        Some("0.5.0")
    );
    assert_eq!(asked(&stub), 2);
}

#[test]
fn a_failed_question_waits_for_the_next_day_too() {
    let (stub, temp) = (Stub::start(), tempfile::tempdir().unwrap());
    let file = temp.path().join("latest.json");
    let now = SystemTime::now();
    // The stub answers 404.
    assert_eq!(ask(&stub, &file, "0.3.1", now), None);
    publish(&stub, "v0.4.0");
    assert_eq!(ask(&stub, &file, "0.3.1", now + HOUR), None);
    assert_eq!(asked(&stub), 1);
    // A clock that went back does not silence it for longer.
    let back = now - 48 * HOUR;
    assert_eq!(ask(&stub, &file, "0.3.1", back).as_deref(), Some("0.4.0"));
}

#[test]
fn only_a_newer_version_is_news() {
    let temp = tempfile::tempdir().unwrap();
    for (number, tag) in ["v0.3.1", "v0.3.0", "nightly", "v1.0.0\u{1b}[31m"]
        .iter()
        .enumerate()
    {
        let stub = Stub::start();
        publish(&stub, tag);
        let file = temp.path().join(number.to_string());
        assert_eq!(ask(&stub, &file, "0.3.1", SystemTime::now()), None, "{tag}");
    }
}

#[test]
fn a_damaged_or_unwritable_file_is_no_problem() {
    let (stub, temp) = (Stub::start(), tempfile::tempdir().unwrap());
    publish(&stub, "v0.4.0");
    let file = temp.path().join("latest.json");
    std::fs::write(&file, "{ broken").unwrap();
    let now = SystemTime::now();
    assert_eq!(ask(&stub, &file, "0.3.1", now).as_deref(), Some("0.4.0"));
    // Without a place to remember the answer, it does not ask every time.
    let inside_a_file = file.join("latest.json");
    assert_eq!(ask(&stub, &inside_a_file, "0.3.1", now), None);
    assert_eq!(asked(&stub), 1);
}
