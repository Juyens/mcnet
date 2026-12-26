//! Command line arguments.

use std::collections::BTreeSet;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use mcnet_core::model::{PluginName, RelPath, ServerName, Text, WorldName};
use mcnet_core::report::Topic;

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
    /// List, add, import, update or remove servers
    #[command(subcommand)]
    Server(ServerCommand),
    /// List, add, update or remove the plugins of a server
    #[command(subcommand)]
    Plugin(PluginCommand),
    /// Regenerate or explain the rules of a server
    #[command(subcommand)]
    Rules(RulesCommand),
    /// Bring a server up to date and start it with its secrets filled in from
    /// the .env
    ///
    /// Does what mcnet fetch does first: puts in place the jars, bucket files
    /// and worlds that are missing or out of date.
    Run(RunArgs),
    /// Upload the jars without a url and the bucket files the bucket does not
    /// have
    ///
    /// Worlds are only uploaded by name, with mcnet upload world.
    #[command(args_conflicts_with_subcommands = true)]
    Upload {
        #[command(subcommand)]
        target: Option<UploadTarget>,
        #[command(flatten)]
        options: UploadOptions,
    },
    /// Put in place the jars, bucket files and worlds that are missing or out
    /// of date
    ///
    /// Asks before replacing a world. The plugins that left the network are
    /// moved to plugins/.old.
    Fetch {
        #[command(flatten)]
        servers: ServerSelection,
        /// Write even when a world's session.lock is held
        #[arg(long)]
        force: bool,
        /// Replace the worlds that are out of date without asking
        #[arg(long)]
        yes: bool,
    },
    /// See, list or clean up the bucket
    #[command(subcommand)]
    Bucket(BucketCommand),
    /// Install a world from the bucket in a server folder
    #[command(subcommand)]
    World(WorldCommand),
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
    ///
    /// Shows a summary. The options below show the details of one question,
    /// and can be combined; --verbose shows every detail.
    Validate {
        #[command(flatten)]
        servers: ServerSelection,
        #[command(flatten)]
        topics: TopicSelection,
    },
    /// Replace this mcnet with the latest release
    Upgrade,
    /// Show the version and build information
    Version,
}

