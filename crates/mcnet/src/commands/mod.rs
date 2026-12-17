//! One module per command: arguments to a core request, and back to a
//! report.

mod init;
mod plugin;
mod rules;
mod run;
mod server;
mod validate;
mod version;

use mcnet_core::network::Network;
use mcnet_core::report::Report;

use crate::cli::{Command, GlobalOptions};

/// What a command produces: its report, and the text of its result for
/// people, written to stdout unless the output is JSON.
pub struct Output {
    pub report: Report,
    pub stdout: String,
    /// The exit code of a process the command ran, for `mcnet run`.
    pub code: Option<i32>,
    /// How many items of the report are already on the screen.
    pub shown: usize,
}

impl Output {
    pub fn new(report: Report, stdout: String) -> Self {
        Self {
            report,
            stdout,
            code: None,
            shown: 0,
        }
    }

    /// A report with nothing for stdout.
    pub fn report(report: Report) -> Self {
        Self::new(report, String::new())
    }
}

pub fn run(command: &Command, global: &GlobalOptions) -> anyhow::Result<Output> {
    match command {
        Command::Init { folder } => init::run(folder.as_deref(), global),
        Command::Server(command) => server::run(command, global),
        Command::Plugin(command) => plugin::run(command, global),
        Command::Rules(command) => rules::run(command, global),
        Command::Run(arguments) => run::run(arguments, global),
        Command::Validate { servers } => validate::run(servers, global),
        Command::Version => version::run(),
    }
}

/// The network of the command: `--network`, or the closest one above the
/// current folder, with `--env` when given.
pub fn network(global: &GlobalOptions) -> anyhow::Result<Network> {
    let network = match &global.network {
        Some(folder) => Network::open(folder)?,
        None => Network::find(&std::env::current_dir()?)?,
    };
    Ok(network.with_env_file(global.env.clone()))
}
