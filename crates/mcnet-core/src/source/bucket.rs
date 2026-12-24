//! The S3-compatible bucket, such as Cloudflare R2.
//!
//! Only this file knows the S3 library. Error messages carry the status,
//! the service's error code and a hint about what to check, never the
//! keys.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use s3::bucket::Bucket;
use s3::creds::Credentials;
use s3::error::S3Error;
use s3::region::Region;

use super::{Kind, Object, Source, SourceError, Store, StoreError};
use crate::Error;
use crate::env::Values;
use crate::model::{Pin, Sha256};

const ENDPOINT: &str = "MCNET_BUCKET_ENDPOINT";
const NAME: &str = "MCNET_BUCKET_NAME";
const ACCESS_KEY: &str = "MCNET_BUCKET_ACCESS_KEY_ID";
const SECRET_KEY: &str = "MCNET_BUCKET_SECRET_ACCESS_KEY";
/// R2 takes `auto`; other services want the region of the bucket.
const REGION: &str = "MCNET_BUCKET_REGION";
/// A folder of the bucket for this network, so that several share one.
const PREFIX: &str = "MCNET_BUCKET_PREFIX";
/// Enough for a big jar that shares a slow connection with others. A server
/// that stops answering is noticed much earlier.
const TIMEOUT: Duration = Duration::from_mins(40);
const REQUIRED: [&str; 4] = [ENDPOINT, NAME, ACCESS_KEY, SECRET_KEY];

/// The settings of the bucket, from the `MCNET_BUCKET_*` variables.
#[derive(Clone)]
pub struct BucketConfig {
    endpoint: String,
    bucket: String,
    region: String,
    /// Without slashes at either end.
    prefix: Option<String>,
    access_key: String,
    secret_key: String,
}

impl std::fmt::Debug for BucketConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BucketConfig")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("prefix", &self.prefix)
            .finish_non_exhaustive()
    }
}

impl BucketConfig {
    /// The settings in `values`, or `None` when no bucket variable is set.
    /// A partial or wrong configuration is an error.
    pub fn from_values(values: &Values) -> Result<Option<Self>, Error> {
        let get = |name: &str| values.get(name).map(str::trim).filter(|v| !v.is_empty());
        if REQUIRED.iter().all(|name| get(name).is_none()) {
            return Ok(None);
        }
        let missing: Vec<_> = REQUIRED
            .into_iter()
            .filter(|name| get(name).is_none())
            .collect();
        if !missing.is_empty() {
            return Err(Error::invalid(
                format!(
                    "the bucket configuration is incomplete: {} missing",
                    missing.join(", ")
                ),
                "set all four MCNET_BUCKET_ variables, or none to work without a bucket",
            ));
        }
        let endpoint = get(ENDPOINT).unwrap_or_default().trim_end_matches('/');
        let bucket = get(NAME).unwrap_or_default();
        check_settings(endpoint, bucket)?;
        let prefix = get(PREFIX).map(|prefix| prefix.trim_matches('/'));
        if let Some(prefix) = prefix {
            check_prefix(prefix)?;
        }
        Ok(Some(Self {
            endpoint: endpoint.to_owned(),
            bucket: bucket.to_owned(),
            region: get(REGION).unwrap_or("auto").to_owned(),
            prefix: prefix
                .filter(|prefix| !prefix.is_empty())
                .map(str::to_owned),
            access_key: get(ACCESS_KEY).unwrap_or_default().to_owned(),
            secret_key: get(SECRET_KEY).unwrap_or_default().to_owned(),
        }))
    }

    pub fn bucket(&self) -> &str {
        &self.bucket
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn prefix(&self) -> Option<&str> {
        self.prefix.as_deref()
    }
}

/// A prefix is folders of plain names, such as `drimtim` or `nets/drimtim`.
fn check_prefix(prefix: &str) -> Result<(), Error> {
    let part = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && part != "."
            && part != ".."
    };
    if prefix.is_empty() || prefix.split('/').all(part) {
        return Ok(());
    }
    Err(Error::invalid(
        format!("{PREFIX} is not a valid folder"),
        "use letters, digits, - and _, with / between folders, such as drimtim",
    ))
}

/// Catches values that cannot work before any request is sent.
fn check_settings(endpoint: &str, bucket: &str) -> Result<(), Error> {
    let help = "use only the provider URL, such as https://<account-id>.r2.cloudflarestorage.com";
    let host = endpoint
        .strip_prefix("https://")
        .or_else(|| endpoint.strip_prefix("http://"));
    let Some(host) = host.filter(|host| !host.is_empty()) else {
        return Err(Error::invalid(format!("{ENDPOINT} is not a URL"), help));
    };
    if host.contains(['/', '?', '#', '@', ' ']) {
        return Err(Error::invalid(
            format!("{ENDPOINT} has more than a host: remove the path, such as the bucket name"),
            help,
        ));
    }
    let edge = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    let valid = (3..=63).contains(&bucket.len())
        && bucket.chars().all(|c| edge(c) || c == '.' || c == '-')
        && bucket.starts_with(edge)
        && bucket.ends_with(edge);
    if !valid {
        return Err(Error::invalid(
            format!("{NAME} is not a valid bucket name"),
            "bucket names use lowercase letters, digits, dots and hyphens",
        ));
    }
    Ok(())
}

