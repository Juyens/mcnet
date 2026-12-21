//! Modrinth: `modrinth:<project>[@<version>] --loader <loader>`, and the
//! url of a local jar, looked up by its SHA-512.
//!
//! mcnet keeps no table of loaders: `--loader` is checked against
//! Modrinth's own list. Only the url of the file is stored in the network.

use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha512};

use super::{Options, ResolveContext, ResolveError, Resolved, Resolver};
use crate::model::Url;

const API: &str = "https://api.modrinth.com/v2";
const LOADER: &str = "loader";
/// A list of versions is at most a few megabytes.
const MAX_JSON: u64 = 64 << 20;
const MAX_JAR: u64 = 1 << 30;
/// How many versions an error suggests.
const SUGGESTED: usize = 5;

/// Resolves jars with the Modrinth API.
pub struct ModrinthResolver {
    api: String,
    agent: ureq::Agent,
}

#[derive(Debug, Deserialize)]
struct Loader {
    name: String,
    #[serde(default)]
    supported_project_types: Vec<String>,
}

#[derive(Debug, Deserialize)]
// The names are the API's.
#[allow(clippy::struct_field_names)]
struct Version {
    id: String,
    version_number: String,
    version_type: String,
    date_published: String,
    files: Vec<File>,
}

#[derive(Debug, Deserialize)]
struct File {
    hashes: Hashes,
    url: String,
    filename: String,
    primary: bool,
}

#[derive(Debug, Deserialize)]
struct Hashes {
    sha512: String,
}

impl Default for ModrinthResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl ModrinthResolver {
    pub fn new() -> Self {
        Self::with_api(API)
    }

    /// A resolver that talks to another address, for tests.
    pub fn with_api(api: impl Into<String>) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .user_agent(crate::USER_AGENT)
            .build();
        Self {
            api: api.into().trim_end_matches('/').to_owned(),
            agent: config.into(),
        }
    }

    /// The JSON answer to `path`, or `None` for a 404.
    fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Option<T>, ResolveError> {
        let mut request = self.agent.get(format!("{}{path}", self.api));
        for (name, value) in query {
            request = request.query(name, value);
        }
        let mut response = match request.call() {
            Ok(response) => response,
            Err(ureq::Error::StatusCode(404)) => return Ok(None),
            Err(error) => return Err(unreachable(&error)),
        };
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_JSON)
            .read_to_vec()
            .map_err(|error| unreachable(&error))?;
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|_| fail("Modrinth sent an answer mcnet does not understand", None))
    }

    /// The loaders Modrinth knows.
    fn loaders(&self) -> Result<Vec<Loader>, ResolveError> {
        self.get("/tag/loader", &[])?
            .ok_or_else(|| fail("Modrinth has no list of loaders", None))
    }

    fn versions(
        &self,
        project: &str,
        loader: &str,
        minecraft: Option<&str>,
    ) -> Result<Vec<Version>, ResolveError> {
        let loaders = serde_json::json!([loader]).to_string();
        let games = minecraft.map(|version| serde_json::json!([version]).to_string());
        let mut query = vec![
            ("loaders", loaders.as_str()),
            ("include_changelog", "false"),
        ];
        if let Some(games) = &games {
            query.push(("game_versions", games));
        }
        self.get(&format!("/project/{}/version", segment(project)), &query)?
            .ok_or_else(|| {
                fail(
                    format!("Modrinth has no project {project}"),
                    Some("use the slug or id from the project's page".to_owned()),
                )
            })
    }

    fn download(&self, file: &File) -> Result<Vec<u8>, ResolveError> {
        let mut response = self
            .agent
            .get(&file.url)
            .call()
            .map_err(|error| fail(format!("cannot download {}: {error}", file.url), None))?;
        let length = response.body().content_length();
        let reader = response.body_mut().with_config().limit(MAX_JAR).reader();
        let bytes = crate::progress::download(&file.filename, reader, length, MAX_JAR)
            .map_err(|error| fail(format!("cannot download {}: {error}", file.url), None))?;
        if !sha512(&bytes).eq_ignore_ascii_case(&file.hashes.sha512) {
            return Err(fail(
                format!("{} does not match the hash Modrinth gives", file.filename),
                Some("try again; if it repeats, report it to Modrinth".to_owned()),
            ));
        }
        Ok(bytes)
    }
}

