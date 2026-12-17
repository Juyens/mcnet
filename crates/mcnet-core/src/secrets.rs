//! Declared secrets in YAML, JSON and `.properties` files, and plaintext
//! secret detection.
//!
//! A declared secret is a key whose value is `${VARIABLE}` in Git; `mcnet
//! run` writes the real value while the server runs and puts the
//! placeholder back. Editing changes only the bytes of that one value, so
//! comments, order, other values and line endings stay as they were.
//!
//! Errors name files and keys, never values.

use std::collections::BTreeSet;

use yaml_edit::{Document, Mapping, YamlNode};

/// A declared secret that cannot be read or written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct SecretError(String);

/// The placeholder Git holds for a variable: `${NAME}`.
pub fn placeholder(variable: &str) -> String {
    format!("${{{variable}}}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Yaml,
    Json,
    Properties,
}

impl Format {
    fn of(file: &str) -> Option<Self> {
        let extension = file.rsplit_once('.')?.1.to_ascii_lowercase();
        match extension.as_str() {
            "yml" | "yaml" => Some(Format::Yaml),
            "json" => Some(Format::Json),
            "properties" => Some(Format::Properties),
            _ => None,
        }
    }
}

fn format_of(file: &str, key: &str) -> Result<Format, SecretError> {
    Format::of(file).ok_or_else(|| {
        SecretError(format!(
            "{file}: cannot read secret {key}, only YAML, JSON and .properties files"
        ))
    })
}

/// The value of `key` in `text`, the contents of `file`. `None` when the
/// key is not there. A dotted key is looked up one part at a time, also
/// trying parts joined by dots, since a key may itself hold a dot.
pub fn lookup(file: &str, text: &str, key: &str) -> Result<Option<String>, SecretError> {
    match format_of(file, key)? {
        Format::Properties => Ok(properties::pairs(text)
            .into_iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)),
        Format::Json => {
            let document: serde_json::Value = serde_json::from_str(text).map_err(|_| {
                SecretError(format!(
                    "{file}: cannot parse the file to read secret {key}"
                ))
            })?;
            match json_value_at(&document, key) {
                None => Ok(None),
                Some(serde_json::Value::String(value)) => Ok(Some(value.clone())),
                Some(_) => Err(not_text(file, key)),
            }
        }
        Format::Yaml => {
            let document = yaml_document(file, key, text)?;
            let Some(mapping) = document.as_mapping() else {
                return Ok(None);
            };
            match yaml_find(&mapping, key) {
                None => Ok(None),
                Some((_, _, YamlNode::Scalar(scalar))) => Ok(Some(scalar.as_string())),
                Some(_) => Err(not_text(file, key)),
            }
        }
    }
}

/// `text` with the value of `key` set to `value`. Only that value changes;
/// the result is read back to check it.
pub fn set(file: &str, text: &str, key: &str, value: &str) -> Result<String, SecretError> {
    match lookup(file, text, key)? {
        None => {
            return Err(SecretError(format!(
                "{file}: declared secret {key} is not in the file"
            )));
        }
        Some(old) if old == value => return Ok(text.to_owned()),
        Some(_) => {}
    }
    let updated = match format_of(file, key)? {
        Format::Properties => Some(properties::set(text, key, value)),
        Format::Json => json_set(text, key, value),
        Format::Yaml => {
            let document = yaml_document(file, key, text)?;
            document
                .as_mapping()
                .and_then(|mapping| yaml_find(&mapping, key))
                .map(|(parent, name, _)| {
                    parent.set(name.as_str(), value);
                    document.to_string()
                })
        }
    };
    match updated {
        Some(updated) if lookup(file, &updated, key)?.as_deref() == Some(value) => Ok(updated),
        _ => Err(SecretError(format!(
            "{file}: cannot safely replace secret {key}; use a plain text value"
        ))),
    }
}

fn not_text(file: &str, key: &str) -> SecretError {
    SecretError(format!("{file}: secret {key} must be a text value"))
}

// ---- YAML ----

fn yaml_document(file: &str, key: &str, text: &str) -> Result<Document, SecretError> {
    text.parse::<Document>().map_err(|_| {
        SecretError(format!(
            "{file}: cannot parse the file to read secret {key}"
        ))
    })
}

fn scalar_text(node: &YamlNode) -> Option<String> {
    node.as_scalar().map(yaml_edit::Scalar::as_string)
}

