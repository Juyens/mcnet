//! Command line arguments.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use mcnet_core::model::{PluginName, ServerName, Text};

/// Describe a Minecraft server network in Git and deploy it
#[derive(Debug, Parser)]
#[command(name = "mcnet", version)]
pub struct App {
    #[command(flatten)]
    pub global: GlobalOptions,

    #[command(subcommand)]
    pub command: Command,
}

/// Options every command takes. Each flag is a separate switch on the
/// command line, so they stay separate bools.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Args)]
pub struct GlobalOptions {
    /// The network folder [default: searched upwards from the current folder]
    #[arg(long, global = true, value_name = "FOLDER")]
    pub network: Option<PathBuf>,

    /// The .env file to use instead of the network's
    #[arg(long, global = true, value_name = "FILE")]
    pub env: Option<PathBuf>,

    /// Report the changes without making them
    #[arg(long, global = true)]
    pub dry_run: bool,

    /// Print one JSON report on stdout and nothing else
    #[arg(long, global = true)]
    pub json: bool,

    /// Show only errors
    #[arg(long, short, global = true, conflicts_with = "verbose")]
    pub quiet: bool,

    /// Also show info items and full lists
    #[arg(long, short, global = true)]
    pub verbose: bool,

    /// When to use colour
    #[arg(long, global = true, value_name = "WHEN", default_value = "auto")]
    pub color: ColorWhen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ColorWhen {
    /// Only when the stream is a terminal, honouring `NO_COLOR` and
    /// `CLICOLOR_FORCE`
    Auto,
    Always,
    Never,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create the folders and files of a new network
    Init {
        /// The folder of the network [default: the current folder]
        folder: Option<PathBuf>,
    },
    /// Add, import or remove servers
    #[command(subcommand)]
    Server(ServerCommand),
    /// Add, update or remove the plugins of a server
    #[command(subcommand)]
    Plugin(PluginCommand),
    /// Regenerate or explain the rules of a server
    #[command(subcommand)]
    Rules(RulesCommand),
    /// Start a server with its secrets filled in from the .env
    Run(RunArgs),
    /// Upload the pinned jars and bucket files the bucket does not have
    Upload {
        #[command(flatten)]
        servers: ServerSelection,
        /// Upload again what is already there, and share this machine's copy of
        /// bucket files that also changed elsewhere
        #[arg(long, conflicts_with = "skip")]
        force: bool,
        /// Leave out what cannot be uploaded instead of failing
        #[arg(long)]
        skip: bool,
        /// Leave out jars with a url, which can be downloaded again
        #[arg(long)]
        private_only: bool,
    },
    /// Put in place the jars and bucket files that are missing or out of date
    Fetch {
        #[command(flatten)]
        servers: ServerSelection,
        /// Write even when a world's session.lock is held
        #[arg(long)]
        force: bool,
    },
    /// List, check or clean up the bucket
    #[command(subcommand)]
    Bucket(BucketCommand),
    /// Build servers for production from a network folder or a Git url
    Deploy {
        /// The network's folder, or the url of its repository
        #[arg(value_name = "FOLDER|GIT_URL")]
        source: String,
        /// A server to deploy; repeat it for more
        #[arg(long = "server", value_name = "NAME", required = true)]
        servers: Vec<ServerName>,
        /// The folder that gets one folder per server
        #[arg(long, value_name = "FOLDER")]
        to: PathBuf,
        /// The branch or tag to clone
        #[arg(long = "ref", value_name = "REF")]
        git_ref: Option<String>,
        /// Write over servers that are already there; nothing is deleted
        #[arg(long)]
        overwrite: bool,
    },
    /// Check the network without changing it
    Validate {
        #[command(flatten)]
        servers: ServerSelection,
        /// Require every pinned jar and bucket file to be in the bucket
        #[arg(long)]
        bucket: bool,
    },
    /// Replace this mcnet with the latest release
    Upgrade,
    /// Show the version and build information
    Version,
}

#[derive(Debug, Subcommand)]
pub enum ServerCommand {
    /// Create a server with its runtime pinned and empty rules
    Add {
        /// The server name
        name: ServerName,
        /// Files the server needs to start, such as the server jar
        #[arg(long, value_name = "FILE", required = true, num_args = 1..)]
        runtime: Vec<PathBuf>,
        /// The Minecraft version the server runs
        #[arg(long, value_name = "VERSION")]
        minecraft: Option<Text>,
        /// Copy another server's plugins, manifests and git files
        #[arg(long, value_name = "SERVER")]
        from: Option<ServerName>,
    },
    /// Adopt an existing server folder
    Import {
        /// The folder of the server
        folder: PathBuf,
        /// Files in the folder the server needs to start
        #[arg(long, value_name = "FILE", required = true, num_args = 1..)]
        runtime: Vec<PathBuf>,
        /// The server name [default: the folder name]
        #[arg(long)]
        name: Option<ServerName>,
        /// The Minecraft version the server runs
        #[arg(long, value_name = "VERSION")]
        minecraft: Option<Text>,
    },
    /// Delete a server and its manifests, data included
    Remove {
        /// The server name
        name: ServerName,
        /// Delete without asking
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum PluginCommand {
    /// Pin a plugin jar, with an empty manifest
    Add {
        #[command(flatten)]
        jar: PluginJar,
    },
    /// Replace a pinned plugin's jar; its manifest stays
    Update {
        #[command(flatten)]
        jar: PluginJar,
    },
    /// Remove a plugin and delete the files its rules own, data included
    Remove {
        /// The plugin name
        name: String,
        /// The server
        #[arg(long, value_name = "NAME")]
        server: ServerName,
        /// Delete without asking
        #[arg(long)]
        yes: bool,
    },
}

/// The jar of `plugin add` and `plugin update`.
#[derive(Debug, Args)]
pub struct PluginJar {
    /// A plugin jar file, or modrinth:<project>[@<version>]
    #[arg(value_name = "JAR")]
    pub source: String,
    /// The server
    #[arg(long, value_name = "NAME")]
    pub server: ServerName,
    /// The plugin name, for a jar without plugin.yml, paper-plugin.yml or
    /// velocity-plugin.json
    #[arg(long)]
    pub name: Option<PluginName>,
    /// The plugin version, for a jar whose descriptor has none
    #[arg(long, value_name = "VERSION")]
    pub version: Option<Text>,
    /// The loader of a modrinth: source, such as paper or velocity
    #[arg(long, value_name = "LOADER")]
    pub loader: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum RulesCommand {
    /// Regenerate the .gitignore of each server from its rules
    Sync {
        #[command(flatten)]
        servers: ServerSelection,
    },
    /// Say which rule decides where a path goes
    Explain {
        /// A path relative to the server's files/ folder
        path: String,
        /// The server
        #[arg(long, value_name = "NAME")]
        server: ServerName,
    },
}

#[derive(Debug, Subcommand)]
pub enum BucketCommand {
    /// Show what the bucket holds, with each folder of files in one line
    ///
    /// With --verbose, each file has its own line.
    List {
        /// Only what is in this folder, relative to a server's files/ folder
        folder: Option<String>,
        #[command(flatten)]
        servers: ServerSelection,
    },
    /// Check access to the bucket
    Check {
        /// Also upload, download and delete a test object
        #[arg(long)]
        write: bool,
    },
    /// Delete from the bucket what no server uses
    Prune {
        /// Keep what was uploaded more recently than this
        #[arg(long, value_name = "DAYS", default_value_t = 1)]
        min_age: u32,
        /// Delete without asking
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// The server to start
    #[arg(long, value_name = "NAME")]
    pub server: ServerName,
    /// Start even when pinned files are missing or differ from their pin
    #[arg(long)]
    pub allow_missing: bool,
    /// Start even when a world's session.lock is held
    #[arg(long)]
    pub force: bool,
    /// The command that starts the server, run in its files/ folder
    #[arg(last = true, required = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

/// `--server <name>` or `--all`; every server when neither is given.
#[derive(Debug, Args)]
pub struct ServerSelection {
    /// Only this server
    #[arg(long, value_name = "NAME", conflicts_with = "all")]
    pub server: Option<ServerName>,
    /// Every server, the default
    #[arg(long)]
    pub all: bool,
}

impl Command {
    /// The name of the command, as written in its report.
    pub fn name(&self) -> &'static str {
        match self {
            Command::Init { .. } => "init",
            Command::Server(ServerCommand::Add { .. }) => "server add",
            Command::Server(ServerCommand::Import { .. }) => "server import",
            Command::Server(ServerCommand::Remove { .. }) => "server remove",
            Command::Plugin(PluginCommand::Add { .. }) => "plugin add",
            Command::Plugin(PluginCommand::Update { .. }) => "plugin update",
            Command::Plugin(PluginCommand::Remove { .. }) => "plugin remove",
            Command::Rules(RulesCommand::Sync { .. }) => "rules sync",
            Command::Rules(RulesCommand::Explain { .. }) => "rules explain",
            Command::Run(_) => "run",
            Command::Upload { .. } => "upload",
            Command::Fetch { .. } => "fetch",
            Command::Bucket(BucketCommand::List { .. }) => "bucket list",
            Command::Bucket(BucketCommand::Check { .. }) => "bucket check",
            Command::Bucket(BucketCommand::Prune { .. }) => "bucket prune",
            Command::Deploy { .. } => "deploy",
            Command::Validate { .. } => "validate",
            Command::Upgrade => "upgrade",
            Command::Version => "version",
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_arguments_are_consistent() {
        App::command().debug_assert();
    }

    #[test]
    fn global_options_go_before_or_after_the_command() {
        let app = App::try_parse_from(["mcnet", "--json", "version", "--color", "never"]).unwrap();
        assert!(app.global.json);
        assert_eq!(app.global.color, ColorWhen::Never);
        assert!(App::try_parse_from(["mcnet", "version", "-q", "-v"]).is_err());
        let app = App::try_parse_from(["mcnet", "rules", "sync", "--dry-run", "--network", "net"])
            .unwrap();
        assert!(app.global.dry_run);
        assert_eq!(app.global.network, Some(PathBuf::from("net")));
    }

    #[test]
    fn deploy_takes_several_servers_and_needs_one() {
        let app = App::try_parse_from([
            "mcnet", "deploy", "net", "--server", "hub", "--server", "survival", "--to", "out",
        ])
        .unwrap();
        let Command::Deploy { servers, .. } = app.command else {
            panic!("not deploy");
        };
        assert_eq!(servers.len(), 2);
        assert!(App::try_parse_from(["mcnet", "deploy", "net", "--to", "out"]).is_err());
    }

    #[test]
    fn values_are_parsed_at_the_edge() {
        assert!(App::try_parse_from(["mcnet", "server", "remove", "Bad Name"]).is_err());
        assert!(App::try_parse_from(["mcnet", "server", "add", "hub"]).is_err());
        let app = App::try_parse_from([
            "mcnet",
            "server",
            "add",
            "hub",
            "--runtime",
            "a.jar",
            "b.jar",
            "--minecraft",
            "26.3",
        ])
        .unwrap();
        let Command::Server(ServerCommand::Add { runtime, .. }) = app.command else {
            panic!("expected server add");
        };
        assert_eq!(runtime.len(), 2);
        assert!(App::try_parse_from(["mcnet", "validate", "--server", "a", "--all"]).is_err());
    }
}
