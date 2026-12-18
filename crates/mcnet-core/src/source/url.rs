//! The public `url` of a pin.

use std::time::Duration;

use super::{Source, SourceError};
use crate::model::Pin;

/// No jar is bigger than this; more means the wrong file.
const MAX_JAR: u64 = 1 << 30;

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
