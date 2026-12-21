//! Planned file changes.
//!
//! An operation first builds the full list of changes, checking everything
//! it can; only then is the plan applied, or reported under `--dry-run`.
//! Files are written to a temporary name and renamed, so an interrupted
//! write never leaves half a file.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::Error;
use crate::network::{check_path, to_os_path};
use crate::report::{Code, Item, Report};

/// The changes an operation will make inside a network folder.
#[derive(Debug)]
pub struct Plan {
    root: PathBuf,
    steps: Vec<Step>,
}

#[derive(Debug)]
struct Step {
    code: Code,
    /// The path changed, relative to the root.
    rel: String,
    message: Option<String>,
    action: Action,
}

#[derive(Debug)]
enum Action {
    /// Nothing to do: the step only tells the user something.
    Note,
    Write(Vec<u8>),
    /// Copy one file from outside the plan.
    Copy(PathBuf),
    /// Copy these files, relative to both folders.
    CopyTree {
        from: PathBuf,
        files: Vec<String>,
    },
    CreateDir,
    /// Delete a file or a whole folder.
    Remove,
}

impl Plan {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            steps: Vec::new(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether the plan changes nothing.
    pub fn is_empty(&self) -> bool {
        self.steps
            .iter()
            .all(|step| matches!(step.action, Action::Note))
    }

    /// Writes `bytes` to `rel`: created when it is missing, updated when it
    /// differs, and left alone when it already holds `bytes`.
    pub fn write(
        &mut self,
        rel: impl Into<String>,
        bytes: impl Into<Vec<u8>>,
    ) -> Result<(), Error> {
        self.write_shown(rel.into(), bytes.into(), None)
    }

    /// Like [`Plan::write`], with `message` replacing the path in the line
    /// the user sees.
    pub fn write_with_message(
        &mut self,
        rel: impl Into<String>,
        bytes: impl Into<Vec<u8>>,
        message: impl Into<String>,
    ) -> Result<(), Error> {
        self.write_shown(rel.into(), bytes.into(), Some(message.into()))
    }

    fn write_shown(
        &mut self,
        rel: String,
        bytes: Vec<u8>,
        message: Option<String>,
    ) -> Result<(), Error> {
        check_path(&self.root, &rel)?;
        let path = to_os_path(&self.root, &rel);
        let code = match std::fs::read(&path) {
            Ok(existing) if existing == bytes => return Ok(()),
            Ok(_) => Code::Update,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Code::Create,
            Err(error) => return Err(Error::io("read", &path, error)),
        };
        self.push(code, rel, message, Action::Write(bytes));
        Ok(())
    }

    /// Writes `bytes` to `rel` only when it does not exist yet. Returns
    /// whether it will be written.
    pub fn write_new(
        &mut self,
        rel: impl Into<String>,
        bytes: impl Into<Vec<u8>>,
    ) -> Result<bool, Error> {
        let rel = rel.into();
        check_path(&self.root, &rel)?;
        if self.exists(&rel)? {
            return Ok(false);
        }
        self.push(Code::Create, rel, None, Action::Write(bytes.into()));
        Ok(true)
    }

    /// Copies `bytes`, already read from somewhere else, to `rel`, unless it
    /// already holds them. `message` replaces the path in the line the user
    /// sees.
    pub fn copy_bytes(
        &mut self,
        rel: impl Into<String>,
        bytes: Vec<u8>,
        message: impl Into<String>,
    ) -> Result<(), Error> {
        let rel = rel.into();
        check_path(&self.root, &rel)?;
        let path = to_os_path(&self.root, &rel);
        match std::fs::read(&path) {
            Ok(existing) if existing == bytes => return Ok(()),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::io("read", &path, error)),
        }
        self.push(Code::Copy, rel, Some(message.into()), Action::Write(bytes));
        Ok(())
    }

    /// Copies the file at `from`, outside the plan, to `rel`.
    pub fn copy(&mut self, from: &Path, rel: impl Into<String>) -> Result<(), Error> {
        let rel = rel.into();
        check_path(&self.root, &rel)?;
        self.push(Code::Copy, rel, None, Action::Copy(from.to_owned()));
        Ok(())
    }