/// The mapping that holds `key`, the key's own name in it, and its value.
fn yaml_find(mapping: &Mapping, key: &str) -> Option<(Mapping, String, YamlNode)> {
    let mut nested = None;
    for (name, value) in mapping.iter() {
        let Some(name) = scalar_text(&name) else {
            continue;
        };
        if name == key {
            return Some((mapping.clone(), name, value));
        }
        if nested.is_none()
            && let Some(rest) = key.strip_prefix(&format!("{name}."))
            && let Some(child) = value.as_mapping()
        {
            nested = yaml_find(child, rest);
        }
    }
    nested
}

/// Calls `check` with the dotted key and the text of every scalar.
fn yaml_walk(node: &YamlNode, prefix: &str, check: &mut dyn FnMut(&str, &str)) {
    match node {
        YamlNode::Mapping(mapping) => {
            for (name, value) in mapping.iter() {
                let Some(name) = scalar_text(&name) else {
                    continue;
                };
                let full = join(prefix, &name);
                if let Some(text) = scalar_text(&value) {
                    check(&full, &text);
                } else {
                    yaml_walk(&value, &full, check);
                }
            }
        }
        YamlNode::Sequence(sequence) => {
            for (index, value) in sequence.into_iter().enumerate() {
                let full = format!("{prefix}[{index}]");
                if let Some(text) = scalar_text(&value) {
                    check(&full, &text);
                } else {
                    yaml_walk(&value, &full, check);
                }
            }
        }
        _ => {}
    }
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}.{name}")
    }
}

// ---- JSON ----

fn json_value_at<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    let object = node.as_object()?;
    if let Some(value) = object.get(key) {
        return Some(value);
    }
    let mut at = 0;
    while let Some(dot) = key[at..].find('.') {
        let end = at + dot;
        if let Some(child) = object.get(&key[..end])
            && let Some(found) = json_value_at(child, &key[end + 1..])
        {
            return Some(found);
        }
        at = end + 1;
    }
    None
}

fn json_walk(node: &serde_json::Value, prefix: &str, check: &mut dyn FnMut(&str, &str)) {
    match node {
        serde_json::Value::Object(object) => {
            for (name, value) in object {
                let full = join(prefix, name);
                match value {
                    serde_json::Value::String(text) => check(&full, text),
                    other => json_walk(other, &full, check),
                }
            }
        }
        serde_json::Value::Array(items) => {
            for (index, value) in items.iter().enumerate() {
                let full = format!("{prefix}[{index}]");
                match value {
                    serde_json::Value::String(text) => check(&full, text),
                    other => json_walk(other, &full, check),
                }
            }
        }
        _ => {}
    }
}

/// Replaces the value of `key` in the bytes, keeping every other byte.
fn json_set(text: &str, key: &str, value: &str) -> Option<String> {
    let (start, end) = json::value_span(text, 0, key)?;
    let quoted = serde_json::to_string(value).ok()?;
    Some(format!("{}{quoted}{}", &text[..start], &text[end..]))
}

/// A minimal scanner that finds where a member's value sits in JSON text.
mod json {
    /// The byte range of the value of `key` in the object that starts at
    /// `at` (after white space). An exact member name wins over a dotted
    /// path into a nested object.
    pub fn value_span(text: &str, at: usize, key: &str) -> Option<(usize, usize)> {
        let bytes = text.as_bytes();
        let mut at = skip_space(bytes, at);
        if bytes.get(at) != Some(&b'{') {
            return None;
        }
        at += 1;
        let mut nested = None;
        loop {
            at = skip_space(bytes, at);
            match bytes.get(at)? {
                b'}' => return nested,
                b',' => {
                    at += 1;
                    continue;
                }
                b'"' => {}
                _ => return None,
            }
            let name_end = skip_string(bytes, at)?;
            let name: String = serde_json::from_str(&text[at..name_end]).ok()?;
            at = skip_space(bytes, name_end);
            if bytes.get(at) != Some(&b':') {
                return None;
            }
            let start = skip_space(bytes, at + 1);
            let end = skip_value(bytes, start)?;
            if name == key {
                return Some((start, end));
            }
            if nested.is_none()
                && let Some(rest) = key.strip_prefix(&format!("{name}."))
            {
                nested = value_span(text, start, rest);
            }
            at = end;
        }
    }

    fn skip_space(bytes: &[u8], mut at: usize) -> usize {
        while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        at
    }

    /// The end of the string that starts at `at`, after its closing quote.
    fn skip_string(bytes: &[u8], mut at: usize) -> Option<usize> {
        at += 1;
        loop {
            match bytes.get(at)? {
                b'\\' => at += 2,
                b'"' => return Some(at + 1),
                _ => at += 1,
            }
        }
    }

