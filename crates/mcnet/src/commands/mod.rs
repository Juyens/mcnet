//! One module per command: arguments to a core request, and back to a
//! report.

mod version;

use mcnet_core::report::Report;

use crate::cli::Command;

/// What a command produces: its report, and the text of its result for
/// people, written to stdout unless the output is JSON.
pub struct Output {
    pub report: Report,
    pub stdout: String,
}

pub fn run(command: &Command) -> anyhow::Result<Output> {
    match command {
        Command::Version => version::run(),
    }
}
