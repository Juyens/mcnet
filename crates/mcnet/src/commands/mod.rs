//! One module per command: arguments to a core request, and back to a
//! report.

mod bucket;
mod deploy;
mod init;
mod plugin;
mod rules;
mod run;
mod server;
mod transfer;
pub mod upgrade;
mod validate;
mod version;

use mcnet_core::Error;
use mcnet_core::env::Values;
use mcnet_core::network::Network;
use mcnet_core::report::Report;
use mcnet_core::source::{BucketConfig, BucketStore};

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
    /// Whether `stdout` sums up the items that have a topic, so that they are
    /// not shown one by one.
    pub brief: bool,
}

impl Output {
    pub fn new(report: Report, stdout: String) -> Self {
        Self {
            report,
            stdout,
            code: None,
            shown: 0,
            brief: false,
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
        Command::Upload { .. } | Command::Fetch { .. } | Command::World(_) => {
            transfer::run(command, global)
        }
        Command::Bucket(command) => bucket::run(command, global),
        Command::Deploy { .. } => deploy::run(command, global),
        Command::Validate { servers, topics } => validate::run(servers, topics, global),
        Command::Upgrade => upgrade::run(global),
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

/// The environment of mcnet, as text; variables that are not valid UTF-8
/// are left out.
fn process_environment() -> Values {
    let mut values = Values::new();
    for (key, value) in std::env::vars_os() {
        if let (Some(key), Some(value)) = (key.to_str(), value.to_str()) {
            values.insert(key, value);
        }
    }
    values
}

/// The settings of the bucket, from the process environment or else the
/// `.env`. `None` when there is no bucket.
fn read_bucket_config(network: &Network) -> anyhow::Result<Option<BucketConfig>> {
    let values = Values::load(network.env_file())?.overridden_by(&process_environment());
    Ok(BucketConfig::from_values(&values)?)
}

/// The settings of the bucket, for the commands that need one.
fn bucket_config(network: &Network) -> anyhow::Result<BucketConfig> {
    read_bucket_config(network)?.ok_or_else(no_bucket)
}

/// The bucket of the `MCNET_BUCKET_*` variables, with its name. `None` when
/// there is none.
fn open_bucket(network: &Network) -> anyhow::Result<Option<(BucketStore, String)>> {
    let Some(config) = read_bucket_config(network)? else {
        return Ok(None);
    };
    let name = config.bucket().to_owned();
    Ok(Some((BucketStore::new(config).map_err(Error::from)?, name)))
}

/// The bucket, for the commands that need one.
fn require_bucket(network: &Network) -> anyhow::Result<(BucketStore, String)> {
    open_bucket(network)?.ok_or_else(no_bucket)
}

fn no_bucket() -> anyhow::Error {
    Error::invalid(
        "no bucket is configured",
        "set MCNET_BUCKET_ENDPOINT, MCNET_BUCKET_NAME, MCNET_BUCKET_ACCESS_KEY_ID and MCNET_BUCKET_SECRET_ACCESS_KEY in the .env",
    )
    .into()
}