    fn skip_value(bytes: &[u8], at: usize) -> Option<usize> {
        match bytes.get(at)? {
            b'"' => skip_string(bytes, at),
            b'{' | b'[' => {
                let mut depth = 0_usize;
                let mut at = at;
                loop {
                    match bytes.get(at)? {
                        b'"' => {
                            at = skip_string(bytes, at)?;
                            continue;
                        }
                        b'{' | b'[' => depth += 1,
                        b'}' | b']' => {
                            depth -= 1;
                            if depth == 0 {
                                return Some(at + 1);
                            }
                        }
                        _ => {}
                    }
                    at += 1;
                }
            }
            _ => {
                let mut at = at;
                while bytes
                    .get(at)
                    .is_some_and(|b| !matches!(b, b',' | b'}' | b']') && !b.is_ascii_whitespace())
                {
                    at += 1;
                }
                Some(at)
            }
        }
    }
}

// ---- .properties ----

/// `.properties` files as `java.util.Properties` reads and writes them.
mod properties {
    use std::fmt::Write;

    /// The key and unescaped value of every line, in order. A key written
    /// twice appears twice; Java keeps the last.
    pub fn pairs(text: &str) -> Vec<(String, String)> {
        text.split('\n').filter_map(line).collect()
    }

    /// The key and value of one line; `None` for blank and comment lines.
    fn line(line: &str) -> Option<(String, String)> {
        let line = line
            .trim_end_matches('\r')
            .trim_start_matches([' ', '\t', '\x0c']);
        if line.is_empty() || line.starts_with(['#', '!']) {
            return None;
        }
        let (key, rest) = cut(line);
        Some((unescape(key), unescape(rest)))
    }

    /// Splits a line at its first unescaped `=`, `:` or white space.
    fn cut(line: &str) -> (&str, &str) {
        let bytes = line.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            match bytes[at] {
                b'\\' => at += 2,
                b'=' | b':' | b' ' | b'\t' | b'\x0c' => {
                    let key = &line[..at];
                    let mut rest = line[at..].trim_start_matches([' ', '\t', '\x0c']);
                    if let Some(after) = rest.strip_prefix(['=', ':']) {
                        rest = after.trim_start_matches([' ', '\t', '\x0c']);
                    }
                    return (key, rest);
                }
                _ => at += 1,
            }
        }
        (line, "")
    }

    /// Sets every line of `key` to `value`, keeping each line's key part
    /// and its line ending.
    pub fn set(text: &str, key: &str, value: &str) -> String {
        text.split('\n')
            .map(|raw| {
                let Some((name, _)) = line(raw) else {
                    return raw.to_owned();
                };
                if name != key {
                    return raw.to_owned();
                }
                let (body, cr) = match raw.strip_suffix('\r') {
                    Some(body) => (body, "\r"),
                    None => (raw, ""),
                };
                let trimmed = body.trim_start_matches([' ', '\t', '\x0c']);
                let (_, rest) = cut(trimmed);
                let mut prefix = body[..body.len() - rest.len()].to_owned();
                // A line that is only a key gains a separator.
                if rest.is_empty() && !prefix.trim_end().ends_with(['=', ':']) {
                    prefix = format!("{}=", prefix.trim_end());
                }
                format!("{prefix}{}{cr}", escape(value))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Escapes a value as `java.util.Properties` writes it, so the server
    /// rewriting the file does not change it.
    fn escape(value: &str) -> String {
        let mut out = String::new();
        for (index, c) in value.chars().enumerate() {
            match c {
                '#' | '!' | '=' | ':' => {
                    out.push('\\');
                    out.push(c);
                }
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                ' ' if index == 0 => out.push_str("\\ "),
                c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                    let mut units = [0_u16; 2];
                    for unit in c.encode_utf16(&mut units) {
                        let _ = write!(out, "\\u{unit:04x}");
                    }
                }
                c => out.push(c),
            }
        }
        out
    }

    fn unescape(text: &str) -> String {
        if !text.contains('\\') {
            return text.to_owned();
        }
        let mut units: Vec<u16> = Vec::new();
        let mut out = String::new();
        let flush = |units: &mut Vec<u16>, out: &mut String| {
            out.push_str(&String::from_utf16_lossy(units));
            units.clear();
        };
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '\\' {
                flush(&mut units, &mut out);
                out.push(c);
                continue;
            }
            match chars.next() {
                None => {
                    flush(&mut units, &mut out);
                    out.push('\\');
                }
                Some('u') => {
                    let hex: String = chars.clone().take(4).collect();
                    if let (4, Ok(unit)) = (hex.len(), u16::from_str_radix(&hex, 16)) {
                        for _ in 0..4 {
                            chars.next();
                        }
                        units.push(unit);
                    } else {
                        flush(&mut units, &mut out);
                        out.push('u');
                    }
                }
                Some(other) => {
                    flush(&mut units, &mut out);
                    out.push(match other {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        'f' => '\x0c',
                        other => other,
                    });
                }
            }
        }
        flush(&mut units, &mut out);
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn escapes_round_trip() {
            for value in [
                "p@ss: w0rd #1",
                " lead",
                "a\\b",
                "ñandú 🙂",
                "x=y!",
                "tab\there",
            ] {
                assert_eq!(unescape(&escape(value)), value, "{value}");
            }
            assert_eq!(escape("ñ"), "\\u00f1");
            assert_eq!(escape("🙂"), "\\ud83d\\ude42");
        }
    }
}

