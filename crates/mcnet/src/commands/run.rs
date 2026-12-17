//! `mcnet run`: the core fills in the secrets and puts them back; this
//! module starts the process and keeps mcnet alive until it ends.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use anstream::AutoStream;
use anyhow::anyhow;
use mcnet_core::Error;
use mcnet_core::env::Values;
use mcnet_core::ops::run::{Launch, RunRequest, run as run_server};

use super::{Output, network};
use crate::cli::{GlobalOptions, RunArgs};
use crate::render;

/// Set once Ctrl+C, SIGTERM or SIGHUP reaches mcnet.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);
/// The id of the server process while it runs, 0 otherwise.
static CHILD: AtomicU32 = AtomicU32::new(0);

pub fn run(arguments: &RunArgs, global: &GlobalOptions) -> anyhow::Result<Output> {
    let network = network(global)?;
    let options = render::Options::from(global);
    if !global.dry_run {
        // A signal must not end mcnet before the placeholders are back.
        // Ctrl+C reaches the server too, as it shares the terminal; the
        // server stops and mcnet cleans up after it.
        ctrlc::set_handler(on_signal)
            .map_err(|error| anyhow!("cannot watch for Ctrl+C: {error}"))?;
    }
    let request = RunRequest {
        server: arguments.server.clone(),
        command: arguments.command.join(" "),
        allow_missing: arguments.allow_missing,
        force: arguments.force,
        dry_run: global.dry_run,
        environment: process_environment(),
    };
    let mut shown = 0;
    let outcome = run_server(&network, &request, |launch: &Launch<'_>| {
        if !options.json {
            // What comes before the server's own output. A closed stderr
            // must not stop the server from starting.
            let mut stderr = AutoStream::new(io::stderr().lock(), options.color);
            let _ = render::items(launch.report, 0, options.verbosity, &mut stderr);
            let _ = stderr.flush();
            shown = launch.report.items().len();
        }
        start(&arguments.command, launch, options.json)
    })?;
    let mut output = Output::report(outcome.report);
    output.code = outcome.code;
    output.shown = shown;
    Ok(output)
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
    let (program, arguments) = command.split_first().expect("clap requires a command");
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

/// The environment of mcnet, as text; variables that are not valid
/// UTF-8 cannot hold a secret value and are left out.
fn process_environment() -> Values {
    let mut values = Values::new();
    for (key, value) in std::env::vars_os() {
        if let (Some(key), Some(value)) = (key.to_str(), value.to_str()) {
            values.insert(key, value);
        }
    }
    values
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
