//! Whether a server is running: Minecraft locks `<world>/session.lock`
//! while a world is open.
//!
//! Java locks the file with `FileChannel.tryLock`: a `fcntl` record lock on
//! Unix and `LockFileEx` on Windows. A lock of the same kind conflicts with
//! it, so mcnet tries a shared lock of the whole file and releases it at
//! once. On Unix that is `fcntl` through `rustix`, because `flock` (what
//! `std` and `fs4` use there) does not see Java's lock on Linux.

use std::fs::File;
use std::path::Path;

use crate::Error;
use crate::model::ServerName;
use crate::network::{Network, layout};

/// The name of the file Minecraft locks in each world folder.
pub const SESSION_LOCK: &str = "session.lock";

/// The `session.lock` held by a running server, relative to the root, if
/// any. Only the folders directly in `files/` are worlds.
pub fn running(network: &Network, server: &ServerName) -> Result<Option<String>, Error> {
    let files = layout::files_dir(server);
    network.check_path(&files)?;
    Ok(running_in(&network.path(&files))?.map(|lock| format!("{files}/{lock}")))
}

/// The `session.lock` held in a server folder, relative to it, if any.
/// Only the folders directly in `dir` are worlds.
pub fn running_in(dir: &Path) -> Result<Option<String>, Error> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::io("read", dir, error)),
    };
    let mut worlds = Vec::new();
    for entry in entries {
        let entry = entry.map_err(Error::io_with("read", dir))?;
        let kind = entry
            .file_type()
            .map_err(Error::io_with("read", &entry.path()))?;
        if kind.is_dir() {
            worlds.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    worlds.sort();
    for world in worlds {
        let path = dir.join(&world).join(SESSION_LOCK);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => {}
            _ => continue,
        }
        if is_locked(&path).map_err(Error::io_with("check", &path))? {
            return Ok(Some(format!("{world}/{SESSION_LOCK}")));
        }
    }
    Ok(None)
}

/// Refuses to go on while the server is running.
pub fn ensure_stopped(network: &Network, server: &ServerName) -> Result<(), Error> {
    match running(network, server)? {
        None => Ok(()),
        Some(lock) => Err(Error::invalid(
            format!("server {server} is running: {lock} is locked"),
            "stop the server first",
        )),
    }
}

/// Whether another process holds a lock on `path`.
fn is_locked(path: &Path) -> std::io::Result<bool> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    try_shared(&file)
}

#[cfg(unix)]
fn try_shared(file: &File) -> std::io::Result<bool> {
    use rustix::fs::{FlockOperation, fcntl_lock};
    match fcntl_lock(file, FlockOperation::NonBlockingLockShared) {
        Ok(()) => {
            fcntl_lock(file, FlockOperation::Unlock)?;
            Ok(false)
        }
        Err(error) if error == rustix::io::Errno::AGAIN || error == rustix::io::Errno::ACCESS => {
            Ok(true)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(not(unix))]
fn try_shared(file: &File) -> std::io::Result<bool> {
    match file.try_lock_shared() {
        Ok(()) => {
            file.unlock()?;
            Ok(false)
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_lock_file_is_not_running() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SESSION_LOCK);
        std::fs::write(&path, "☃").unwrap();
        assert!(!is_locked(&path).unwrap());
        assert!(!is_locked(&dir.path().join("missing")).unwrap());
    }

    /// Windows byte-range locks belong to a handle, so a lock held through
    /// another handle of this process conflicts as Java's would.
    #[cfg(windows)]
    #[test]
    fn a_held_lock_means_running() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SESSION_LOCK);
        std::fs::write(&path, "☃").unwrap();
        let held = File::options().write(true).open(&path).unwrap();
        held.lock().unwrap();
        assert!(is_locked(&path).unwrap());
        held.unlock().unwrap();
        assert!(!is_locked(&path).unwrap());
    }

    /// `fcntl` locks belong to a process, so the lock must come from another
    /// one. Python's `fcntl.lockf` takes the same kind of lock as Java.
    #[cfg(unix)]
    #[test]
    fn a_held_lock_means_running() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SESSION_LOCK);
        std::fs::write(&path, "x").unwrap();
        let script = "import fcntl, sys\nf = open(sys.argv[1], 'r+')\nfcntl.lockf(f, fcntl.LOCK_EX)\nprint('locked', flush=True)\nsys.stdin.read()\n";
        let Ok(mut child) = Command::new("python3")
            .args(["-c", script])
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
        else {
            eprintln!("python3 is not available; skipping");
            return;
        };
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "locked");
        assert!(is_locked(&path).unwrap());
        drop(child.stdin.take());
        child.wait().unwrap();
        assert!(!is_locked(&path).unwrap());
    }
}
