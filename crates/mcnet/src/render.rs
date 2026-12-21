//! Turns a report into output: text for people on stderr, the command's
//! result on stdout, or one JSON report on stdout.

use std::io::{self, Write};

use anstream::{AutoStream, ColorChoice};
use anstyle::{AnsiColor, Style};
use mcnet_core::report::{Code, Item, Level, Report};

use crate::cli::{ColorWhen, GlobalOptions};
use crate::commands::Output;

/// Width of the right-aligned status verb, as in Cargo.
const VERB_WIDTH: usize = 12;

const STATUS: Style = AnsiColor::Green.on_default().bold();
const ERROR: Style = AnsiColor::Red.on_default().bold();
const WARNING: Style = AnsiColor::Yellow.on_default().bold();
const ACCENT: Style = AnsiColor::Cyan.on_default().bold();
const EMPHASIS: Style = Style::new().bold();

/// How much to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verbosity {
    /// Only errors.
    Quiet,
    /// Errors, warnings and changes.
    Normal,
    /// Everything, `info` items included.
    Verbose,
}

impl Verbosity {
    fn shows(self, level: Level) -> bool {
        match self {
            Verbosity::Quiet => level == Level::Error,
            Verbosity::Normal => level != Level::Info,
            Verbosity::Verbose => true,
        }
    }
}

/// How to write the output, from the global options.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub json: bool,
    pub verbosity: Verbosity,
    pub color: ColorChoice,
}

impl From<&GlobalOptions> for Options {
    fn from(global: &GlobalOptions) -> Self {
        let verbosity = if global.quiet {
            Verbosity::Quiet
        } else if global.verbose {
            Verbosity::Verbose
        } else {
            Verbosity::Normal
        };
        let color = match global.color {
            ColorWhen::Auto => ColorChoice::Auto,
            ColorWhen::Always => ColorChoice::Always,
            ColorWhen::Never => ColorChoice::Never,
        };
        Self {
            json: global.json,
            verbosity,
            color,
        }
    }
}

/// Writes a command's output to stdout and stderr.
pub fn emit(output: &Output, options: Options) -> io::Result<()> {
    if options.json {
        let mut stdout = io::stdout().lock();
        serde_json::to_writer_pretty(&mut stdout, &output.report)?;
        return writeln!(stdout);
    }
    // Diagnostics first, so the result (such as the summary of validate) is the
    // last thing on a terminal that shows both streams.
    let mut stderr = AutoStream::new(io::stderr().lock(), options.color);
    if output.brief {
        let report = &output.report;
        for loose in report.items().iter().filter(|item| item.topic.is_none()) {
            item(loose, report.is_dry_run(), options.verbosity, &mut stderr)?;
        }
        summary(report, 0, options.verbosity, &mut stderr)?;
    } else {
        human(&output.report, output.shown, options.verbosity, &mut stderr)?;
    }
    stderr.flush()?;
    let mut stdout = AutoStream::new(io::stdout().lock(), options.color);
    stdout.write_all(output.stdout.as_bytes())?;
    stdout.flush()
}

/// Says that a newer version can be installed.
pub fn newer(latest: &str, options: Options) -> io::Result<()> {
    let mut stderr = AutoStream::new(io::stderr().lock(), options.color);
    writeln!(
        stderr,
        "\n{STATUS}A new version is available{STATUS:#}: {latest} (you have {}). Run mcnet upgrade",
        env!("CARGO_PKG_VERSION")
    )
}

/// A report for a command that stopped with an error before it could
/// report anything else.
pub fn failure(command: &str, error: &anyhow::Error) -> Report {
    let mut item = Item::error(Code::Failed, format!("{error:#}"));
    if let Some(help) = help(error) {
        item = item.help(help);
    }
    let mut report = Report::new(command);
    report.push(item);
    report
}

fn help(error: &anyhow::Error) -> Option<String> {
    error.chain().find_map(|cause| {
        if let Some(error) = cause.downcast_ref::<mcnet_core::Error>() {
            error.help()
        } else {
            cause
                .downcast_ref::<mcnet_core::model::LoadError>()
                .map(mcnet_core::model::LoadError::help)
        }
    })
}

/// Writes the items of a report for people, from item `from` on: changes
/// as status lines, problems as diagnostics, and a closing summary.
pub fn human(
    report: &Report,
    from: usize,
    verbosity: Verbosity,
    out: &mut dyn Write,
) -> io::Result<()> {
    items(report, from, verbosity, out)?;
    summary(report, from, verbosity, out)
}

