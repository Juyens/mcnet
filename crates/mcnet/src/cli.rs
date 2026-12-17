//! Command line arguments.

use clap::{Args, Parser, Subcommand, ValueEnum};

/// Describe a Minecraft server network in Git and deploy it
#[derive(Debug, Parser)]
#[command(name = "mcnet", version)]
pub struct App {
    #[command(flatten)]
    pub global: GlobalOptions,

    #[command(subcommand)]
    pub command: Command,
}

/// Options every command takes.
#[derive(Debug, Args)]
pub struct GlobalOptions {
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
    /// Show the version and build information
    Version,
}

impl Command {
    /// The name of the command, as written in its report.
    pub fn name(&self) -> &'static str {
        match self {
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
    }
}
