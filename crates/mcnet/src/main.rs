//! The `mcnet` command line. All the work happens in `mcnet-core`; this
//! binary parses arguments, runs one command and renders its report.

mod cli;
mod commands;
mod prompt;
mod render;

use std::process::ExitCode;

use clap::Parser;

use crate::cli::App;
use crate::commands::Output;

fn main() -> ExitCode {
    let app = App::parse();
    let options = render::Options::from(&app.global);
    let output = commands::run(&app.command, &app.global).unwrap_or_else(|error| Output {
        report: render::failure(app.command.name(), &error),
        stdout: String::new(),
    });
    let ok = output.report.ok();
    if let Err(error) = render::emit(&output, options) {
        // stdout or stderr is closed, for example by a pipe; nothing more
        // can be shown.
        if error.kind() != std::io::ErrorKind::BrokenPipe {
            return ExitCode::FAILURE;
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
