//! `mcnet run`: start a server with its secrets filled in, then put the
//! placeholders back.
//!
//! The core prepares and cleans up; the caller starts the process, so the
//! CLI keeps signals and terminals to itself. The placeholders go back
//! however the process ends: a normal exit, a failure, a kill, an error
//! while starting it, or a panic (the guard restores on drop). If mcnet
//! itself is killed, the next `run` starts by putting every placeholder
//! back, and `validate` reports a declared secret that holds a value.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;

use crate::Error;
use crate::env::{RESERVED_PREFIX, Values};
use crate::jar::sha256_file;
use crate::lock;
use crate::model::{Secret, ServerName};
use crate::network::{Network, Rules, layout};
use crate::ops::rules::stale_gitignore;
use crate::ops::stored::{State, StoredFiles};
use crate::plan::write_file;
use crate::report::{Code, Item, Report};
use crate::secrets::{placeholder, set};

#[derive(Debug, Clone)]
pub struct RunRequest {
    pub server: ServerName,
    /// The command, as the user wrote it; only shown.
    pub command: String,
    /// Start even when pinned files are missing or differ from their pin.
    pub allow_missing: bool,
    /// Start even when a world's `session.lock` is held.
    pub force: bool,
    pub dry_run: bool,
    /// The process environment. It wins over the `.env` for secret values,
    /// and the server process inherits it anyway.
    pub environment: Values,
}

/// What the caller needs to start the server.
#[derive(Debug)]
pub struct Launch<'a> {
    /// The server's `files/` folder, where the command runs.
    pub dir: PathBuf,
    /// Variables from the `.env` to add to the process environment: not
    /// `MCNET_*` and not already set in the process environment.
    pub env: Vec<(String, String)>,
    /// What to show before the server starts.
    pub report: &'a Report,
}

/// The data of the report.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RunData<'a> {
    server: &'a ServerName,
    command: &'a str,
    /// `None` when the server did not run.
    exit_code: Option<i32>,
}

/// The report and the exit code of the server process, when it ran.
#[derive(Debug)]
pub struct Outcome {
    pub report: Report,
    pub code: Option<i32>,
}