impl Resolver for ModrinthResolver {
    fn scheme(&self) -> &'static str {
        "modrinth"
    }

    fn options(&self) -> &[&str] {
        &[LOADER]
    }

    fn resolve(
        &self,
        spec: &str,
        options: &Options,
        context: &ResolveContext,
    ) -> Result<Resolved, ResolveError> {
        let (project, wanted) = match spec.split_once('@') {
            Some((project, version)) => (project, Some(version)),
            None => (spec, None),
        };
        if matches!(project, "" | "." | "..") || wanted == Some("") {
            return Err(fail(
                format!("{spec:?} does not name a project"),
                Some("write it as modrinth:<project>@<version>".to_owned()),
            ));
        }
        let own = context.loader.as_ref().map(crate::model::Text::as_str);
        let Some(loader) = options.get(LOADER).map(String::as_str).or(own) else {
            return Err(fail(
                "needs --loader",
                Some(
                    "pass --loader, such as --loader paper, or set \"loader\" in the server.json"
                        .to_owned(),
                ),
            ));
        };
        let loaders = self.loaders()?;
        if !loaders.iter().any(|known| known.name == loader) {
            return Err(unknown_loader(loader, &loaders));
        }
        let version = if let Some(wanted) = wanted {
            let versions = self.versions(project, loader, None)?;
            named(versions, wanted, &loaders, project, loader)?
        } else {
            let minecraft = context.minecraft.as_ref().map(crate::model::Text::as_str);
            latest(
                self.versions(project, loader, minecraft)?,
                project,
                loader,
                minecraft,
            )?
        };
        let file = jar_of(&version)?;
        let bytes = self.download(file)?;
        let url = file.url.parse::<Url>().map_err(|_| {
            fail(
                format!("Modrinth gives an invalid url for {}", file.filename),
                None,
            )
        })?;
        Ok(Resolved {
            file_name: file.filename.clone(),
            bytes,
            url: Some(url),
            version: None,
            loader: None,
        })
    }

    fn identify(&self, jar: &[u8]) -> Result<Option<Url>, ResolveError> {
        let hash = sha512(jar);
        let version: Option<Version> =
            self.get(&format!("/version_file/{hash}"), &[("algorithm", "sha512")])?;
        Ok(version
            .into_iter()
            .flat_map(|version| version.files)
            .find(|file| file.hashes.sha512.eq_ignore_ascii_case(&hash))
            .and_then(|file| file.url.parse().ok()))
    }
}

/// The version the user asked for, by id or number. A number may leave out
/// a leading `v` and a loader suffix: `5.5.95` finds `v5.5.95-bukkit`.
fn named(
    versions: Vec<Version>,
    wanted: &str,
    loaders: &[Loader],
    project: &str,
    loader: &str,
) -> Result<Version, ResolveError> {
    let exact = |version: &Version| version.id == wanted || version.version_number == wanted;
    let short = bare(wanted, loaders);
    let matching: Vec<usize> = if versions.iter().any(exact) {
        (0..versions.len())
            .filter(|&i| exact(&versions[i]))
            .collect()
    } else {
        (0..versions.len())
            .filter(|&i| bare(&versions[i].version_number, loaders) == short)
            .collect()
    };
    let numbers = |indexes: &mut dyn Iterator<Item = usize>| {
        indexes
            .take(SUGGESTED)
            .map(|i| versions[i].version_number.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match matching[..] {
        [index] => Ok(versions
            .into_iter()
            .nth(index)
            .expect("the index is in range")),
        [] => {
            let help = if versions.is_empty() {
                "check the --loader; the project's page lists the loaders of each version"
                    .to_owned()
            } else {
                format!("some versions are {}", numbers(&mut (0..versions.len())))
            };
            Err(fail(
                format!("{project} has no version {wanted} for {loader}"),
                Some(help),
            ))
        }
        _ => Err(fail(
            format!("{project} has several versions {wanted} for {loader}"),
            Some(format!(
                "write one of them in full: {}",
                numbers(&mut matching.iter().copied())
            )),
        )),
    }
}

/// `v1.2-paper` as `1.2`: without a leading `v` and a loader suffix.
fn bare<'a>(number: &'a str, loaders: &[Loader]) -> &'a str {
    let number = number
        .strip_prefix('v')
        .filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(number);
    loaders
        .iter()
        .find_map(|loader| {
            number
                .strip_suffix(&loader.name)
                .and_then(|rest| rest.strip_suffix(['-', '+']))
        })
        .unwrap_or(number)
}