#[derive(Debug, Subcommand)]
pub enum ServerCommand {
    /// List the servers with their version, loader and number of plugins
    List,
    /// Create a server with its runtime pinned and empty rules
    #[command(
        override_usage = "mcnet server add <NAME> --minecraft <VERSION> --runtime <FILE> [OPTIONS]\n       mcnet server add <NAME> --proxy --runtime <FILE> [OPTIONS]",
        after_help = "Examples:\n  mcnet server add lobby --minecraft 26.3 --runtime papermc:paper\n  mcnet server add lobby --minecraft 26.3 --runtime server.jar --loader paper\n  mcnet server add proxy --proxy --runtime papermc:velocity"
    )]
    Add {
        /// The server name
        name: ServerName,
        /// The Minecraft version the server runs; with --from, that of the
        /// other server by default
        #[arg(long, value_name = "VERSION", required_unless_present_any = ["proxy", "from"])]
        minecraft: Option<Text>,
        /// Create a proxy, such as Velocity, which has no Minecraft version
        #[arg(long, conflicts_with = "minecraft")]
        proxy: bool,
        /// A file the server needs to start, such as the server jar, or
        /// papermc:<project>[@<version>] to download it; repeat it for more
        #[arg(long, value_name = "FILE", required = true)]
        runtime: Vec<String>,
        /// The software that loads the plugins, such as paper or velocity
        /// [default: the project of papermc:]
        #[arg(long, value_name = "LOADER")]
        loader: Option<Text>,
        /// Copy another server's plugins, manifests and git files
        #[arg(long, value_name = "SERVER")]
        from: Option<ServerName>,
    },
    /// Adopt an existing server folder
    #[command(
        override_usage = "mcnet server import <FOLDER> --minecraft <VERSION> --runtime <FILE> [OPTIONS]\n       mcnet server import <FOLDER> --proxy --runtime <FILE> [OPTIONS]"
    )]
    Import {
        /// The folder of the server
        folder: PathBuf,
        /// A file in the folder the server needs to start; repeat it for more
        #[arg(long, value_name = "FILE", required = true)]
        runtime: Vec<PathBuf>,
        /// The server name [default: the folder name]
        #[arg(long)]
        name: Option<ServerName>,
        /// The Minecraft version the server runs
        #[arg(long, value_name = "VERSION", required_unless_present = "proxy")]
        minecraft: Option<Text>,
        /// Import it as a proxy, which has no Minecraft version
        #[arg(long, conflicts_with = "minecraft")]
        proxy: bool,
        /// The software that loads the plugins, such as paper or velocity
        #[arg(long, value_name = "LOADER")]
        loader: Option<Text>,
    },
    /// Change the server jar, the Minecraft version or the loader of a server
    #[command(
        after_help = "Examples:\n  mcnet server update survival --minecraft 26.3 --runtime papermc:paper\n  mcnet server update survival --loader paper"
    )]
    Update {
        /// The server name
        name: ServerName,
        /// The new server jar, or papermc:<project>[@<version>] to download it
        #[arg(long, value_name = "FILE")]
        runtime: Option<String>,
        /// The startup file it replaces, when the server has several
        #[arg(long, value_name = "FILE", requires = "runtime")]
        replace: Option<RelPath>,
        /// The Minecraft version the server runs from now on
        #[arg(long, value_name = "VERSION")]
        minecraft: Option<Text>,
        /// The software that loads the plugins, such as paper or velocity
        #[arg(long, value_name = "LOADER")]
        loader: Option<Text>,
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
    /// List the plugins with their version and where they are downloaded from
    List {
        #[command(flatten)]
        servers: ServerSelection,
    },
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
    /// The loader of a modrinth: source, such as paper or velocity [default:
    /// the server's]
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

/// What `mcnet upload` uploads when it is not everything.
#[derive(Debug, Subcommand)]
pub enum UploadTarget {
    /// Upload only the pinned jars, those without a url
    Plugins {
        /// Also the jars with a url, which can be downloaded again
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        options: UploadOptions,
    },
    /// Upload a world of world.rules.json as a zip, with the server stopped
    World {
        /// The name of the world in world.rules.json
        name: WorldName,
        /// The server [default: the only one that declares the world]
        #[arg(long, value_name = "SERVER")]
        server: Option<ServerName>,
        /// Upload it again even when the bucket already has it
        #[arg(long)]
        force: bool,
    },
}

/// The options shared by the uploads of jars and bucket files.
#[derive(Debug, Args)]
pub struct UploadOptions {
    #[command(flatten)]
    pub servers: ServerSelection,
    /// Upload again what is already there, and share this machine's copy of
    /// bucket files that also changed elsewhere
    #[arg(long, conflicts_with = "skip")]
    pub force: bool,
    /// Leave out what cannot be uploaded instead of failing
    #[arg(long)]
    pub skip: bool,
}

#[derive(Debug, Subcommand)]
pub enum WorldCommand {
    /// Replace a world of a stopped server with the uploaded one
    ///
    /// The world that was there is moved to .world-backups, in the folder of
    /// --to or in the server's files/ folder.
    Install {
        /// The name of the world in world.rules.json
        name: WorldName,
        /// The folder that has one folder per server, as in mcnet deploy
        /// [default: the servers of the network]
        #[arg(long, value_name = "FOLDER")]
        to: Option<PathBuf>,
        /// The server [default: the only one that declares the world]
        #[arg(long, value_name = "SERVER")]
        server: Option<ServerName>,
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
    /// Show the bucket, whether it can be read, written and cleaned up, and
    /// what it holds
    ///
    /// Stores and deletes a small test object, unless --dry-run.
    Status,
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
    /// The server to start [default: the only one of the network]
    #[arg(long, value_name = "NAME")]
    pub server: Option<ServerName>,
    /// Start with the files that are here, without fetching any
    #[arg(long)]
    pub allow_missing: bool,
    /// Start even when a world's session.lock is held
    #[arg(long)]
    pub force: bool,
    /// The command that starts the server, run in its files/ folder
    /// [default: the script of start in server.json, or else run.bat or
    /// start.bat on Windows and run.sh or start.sh elsewhere]
    #[arg(last = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

/// `--server <name>`, or every server without it.
#[derive(Debug, Args)]
pub struct ServerSelection {
    /// Only this server [default: every server]
    #[arg(long, value_name = "NAME")]
    pub server: Option<ServerName>,
}

/// The questions of `validate`. Each flag is a separate switch.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Args)]
pub struct TopicSelection {
    /// Does every file have a rule?
    #[arg(long)]
    pub rules: bool,
    /// Can other machines get every jar? Checks the urls and the bucket
    #[arg(long)]
    pub sources: bool,
    /// Are the jars in plugins/ the ones in server.json?
    #[arg(long)]
    pub jars: bool,
    /// Is it safe to commit? Looks for secrets and files left out
    #[arg(long)]
    pub git: bool,
}

impl TopicSelection {
    /// The chosen questions; none when no flag was given.
    pub fn chosen(&self) -> BTreeSet<Topic> {
        [
            (self.rules, Topic::Rules),
            (self.sources, Topic::Sources),
            (self.jars, Topic::Jars),
            (self.git, Topic::Git),
        ]
        .into_iter()
        .filter_map(|(chosen, topic)| chosen.then_some(topic))
        .collect()
    }
}

impl Command {
    /// The name of the command, as written in its report.
    pub fn name(&self) -> &'static str {
        match self {
            Command::Init { .. } => "init",
            Command::Server(ServerCommand::List) => "server list",
            Command::Server(ServerCommand::Add { .. }) => "server add",
            Command::Server(ServerCommand::Import { .. }) => "server import",
            Command::Server(ServerCommand::Update { .. }) => "server update",
            Command::Server(ServerCommand::Remove { .. }) => "server remove",
            Command::Plugin(PluginCommand::List { .. }) => "plugin list",
            Command::Plugin(PluginCommand::Add { .. }) => "plugin add",
            Command::Plugin(PluginCommand::Update { .. }) => "plugin update",
            Command::Plugin(PluginCommand::Remove { .. }) => "plugin remove",
            Command::Rules(RulesCommand::Sync { .. }) => "rules sync",
            Command::Rules(RulesCommand::Explain { .. }) => "rules explain",
            Command::Run(_) => "run",
            Command::Upload {
                target: Some(UploadTarget::World { .. }),
                ..
            } => "upload world",
            Command::Upload { .. } => "upload",
            Command::Fetch { .. } => "fetch",
            Command::Bucket(BucketCommand::List { .. }) => "bucket list",
            Command::Bucket(BucketCommand::Status) => "bucket status",
            Command::Bucket(BucketCommand::Prune { .. }) => "bucket prune",
            Command::World(WorldCommand::Install { .. }) => "world install",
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
    fn upload_takes_everything_or_one_target() {
        let parse = |arguments: &[&str]| {
            App::try_parse_from(["mcnet", "upload"].iter().chain(arguments)).map(|app| app.command)
        };
        assert!(matches!(
            parse(&["--server", "survival", "--skip"]),
            Ok(Command::Upload { target: None, .. })
        ));
        let Ok(Command::Upload {
            target: Some(UploadTarget::Plugins { all, options }),
            ..
        }) = parse(&["plugins", "--all", "--force", "--dry-run"])
        else {
            panic!("expected upload plugins");
        };
        assert!(all && options.force);
        assert_eq!(parse(&["world", "hub"]).unwrap().name(), "upload world");
        // An option of the whole upload would be lost before a target.
        assert!(parse(&["--force", "plugins"]).is_err());
        assert!(parse(&["world"]).is_err());
        assert!(parse(&["world", "../hub"]).is_err());
    }

    #[test]
    fn values_are_parsed_at_the_edge() {
        assert!(App::try_parse_from(["mcnet", "server", "remove", "Bad Name"]).is_err());
        let add = |arguments: &[&str]| {
            App::try_parse_from(["mcnet", "server", "add"].iter().chain(arguments))
        };
        assert!(add(&["hub"]).is_err());
        assert!(add(&["hub", "--runtime", "a.jar"]).is_err());
        assert!(add(&["hub", "--runtime", "a.jar", "--from", "lobby"]).is_ok());
        assert!(add(&["hub", "--runtime", "a.jar", "--proxy"]).is_ok());
        let both = [
            "hub",
            "--runtime",
            "a.jar",
            "--proxy",
            "--minecraft",
            "26.3",
        ];
        assert!(add(&both).is_err());
        // The name can also go last.
        let app = add(&[
            "--minecraft",
            "26.3",
            "--runtime",
            "a.jar",
            "--runtime",
            "b.jar",
            "hub",
        ])
        .unwrap();
        let Command::Server(ServerCommand::Add { name, runtime, .. }) = app.command else {
            panic!("expected server add");
        };
        assert_eq!(name.as_str(), "hub");
        assert_eq!(runtime.len(), 2);
    }

    #[test]
    fn the_questions_of_validate_can_be_combined() {
        let chosen = |arguments: &[&str]| {
            let app = App::try_parse_from(["mcnet", "validate"].iter().chain(arguments)).unwrap();
            let Command::Validate { topics, .. } = app.command else {
                panic!("not validate");
            };
            topics.chosen().into_iter().collect::<Vec<_>>()
        };
        assert_eq!(chosen(&[]), []);
        assert_eq!(
            chosen(&["--jars", "--server", "a", "--rules"]),
            [Topic::Rules, Topic::Jars]
        );
        assert_eq!(
            chosen(&["--sources", "--git"]),
            [Topic::Sources, Topic::Git]
        );
    }
}