    /// Copies `files`, relative to `from`, into the folder `rel`. The user
    /// sees one line, `message`.
    pub fn copy_tree(
        &mut self,
        from: &Path,
        rel: impl Into<String>,
        files: Vec<String>,
        message: impl Into<String>,
    ) -> Result<(), Error> {
        let rel = rel.into();
        for file in &files {
            check_path(&self.root, &format!("{rel}/{file}"))?;
        }
        let action = Action::CopyTree {
            from: from.to_owned(),
            files,
        };
        self.push(Code::Copy, rel, Some(message.into()), action);
        Ok(())
    }

    /// Creates the folder `rel` when it is missing.
    pub fn create_dir(&mut self, rel: impl Into<String>) -> Result<(), Error> {
        let rel = rel.into();
        check_path(&self.root, &rel)?;
        if !self.exists(&rel)? {
            let shown = format!("{rel}/");
            self.push(Code::Create, rel, Some(shown), Action::CreateDir);
        }
        Ok(())
    }

    /// Deletes the file or folder `rel`. `message` replaces the path in the
    /// line the user sees.
    pub fn remove(&mut self, rel: impl Into<String>, message: Option<String>) -> Result<(), Error> {
        let rel = rel.into();
        check_path(&self.root, &rel)?;
        self.push(Code::Delete, rel, message, Action::Remove);
        Ok(())
    }

    /// Adds a line for the user that changes no file by itself, such as a
    /// jar pinned in a `server.json` the plan also writes.
    pub fn note(&mut self, code: Code, rel: impl Into<String>, message: impl Into<String>) {
        self.push(code, rel.into(), Some(message.into()), Action::Note);
    }

    fn push(&mut self, code: Code, rel: String, message: Option<String>, action: Action) {
        self.steps.push(Step {
            code,
            rel,
            message,
            action,
        });
    }

    fn exists(&self, rel: &str) -> Result<bool, Error> {
        let path = to_os_path(&self.root, rel);
        match std::fs::symlink_metadata(&path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(Error::io("read", &path, error)),
        }
    }

    /// Makes the changes, or only reports them when `report` is a dry run.
    /// Each change becomes a `change` item of the report.
    pub fn apply(self, report: &mut Report) -> Result<(), Error> {
        let dry_run = report.is_dry_run();
        for step in self.steps {
            if !dry_run {
                run(&self.root, &step)?;
            }
            let mut item = Item::change(step.code, step.rel);
            if let Some(message) = step.message {
                item = item.message(message);
            }
            report.push(item);
        }
        Ok(())
    }
}

fn run(root: &Path, step: &Step) -> Result<(), Error> {
    let target = to_os_path(root, &step.rel);
    match &step.action {
        Action::Note => Ok(()),
        Action::Write(bytes) => replace(&target, |temp| std::fs::write(temp, bytes)),
        Action::Copy(from) => replace(&target, |temp| std::fs::copy(from, temp).map(drop))
            .map_err(|error| with_source(error, from)),
        Action::CopyTree { from, files } => {
            let copying = crate::progress::task("Copying", step.rel.as_str(), Some(files.len()));
            for file in files {
                copying.add(1);
                let source = to_os_path(from, file);
                replace(&to_os_path(&target, file), |temp| {
                    std::fs::copy(&source, temp).map(drop)
                })
                .map_err(|error| with_source(error, &source))?;
            }
            Ok(())
        }
        Action::CreateDir => {
            std::fs::create_dir_all(&target).map_err(Error::io_with("create", &target))
        }
        Action::Remove => {
            let result = if target.is_dir() {
                std::fs::remove_dir_all(&target)
            } else {
                std::fs::remove_file(&target)
            };
            match result {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    Err(Error::io("delete", &target, error))
                }
                _ => Ok(()),
            }
        }
    }
}

/// Points a copy failure at the file that could not be read, when that is
/// what failed.
fn with_source(error: Error, from: &Path) -> Error {
    match error {
        Error::Io { source, .. } if source.kind() == std::io::ErrorKind::NotFound => {
            Error::io("read", from, source)
        }
        other => other,
    }
}

/// Writes `bytes` to `path` through a temporary file and a rename, so an
/// interrupted write never leaves half a file.
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    replace(path, |temp| std::fs::write(temp, bytes))
}

