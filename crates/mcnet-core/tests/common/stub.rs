//! A local HTTP server that answers like an S3 bucket, enough for the
//! requests mcnet makes, serves fixed files under `/files/` and fixed
//! answers under `/v2/`, where the Modrinth API is.
// Each test binary uses its own part of it.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

pub const BUCKET: &str = "my-jars";
pub const ACCESS_KEY: &str = "fake-access";
pub const SECRET_KEY: &str = "fake-secret";
/// Jars in one page of a listing, small to test paging.
const PAGE: usize = 2;

#[derive(Default)]
pub struct State {
    /// Objects by key, such as `jars/<sha256>.jar`.
    pub objects: BTreeMap<String, Vec<u8>>,
    /// Files served under `/files/`.
    pub files: BTreeMap<String, Vec<u8>>,
    /// Answers by path without query, such as `/v2/tag/loader`.
    pub api: BTreeMap<String, Vec<u8>>,
    pub requests: Vec<String>,
    /// The `User-Agent` of every request.
    pub agents: Vec<String>,
}

pub struct Stub {
    pub url: String,
    pub state: Arc<Mutex<State>>,
}

impl Stub {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = Arc::clone(&shared);
                std::thread::spawn(move || serve(stream, &state));
            }
        });
        Self { url, state }
    }

    /// The `MCNET_BUCKET_*` variables that reach this stub.
    pub fn variables(&self) -> [(&'static str, String); 4] {
        [
            ("MCNET_BUCKET_ENDPOINT", self.url.clone()),
            ("MCNET_BUCKET_NAME", BUCKET.to_owned()),
            ("MCNET_BUCKET_ACCESS_KEY_ID", ACCESS_KEY.to_owned()),
            ("MCNET_BUCKET_SECRET_ACCESS_KEY", SECRET_KEY.to_owned()),
        ]
    }
}

fn serve(stream: TcpStream, state: &Mutex<State>) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return;
    };
    let (method, target) = (method.to_owned(), target.to_owned());
    let mut length = 0;
    let mut authorization = String::new();
    let mut agent = String::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().unwrap_or(0);
        } else if name.eq_ignore_ascii_case("authorization") {
            value.trim().clone_into(&mut authorization);
        } else if name.eq_ignore_ascii_case("user-agent") {
            value.trim().clone_into(&mut agent);
        }
    }
    let mut body = vec![0; length];
    if reader.read_exact(&mut body).is_err() {
        return;
    }
    state.lock().unwrap().agents.push(agent);
    let (status, response) = answer(&method, &target, &authorization, body, state);
    let mut stream = reader.into_inner();
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        response.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&response);
}

fn answer(
    method: &str,
    target: &str,
    authorization: &str,
    body: Vec<u8>,
    state: &Mutex<State>,
) -> (u16, Vec<u8>) {
    let mut state = state.lock().unwrap();
    state.requests.push(format!("{method} {target}"));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if let Some(name) = path.strip_prefix("/files/") {
        return match state.files.get(name) {
            Some(bytes) => (200, bytes.clone()),
            None => (404, b"no such file".to_vec()),
        };
    }
    if path.starts_with("/v2/") {
        return match state.api.get(path) {
            Some(json) => (200, json.clone()),
            None => (404, Vec::new()),
        };
    }
    if !authorization.contains(ACCESS_KEY) {
        return (403, error("InvalidAccessKeyId", authorization));
    }
    let Some(rest) = path.strip_prefix(&format!("/{BUCKET}")) else {
        return (404, error("NoSuchBucket", "there is no such bucket"));
    };
    let key = rest.trim_start_matches('/').to_owned();
    match method {
        "GET" if key.is_empty() => (200, listing(query, &state.objects)),
        "GET" => match state.objects.get(&key) {
            Some(bytes) => (200, bytes.clone()),
            None => (404, error("NoSuchKey", "no such object")),
        },
        "PUT" => {
            state.objects.insert(key, body);
            (200, Vec::new())
        }
        "DELETE" => {
            state.objects.remove(&key);
            (204, Vec::new())
        }
        _ => (405, error("MethodNotAllowed", "")),
    }
}

fn error(code: &str, message: &str) -> Vec<u8> {
    format!("<Error><Code>{code}</Code><Message>{message}</Message></Error>").into_bytes()
}

fn listing(query: &str, objects: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let after = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("continuation-token="))
        .map(|token| token.replace("%2F", "/"));
    let mut keys: Vec<_> = objects
        .iter()
        .filter(|(key, _)| after.as_ref().is_none_or(|after| *key > after))
        .collect();
    let truncated = keys.len() > PAGE;
    keys.truncate(PAGE);
    let mut xml = format!("<ListBucketResult><Name>{BUCKET}</Name><Prefix>jars/</Prefix>");
    for (key, bytes) in &keys {
        let _ = write!(
            xml,
            "<Contents><Key>{key}</Key><LastModified>2020-01-02T03:04:05.000Z</LastModified><Size>{}</Size></Contents>",
            bytes.len()
        );
    }
    let _ = write!(xml, "<IsTruncated>{truncated}</IsTruncated>");
    if truncated {
        let last = keys.last().map_or_default(|(key, _)| key.as_str());
        let _ = write!(xml, "<NextContinuationToken>{last}</NextContinuationToken>");
    }
    xml.push_str("</ListBucketResult>");
    xml.into_bytes()
}
