//! `mcnet upgrade`: replaces the program itself with the latest release.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::jar::sha256;
use crate::plan::write_file;
use crate::report::{Code, Item, Report};

/// The repository of the package, whose releases are the ones to install.
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
/// An answer of the API is at most a few kilobytes.
const MAX_JSON: u64 = 8 << 20;
const MAX_PROGRAM: u64 = 256 << 20;

#[derive(Debug, Clone)]
pub struct UpgradeRequest {
    /// The program to replace.
    pub program: PathBuf,
    /// Its version.
    pub current: String,
    pub dry_run: bool,
}

#[derive(Debug, Serialize)]
struct UpgradeData<'a> {
    current: &'a str,
    latest: &'a str,
}

/// Where the releases are published: the GitHub API.
pub struct Releases {
    latest: String,
    agent: ureq::Agent,
}

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    /// `sha256:<hex>`, computed by GitHub when the file was uploaded.
    digest: Option<String>,
}

impl Release {
    fn version(&self) -> &str {
        self.tag_name.strip_prefix('v').unwrap_or(&self.tag_name)
    }
}

fn agent(limit: Option<Duration>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(limit)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .user_agent(crate::USER_AGENT)
        .build()
        .into()
}

impl Default for Releases {
    fn default() -> Self {
        Self::new()
    }
}

impl Releases {
    pub fn new() -> Self {
        let api = REPOSITORY.replacen("https://github.com/", "https://api.github.com/repos/", 1);
        Self::with_api(&api)
    }

    /// The releases of the repository at another address, for tests.
    pub fn with_api(api: &str) -> Self {
        Self {
            latest: format!("{}/releases/latest", api.trim_end_matches('/')),
            agent: agent(None),
        }
    }

    /// Gives up on every request after `limit`.
    #[must_use]
    pub fn with_timeout(mut self, limit: Duration) -> Self {
        self.agent = agent(Some(limit));
        self
    }

    /// The version of the latest release.
    pub fn latest_version(&self) -> Result<String, Error> {
        Ok(self.latest()?.version().to_owned())
    }

    fn latest(&self) -> Result<Release, Error> {
        let bytes = self.get(&self.latest, MAX_JSON).map_err(|error| {
            let help = match error {
                ureq::Error::StatusCode(403 | 429) => {
                    "GitHub limits how often it can be asked; try again in an hour"
                }
                _ => "check the internet connection and try again",
            };
            Error::invalid(format!("cannot ask for the latest release: {error}"), help)
        })?;
        serde_json::from_slice(&bytes).map_err(|_| {
            Error::invalid("GitHub sent an answer mcnet does not understand", by_hand())
        })
    }

    /// Downloads a program and checks it against the hash of the release.
    fn download(&self, asset: &Asset) -> Result<Vec<u8>, Error> {
        let expected = asset
            .digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .ok_or_else(|| {
                Error::invalid(
                    format!("the release gives no SHA-256 for {}", asset.name),
                    by_hand(),
                )
            })?;
        let bytes = self
            .download_program(&asset.browser_download_url, &asset.name)
            .map_err(|error| {
                Error::invalid(
                    format!("cannot download {}: {error}", asset.name),
                    "check the internet connection and try again",
                )
            })?;
        if !sha256(&bytes).as_str().eq_ignore_ascii_case(expected) {
            return Err(Error::invalid(
                format!("{} does not match the SHA-256 of the release", asset.name),
                "try again; nothing was changed",
            ));
        }
        Ok(bytes)
    }

    fn download_program(&self, url: &str, name: &str) -> Result<Vec<u8>, String> {
        let mut response = self.agent.get(url).call().map_err(|e| e.to_string())?;
        let length = response.body().content_length();
        let reader = response
            .body_mut()
            .with_config()
            .limit(MAX_PROGRAM)
            .reader();
        crate::progress::download(name, reader, length, MAX_PROGRAM).map_err(|e| e.to_string())
    }

    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, ureq::Error> {
        self.agent
            .get(url)
            .call()?
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
    }
}

