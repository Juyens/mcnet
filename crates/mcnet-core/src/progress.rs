//! What a long operation is doing, while it does it.
//!
//! An operation opens a [`Task`] and moves it forward; nothing is shown
//! unless the program [installed](install) a [`Sink`]. Tasks nest: the
//! newest one is on screen, and the one below comes back when it ends.

use std::fmt::Write as _;
use std::io::Read;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::ops::format_size;

/// Fewer redraws than this apart are skipped.
const EVERY: Duration = Duration::from_millis(100);
/// Longer subjects are cut, so the line fits a terminal.
const SUBJECT: usize = 48;

/// One line of progress: a verb, such as `Fetching`, and the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub verb: &'static str,
    pub rest: String,
}

/// Where the progress goes, such as the terminal.
pub trait Sink: Send + Sync {
    /// Shows `line` in place of the last one, or clears it with `None`.
    fn show(&self, line: Option<&Line>);
}

static SINK: OnceLock<Box<dyn Sink>> = OnceLock::new();
static TASKS: Mutex<Board> = Mutex::new(Board::new());

/// Sends progress to `sink` from now on. Only the first call counts.
pub fn install(sink: Box<dyn Sink>) {
    let _ = SINK.set(sink);
}

/// What is counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Items,
    Bytes,
}

/// What the screen needs.
#[derive(Debug, PartialEq, Eq)]
enum Draw {
    /// Nothing yet: the last redraw was a moment ago.
    Skip,
    Clear,
    Line(Line),
}

/// The open tasks, the newest last.
struct Board {
    next: u64,
    tasks: Vec<Entry>,
    drawn: Option<Instant>,
}

struct Entry {
    id: u64,
    verb: &'static str,
    subject: String,
    unit: Unit,
    done: u64,
    total: Option<u64>,
}

impl Entry {
    fn line(&self) -> Line {
        let amount = |count: u64| match self.unit {
            Unit::Items => count.to_string(),
            Unit::Bytes => format_size(count),
        };
        let mut rest = self.subject.clone();
        match (self.total, self.unit) {
            (Some(total), _) => {
                let _ = write!(rest, " {}/{}", amount(self.done), amount(total));
            }
            (None, Unit::Bytes) if self.done > 0 => {
                let _ = write!(rest, " {}", amount(self.done));
            }
            (None, _) => {}
        }
        Line {
            verb: self.verb,
            rest: rest.trim_start().to_owned(),
        }
    }
}

impl Board {
    const fn new() -> Self {
        Self {
            next: 0,
            tasks: Vec::new(),
            drawn: None,
        }
    }

    fn open(&mut self, verb: &'static str, subject: String, unit: Unit, total: Option<u64>) -> u64 {
        self.next += 1;
        self.tasks.push(Entry {
            id: self.next,
            verb,
            subject,
            unit,
            done: 0,
            total,
        });
        self.next
    }

    fn add(&mut self, id: u64, amount: u64) {
        if let Some(entry) = self.tasks.iter_mut().find(|entry| entry.id == id) {
            entry.done += amount;
        }
    }

    fn close(&mut self, id: u64) {
        self.tasks.retain(|entry| entry.id != id);
    }

    /// What to draw now: the newest task's line, or nothing.
    fn redraw(&mut self, force: bool, now: Instant) -> Draw {
        let due = self.drawn.is_none_or(|drawn| now - drawn >= EVERY);
        if !force && !due {
            return Draw::Skip;
        }
        self.drawn = Some(now);
        match self.tasks.last() {
            Some(entry) => Draw::Line(entry.line()),
            None => Draw::Clear,
        }
    }
}

fn update(force: bool, change: impl FnOnce(&mut Board)) {
    let Some(sink) = SINK.get() else {
        return;
    };
    let mut board = TASKS.lock().unwrap_or_else(PoisonError::into_inner);
    change(&mut board);
    match board.redraw(force, Instant::now()) {
        Draw::Skip => {}
        Draw::Clear => sink.show(None),
        Draw::Line(line) => sink.show(Some(&line)),
    }
}

/// Something under way. It leaves the screen when dropped.
pub struct Task {
    id: Option<u64>,
}

