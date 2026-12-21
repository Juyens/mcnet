//! Where a plugin or server jar comes from: a local file, or `scheme:spec` handed to
//! a resolver.
//!
//! Operations know no concrete resolver: they split off the scheme, reject
//! options the resolver does not declare, and pin what comes back. Only a
//! `url` is ever stored, so removing a resolver changes no format.

mod modrinth;
mod papermc;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub use modrinth::ModrinthResolver;
pub use papermc::PaperMcResolver;

use crate::model::{Text, Url};

/// Options passed through from the command line, uninterpreted by the core.
pub type Options = BTreeMap<String, String>;

/// What a resolver may use to pick a version.
#[derive(Debug, Clone, Default)]
pub struct ResolveContext {
    /// The Minecraft version of the server, when it has one.
    pub minecraft: Option<Text>,
    /// The loader of the server, for when no option names another.
    pub loader: Option<Text>,
}

/// A downloaded jar.
#[derive(Debug, Clone)]
pub struct Resolved {
    /// The file name to give the jar.
    pub file_name: String,
    pub bytes: Vec<u8>,
    /// The public direct download of these bytes.
    pub url: Option<Url>,
    /// The version, for a jar that does not say it itself.
    pub version: Option<Text>,
    /// The loader the jar is, for one that runs a server.
    pub loader: Option<Text>,
}

/// A resolver that could not resolve.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct ResolveError {
    pub message: String,
    pub help: Option<String>,
}

/// Turns `scheme:spec` plus options into a downloaded jar and its public URL.
pub trait Resolver {
    fn scheme(&self) -> &str;

    /// The options this resolver accepts, such as `loader`.
    fn options(&self) -> &[&str] {
        &[]
    }

    fn resolve(
        &self,
        spec: &str,
        options: &Options,
        context: &ResolveContext,
    ) -> Result<Resolved, ResolveError>;

    /// The public URL of a local jar, when the resolver recognises it.
    fn identify(&self, _jar: &[u8]) -> Result<Option<Url>, ResolveError> {
        Ok(None)
    }
}

/// The resolvers mcnet knows, by scheme.
#[derive(Default)]
pub struct Resolvers {
    resolvers: Vec<Box<dyn Resolver>>,
}

impl Resolvers {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with(mut self, resolver: Box<dyn Resolver>) -> Self {
        self.resolvers.push(resolver);
        self
    }

    pub fn get(&self, scheme: &str) -> Option<&dyn Resolver> {
        self.resolvers
            .iter()
            .find(|resolver| resolver.scheme() == scheme)
            .map(AsRef::as_ref)
    }

    pub fn iter(&self) -> impl Iterator<Item = &dyn Resolver> {
        self.resolvers.iter().map(AsRef::as_ref)
    }
}

impl std::fmt::Debug for Resolvers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.iter().map(Resolver::scheme))
            .finish()
    }
}

/// The source argument of `plugin add` and `plugin update`, and the runtime
/// of `server add`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JarSource {
    File(PathBuf),
    Resolve { scheme: String, spec: String },
}

impl JarSource {
    /// Reads `scheme:spec` when the text starts with a scheme of two or more
    /// characters (letters, digits, `+`, `-`, `.`, starting with a letter)
    /// and is not an existing file; anything else is a path. A Windows
    /// drive (`C:\`) has a one-letter "scheme", so it stays a path.
    pub fn parse(text: &str) -> Self {
        Self::parse_with(text, Path::is_file)
    }

    fn parse_with(text: &str, is_file: impl Fn(&Path) -> bool) -> Self {
        if let Some((scheme, spec)) = text.split_once(':')
            && is_scheme(scheme)
            && !is_file(Path::new(text))
        {
            return JarSource::Resolve {
                scheme: scheme.to_owned(),
                spec: spec.to_owned(),
            };
        }
        JarSource::File(PathBuf::from(text))
    }
}

impl std::fmt::Display for JarSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JarSource::File(path) => write!(f, "{}", path.display()),
            JarSource::Resolve { scheme, spec } => write!(f, "{scheme}:{spec}"),
        }
    }
}

fn is_scheme(text: &str) -> bool {
    let mut chars = text.chars();
    text.len() >= 2
        && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scheme_is_split_off_but_a_drive_is_not() {
        assert_eq!(
            JarSource::parse("modrinth:luckperms@5.5.95"),
            JarSource::Resolve {
                scheme: "modrinth".into(),
                spec: "luckperms@5.5.95".into()
            }
        );
        for path in [
            r"C:\jars\LuckPerms.jar",
            "./LuckPerms.jar",
            "LuckPerms.jar",
            "1x:a.jar",
            ":a",
        ] {
            assert_eq!(
                JarSource::parse(path),
                JarSource::File(path.into()),
                "{path}"
            );
        }
    }

    #[test]
    fn an_existing_file_wins_over_a_scheme() {
        assert_eq!(
            JarSource::parse_with("lp:x.jar", |_| true),
            JarSource::File("lp:x.jar".into())
        );
    }

    struct Fake;

    impl Resolver for Fake {
        fn scheme(&self) -> &'static str {
            "fake"
        }

        fn resolve(
            &self,
            _: &str,
            _: &Options,
            _: &ResolveContext,
        ) -> Result<Resolved, ResolveError> {
            unreachable!()
        }
    }

    #[test]
    fn resolvers_are_found_by_scheme() {
        let resolvers = Resolvers::new().with(Box::new(Fake));
        assert!(resolvers.get("fake").is_some());
        assert!(resolvers.get("modrinth").is_none());
        assert_eq!(format!("{resolvers:?}"), r#"["fake"]"#);
    }
}
