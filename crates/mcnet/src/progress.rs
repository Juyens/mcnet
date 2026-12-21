//! The progress line on the terminal: one line that is drawn again in place,
//! on stderr, and erased when the work ends.

use std::io::{IsTerminal, Write};
use std::sync::{Mutex, PoisonError};

use anstream::AutoStream;
use anstyle::{AnsiColor, Style};
use mcnet_core::progress::{Line, Sink, install};

use crate::cli::GlobalOptions;
use crate::render::Options;

const VERB: Style = AnsiColor::Cyan.on_default().bold();
/// As the status verbs of the report.
const VERB_WIDTH: usize = 12;

/// Draws progress when someone is watching: on a terminal, and not with
/// `--json` or `--quiet`.
pub fn start(global: &GlobalOptions, options: Options) {
    if std::io::stderr().is_terminal() && !global.json && !global.quiet {
        install(Box::new(Terminal {
            options,
            width: Mutex::new(0),
        }));
    }
}

struct Terminal {
    options: Options,
    /// How long the line on screen is, to erase what a shorter one leaves.
    width: Mutex<usize>,
}

impl Sink for Terminal {
    fn show(&self, line: Option<&Line>) {
        let mut width = self.width.lock().unwrap_or_else(PoisonError::into_inner);
        let mut stderr = AutoStream::new(std::io::stderr().lock(), self.options.color);
        let (text, length) = match line {
            Some(line) => (
                format!("{VERB}{:>VERB_WIDTH$}{VERB:#} {}", line.verb, line.rest),
                VERB_WIDTH.max(line.verb.len()) + 1 + line.rest.chars().count(),
            ),
            None => (String::new(), 0),
        };
        let blank = " ".repeat(width.saturating_sub(length));
        // A terminal that is gone can be left as it is.
        let _ = write!(stderr, "\r{text}{blank}\r");
        if line.is_some() {
            let _ = write!(stderr, "{text}");
        }
        let _ = stderr.flush();
        *width = length;
    }
}