impl Task {
    fn open(
        verb: &'static str,
        subject: impl Into<String>,
        unit: Unit,
        total: Option<u64>,
    ) -> Self {
        if SINK.get().is_none() {
            return Self { id: None };
        }
        let subject = cut(subject.into());
        let mut id = None;
        update(true, |board| {
            id = Some(board.open(verb, subject, unit, total));
        });
        Self { id }
    }

    /// Counts `amount` more done.
    pub fn add(&self, amount: u64) {
        if let Some(id) = self.id {
            update(false, |board| board.add(id, amount));
        }
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            update(true, |board| board.close(id));
        }
    }
}

/// A task of `total` items, such as files to fetch, or of an unknown number.
pub fn task(verb: &'static str, subject: impl Into<String>, total: Option<usize>) -> Task {
    let total = total.map(|total| u64::try_from(total).unwrap_or(u64::MAX));
    Task::open(verb, subject, Unit::Items, total)
}

/// Reads all of `reader`, at most `limit` bytes, showing how many came of
/// `length`, when it is known.
pub fn download(
    name: &str,
    mut reader: impl Read,
    length: Option<u64>,
    limit: u64,
) -> std::io::Result<Vec<u8>> {
    let task = Task::open("Downloading", name, Unit::Bytes, length);
    let mut bytes = Vec::new();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            return Ok(bytes);
        }
        if bytes.len() + read > usize::try_from(limit).unwrap_or(usize::MAX) {
            return Err(std::io::Error::other(format!(
                "more than {} to download",
                format_size(limit)
            )));
        }
        bytes.extend_from_slice(&chunk[..read]);
        task.add(read as u64);
    }
}

/// `text`, cut at the start with `...` when it is too long.
fn cut(text: String) -> String {
    let count = text.chars().count();
    if count <= SUBJECT {
        return text;
    }
    let kept: String = text.chars().skip(count - (SUBJECT - 3)).collect();
    format!("...{kept}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(draw: Draw) -> Line {
        match draw {
            Draw::Line(line) => line,
            other => panic!("no line: {other:?}"),
        }
    }

    #[test]
    fn the_newest_task_is_shown_and_the_older_comes_back() {
        let mut board = Board::new();
        let start = Instant::now();
        let outer = board.open("Checking", "server survival".into(), Unit::Items, None);
        let line = shown(board.redraw(true, start));
        assert_eq!(
            (line.verb, line.rest.as_str()),
            ("Checking", "server survival")
        );
        let inner = board.open("Checking", "urls".into(), Unit::Items, Some(26));
        board.add(inner, 3);
        // Too soon after the last redraw, unless forced.
        assert_eq!(board.redraw(false, start), Draw::Skip);
        let line = shown(board.redraw(false, start + EVERY));
        assert_eq!(line.rest, "urls 3/26");
        board.close(inner);
        let line = shown(board.redraw(true, start + EVERY));
        assert_eq!(line.rest, "server survival");
        board.close(outer);
        assert_eq!(board.redraw(true, start + EVERY), Draw::Clear);
    }

    #[test]
    fn bytes_are_shown_as_sizes() {
        let mut board = Board::new();
        let id = board.open(
            "Downloading",
            "paper.jar".into(),
            Unit::Bytes,
            Some(64_500_000),
        );
        board.add(id, 12_300_000);
        let line = shown(board.redraw(true, Instant::now()));
        assert_eq!(line.rest, "paper.jar 12.3 MB/64.5 MB");
    }

    #[test]
    fn a_download_stops_at_its_limit() {
        let bytes = vec![7; 200_000];
        assert_eq!(
            download("a", bytes.as_slice(), None, 300_000).unwrap(),
            bytes
        );
        let error = download("a", bytes.as_slice(), None, 100_000).unwrap_err();
        assert!(error.to_string().starts_with("more than"), "{error}");
    }

    #[test]
    fn long_names_keep_their_end() {
        let long = format!("{}/paper-26.2-135.jar", "plugins/".repeat(10));
        let cut = cut(long);
        assert_eq!(cut.chars().count(), SUBJECT);
        assert!(cut.starts_with("...") && cut.ends_with("paper-26.2-135.jar"));
    }
}