/// A [`Store`] in an S3-compatible bucket, with keys `jars/<sha256>.jar`,
/// `files/<sha256>` and `worlds/<sha256>.zip`.
pub struct BucketStore {
    bucket: Box<Bucket>,
    config: BucketConfig,
}

impl BucketStore {
    /// Prepares the client; nothing is sent yet.
    pub fn new(config: BucketConfig) -> Result<Self, SourceError> {
        let region = Region::Custom {
            region: config.region.clone(),
            endpoint: config.endpoint.clone(),
        };
        let credentials = Credentials::new(
            Some(&config.access_key),
            Some(&config.secret_key),
            None,
            None,
            None,
        )
        .map_err(|_| SourceError::new("cannot use the bucket keys"))?;
        let mut bucket = Bucket::new(&config.bucket, region, credentials)
            .map_err(|error| SourceError::new(format!("cannot set up the bucket: {error}")))?
            .with_path_style();
        bucket.set_request_timeout(Some(TIMEOUT));
        Ok(Self { bucket, config })
    }

    /// Turns a failure into what to check, without the keys.
    fn explain(&self, action: &str, error: &S3Error) -> SourceError {
        let bucket = &self.config.bucket;
        let error = match error {
            S3Error::HttpFailWithBody(status, body) => {
                let code = tag(body, "Code").unwrap_or_default();
                let hint = match (*status, code) {
                    (_, "AuthorizationHeaderMalformed" | "InvalidRegion") => {
                        format!("set {REGION} to the region of the bucket")
                    }
                    (401, _) | (_, "InvalidAccessKeyId" | "SignatureDoesNotMatch") => format!(
                        "check that {ACCESS_KEY} and {SECRET_KEY} come from the same token and that {ENDPOINT} is the endpoint shown with it"
                    ),
                    (403, _) => format!(
                        "check that the token is allowed on bucket {bucket}, with write permission to upload and delete"
                    ),
                    (404, _) => format!("check {NAME} and {ENDPOINT}: there is no bucket {bucket}"),
                    _ => format!("check the settings of bucket {bucket}"),
                };
                let code = if code.is_empty() {
                    String::new()
                } else {
                    format!(" {code}")
                };
                SourceError::new(format!(
                    "cannot {action}: the bucket answered {status}{code}"
                ))
                .with_help(hint)
            }
            error => SourceError::new(format!("cannot {action}: {error}"))
                .with_help(format!("check {ENDPOINT} and the network of this machine")),
        };
        self.redact(error)
    }

    /// The key of an object, inside the prefix.
    fn key(&self, kind: Kind, sha256: &Sha256) -> String {
        self.prefixed(&kind.key(sha256))
    }

    fn prefixed(&self, key: &str) -> String {
        match &self.config.prefix {
            Some(prefix) => format!("{prefix}/{key}"),
            None => key.to_owned(),
        }
    }

    fn get(&self, kind: Kind, sha256: &Sha256) -> Result<Option<Vec<u8>>, SourceError> {
        let key = self.key(kind, sha256);
        match self.bucket.get_object(&key) {
            Ok(response) => Ok(Some(response.into_bytes().to_vec())),
            Err(S3Error::HttpFailWithBody(404, body)) if !body.contains("NoSuchBucket") => Ok(None),
            Err(error) => Err(self.explain(&format!("download {key}"), &error)),
        }
    }

    fn redact(&self, mut error: SourceError) -> SourceError {
        for key in [&self.config.access_key, &self.config.secret_key] {
            error.message = error.message.replace(key.as_str(), "[key]");
        }
        error
    }
}

/// The text of the first `<name>` element of an S3 error body.
fn tag<'a>(body: &'a str, name: &str) -> Option<&'a str> {
    let start = body.find(&format!("<{name}>"))? + name.len() + 2;
    let end = body[start..].find(&format!("</{name}>"))? + start;
    Some(&body[start..end])
}

impl Source for BucketStore {
    fn name(&self) -> &'static str {
        "the bucket"
    }

    fn fetch(&self, pin: &Pin) -> Result<Option<Vec<u8>>, SourceError> {
        self.get(Kind::Jar, &pin.sha256)
    }

    fn fetch_file(&self, sha256: &Sha256) -> Result<Option<Vec<u8>>, SourceError> {
        self.get(Kind::File, sha256)
    }

    fn fetch_world(&self, sha256: &Sha256) -> Result<Option<Vec<u8>>, SourceError> {
        self.get(Kind::World, sha256)
    }
}

