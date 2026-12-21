//! Tells people that a newer mcnet exists, without getting in the way of
//! the command: the question runs next to it, and at most once a day.

use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime};

use mcnet_core::ops::newer::newer;

use crate::cli::{Command, GlobalOptions};
use crate::commands::upgrade::releases;

/// Set to anything to never ask.
const OFF: &str = "MCNET_NO_UPDATE_NOTICE";
/// How long the question may take, counted from the start of the command.
const LIMIT: Duration = Duration::from_secs(2);

/// A question on its way.
pub struct Notice {
    answer: Receiver<Option<String>>,
    until: Instant,
}

impl Notice {
    /// Asks in the background. `None` when nobody would read the answer.
    pub fn start(command: &Command, global: &GlobalOptions) -> Option<Self> {
        if !wanted(
            command,
            global,
            std::io::stderr().is_terminal(),
            std::env::var_os(OFF),
        ) {
            return None;
        }
        let file = cache_folder()?.join("mcnet").join("latest-release.json");
        let (sender, answer) = channel();
        std::thread::spawn(move || {
            let releases = releases().with_timeout(LIMIT);
            let current = env!("CARGO_PKG_VERSION");
            let _ = sender.send(newer(&releases, &file, current, SystemTime::now()));
        });
        Some(Self {
            answer,
            until: Instant::now() + LIMIT,
        })
    }

    /// The newer version. Waits only for what is left of the limit.
    pub fn finish(self) -> Option<String> {
        let left = self.until.saturating_duration_since(Instant::now());
        self.answer.recv_timeout(left).ok().flatten()
    }
}

fn wanted(
    command: &Command,
    global: &GlobalOptions,
    terminal: bool,
    off: Option<OsString>,
) -> bool {
    terminal
        && !global.json
        && !global.quiet
        && off.is_none_or(|value| value.is_empty())
        && !matches!(command, Command::Upgrade)
}

/// The folder for files that can be deleted at any time.
fn cache_folder() -> Option<PathBuf> {
    let folder = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    if cfg!(windows) {
        folder("LOCALAPPDATA")
    } else {
        folder("XDG_CACHE_HOME").or_else(|| Some(folder("HOME")?.join(".cache")))
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::cli::App;

    #[test]
    fn only_people_at_a_terminal_get_the_notice() {
        let wanted = |arguments: &[&str], terminal, off: Option<&str>| {
            let app = App::try_parse_from(["mcnet"].iter().chain(arguments)).unwrap();
            wanted(&app.command, &app.global, terminal, off.map(OsString::from))
        };
        assert!(wanted(&["validate"], true, None));
        assert!(wanted(&["validate"], true, Some("")));
        assert!(!wanted(&["validate"], true, Some("1")));
        assert!(!wanted(&["validate"], false, None));
        assert!(!wanted(&["validate", "--json"], true, None));
        assert!(!wanted(&["validate", "--quiet"], true, None));
        assert!(!wanted(&["upgrade"], true, None));
    }
}