// ---- detection ----

/// Key endings that name a secret.
const SECRET_ENDINGS: [&str; 10] = [
    "password",
    "passwd",
    "secret",
    "token",
    "apikey",
    "api-key",
    "api_key",
    "privatekey",
    "private-key",
    "private_key",
];

/// The credential words of a key that holds nothing but a credential.
const PLAIN_WORDS: [&str; 11] = [
    "password",
    "passwd",
    "pass",
    "secret",
    "token",
    "apikey",
    "api-key",
    "api_key",
    "privatekey",
    "private-key",
    "private_key",
];

/// What may come before a credential word in such a key, as in
/// `db-password` or `rcon.password`.
const PLAIN_PREFIXES: [&str; 29] = [
    "db",
    "database",
    "sql",
    "mysql",
    "mariadb",
    "postgres",
    "postgresql",
    "mongo",
    "mongodb",
    "redis",
    "rcon",
    "smtp",
    "mail",
    "bot",
    "api",
    "auth",
    "client",
    "server",
    "access",
    "admin",
    "user",
    "account",
    "discord",
    "webhook",
    "proxy",
    "forwarding",
    "velocity",
    "bungee",
    "secret",
];

/// Values that are defaults or examples, not secrets.
const NOT_SECRET: [&str; 23] = [
    "",
    "true",
    "false",
    "yes",
    "no",
    "none",
    "null",
    "~",
    "changeme",
    "change-me",
    "password",
    "secret",
    "token",
    "guest",
    "admin",
    "root",
    "minecraft",
    "default",
    "example",
    "pass",
    "passwd",
    "apikey",
    "api-key",
];

/// Folders and file names of translations, whose values are messages
/// such as "Wrong password!".
const LANGUAGE_FOLDERS: [&str; 9] = [
    "lang",
    "langs",
    "language",
    "languages",
    "locale",
    "locales",
    "messages",
    "translations",
    "i18n",
];
const LANGUAGE_FILES: [&str; 4] = ["messages", "lang", "locale", "translation"];

/// The keys of `text`, the contents of `file`, that seem to hold a secret
/// in plain text, sorted. Values in `known` (the real values of declared
/// secrets) count wherever they appear, translations included; otherwise
/// translation files give none.
pub fn scan(file: &str, text: &str, known: &BTreeSet<String>) -> Vec<String> {
    let translation = is_language_file(file);
    if translation && known.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut check = |key: &str, value: &str| {
        let last = key.rsplit('.').next().unwrap_or(key).to_ascii_lowercase();
        let named = SECRET_ENDINGS.iter().any(|ending| last.ends_with(ending));
        if known.contains(value)
            || (!translation && named && looks_secret(value, is_plain_key(&last)))
        {
            found.push(key.to_owned());
        }
    };
    match Format::of(file) {
        Some(Format::Yaml) => {
            if let Ok(document) = text.parse::<Document>()
                && let Some(mapping) = document.as_mapping()
            {
                yaml_walk(&YamlNode::Mapping(mapping), "", &mut check);
            }
        }
        Some(Format::Json) => {
            if let Ok(document) = serde_json::from_str::<serde_json::Value>(text) {
                json_walk(&document, "", &mut check);
            }
        }
        Some(Format::Properties) => {
            for (key, value) in properties::pairs(text) {
                check(&key, &value);
            }
        }
        None => {}
    }
    found.sort();
    found.dedup();
    found
}

