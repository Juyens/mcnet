//! The `mcnet` command line. All the work happens in `mcnet-core`; this
//! binary parses arguments, runs one command and renders its report.

mod cli;
mod commands;
mod notice;
mod progress;
mod prompt;
mod render;
mod table;

use std::process::ExitCode;

use clap::Parser;

use crate::cli::App;
use crate::commands::Output;
use crate::notice::Notice;

fn main() -> ExitCode {
    let app = App::parse();
    let options = render::Options::from(&app.global);
    progress::start(&app.global, options);
    let notice = Notice::start(&app.command, &app.global);
    let output = commands::run(&app.command, &app.global)
        .unwrap_or_else(|error| Output::report(render::failure(app.command.name(), &error)));
    let ok = output.report.ok();
    if let Err(error) = render::emit(&output, options) {
        // stdout or stderr is closed, for example by a pipe; nothing more
        // can be shown.
        if error.kind() != std::io::ErrorKind::BrokenPipe {
            return ExitCode::FAILURE;
        }
    }
    if let Some(latest) = notice.and_then(Notice::finish) {
        // The command is done; not being able to say this is no failure.
        let _ = render::newer(&latest, options);
    }
    match (ok, output.code) {
        (false, _) => ExitCode::FAILURE,
        (true, None) => ExitCode::SUCCESS,
        // The code of the server process; one that does not fit is a failure.
        (true, Some(code)) => u8::try_from(code).map_or(ExitCode::FAILURE, ExitCode::from),
    }
}