/// Fills a temporary file next to `target` with `fill`, then renames it
/// over `target`.
fn replace(target: &Path, fill: impl FnOnce(&Path) -> std::io::Result<()>) -> Result<(), Error> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = target.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(Error::io_with("create", parent))?;
    let temp = parent.join(format!(
        ".mcnet-tmp-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = fill(&temp).and_then(|()| std::fs::rename(&temp, target));
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temp);
        return Err(Error::io("write", target, error));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::Level;

    fn changes(report: &Report) -> Vec<(Code, String)> {
        report
            .items()
            .iter()
            .filter(|item| item.level == Level::Change)
            .map(|item| {
                (
                    item.code,
                    item.message.clone().or(item.path.clone()).unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn writes_creates_updates_and_skips() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("same.txt"), "x").unwrap();
        std::fs::write(dir.path().join("old.txt"), "x").unwrap();
        let mut plan = Plan::new(dir.path());
        plan.write("same.txt", "x").unwrap();
        plan.write("old.txt", "y").unwrap();
        plan.write("a/new.txt", "z").unwrap();
        assert!(!plan.write_new("old.txt", "w").unwrap());
        assert!(plan.write_new("b/c.txt", "w").unwrap());
        plan.create_dir("d").unwrap();
        let mut report = Report::new("test");
        plan.apply(&mut report).unwrap();
        assert_eq!(
            changes(&report),
            [
                (Code::Update, "old.txt".to_owned()),
                (Code::Create, "a/new.txt".to_owned()),
                (Code::Create, "b/c.txt".to_owned()),
                (Code::Create, "d/".to_owned()),
            ]
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("old.txt")).unwrap(),
            "y"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a/new.txt")).unwrap(),
            "z"
        );
        assert!(dir.path().join("d").is_dir());
        let leftovers: Vec<_> = std::fs::read_dir(dir.path().join("a"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(leftovers, ["new.txt"]);
    }

    #[test]
    fn copied_bytes_are_skipped_when_already_there() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("same.jar"), "x").unwrap();
        let mut plan = Plan::new(dir.path());
        plan.copy_bytes("same.jar", b"x".to_vec(), "same").unwrap();
        plan.copy_bytes("plugins/new.jar", b"y".to_vec(), "plugins/new.jar")
            .unwrap();
        let mut report = Report::new("test");
        plan.apply(&mut report).unwrap();
        assert_eq!(
            changes(&report),
            [(Code::Copy, "plugins/new.jar".to_owned())]
        );
        assert_eq!(
            std::fs::read(dir.path().join("plugins/new.jar")).unwrap(),
            b"y"
        );
    }

    #[test]
    fn a_dry_run_reports_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let mut plan = Plan::new(dir.path());
        plan.write("a.txt", "x").unwrap();
        plan.note(
            Code::Pin,
            "servers/a/server.json",
            "A 1.0 in servers/a/server.json",
        );
        assert!(!plan.is_empty());
        let mut report = Report::new("test").dry_run(true);
        plan.apply(&mut report).unwrap();
        assert_eq!(report.items().len(), 2);
        assert!(!dir.path().join("a.txt").exists());
    }

    #[test]
    fn copies_and_removes() {
        let source = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(source.path().join("x/y")).unwrap();
        std::fs::write(source.path().join("x/y/a.txt"), "a").unwrap();
        std::fs::write(source.path().join("b.txt"), "b").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut plan = Plan::new(dir.path());
        plan.copy(&source.path().join("b.txt"), "one/b.txt")
            .unwrap();
        plan.copy_tree(
            source.path(),
            "tree",
            vec!["x/y/a.txt".to_owned(), "b.txt".to_owned()],
            "2 files",
        )
        .unwrap();
        let mut report = Report::new("test");
        plan.apply(&mut report).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("one/b.txt")).unwrap(),
            "b"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("tree/x/y/a.txt")).unwrap(),
            "a"
        );

        let mut plan = Plan::new(dir.path());
        plan.remove("tree", Some("tree/ (2 files)".to_owned()))
            .unwrap();
        plan.remove("one/b.txt", None).unwrap();
        plan.apply(&mut report).unwrap();
        assert!(!dir.path().join("tree").exists());
        assert!(!dir.path().join("one/b.txt").exists());
    }

    #[test]
    fn a_failed_copy_names_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let mut plan = Plan::new(dir.path());
        plan.copy(&dir.path().join("missing.jar"), "a.jar").unwrap();
        let error = plan.apply(&mut Report::new("test")).unwrap_err();
        assert!(error.to_string().contains("missing.jar"), "{error}");
    }

    #[test]
    fn refuses_paths_through_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("file"), "x").unwrap();
        let mut plan = Plan::new(dir.path());
        assert!(plan.write("file/a.txt", "x").is_err());
    }
}
