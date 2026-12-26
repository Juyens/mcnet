//! `mcnet run`: the core brings the server up to date, fills in the secrets
//! and puts them back; this module starts the process and keeps mcnet alive
//! until it ends.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use anstream::AutoStream;
use anyhow::anyhow;
use mcnet_core::Error;
use mcnet_core::lock;
use mcnet_core::model::ServerName;
use mcnet_core::network::{Network, layout};
use mcnet_core::ops::run::{Launch, RunRequest, run as run_server};

use mcnet_core::ops::sync::SyncRequest;
use mcnet_core::report::{Code, Level, Report};

use super::transfer::bring_up_to_date;
use super::{Output, network, process_environment};
use crate::cli::{GlobalOptions, RunArgs};
use crate::render;

/// Set once Ctrl+C, SIGTERM or SIGHUP reaches mcnet.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);
/// The id of the server process while it runs, 0 otherwise.
static CHILD: AtomicU32 = AtomicU32::new(0);

pub fn run(arguments: &RunArgs, global: &GlobalOptions) -> anyhow::Result<Output> {
    let network = network(global)?;
    let options = render::Options::from(global);
    let server = match &arguments.server {
        Some(server) => server.clone(),
        None => only_server(&network)?,
    };
    let mut fetched = None;
    if !arguments.allow_missing {
        if !arguments.force {
            lock::ensure_stopped(&network, &server)?;
        }
        let request = SyncRequest {
            server: Some(server.clone()),
            force: arguments.force,
            keep_changed: true,
            yes: false,
            dry_run: global.dry_run,
        };
        let found = bring_up_to_date(&network, &request, global)?;
        let mut report = Report::new("run").dry_run(global.dry_run);
        report.extend(found.items().iter().cloned());
        // A dry run cannot start with files that were not written.
        if !report.ok() || (global.dry_run && report.count(Level::Change) > 0) {
            return Ok(Output::report(report));
        }
        // Starting the server says this one again.
        let items = report.items().iter();
        let items: Vec<_> = items
            .filter(|item| item.code != Code::GitignoreStale)
            .cloned()
            .collect();
        let mut report = Report::new("run");
        report.extend(items);
        if !options.json {
            show(&report, options);
        }
        fetched = Some(report);
    }
    let command = if arguments.command.is_empty() {
        start_script(&network, &server)?
    } else {
        arguments.command.clone()
    };
    if !global.dry_run {
        // A signal must not end mcnet before the placeholders are back.
        // Ctrl+C reaches the server too, as it shares the terminal; the
        // server stops and mcnet cleans up after it.
        ctrlc::set_handler(on_signal)
            .map_err(|error| anyhow!("cannot watch for Ctrl+C: {error}"))?;
    }
    let request = RunRequest {
        server,
        command: command.join(" "),
        allow_missing: arguments.allow_missing,
        force: arguments.force,
        dry_run: global.dry_run,
        environment: process_environment(),
    };
    let mut shown = 0;
    let outcome = run_server(&network, &request, |launch: &Launch<'_>| {
        if !options.json {
            // What comes before the server's own output.
            show(launch.report, options);
            shown = launch.report.items().len();
        }
        start(&command, launch, options.json)
    })?;
    let mut report = outcome.report;
    if options.json
        && let Some(fetched) = fetched
    {
        report.extend(fetched.items().iter().cloned());
    }
    let mut output = Output::report(report);
    output.code = outcome.code;
    output.shown = shown;
    Ok(output)
}

/// Writes a report to stderr. A closed one must not stop the server from
/// starting.
fn show(report: &Report, options: render::Options) {
    let mut stderr = AutoStream::new(io::stderr().lock(), options.color);
    let _ = render::items(report, 0, options.verbosity, &mut stderr);
    let _ = stderr.flush();
}

