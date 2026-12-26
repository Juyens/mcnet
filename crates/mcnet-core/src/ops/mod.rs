//! One module per command. Each takes a request and returns a report.

pub mod bucket;
pub mod deploy;
pub mod init;
mod installed;
pub mod listing;
pub mod newer;
pub mod plugin;
pub mod rules;
pub mod run;
pub mod server;
mod stored;
pub mod sync;
pub mod upgrade;
pub mod validate;
pub mod world;

/// A question for the user before a destructive change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// The question, such as `"delete server survival"`.
    pub message: String,
    /// What will be deleted, one line each.
    pub details: Vec<String>,
}

/// The user's answer to a [`Prompt`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    /// Nobody can answer: no terminal, or output for a script.
    CannotAsk,
}

/// Asks the user. The CLI asks in the terminal, the app shows a dialog and
/// tests answer fixed values.
pub trait Confirm {
    fn confirm(&self, prompt: &Prompt) -> Answer;
}

/// Answers every prompt the same way, for tests and for `--yes`.
#[derive(Debug, Clone, Copy)]
pub struct Always(pub Answer);

impl Confirm for Always {
    fn confirm(&self, _: &Prompt) -> Answer {
        self.0
    }
}

/// A size in bytes for people: `512 B`, `3.4 KB`, `1.2 GB`.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut size = bytes;
    let mut unit = 0;
    // Tenths of the unit, in integers to stay exact.
    while size >= 1_000_000 && unit + 1 < UNITS.len() {
        size /= 1000;
        unit += 1;
    }
    let tenths = (size + 50) / 100;
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

/// `1 file` or `2 files`.
pub(crate) fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_for_people() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(999), "999 B");
        assert_eq!(format_size(1000), "1.0 KB");
        assert_eq!(format_size(3_449), "3.4 KB");
        assert_eq!(format_size(1_250_000), "1.3 MB");
        assert_eq!(format_size(90_000_000), "90.0 MB");
        assert_eq!(format_size(1_200_000_000), "1.2 GB");
    }
}