/// Writes the items of a report from item `from` on, without a summary,
/// for what a command shows before it goes on.
pub fn items(
    report: &Report,
    from: usize,
    verbosity: Verbosity,
    out: &mut dyn Write,
) -> io::Result<()> {
    for one in report.items().iter().skip(from) {
        item(one, report.is_dry_run(), verbosity, out)?;
    }
    Ok(())
}

fn item(item: &Item, dry_run: bool, verbosity: Verbosity, out: &mut dyn Write) -> io::Result<()> {
    if !verbosity.shows(item.level) {
        return Ok(());
    }
    match item.level {
        Level::Change => change(item, dry_run, out),
        Level::Error => problem(item, "error", ERROR, out),
        Level::Warning => problem(item, "warning", WARNING, out),
        Level::Info => problem(item, "info", EMPHASIS, out),
    }
}

fn change(item: &Item, dry_run: bool, out: &mut dyn Write) -> io::Result<()> {
    let (done, planned) = item.code.verbs().unwrap_or(("Changed", "Would change"));
    let verb = if dry_run { planned } else { done };
    let subject = item
        .message
        .as_deref()
        .or(item.path.as_deref())
        .unwrap_or_default();
    writeln!(out, "{STATUS}{verb:>VERB_WIDTH$}{STATUS:#} {subject}")
}

fn problem(item: &Item, label: &str, style: Style, out: &mut dyn Write) -> io::Result<()> {
    write!(out, "{style}{label}")?;
    if item.code != Code::Failed {
        write!(out, "[{}]", item.code.as_str())?;
    }
    let message = item.message.as_deref().unwrap_or_default();
    writeln!(out, "{style:#}{EMPHASIS}: {message}{EMPHASIS:#}")?;
    let location = match (&item.path, &item.server) {
        (Some(path), _) => Some(path.clone()),
        (None, Some(server)) => Some(format!("server {server}")),
        (None, None) => None,
    };
    if let Some(location) = location {
        writeln!(out, "  {ACCENT}-->{ACCENT:#} {location}")?;
    }
    if let Some(help) = &item.help {
        writeln!(
            out,
            "   {ACCENT}={ACCENT:#} {EMPHASIS}help{EMPHASIS:#}: {help}"
        )?;
    }
    writeln!(out)
}

/// Errors and warnings count from the start; changes only from `from`
/// on, so changes shown earlier are not summed up again.
fn summary(
    report: &Report,
    from: usize,
    verbosity: Verbosity,
    out: &mut dyn Write,
) -> io::Result<()> {
    let found = |level| {
        report
            .items()
            .iter()
            .filter(|item| item.level == level && item.code != Code::Failed)
            .count()
    };
    let (errors, warnings) = (found(Level::Error), found(Level::Warning));
    if errors > 0 {
        let mut counts = plural(errors, "error");
        if warnings > 0 {
            counts = format!("{counts}, {}", plural(warnings, "warning"));
        }
        return writeln!(
            out,
            "{ERROR}error{ERROR:#}{EMPHASIS}: {} failed: {counts}{EMPHASIS:#}",
            report.command()
        );
    }
    let changes = report
        .items()
        .iter()
        .skip(from)
        .filter(|item| item.level == Level::Change)
        .count();
    if changes > 0 && verbosity != Verbosity::Quiet {
        let counts = plural(changes, "change");
        let verb = "Finished";
        if report.is_dry_run() {
            writeln!(
                out,
                "{STATUS}{verb:>VERB_WIDTH$}{STATUS:#} {counts} (dry run, nothing written)"
            )?;
        } else {
            writeln!(out, "{STATUS}{verb:>VERB_WIDTH$}{STATUS:#} {counts}")?;
        }
    }
    Ok(())
}

pub fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

#[cfg(test)]
mod tests {
    use mcnet_core::model::ServerName;

    use super::*;

    fn render(report: &Report, verbosity: Verbosity) -> (String, String) {
        let mut out = Vec::new();
        human(report, 0, verbosity, &mut out).unwrap();
        let raw = String::from_utf8(out).unwrap();
        let plain = anstream::adapter::strip_str(&raw).to_string();
        (plain, raw)
    }

    fn survival() -> ServerName {
        "survival".parse().unwrap()
    }

    fn validate_report() -> Report {
        let mut report = Report::new("validate");
        report.push(
            Item::warning(Code::NoRule, "14 files have no rule")
                .server(survival())
                .path("servers/survival/files/plugins/Essentials/")
                .help("add rules to manifests/survival/plugins/Essentials.json, or run with --verbose to list the files"),
        );
        report.push(Item::info(
            Code::NoRule,
            "plugins/Essentials/userdata/abc.yml",
        ));
        report.push(
            Item::error(
                Code::SecretPlaintext,
                "possible password in a file tracked by Git",
            )
            .server(survival())
            .path("servers/survival/files/plugins/LuckPerms/config.yml (key data.password)")
            .help("declare it in secrets and use ${VARIABLE} instead of the value"),
        );
        report
    }

