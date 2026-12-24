//! Everything an operation tells the user.
//!
//! An operation returns one [`Report`]. The caller renders it once, as
//! text for people or as JSON for scripts, so both always agree.

use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::model::ServerName;

/// How much an item matters. The order goes from most to least serious.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// The operation failed or found something that must be fixed.
    Error,
    /// Something that works but deserves attention.
    Warning,
    /// Detail shown with `--verbose`.
    Info,
    /// A file written, or that would be written under `--dry-run`.
    Change,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warning => "warning",
            Level::Info => "info",
            Level::Change => "change",
        }
    }
}

/// The question of `validate` an item answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Topic {
    /// Does every file have a rule?
    Rules,
    /// Can another machine get every jar?
    Sources,
    /// Are the jars here the pinned ones?
    Jars,
    /// Is it safe to commit?
    Git,
}

impl Topic {
    pub const ALL: [Self; 4] = [Self::Rules, Self::Sources, Self::Jars, Self::Git];

    pub fn as_str(self) -> &'static str {
        match self {
            Topic::Rules => "rules",
            Topic::Sources => "sources",
            Topic::Jars => "jars",
            Topic::Git => "git",
        }
    }
}

/// The stable kind of an item. Scripts and the app compare codes, never
/// message text, so a code never changes once released.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Code {
    /// The operation stopped because of an error.
    Failed,
    /// A file that no rule covers.
    NoRule,
    /// A `.gitignore` that does not match the rules.
    GitignoreStale,
    /// A value that looks like a secret in a file tracked by Git.
    SecretPlaintext,
    /// A declared secret whose file or key is not there.
    SecretMissing,
    /// A jar whose hash differs from its pin.
    JarHashMismatch,
    /// A pinned jar that is not there.
    JarMissing,
    /// An unused jar `prune` keeps because it was uploaded recently.
    JarYoung,
    /// A file of a `bucket` rule changed on this machine and not uploaded,
    /// or a declared world that never was.
    NotUploaded,
    /// A file of `bucket.json` that is not there.
    FileMissing,
    /// A bucket file older here than in the network.
    FileOutdated,
    /// A bucket file changed both here and in the network.
    FileConflict,
    /// A file of `bucket.json` or a world of `worlds.json` the bucket does
    /// not have.
    FileNotInBucket,
    /// Objects of the bucket no server uses.
    BucketUnused,
    /// A source of jars that failed or gave the wrong bytes.
    SourceFailed,
    /// A rule that matches no file.
    RuleUnused,
    /// A rule that never decides anything because an earlier one matches
    /// all its files.
    RuleShadowed,
    /// A file that cannot be read or does not follow its format.
    InvalidFile,
    /// A manifest the server needs that does not exist.
    ManifestMissing,
    /// A manifest that belongs to no server or plugin.
    ManifestUnused,
    /// A manifest without rules for a plugin that has files.
    ManifestEmpty,
    /// A file that names a startup file by its old name.
    RuntimeRenamed,
    /// A schema in `schema/` that is not the one of this mcnet.
    SchemaStale,
    /// A pinned jar without a url or a copy in the bucket: it exists only on
    /// this machine.
    JarNoUrl,
    /// The url of a pinned jar does not work.
    UrlFailed,
    /// A jar in `plugins/` that no pin names.
    JarUnpinned,
    /// Two jars in `plugins/` for the same plugin.
    JarDuplicate,
    /// A pinned jar whose descriptor names another plugin or version.
    JarPinMismatch,
    /// A jar that cannot be read.
    JarInvalid,
    /// A declared variable missing from `.env.example`.
    EnvExampleMissing,
    /// A root `.gitignore` that lets `.env` or jars into Git.
    RootGitignore,
    /// A link inside a server's files, which mcnet does not follow.
    Link,
    /// A file copied.
    Copy,
    /// A file created.
    Create,
    /// A file deleted.
    Delete,
    /// A file moved.
    Move,
    /// A jar pinned in `server.json`.
    Pin,
    /// A pin taken out of `server.json`.
    Unpin,
    /// A server started by `mcnet run`.
    Run,
    /// A jar uploaded to the bucket.
    Upload,
    /// A pinned file put in place.
    Fetch,
    /// A file changed.
    Update,
    /// A file written.
    Write,
    /// A server built for production.
    Deploy,
    /// A world put in place.
    Install,
    /// A source folder with changes not committed.
    Uncommitted,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::Failed => "failed",
            Code::NoRule => "no-rule",
            Code::GitignoreStale => "gitignore-stale",
            Code::SecretPlaintext => "secret-plaintext",
            Code::SecretMissing => "secret-missing",
            Code::JarHashMismatch => "jar-hash-mismatch",
            Code::JarMissing => "jar-missing",
            Code::JarYoung => "jar-young",
            Code::NotUploaded => "not-uploaded",
            Code::FileMissing => "file-missing",
            Code::FileOutdated => "file-outdated",
            Code::FileConflict => "file-conflict",
            Code::FileNotInBucket => "file-not-in-bucket",
            Code::BucketUnused => "bucket-unused",
            Code::SourceFailed => "source-failed",
            Code::RuleUnused => "rule-unused",
            Code::RuleShadowed => "rule-shadowed",
            Code::InvalidFile => "invalid-file",
            Code::ManifestMissing => "manifest-missing",
            Code::ManifestUnused => "manifest-unused",
            Code::ManifestEmpty => "manifest-empty",
            Code::RuntimeRenamed => "runtime-renamed",
            Code::SchemaStale => "schema-stale",
            Code::JarNoUrl => "jar-no-url",
            Code::UrlFailed => "url-failed",
            Code::JarUnpinned => "jar-unpinned",
            Code::JarDuplicate => "jar-duplicate",
            Code::JarPinMismatch => "jar-pin-mismatch",
            Code::JarInvalid => "jar-invalid",
            Code::EnvExampleMissing => "env-example-missing",
            Code::RootGitignore => "root-gitignore",
            Code::Link => "link",
            Code::Copy => "copy",
            Code::Create => "create",
            Code::Delete => "delete",
            Code::Move => "move",
            Code::Pin => "pin",
            Code::Unpin => "unpin",
            Code::Run => "run",
            Code::Upload => "upload",
            Code::Fetch => "fetch",
            Code::Update => "update",
            Code::Write => "write",
            Code::Deploy => "deploy",
            Code::Install => "install",
            Code::Uncommitted => "uncommitted",
        }
    }

    /// The verbs that describe a change, done and planned: `("Copied",
    /// "Would copy")`. `None` for codes that are not changes.
    pub fn verbs(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Code::Copy => ("Copied", "Would copy"),
            Code::Create => ("Created", "Would create"),
            Code::Delete => ("Deleted", "Would delete"),
            Code::Move => ("Moved", "Would move"),
            Code::Pin => ("Pinned", "Would pin"),
            Code::Unpin => ("Unpinned", "Would unpin"),
            Code::Run => ("Running", "Would run"),
            Code::Upload => ("Uploaded", "Would upload"),
            Code::Fetch => ("Fetched", "Would fetch"),
            Code::Update => ("Updated", "Would update"),
            Code::Write => ("Wrote", "Would write"),
            Code::Deploy => ("Deployed", "Would deploy"),
            Code::Install => ("Installed", "Would install"),
            _ => return None,
        })
    }
}

