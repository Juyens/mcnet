//! Whether a release newer than this program exists, asked at most once a
//! day so that a command can say so.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::upgrade::{Releases, numbers};
use crate::plan::write_file;

const DAY: Duration = Duration::from_hours(24);

/// What the last question left in the file.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Seen {
    /// Seconds since 1970, also when the question failed.
    asked: u64,
    latest: Option<String>,
}

/// The latest release when it is newer than `current`. `file` remembers the
/// last answer for a day. Nothing here is worth an error: whatever goes wrong
/// only means that there is no news.
pub fn newer(releases: &Releases, file: &Path, current: &str, now: SystemTime) -> Option<String> {
    let mut seen = read(file);
    let now = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
    // A time in the future is from a clock that was wrong.
    let recent = now
        .checked_sub(seen.asked)
        .is_some_and(|age| age < DAY.as_secs());
    if !recent {
        // Written first: if it cannot be, or there is no network, the next
        // command must not ask again.
        seen.asked = now;
        write(file, &seen)?;
        if let Ok(latest) = releases.latest_version() {
            seen.latest = Some(latest);
            write(file, &seen)?;
        }
    }
    seen.latest
        .filter(|latest| numbers(latest) > numbers(current))
}

fn read(file: &Path) -> Seen {
    std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write(file: &Path, seen: &Seen) -> Option<()> {
    let bytes = serde_json::to_vec(seen).ok()?;
    write_file(file, &bytes).ok()
}