fn only_server(network: &Network) -> Result<ServerName, Error> {
    let mut servers = network.select(None)?;
    if servers.len() == 1 {
        return Ok(servers.remove(0));
    }
    let names: Vec<_> = servers.iter().map(ServerName::as_str).collect();
    Err(if names.is_empty() {
        Error::invalid(
            "the network has no servers",
            "add one with mcnet server add",
        )
    } else {
        Error::invalid(
            format!("the network has several servers: {}", names.join(", ")),
            "pass --server <name>",
        )
    })
}

/// The command for the start script of the server on this system.
fn start_script(network: &Network, server: &ServerName) -> Result<Vec<String>, Error> {
    let (names, shell): (_, &[&str]) = if cfg!(windows) {
        (["run.bat", "start.bat"], &["cmd", "/c"])
    } else {
        (["run.sh", "start.sh"], &["sh"])
    };
    let files = layout::files_dir(server);
    let Some(script) = names
        .into_iter()
        .find(|name| network.path(&format!("{files}/{name}")).is_file())
    else {
        return Err(Error::invalid(
            format!("{files}/ has no {}", names.join(" or ")),
            format!("add one, or pass the command: mcnet run --server {server} -- <command>"),
        ));
    };
    let mut command: Vec<String> = shell.iter().map(|&part| part.to_owned()).collect();
    // The prefix finds it even when Windows does not look in the folder.
    command.push(if cfg!(windows) {
        format!(".\\{script}")
    } else {
        script.to_owned()
    });
    Ok(command)
}

fn on_signal() {
    INTERRUPTED.store(true, Ordering::SeqCst);
    // SIGTERM or SIGHUP may come for mcnet alone, as from a service
    // manager: the server must stop too. A second signal after Ctrl+C is
    // harmless, as the server is already stopping.
    #[cfg(unix)]
    {
        let id = CHILD.load(Ordering::SeqCst);
        if let Some(pid) = i32::try_from(id)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        }
    }
}

/// Starts the server and waits for it; returns its exit code.
fn start(command: &[String], launch: &Launch<'_>, json: bool) -> Result<i32, Error> {
    let (program, arguments) = command.split_first().expect("there is always a command");
    let program = resolve(program, &launch.dir);
    if INTERRUPTED.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    let mut process = Command::new(&program);
    process
        .args(arguments)
        .current_dir(&launch.dir)
        .envs(launch.env.iter().map(|(key, value)| (key, value)));
    if json {
        // stdout holds only the JSON report.
        process.stdout(Stdio::from(io::stderr()));
    }
    let mut child = process.spawn().map_err(|error| {
        Error::invalid(
            format!("cannot start {}: {error}", program.display()),
            "check the command; a relative path such as ./start.sh is taken from the server's files/ folder",
        )
    })?;
    CHILD.store(child.id(), Ordering::SeqCst);
    if INTERRUPTED.load(Ordering::SeqCst) {
        // Interrupted while starting: the signal missed the new process.
        let _ = child.kill();
    }
    let status = child.wait();
    CHILD.store(0, Ordering::SeqCst);
    let status = status.map_err(|error| {
        Error::invalid(
            format!("lost track of the server process: {error}"),
            "check that the server stopped before starting it again",
        )
    })?;
    Ok(exit_code(status))
}

/// A relative path with a folder in it, such as `./start.sh`, is taken
/// from the server's folder; a bare name is looked up in `PATH`.
fn resolve(program: &str, dir: &Path) -> PathBuf {
    let path = Path::new(program);
    let has_folder = program.contains('/') || (cfg!(windows) && program.contains('\\'));
    if path.is_relative() && has_folder {
        dir.join(path)
    } else {
        path.to_path_buf()
    }
}

/// The process's exit code; on Unix, 128 plus the signal that ended it,
/// as shells report it.
fn exit_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_with_a_folder_run_from_the_server() {
        let dir = Path::new("servers").join("survival").join("files");
        assert_eq!(resolve("./start.sh", &dir), dir.join("./start.sh"));
        assert_eq!(resolve("bin/java", &dir), dir.join("bin/java"));
        assert_eq!(resolve("java", &dir), PathBuf::from("java"));
    }
}