/// Checks the server, writes the secret values, calls `launch` to run the
/// server, and puts the placeholders back. `launch` returns the process's
/// exit code.
pub fn run(
    network: &Network,
    request: &RunRequest,
    launch: impl FnOnce(&Launch<'_>) -> Result<i32, Error>,
) -> Result<Outcome, Error> {
    let name = &request.server;
    let server = network.load_server(name)?;
    let mut report = Report::new("run").dry_run(request.dry_run);
    if !request.force
        && let Some(held) = lock::running(network, name)?
    {
        return Err(Error::invalid(
            format!("server {name} is running: {held} is locked"),
            "stop the server first, or pass --force if the lock is left over",
        ));
    }
    if !check_pins(network, &server, request.allow_missing, &mut report)? {
        // Say everything mcnet fetch has to bring at once.
        if let Ok(rules) = network.load_rules(&server) {
            check_files(network, &server, &rules, request.allow_missing, &mut report)?;
        }
        return Ok(finish(report, request, None));
    }
    let rules = network.load_rules(&server)?;
    if let Some(item) = stale_gitignore(network, name, &rules) {
        report.push(item);
    }
    if !check_files(network, &server, &rules, request.allow_missing, &mut report)? {
        return Ok(finish(report, request, None));
    }

    let file_values = Values::load(network.env_file())?;
    let prepared = prepare(network, request, &rules, &file_values)?;

    let files = layout::files_dir(name);
    report.push(
        Item::change(Code::Run, files.clone())
            .server(name.clone())
            .message(format!("{} in {files}/", request.command)),
    );
    if request.dry_run {
        return Ok(finish(report, request, None));
    }

    let mut filled = Filled::default();
    // Placeholders first, in every file, so values left by a killed mcnet
    // never stay; then the values.
    for file in &prepared {
        if file.original != file.clean {
            write_file(&file.path, file.clean.as_bytes())?;
        }
    }
    for file in prepared {
        if file.clean != file.filled {
            // Registered before writing: a failed write is restored too.
            let path = file.path.clone();
            let text = file.filled.clone();
            filled.files.push(file);
            write_file(&path, text.as_bytes())?;
        }
    }

    let env = file_values
        .iter()
        .filter(|(key, _)| {
            !key.starts_with(RESERVED_PREFIX) && request.environment.get(key).is_none()
        })
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
    let launched = launch(&Launch {
        dir: network.path(&files),
        env,
        report: &report,
    });
    for (rel, problem) in filled.restore() {
        report.push(
            Item::error(
                Code::SecretPlaintext,
                format!("cannot put the placeholders back: {problem}"),
            )
            .server(name.clone())
            .path(rel)
            .help("put each ${VARIABLE} back before committing, or run mcnet run again"),
        );
    }
    match launched {
        Ok(code) => Ok(finish(report, request, Some(code))),
        Err(error) => {
            let mut item = Item::error(Code::Failed, error.to_string());
            if let Some(help) = error.help() {
                item = item.help(help);
            }
            report.push(item);
            Ok(finish(report, request, None))
        }
    }
}

fn finish(mut report: Report, request: &RunRequest, code: Option<i32>) -> Outcome {
    report
        .set_data(&RunData {
            server: &request.server,
            command: &request.command,
            exit_code: code,
        })
        .expect("run data always serializes");
    Outcome { report, code }
}

/// Reads each file with declared secrets and computes it with its
/// placeholders and with its values. Fails, before anything is written,
/// when a variable has no value or a secret cannot be set.
fn prepare(
    network: &Network,
    request: &RunRequest,
    rules: &Rules,
    file_values: &Values,
) -> Result<Vec<Prepared>, Error> {
    let name = &request.server;
    let values = file_values.clone().overridden_by(&request.environment);
    let mut by_file: BTreeMap<String, Vec<Secret>> = BTreeMap::new();
    for (_, secret) in rules.secrets() {
        by_file
            .entry(secret.file.to_string())
            .or_default()
            .push(secret.clone());
    }
    let missing = values.missing(by_file.values().flatten().map(|secret| secret.env.as_str()));
    if !missing.is_empty() {
        return Err(Error::invalid(
            format!(
                "no value for {} in {}",
                missing.join(", "),
                env_name(network)
            ),
            "add the missing variables; .env.example lists every declared one",
        ));
    }

    let files = layout::files_dir(name);
    let mut prepared = Vec::new();
    for (file, secrets) in by_file {
        let rel = format!("{files}/{file}");
        network.check_path(&rel)?;
        let path = network.path(&rel);
        let original = std::fs::read_to_string(&path).map_err(Error::io_with("read", &path))?;
        let clean = fill(&file, &original, &secrets, None)?;
        let with_values = fill(&file, &clean, &secrets, Some(&values))?;
        prepared.push(Prepared {
            path,
            rel,
            file,
            secrets,
            original,
            clean,
            filled: with_values,
        });
    }
    Ok(prepared)
}

/// `text` with each secret set to its value, or to its placeholder when
/// `values` is `None`.
pub(crate) fn fill(
    file: &str,
    text: &str,
    secrets: &[Secret],
    values: Option<&Values>,
) -> Result<String, Error> {
    let mut text = text.to_owned();
    for secret in secrets {
        let value = match values {
            Some(values) => values
                .get(secret.env.as_str())
                .unwrap_or_default()
                .to_owned(),
            None => placeholder(secret.env.as_str()),
        };
        text = set(file, &text, secret.key.as_str(), &value).map_err(|error| {
            Error::invalid(
                error.to_string(),
                "fix the file or the secret's key in its manifest",
            )
        })?;
    }
    Ok(text)
}

/// Pinned files must be in place with their hash: each one that is not
/// is an error, or a warning with `--allow-missing`. Returns whether the
/// server may start.
fn check_pins(
    network: &Network,
    server: &crate::model::Server,
    allow_missing: bool,
    report: &mut Report,
) -> Result<bool, Error> {
    let files = layout::files_dir(server.name());
    let pins = server
        .runtime()
        .iter()
        .map(|pin| (pin.path.as_str(), &pin.sha256))
        .chain(
            server
                .plugins()
                .iter()
                .map(|plugin| (plugin.path.as_str(), &plugin.sha256)),
        );
    let mut problems = Vec::new();
    for (path, sha256) in pins {
        let rel = format!("{files}/{path}");
        network.check_path(&rel)?;
        let full = network.path(&rel);
        if !full.is_file() {
            problems.push((rel, Code::JarMissing, "the pinned file is not there"));
        } else if &sha256_file(&full).map_err(Error::io_with("read", &full))? != sha256 {
            problems.push((rel, Code::JarHashMismatch, "the file differs from its pin"));
        }
    }
    for (rel, code, message) in &problems {
        let item = if allow_missing {
            Item::warning(*code, *message)
        } else {
            Item::error(*code, *message)
                .help("put the pinned file in place, or pass --allow-missing")
        };
        report.push(item.server(server.name().clone()).path(rel.clone()));
    }
    Ok(allow_missing || problems.is_empty())
}

/// Whether the bucket files are here and up to date. One changed on this
/// machine is fine: running the server is how it is tried.
fn check_files(
    network: &Network,
    server: &crate::model::Server,
    rules: &Rules,
    allow_missing: bool,
    report: &mut Report,
) -> Result<bool, Error> {
    let stored = StoredFiles::read(network, server, rules)?;
    let mut ok = true;
    for file in stored.files() {
        let (code, message) = match file.state {
            State::Missing => (Code::FileMissing, "the bucket file is not there"),
            State::Outdated => (
                Code::FileOutdated,
                "the bucket file is older than the network's",
            ),
            _ => continue,
        };
        let item = if allow_missing {
            Item::warning(code, message)
        } else {
            ok = false;
            Item::error(code, message).help("run mcnet fetch, or pass --allow-missing")
        };
        report.push(
            item.server(server.name().clone())
                .path(stored.rel(file.path)),
        );
    }
    Ok(ok)
}

/// The `.env` as the user knows it: relative to the root when inside it.
fn env_name(network: &Network) -> String {
    let file = network.env_file();
    file.strip_prefix(network.root()).map_or_else(
        |_| file.display().to_string(),
        |rel| rel.to_string_lossy().replace('\\', "/"),
    )
}

/// A file with secrets to fill in.
struct Prepared {
    path: PathBuf,
    /// Relative to the root.
    rel: String,
    /// Relative to `files/`, as the secrets declare it.
    file: String,
    secrets: Vec<Secret>,
    original: String,
    clean: String,
    filled: String,
}

/// The files that hold secret values; dropping it puts the placeholders
/// back, so a panic or an early return restores them too.
#[derive(Default)]
struct Filled {
    files: Vec<Prepared>,
}

impl Filled {
    /// Puts the placeholders back in every file and returns the problems,
    /// as `(file, message)`. One broken file does not stop the others.
    fn restore(&mut self) -> Vec<(String, String)> {
        let mut problems = Vec::new();
        for file in std::mem::take(&mut self.files) {
            if let Err(problem) = restore(&file) {
                problems.push((file.rel, problem));
            }
        }
        problems
    }
}

impl Drop for Filled {
    fn drop(&mut self) {
        self.restore();
    }
}

/// Puts the placeholders back in one file. The server may have rewritten
/// it while running, so the file is read again and only the declared keys
/// are reset; its other changes stay.
fn restore(file: &Prepared) -> Result<(), String> {
    let current = std::fs::read_to_string(&file.path).map_err(|error| error.to_string())?;
    if current == file.filled {
        return write_file(&file.path, file.clean.as_bytes()).map_err(|error| error.to_string());
    }
    let mut text = current.clone();
    let mut problems = Vec::new();
    for secret in &file.secrets {
        match set(
            &file.file,
            &text,
            secret.key.as_str(),
            &placeholder(secret.env.as_str()),
        ) {
            Ok(updated) => text = updated,
            Err(error) => problems.push(error.to_string()),
        }
    }
    if text != current {
        write_file(&file.path, text.as_bytes()).map_err(|error| error.to_string())?;
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}