/// The newest release, when no version is asked for.
fn latest(
    versions: Vec<Version>,
    project: &str,
    loader: &str,
    minecraft: Option<&str>,
) -> Result<Version, ResolveError> {
    versions
        .into_iter()
        .filter(|version| version.version_type == "release")
        // RFC 3339 times in UTC sort as text.
        .max_by(|a, b| a.date_published.cmp(&b.date_published))
        .ok_or_else(|| {
            let on = minecraft.map_or_default(|version| format!(" on Minecraft {version}"));
            fail(
                format!("{project} has no release for {loader}{on}"),
                Some(format!("name a version: modrinth:{project}@<version>")),
            )
        })
}

/// The primary jar of a version, or else its first one.
fn jar_of(version: &Version) -> Result<&File, ResolveError> {
    let is_jar = |file: &&File| {
        crate::network::is_jar(&file.filename) && !file.filename.contains(['/', '\\'])
    };
    version
        .files
        .iter()
        .find(|file| file.primary && is_jar(file))
        .or_else(|| version.files.iter().find(is_jar))
        .ok_or_else(|| {
            fail(
                format!("version {} has no jar", version.version_number),
                None,
            )
        })
}

fn unknown_loader(loader: &str, loaders: &[Loader]) -> ResolveError {
    let plugins: Vec<_> = loaders
        .iter()
        .filter(|known| known.supported_project_types.iter().any(|t| t == "plugin"))
        .collect();
    let shown = if plugins.is_empty() {
        loaders.iter().collect()
    } else {
        plugins
    };
    let names: Vec<_> = shown.iter().map(|known| known.name.as_str()).collect();
    fail(
        format!("Modrinth has no loader {loader}"),
        Some(format!("use one of {}", names.join(", "))),
    )
}

pub(super) fn fail(message: impl Into<String>, help: Option<String>) -> ResolveError {
    ResolveError {
        message: message.into(),
        help,
    }
}

fn unreachable(error: &ureq::Error) -> ResolveError {
    fail(
        format!("cannot reach Modrinth: {error}"),
        Some("check the network of this machine and try again".to_owned()),
    )
}

fn sha512(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha512::digest(bytes)
        .iter()
        .fold(String::with_capacity(128), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// A path segment, percent-encoded.
pub(super) fn segment(text: &str) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaders() -> Vec<Loader> {
        ["bukkit", "paper", "velocity"]
            .map(|name| Loader {
                name: name.to_owned(),
                supported_project_types: Vec::new(),
            })
            .into()
    }

    #[test]
    fn numbers_without_their_decoration() {
        let loaders = loaders();
        for (number, expected) in [
            ("v5.5.95-bukkit", "5.5.95"),
            ("5.5.95+velocity", "5.5.95"),
            ("v2.0-beta", "2.0-beta"),
            ("velocity-1.0", "velocity-1.0"),
            ("vanilla", "vanilla"),
            ("1.0paper", "1.0paper"),
        ] {
            assert_eq!(bare(number, &loaders), expected, "{number}");
        }
    }

    #[test]
    fn path_segments_are_encoded() {
        assert_eq!(segment("lp_x.1-a"), "lp_x.1-a");
        assert_eq!(segment("a/b?c d"), "a%2Fb%3Fc%20d");
    }
}