/// Whether the last part of a key holds only a credential, such as
/// `password` or `db-password`, unlike `wrong-password`, whose value is a
/// message.
fn is_plain_key(last: &str) -> bool {
    PLAIN_WORDS.iter().any(|word| {
        let Some(before) = last.strip_suffix(word) else {
            return false;
        };
        let before = before.strip_suffix(['-', '_', '.']).unwrap_or(before);
        before.is_empty() || PLAIN_PREFIXES.contains(&before)
    })
}

/// Rejects defaults, placeholders, numbers and messages. A value with a
/// space counts only under a key that holds nothing but a credential, and
/// not when it reads like a message.
fn looks_secret(value: &str, plain: bool) -> bool {
    let lower = value.to_lowercase();
    if NOT_SECRET.contains(&lower.as_str()) || value.chars().count() < 4 {
        return false;
    }
    if value.contains([' ', '\t'])
        && (!plain || has_color_codes(value) || value.ends_with(['.', '!', '?']))
    {
        return false;
    }
    if value.contains("${") || value.contains(['<', '>']) || lower.contains("your") {
        return false;
    }
    value.parse::<f64>().is_err()
}

/// Minecraft colour codes (`&a`, `§l`) or `MiniMessage` tags (`<red>`).
fn has_color_codes(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    chars.windows(2).any(|pair| {
        matches!(pair[0], '&' | '§')
            && matches!(pair[1].to_ascii_lowercase(), '0'..='9' | 'a'..='f' | 'k'..='o' | 'r' | 'x')
    }) || chars.windows(2).any(|pair| {
        pair[0] == '<' && (pair[1].is_ascii_lowercase() || matches!(pair[1], '_' | '#' | '/'))
    })
}