/// Replaces the program with the latest release, when it is newer. Without
/// a newer one the report has no changes.
pub fn upgrade(releases: &Releases, request: &UpgradeRequest) -> Result<Report, Error> {
    let release = releases.latest()?;
    let latest = release.version();
    let (Some(new), Some(old)) = (numbers(latest), numbers(&request.current)) else {
        return Err(Error::invalid(
            format!("cannot compare version {} with {latest}", request.current),
            by_hand(),
        ));
    };
    let mut report = Report::new("upgrade").dry_run(request.dry_run);
    report
        .set_data(&UpgradeData {
            current: &request.current,
            latest,
        })
        .expect("upgrade data always serializes");
    if new <= old {
        return Ok(report);
    }
    let asset = asset_name()
        .and_then(|name| release.assets.iter().find(|asset| asset.name == name))
        .ok_or_else(|| {
            Error::invalid(
                format!(
                    "mcnet {latest} has no program for {} {}",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
                format!("build it from {REPOSITORY}"),
            )
        })?;
    if !request.dry_run {
        let bytes = releases.download(asset)?;
        // Through a link, the file it points to is the program.
        let program = if request.program.is_symlink() {
            std::fs::canonicalize(&request.program)
                .map_err(|error| Error::io("read", &request.program, error))?
        } else {
            request.program.clone()
        };
        install(&program, &bytes)?;
    }
    report.push(
        Item::change(Code::Update, request.program.display().to_string())
            .message(format!("mcnet {} to {latest}", request.current)),
    );
    Ok(report)
}

/// The file of a release for this system, as the release workflow names it.
fn asset_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("mcnet-x86_64-linux"),
        ("windows", "x86_64") => Some("mcnet-x86_64-windows.exe"),
        _ => None,
    }
}

/// The parts of a version, or `None` when it is not three numbers.
pub(super) fn numbers(version: &str) -> Option<[u64; 3]> {
    let parts: Vec<u64> = version
        .split('.')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    parts.try_into().ok()
}

fn by_hand() -> String {
    format!("download it from {REPOSITORY}/releases")
}

/// Puts `bytes` in place of the running `program`.
///
/// Windows does not let a running program be overwritten, but it does let
/// it be renamed: the old one moves to `<program>.old`, which the next
/// upgrade deletes.
fn install(program: &Path, bytes: &[u8]) -> Result<(), Error> {
    let suffixed = |suffix: &str| {
        let mut path = program.as_os_str().to_owned();
        path.push(suffix);
        PathBuf::from(path)
    };
    let (new, old) = (suffixed(".new"), suffixed(".old"));
    let installed = write_file(&new, bytes)
        .and_then(|()| {
            let permissions = std::fs::metadata(program)
                .map_err(Error::io_with("read", program))?
                .permissions();
            std::fs::set_permissions(&new, permissions).map_err(Error::io_with("write", &new))
        })
        .and_then(|()| {
            if cfg!(windows) {
                swap(program, &new, &old)
            } else {
                std::fs::rename(&new, program).map_err(Error::io_with("replace", program))
            }
        });
    if installed.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    installed
}

fn swap(program: &Path, new: &Path, old: &Path) -> Result<(), Error> {
    match std::fs::remove_file(old) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(Error::invalid(
                format!("cannot delete {}: {error}", old.display()),
                "stop the servers started with mcnet run, then try again",
            ));
        }
        _ => {}
    }
    std::fs::rename(program, old).map_err(Error::io_with("replace", program))?;
    std::fs::rename(new, program).map_err(|error| {
        // Never leave the machine without a program.
        let _ = std::fs::rename(old, program);
        Error::io("replace", program, error)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(numbers("0.10.0") > numbers("0.9.9"));
        assert_eq!(numbers("1.2.3"), Some([1, 2, 3]));
        for bad in ["", "1.2", "1.2.3.4", "1.2.3-rc1", "a.b.c"] {
            assert_eq!(numbers(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_api_is_the_one_of_the_repository() {
        let latest = Releases::new().latest;
        assert!(latest.starts_with("https://api.github.com/repos/"));
        assert!(latest.ends_with("/mcnet/releases/latest"));
    }

    #[test]
    fn installing_replaces_the_program_every_time() {
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("mcnet.exe");
        std::fs::write(&program, b"one").unwrap();
        for bytes in [b"two".as_slice(), b"three"] {
            install(&program, bytes).unwrap();
            assert_eq!(std::fs::read(&program).unwrap(), bytes);
        }
        assert!(!temp.path().join("mcnet.exe.new").exists());
    }
}
