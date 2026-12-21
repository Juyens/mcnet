//! The public `url` of a pin.

use std::time::Duration;

use super::{Source, SourceError};
use crate::model::Pin;

/// No jar is bigger than this; more means the wrong file.
const MAX_JAR: u64 = 1 << 30;

/// How long a url has to answer when it is only being checked.
const PROBE: Duration = Duration::from_secs(10);

/// What came of asking for a url without downloading it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    Works,
    /// The server answered with this status.
    Fails(u16),
    /// Nobody answered.
    Unreachable(String),
}

/// Downloads a pin from its `url`.
pub struct UrlSource {
    agent: ureq::Agent,
}

impl UrlSource {
    pub fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .user_agent(crate::USER_AGENT)
            .build();
        Self {
            agent: config.into(),
        }
    }

    /// Asks whether `url` can be downloaded.
    pub fn probe(&self, url: &str) -> Probe {
        let head = self.agent.head(url);
        let head = head.config().timeout_global(Some(PROBE)).build().call();
        match answer(head) {
            // Some servers only answer to a download, which stops here.
            Probe::Fails(_) => {
                let get = self.agent.get(url).header("Range", "bytes=0-0");
                answer(get.config().timeout_global(Some(PROBE)).build().call())
            }
            other => other,
        }
    }
}

fn answer<T>(result: Result<T, ureq::Error>) -> Probe {
    match result {
        Ok(_) => Probe::Works,
        Err(ureq::Error::StatusCode(status)) => Probe::Fails(status),
        Err(error) => Probe::Unreachable(error.to_string()),
    }
}

impl Default for UrlSource {
    fn default() -> Self {
        Self::new()
    }
}

impl Source for UrlSource {
    fn name(&self) -> &'static str {
        "the url"
    }

    fn fetch(&self, pin: &Pin) -> Result<Option<Vec<u8>>, SourceError> {
        let Some(url) = &pin.url else {
            return Ok(None);
        };
        let failed = |error: ureq::Error| match error {
            ureq::Error::StatusCode(status) => SourceError::new(format!("{url} answered {status}")),
            error => SourceError::new(format!("cannot download {url}: {error}")),
        };
        let mut response = self.agent.get(url.as_str()).call().map_err(failed)?;
        response
            .body_mut()
            .with_config()
            .limit(MAX_JAR)
            .read_to_vec()
            .map(Some)
            .map_err(failed)
    }
}