fn is_language_file(file: &str) -> bool {
    let lower = file.to_lowercase();
    let mut parts: Vec<&str> = lower.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    parts.iter().any(|part| LANGUAGE_FOLDERS.contains(part))
        || LANGUAGE_FILES.iter().any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> BTreeSet<String> {
        BTreeSet::new()
    }

    #[test]
    fn lookup_reads_the_three_formats() {
        let yaml = "proxies:\n  velocity:\n    secret: abc123xyz\ndb.password: '12345'\n";
        assert_eq!(
            lookup("a.yml", yaml, "proxies.velocity.secret")
                .unwrap()
                .as_deref(),
            Some("abc123xyz")
        );
        assert_eq!(
            lookup("a.yml", yaml, "db.password").unwrap().as_deref(),
            Some("12345")
        );
        assert_eq!(lookup("a.yml", yaml, "missing").unwrap(), None);
        let error = lookup("a.yml", yaml, "proxies").unwrap_err();
        assert_eq!(
            error.to_string(),
            "a.yml: secret proxies must be a text value"
        );

        let json = r#"{ "data": { "password": "x", "n": 1 }, "a.b": "c" }"#;
        assert_eq!(
            lookup("a.json", json, "data.password").unwrap().as_deref(),
            Some("x")
        );
        assert_eq!(lookup("a.json", json, "a.b").unwrap().as_deref(), Some("c"));
        assert!(lookup("a.json", json, "data.n").is_err());

        let props = "# comment\nrcon.password=one\nrcon.password = two\nmotd:hi\n";
        assert_eq!(
            lookup("server.properties", props, "rcon.password")
                .unwrap()
                .as_deref(),
            Some("two")
        );
        assert_eq!(
            lookup("server.properties", props, "motd")
                .unwrap()
                .as_deref(),
            Some("hi")
        );
    }

    #[test]
    fn yaml_set_changes_only_that_value() {
        let text = "# settings\r\nproxies:\r\n  velocity:\r\n    enabled: true # keep\r\n    secret: '${VELOCITY_SECRET}' # the secret\r\n    other: '${VELOCITY_SECRET}'\r\n";
        let filled = set("c.yml", text, "proxies.velocity.secret", "p@ss: w0rd #1").unwrap();
        assert_eq!(
            lookup("c.yml", &filled, "proxies.velocity.secret")
                .unwrap()
                .as_deref(),
            Some("p@ss: w0rd #1")
        );
        assert_eq!(
            lookup("c.yml", &filled, "proxies.velocity.other")
                .unwrap()
                .as_deref(),
            Some("${VELOCITY_SECRET}")
        );
        assert!(filled.contains("enabled: true # keep\r\n"));
        assert!(filled.contains("# the secret\r\n"));
        let restored = set(
            "c.yml",
            &filled,
            "proxies.velocity.secret",
            "${VELOCITY_SECRET}",
        )
        .unwrap();
        // The quotes around the placeholder go once, then the text is stable.
        let again = set(
            "c.yml",
            &set("c.yml", &restored, "proxies.velocity.secret", "x1x1").unwrap(),
            "proxies.velocity.secret",
            "${VELOCITY_SECRET}",
        )
        .unwrap();
        assert_eq!(again, restored);
        for value in ["12345", "true", "a'b\"c"] {
            let out = set("c.yml", text, "proxies.velocity.secret", value).unwrap();
            assert_eq!(
                lookup("c.yml", &out, "proxies.velocity.secret")
                    .unwrap()
                    .as_deref(),
                Some(value)
            );
        }
    }

    #[test]
    fn json_set_keeps_every_other_byte() {
        let text = "{\n  \"big\": 12345678901234567890,\n  \"data\": {\"password\" : \"${DB}\", \"list\": [1, {\"x\": \"}\"}]}\n}\n";
        let filled = set("a.json", text, "data.password", "a\"b\\c").unwrap();
        assert_eq!(filled, text.replace("\"${DB}\"", r#""a\"b\\c""#));
        assert_eq!(
            set("a.json", &filled, "data.password", "${DB}").unwrap(),
            text
        );
    }

    #[test]
    fn properties_set_keeps_the_line_shape() {
        let text = "a=1\r\n  rcon.password : ${RCON}\r\nrcon.password=${RCON}\r\nlonely\r\n";
        let filled = set("s.properties", text, "rcon.password", "p:w#1 ñ").unwrap();
        assert_eq!(
            filled,
            "a=1\r\n  rcon.password : p\\:w\\#1 \\u00f1\r\nrcon.password=p\\:w\\#1 \\u00f1\r\nlonely\r\n"
        );
        assert_eq!(
            set("s.properties", &filled, "rcon.password", "${RCON}").unwrap(),
            text
        );
        let filled = set("s.properties", "lonely\n", "lonely", "v").unwrap();
        assert_eq!(filled, "lonely=v\n");
    }

    #[test]
    fn set_refuses_a_missing_key() {
        let error = set("s.properties", "a=1\n", "b", "x").unwrap_err();
        assert_eq!(
            error.to_string(),
            "s.properties: declared secret b is not in the file"
        );
        let error = set("a.yml", "a: [", "a", "x").unwrap_err();
        assert!(!error.to_string().contains('['));
    }

    #[test]
    fn scan_finds_credentials_not_messages() {
        let yaml = "storage:\n  password: hunter2x\n  user: steve\nmessages:\n  wrong-password: '&cWrong password!'\nbot-token: abcd efgh\ndb-password: correct horse battery\nexample:\n  password: changeme\n  token: ${TOKEN}\n  secret: 1234\n  api-key: <your key>\nlist:\n  - password\n";
        assert_eq!(
            scan("config.yml", yaml, &none()),
            ["bot-token", "db-password", "storage.password"]
        );
        let props = "rcon.password=s3cr3tpw\nmotd=A server\nwrong-password=Wrong password.\n";
        assert_eq!(scan("server.properties", props, &none()), ["rcon.password"]);
        let json = r#"{ "auth": { "token": "tok-123456" }, "items": [{ "apikey": "k-999999" }] }"#;
        assert_eq!(
            scan("a.json", json, &none()),
            ["auth.token", "items[0].apikey"]
        );
    }

    #[test]
    fn translations_only_match_known_values() {
        let text = "password: hunter2x\nhello: copied-value\n";
        assert_eq!(scan("lang/en.yml", text, &none()), Vec::<String>::new());
        assert_eq!(
            scan("plugins/X/messages_en.yml", text, &none()),
            Vec::<String>::new()
        );
        let known: BTreeSet<String> = ["copied-value".to_owned()].into();
        assert_eq!(scan("lang/en.yml", text, &known), ["hello"]);
        assert_eq!(scan("config.yml", text, &known), ["hello", "password"]);
    }

    #[test]
    fn plain_keys_and_colour_codes() {
        assert!(is_plain_key("password"));
        assert!(is_plain_key("db-password"));
        assert!(is_plain_key("rconpassword"));
        assert!(!is_plain_key("wrong-password"));
        assert!(has_color_codes("&aHi there"));
        assert!(has_color_codes("<red>Hi"));
        assert!(!has_color_codes("a & b"));
    }
}