    #[test]
    fn problems_look_like_rustc_diagnostics() {
        let (plain, _) = render(&validate_report(), Verbosity::Normal);
        assert_eq!(
            plain,
            "\
warning[no-rule]: 14 files have no rule
  --> servers/survival/files/plugins/Essentials/
   = help: add rules to manifests/survival/plugins/Essentials.json, or run with --verbose to list the files

error[secret-plaintext]: possible password in a file tracked by Git
  --> servers/survival/files/plugins/LuckPerms/config.yml (key data.password)
   = help: declare it in secrets and use ${VARIABLE} instead of the value

error: validate failed: 1 error, 1 warning
"
        );
    }

    #[test]
    fn quiet_shows_only_errors_and_verbose_adds_info() {
        let (quiet, _) = render(&validate_report(), Verbosity::Quiet);
        assert!(!quiet.contains("warning["));
        assert!(quiet.contains("error[secret-plaintext]"));
        assert!(!quiet.contains("info"));
        let (verbose, _) = render(&validate_report(), Verbosity::Verbose);
        assert!(verbose.contains("info[no-rule]: plugins/Essentials/userdata/abc.yml\n\n"));
    }

    fn plugin_add_report(dry_run: bool) -> Report {
        let mut report = Report::new("plugin add").dry_run(dry_run);
        report.push(Item::change(Code::Copy, "plugins/EssentialsX-2.21.0.jar"));
        report.push(
            Item::change(Code::Pin, "servers/survival/server.json")
                .message("EssentialsX 2.21.0 in servers/survival/server.json"),
        );
        report.push(
            Item::change(Code::Create, "manifests/survival/plugins/Essentials.json")
                .message("manifests/survival/plugins/Essentials.json (no rules yet)"),
        );
        report.push(Item::change(
            Code::Update,
            "servers/survival/files/.gitignore",
        ));
        report
    }

    #[test]
    fn changes_look_like_cargo_status_lines() {
        let (plain, _) = render(&plugin_add_report(false), Verbosity::Normal);
        assert_eq!(
            plain,
            "      Copied plugins/EssentialsX-2.21.0.jar
      Pinned EssentialsX 2.21.0 in servers/survival/server.json
     Created manifests/survival/plugins/Essentials.json (no rules yet)
     Updated servers/survival/files/.gitignore
    Finished 4 changes
"
        );
        let (quiet, _) = render(&plugin_add_report(false), Verbosity::Quiet);
        assert_eq!(quiet, "");
    }

    #[test]
    fn a_dry_run_says_what_would_change() {
        let (plain, _) = render(&plugin_add_report(true), Verbosity::Normal);
        assert_eq!(
            plain,
            "  Would copy plugins/EssentialsX-2.21.0.jar
   Would pin EssentialsX 2.21.0 in servers/survival/server.json
Would create manifests/survival/plugins/Essentials.json (no rules yet)
Would update servers/survival/files/.gitignore
    Finished 4 changes (dry run, nothing written)
"
        );
    }

    #[test]
    fn a_failure_has_no_code_and_keeps_its_help() {
        let dir = std::env::temp_dir().join("mcnet-render-test-missing");
        let error = mcnet_core::model::Server::load(&dir.join("server.json")).unwrap_err();
        let error = anyhow::Error::new(error).context("cannot load the network");
        let report = failure("validate", &error);
        assert!(!report.ok());
        let (plain, _) = render(&report, Verbosity::Normal);
        assert!(
            plain.starts_with("error: cannot load the network: cannot read "),
            "{plain}"
        );
        assert!(plain.ends_with("   = help: check that the file exists and can be read\n\n"));
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["items"][0]["code"], "failed");
    }

    #[test]
    fn colour_is_in_the_raw_output_only() {
        let (plain, raw) = render(&validate_report(), Verbosity::Normal);
        assert!(raw.contains('\u{1b}'));
        assert!(!plain.contains('\u{1b}'));
        let mut stripped = Vec::new();
        {
            let mut never = AutoStream::new(&mut stripped, ColorChoice::Never);
            human(&validate_report(), 0, Verbosity::Normal, &mut never).unwrap();
        }
        assert_eq!(String::from_utf8(stripped).unwrap(), plain);
    }
}
