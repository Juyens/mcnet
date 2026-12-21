//! PaperMC: `papermc:<project>[@<version>]`, for the jar that runs a server
//! or a proxy.
//!
//! mcnet keeps no table of projects: PaperMC says which ones it has, and
//! names them as Modrinth names its loaders, so the project is the loader of
//! the server.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::modrinth::{fail, segment};
use super::{Options, ResolveContext, ResolveError, Resolved, Resolver};
use crate::jar::sha256;

const API: &str = "https://fill.papermc.io/v3";
/// PaperMC asks every program to say where to find whoever makes it.
const USER_AGENT: &str = concat!(
    "mcnet/",
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("CARGO_PKG_REPOSITORY"),
    ")"
);
const MAX_JSON: u64 = 64 << 20;
const MAX_JAR: u64 = 1 << 30;
/// The download that runs, among those of a build.
const SERVER: &str = "server:default";
const STABLE: &str = "STABLE";
/// How many versions are looked at for a stable build, or suggested.
const NEWEST: usize = 10;

/// Resolves server jars with the PaperMC API.
pub struct PaperMcResolver {
    api: String,
    agent: ureq::Agent,
}

#[derive(Debug, Deserialize)]
struct Projects {
    projects: Vec<ProjectEntry>,
}

#[derive(Debug, Deserialize)]
struct ProjectEntry {
    project: Named,
}

/// The newest first.
#[derive(Debug, Deserialize)]
struct Versions {
    versions: Vec<VersionEntry>,
}

#[derive(Debug, Deserialize)]
struct VersionEntry {
    version: Named,
}

#[derive(Debug, Deserialize)]
struct Named {
    id: String,
}

#[derive(Debug, Deserialize)]
struct Build {
    id: u64,
    channel: String,
    downloads: BTreeMap<String, Download>,
}

#[derive(Debug, Deserialize)]
struct Download {
    name: String,
    checksums: Checksums,
    url: String,
}

#[derive(Debug, Deserialize)]
struct Checksums {
    sha256: String,
}

impl Default for PaperMcResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl PaperMcResolver {
    pub fn new() -> Self {
        Self::with_api(API)
    }