/// One thing an operation tells the user.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    pub level: Level,
    pub code: Code,
    /// Only in the report of `validate`. An item without one is about the
    /// whole network, such as a `server.json` that cannot be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<Topic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<ServerName>,
    /// The file or folder the item is about, with `/` separators.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// What happened, in lowercase without a final period. For a change it
    /// replaces the path as the subject of the line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// What to do about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
}

impl Item {
    fn new(level: Level, code: Code) -> Self {
        Self {
            level,
            code,
            topic: None,
            server: None,
            path: None,
            message: None,
            help: None,
        }
    }

    pub fn error(code: Code, message: impl Into<String>) -> Self {
        Self::new(Level::Error, code).message(message)
    }

    pub fn warning(code: Code, message: impl Into<String>) -> Self {
        Self::new(Level::Warning, code).message(message)
    }

    pub fn info(code: Code, message: impl Into<String>) -> Self {
        Self::new(Level::Info, code).message(message)
    }

    /// A change to the file at `path`.
    pub fn change(code: Code, path: impl Into<String>) -> Self {
        Self::new(Level::Change, code).path(path)
    }

    #[must_use]
    pub fn server(mut self, server: ServerName) -> Self {
        self.server = Some(server);
        self
    }

    #[must_use]
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    #[must_use]
    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    #[must_use]
    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }
}

/// The result of one command: an ordered list of items and the command's
/// own data.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    command: String,
    dry_run: bool,
    items: Vec<Item>,
    data: Value,
}

impl Report {
    /// An empty report for `command`, such as `"validate"` or
    /// `"plugin add"`.
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            dry_run: false,
            items: Vec::new(),
            data: Value::Object(serde_json::Map::new()),
        }
    }

    /// Marks the changes of the report as planned, not made.
    #[must_use]
    pub fn dry_run(mut self, dry_run: bool) -> Self {
        self.dry_run = dry_run;
        self
    }

    pub fn push(&mut self, item: Item) {
        self.items.push(item);
    }

    pub fn extend(&mut self, items: impl IntoIterator<Item = Item>) {
        self.items.extend(items);
    }

    /// Says that the items from `start` on answer `topic`.
    pub(crate) fn set_topic(&mut self, start: usize, topic: Topic) {
        for item in &mut self.items[start..] {
            item.topic.get_or_insert(topic);
        }
    }

    /// Puts together the items of each topic, those without one first.
    pub(crate) fn sort_by_topic(&mut self) {
        self.items.sort_by_key(|item| item.topic);
    }

    /// Sets the command's own result, shown under `data` in JSON.
    pub fn set_data(&mut self, data: &impl Serialize) -> Result<(), serde_json::Error> {
        self.data = serde_json::to_value(data)?;
        Ok(())
    }

    pub fn command(&self) -> &str {
        &self.command
    }

    pub fn is_dry_run(&self) -> bool {
        self.dry_run
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn data(&self) -> &Value {
        &self.data
    }

    /// Whether the command succeeded: no item is an error.
    pub fn ok(&self) -> bool {
        self.count(Level::Error) == 0
    }

    /// The number of items of `level`.
    pub fn count(&self, level: Level) -> usize {
        self.items.iter().filter(|item| item.level == level).count()
    }
}