impl Store for BucketStore {
    fn put(&self, kind: Kind, sha256: &Sha256, bytes: &[u8]) -> Result<(), StoreError> {
        let key = self.key(kind, sha256);
        self.bucket
            .put_object(&key, bytes)
            .map(drop)
            .map_err(|error| self.explain(&format!("upload {key}"), &error))
    }

    fn delete(&self, kind: Kind, sha256: &Sha256) -> Result<(), StoreError> {
        let key = self.key(kind, sha256);
        self.bucket
            .delete_object(&key)
            .map(drop)
            .map_err(|error| self.explain(&format!("delete {key}"), &error))
    }

    fn list(&self, kind: Kind) -> Result<Vec<Object>, StoreError> {
        let (folder, suffix) = kind.affixes();
        let prefix = self.prefixed(folder);
        let pages = self
            .bucket
            .list(prefix.clone(), None)
            .map_err(|error| self.explain("list the bucket", &error))?;
        Ok(pages
            .into_iter()
            .flat_map(|page| page.contents)
            .filter_map(|object| {
                let sha256: Sha256 = object
                    .key
                    .strip_prefix(&prefix)?
                    .strip_suffix(suffix)?
                    .parse()
                    .ok()?;
                // Keys mcnet would not write are not its objects.
                (self.key(kind, &sha256) == object.key).then(|| Object {
                    sha256,
                    size: object.size,
                    modified: parse_time(&object.last_modified),
                })
            })
            .collect())
    }
}

/// An S3 time such as `2026-01-31T12:34:56.000Z`, always in UTC.
fn parse_time(text: &str) -> Option<SystemTime> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let mut date = date.splitn(3, '-').map(|part| part.parse::<u64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let time = time.split_once('.').map_or(time, |(whole, _)| whole);
    let mut time = time.splitn(3, ':').map(|part| part.parse::<u64>().ok());
    let (hour, minute, second) = (time.next()??, time.next()??, time.next()??);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days since 1970-01-01, counting years from March so that the leap
    // day is the last one.
    let year = if month <= 2 { year - 1 } else { year };
    let month = (month + 9) % 12;
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 1;
    let days = days.checked_sub(719_468)?;
    Some(UNIX_EPOCH + Duration::from_secs(days * 86_400 + hour * 3600 + minute * 60 + second))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> Values {
        let mut values = Values::new();
        for (key, value) in pairs {
            values.insert(*key, *value);
        }
        values
    }

    fn full() -> Vec<(&'static str, &'static str)> {
        vec![
            (ENDPOINT, "https://account.example.com/"),
            (NAME, "my-jars"),
            (ACCESS_KEY, "fake-access"),
            (SECRET_KEY, "fake-secret"),
        ]
    }

    #[test]
    fn no_variables_mean_no_bucket() {
        assert!(BucketConfig::from_values(&values(&[])).unwrap().is_none());
        let blank = values(&[(ENDPOINT, " "), (REGION, "auto")]);
        assert!(BucketConfig::from_values(&blank).unwrap().is_none());
    }

    #[test]
    fn a_full_configuration_hides_its_keys() {
        let config = BucketConfig::from_values(&values(&full()))
            .unwrap()
            .unwrap();
        assert_eq!(config.endpoint, "https://account.example.com");
        assert_eq!(config.region, "auto");
        assert_eq!(config.prefix(), None);
        let mut pairs = full();
        pairs.push((PREFIX, "/nets/drimtim/"));
        let config = BucketConfig::from_values(&values(&pairs)).unwrap().unwrap();
        assert_eq!(config.prefix(), Some("nets/drimtim"));
        let debug = format!("{config:?}");
        assert!(!debug.contains("fake-"), "{debug}");
    }

    #[test]
    fn partial_or_wrong_settings_are_errors() {
        let error = BucketConfig::from_values(&values(&[(NAME, "my-jars")])).unwrap_err();
        assert!(error.to_string().contains(SECRET_KEY), "{error}");
        for (name, value) in [
            (ENDPOINT, "account.example.com"),
            (ENDPOINT, "https://account.example.com/my-jars"),
            (NAME, "My_Jars"),
            (PREFIX, "a/../b"),
            (PREFIX, "drim tim"),
        ] {
            let mut pairs = full();
            pairs.retain(|(key, _)| *key != name);
            pairs.push((name, value));
            assert!(
                BucketConfig::from_values(&values(&pairs)).is_err(),
                "{name}={value}"
            );
        }
    }

    #[test]
    fn s3_times() {
        let at = |text| {
            parse_time(text)
                .unwrap()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
        };
        assert_eq!(at("1970-01-01T00:00:00.000Z"), 0);
        assert_eq!(at("2000-03-01T00:00:00Z"), 951_868_800);
        assert_eq!(at("2026-12-17T13:45:30.500Z"), 1_797_515_130);
        assert!(parse_time("yesterday").is_none());
    }
}