    /// A resolver that talks to another address, for tests.
    pub fn with_api(api: impl Into<String>) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .user_agent(USER_AGENT)
            .build();
        Self {
            api: api.into().trim_end_matches('/').to_owned(),
            agent: config.into(),
        }
    }

    /// The JSON answer to `path`, or `None` for a 404.
    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>, ResolveError> {
        let url = format!("{}/projects{path}", self.api);
        let body = match self.bytes(&url, MAX_JSON) {
            Ok(body) => body,
            Err(ureq::Error::StatusCode(404)) => return Ok(None),
            Err(error) => {
                return Err(fail(
                    format!("cannot reach PaperMC: {error}"),
                    Some("check the network of this machine and try again".to_owned()),
                ));
            }
        };
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|_| fail("PaperMC sent an answer mcnet does not understand", None))
    }

    fn bytes(&self, url: &str, limit: u64) -> Result<Vec<u8>, ureq::Error> {
        let mut response = self.agent.get(url).call()?;
        let body = response.body_mut().with_config().limit(limit);
        body.read_to_vec()
    }

    /// The versions of a project, the newest first.
    fn versions(&self, project: &str) -> Result<Vec<String>, ResolveError> {
        let found: Option<Versions> = self.get(&format!("/{}/versions", segment(project)))?;
        if let Some(found) = found {
            let versions = found.versions.into_iter();
            return Ok(versions.map(|entry| entry.version.id).collect());
        }
        let known: Option<Projects> = self.get("")?;
        let known: Vec<_> = known
            .into_iter()
            .flat_map(|known| known.projects)
            .map(|entry| entry.project.id)
            .collect();
        Err(fail(
            format!("PaperMC has no project {project}"),
            Some(format!("it has {}", known.join(", "))),
        ))
    }

    /// The builds of a version, or `None` when there is no such version.
    fn builds(&self, project: &str, version: &str) -> Result<Option<Vec<Build>>, ResolveError> {
        let (project, version) = (segment(project), segment(version));
        self.get(&format!("/{project}/versions/{version}/builds"))
    }

    /// The newest stable build of the newest version that has one.
    fn newest(&self, project: &str) -> Result<(String, Build), ResolveError> {
        for version in self.versions(project)?.into_iter().take(NEWEST) {
            let builds = self.builds(project, &version)?.unwrap_or_default();
            if let Some(build) = stable(builds) {
                return Ok((version, build));
            }
        }
        Err(fail(
            format!("the newest versions of {project} have no stable build"),
            Some(format!("choose a version with papermc:{project}@<version>")),
        ))
    }

    fn of_version(&self, project: &str, version: &str) -> Result<Build, ResolveError> {
        match self.builds(project, version)?.map(stable) {
            Some(Some(build)) => Ok(build),
            Some(None) => Err(fail(
                format!("{project} {version} has no stable build yet"),
                Some(
                    "choose another version, or download a build yourself and pass its file"
                        .to_owned(),
                ),
            )),
            None => {
                let mut versions = self.versions(project)?;
                versions.truncate(NEWEST);
                Err(fail(
                    format!("{project} has no version {version}"),
                    Some(format!(
                        "its newest versions are {}; for a proxy, pass --proxy instead of --minecraft",
                        versions.join(", ")
                    )),
                ))
            }
        }
    }

    fn download(&self, file: &Download) -> Result<Vec<u8>, ResolveError> {
        let failed = |error: &dyn std::fmt::Display| {
            fail(format!("cannot download {}: {error}", file.url), None)
        };
        let mut response = self.agent.get(&file.url).call().map_err(|e| failed(&e))?;
        let length = response.body().content_length();
        let reader = response.body_mut().with_config().limit(MAX_JAR).reader();
        let bytes = crate::progress::download(&file.name, reader, length, MAX_JAR)
            .map_err(|e| failed(&e))?;
        if !sha256(&bytes)
            .as_str()
            .eq_ignore_ascii_case(&file.checksums.sha256)
        {
            return Err(fail(
                format!("{} does not match the hash PaperMC gives", file.name),
                Some("try again; if it repeats, report it to PaperMC".to_owned()),
            ));
        }
        Ok(bytes)
    }
}

/// The newest build ready for use.
fn stable(builds: Vec<Build>) -> Option<Build> {
    builds
        .into_iter()
        .filter(|build| build.channel == STABLE)
        .max_by_key(|build| build.id)
}

impl Resolver for PaperMcResolver {
    fn scheme(&self) -> &'static str {
        "papermc"
    }

    /// The version is the one in `spec`, else the Minecraft version of the
    /// server, else the newest one, as for a proxy.
    fn resolve(
        &self,
        spec: &str,
        _: &Options,
        context: &ResolveContext,
    ) -> Result<Resolved, ResolveError> {
        let (project, wanted) = match spec.split_once('@') {
            Some((project, version)) => (project, Some(version)),
            None => (spec, None),
        };
        if matches!(project, "" | "." | "..") || matches!(wanted, Some("" | "." | "..")) {
            return Err(fail(
                format!("{spec:?} does not name a project"),
                Some("write it as papermc:<project>, such as papermc:paper".to_owned()),
            ));
        }
        let minecraft = context.minecraft.as_ref().map(crate::model::Text::as_str);
        let (version, build) = match wanted.or(minecraft) {
            Some(version) => (version.to_owned(), self.of_version(project, version)?),
            None => self.newest(project)?,
        };
        let invalid = |what: &str| fail(format!("PaperMC gives an invalid {what}"), None);
        let file = build
            .downloads
            .get(SERVER)
            .ok_or_else(|| fail(format!("{project} {version} has no server jar"), None))?;
        Ok(Resolved {
            file_name: file.name.clone(),
            bytes: self.download(file)?,
            url: Some(file.url.parse().map_err(|_| invalid("url"))?),
            version: Some(
                format!("{version}-{}", build.id)
                    .parse()
                    .map_err(|_| invalid("version"))?,
            ),
            loader: Some(project.parse().map_err(|_| invalid("project"))?),
        })
    }
}