impl Serialize for Report {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct JsonReport<'a> {
            command: &'a str,
            ok: bool,
            dry_run: bool,
            items: &'a [Item],
            data: &'a Value,
        }

        JsonReport {
            command: &self.command,
            ok: self.ok(),
            dry_run: self.dry_run,
            items: &self.items,
            data: &self.data,
        }
        .serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn serializes_as_the_json_report() {
        let survival: ServerName = "survival".parse().unwrap();
        let mut report = Report::new("validate");
        report.push(
            Item::error(Code::GitignoreStale, "out of date")
                .server(survival.clone())
                .path("servers/survival/files/.gitignore")
                .help("run mcnet rules sync --server survival"),
        );
        report.push(
            Item::warning(Code::NoRule, "no rule covers this file")
                .server(survival)
                .path("plugins/Essentials/userdata/abc.yml"),
        );
        report.push(Item::change(
            Code::Write,
            "plugins/LuckPerms-Bukkit-5.5.96.jar",
        ));
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            json!({
                "command": "validate",
                "ok": false,
                "dryRun": false,
                "items": [
                    { "level": "error", "code": "gitignore-stale", "server": "survival",
                      "path": "servers/survival/files/.gitignore",
                      "message": "out of date", "help": "run mcnet rules sync --server survival" },
                    { "level": "warning", "code": "no-rule", "server": "survival",
                      "path": "plugins/Essentials/userdata/abc.yml",
                      "message": "no rule covers this file" },
                    { "level": "change", "code": "write", "path": "plugins/LuckPerms-Bukkit-5.5.96.jar" }
                ],
                "data": {}
            })
        );
    }

    #[test]
    fn ok_and_counts() {
        let mut report = Report::new("rules sync").dry_run(true);
        assert!(report.ok());
        report.push(Item::change(Code::Update, "servers/a/files/.gitignore"));
        report.push(Item::warning(Code::RuleUnused, "matches no file"));
        assert!(report.ok());
        assert_eq!(report.count(Level::Change), 1);
        report.push(Item::error(Code::Failed, "cannot write"));
        assert!(!report.ok());
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["dryRun"], true);
        assert_eq!(json["ok"], false);
    }

    #[test]
    fn data_holds_the_command_result() {
        let mut report = Report::new("version");
        report.set_data(&json!({ "version": "0.1.0" })).unwrap();
        assert_eq!(report.data()["version"], "0.1.0");
    }

    #[test]
    fn codes_serialize_as_their_names() {
        for code in [
            Code::Failed,
            Code::NoRule,
            Code::GitignoreStale,
            Code::SecretPlaintext,
            Code::SecretMissing,
            Code::JarHashMismatch,
            Code::JarMissing,
            Code::BucketUnused,
            Code::ManifestEmpty,
            Code::RuntimeRenamed,
            Code::SchemaStale,
            Code::UrlFailed,
            Code::JarYoung,
            Code::NotUploaded,
            Code::FileMissing,
            Code::FileOutdated,
            Code::FileConflict,
            Code::FileNotInBucket,
            Code::SourceFailed,
            Code::RuleUnused,
            Code::RuleShadowed,
            Code::InvalidFile,
            Code::ManifestMissing,
            Code::ManifestUnused,
            Code::JarNoUrl,
            Code::JarUnpinned,
            Code::JarDuplicate,
            Code::JarPinMismatch,
            Code::JarInvalid,
            Code::EnvExampleMissing,
            Code::RootGitignore,
            Code::Link,
            Code::Copy,
            Code::Create,
            Code::Delete,
            Code::Move,
            Code::Pin,
            Code::Unpin,
            Code::Run,
            Code::Upload,
            Code::Fetch,
            Code::Update,
            Code::Write,
            Code::Deploy,
            Code::Uncommitted,
        ] {
            assert_eq!(serde_json::to_value(code).unwrap(), code.as_str());
            assert_eq!(
                code.verbs().is_some(),
                matches!(
                    code,
                    Code::Copy
                        | Code::Create
                        | Code::Delete
                        | Code::Move
                        | Code::Pin
                        | Code::Unpin
                        | Code::Run
                        | Code::Upload
                        | Code::Fetch
                        | Code::Update
                        | Code::Write
                        | Code::Deploy
                )
            );
        }
    }
}
