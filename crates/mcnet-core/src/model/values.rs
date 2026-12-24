//! Validated string types used by the formats.
//!
//! Each type is checked once, when it is built or deserialized, so code
//! that receives one does not check it again.

#[cfg(test)]
use std::str::FromStr;

use schemars::json_schema;

/// A value that does not have the form its type requires.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid {what} {value:?}: {reason}")]
pub struct InvalidValue {
    what: &'static str,
    value: String,
    reason: &'static str,
}

impl InvalidValue {
    pub(crate) fn new(what: &'static str, value: &str, reason: &'static str) -> Self {
        Self {
            what,
            value: value.to_owned(),
            reason,
        }
    }
}

/// The result of a check: `Ok(None)` keeps the value as given,
/// `Ok(Some(_))` replaces it with its normal form.
pub(crate) type Check = Result<Option<String>, &'static str>;

checked_string!(
    /// The name of a server: also the name of its folders under `servers/`
    /// and `manifests/`.
    ServerName,
    "server name",
    check_server_name,
    json_schema!({
        "description": "Server name: up to 32 lowercase letters, digits, - and _, starting with a letter or digit.",
        "type": "string",
        "pattern": "^[a-z0-9][a-z0-9_-]{0,31}$",
        "not": { "pattern": "^(con|prn|aux|nul|com[0-9]|lpt[0-9])$" }
    })
);

checked_string!(
    /// The name of a world in `world.rules.json`, for commands and for the
    /// folder of its backups.
    WorldName,
    "world name",
    check_server_name,
    json_schema!({
        "description": "World name: up to 32 lowercase letters, digits, - and _, starting with a letter or digit.",
        "type": "string",
        "pattern": "^[a-z0-9][a-z0-9_-]{0,31}$",
        "not": { "pattern": "^(con|prn|aux|nul|com[0-9]|lpt[0-9])$" }
    })
);

checked_string!(
    /// The name of a plugin: also the file name of its manifest,
    /// `manifests/<server>/plugins/<name>.json`.
    PluginName,
    "plugin name",
    check_plugin_name,
    json_schema!({
        "description": "Plugin name: letters, digits, _, - and dots, not starting or ending with a dot.",
        "type": "string",
        "pattern": "^[A-Za-z0-9_-]([A-Za-z0-9_.-]*[A-Za-z0-9_-])?$",
        "not": { "pattern": "^([cC][oO][nN]|[pP][rR][nN]|[aA][uU][xX]|[nN][uU][lL]|[cC][oO][mM][0-9]|[lL][pP][tT][0-9])(\\.|$)" }
    })
);

checked_string!(
    /// A path relative to a server's `files/` folder, with `/` separators.
    RelPath,
    "path",
    check_rel_path,
    json_schema!({
        "description": "Path relative to files/, with / separators.",
        "type": "string",
        "pattern": REL_PATH_PATTERN,
        "not": { "pattern": DOT_SEGMENT_PATTERN }
    })
);

checked_string!(
    /// The path of a plugin jar relative to `files/`. The folder is the
    /// jar's kind: `plugins/` for now.
    JarPath,
    "plugin path",
    check_jar_path,
    json_schema!({
        "description": "Path of the plugin jar relative to files/. The folder is the jar's kind.",
        "type": "string",
        "pattern": "^plugins/[^/\\\\:\\u0000-\\u001f]+\\.[jJ][aA][rR]$",
        "not": { "pattern": DOT_SEGMENT_PATTERN }
    })
);

checked_string!(
    /// A file that declares secrets: YAML, JSON or `.properties`, relative
    /// to `files/`.
    SecretFile,
    "secret file",
    check_secret_file,
    json_schema!({
        "description": "YAML, JSON or .properties file relative to files/, with / separators.",
        "type": "string",
        "allOf": [
            { "pattern": REL_PATH_PATTERN },
            { "pattern": "\\.([yY][aA]?[mM][lL]|[jJ][sS][oO][nN]|[pP][rR][oO][pP][eE][rR][tT][iI][eE][sS])$" }
        ],
        "not": { "pattern": "(^|/)(\\.\\.?|\\.[eE][nN][vV]|\\.[gG][iI][tT])(/|$)" }
    })
);

checked_string!(
    /// The name of an environment variable that holds a secret value.
    EnvVar,
    "variable name",
    check_env_var,
    json_schema!({
        "description": "Uppercase variable name. MCNET_ is reserved for mcnet's own settings.",
        "type": "string",
        "pattern": "^[A-Z][A-Z0-9_]*$",
        "not": { "pattern": "^MCNET_" }
    })
);

checked_string!(
    /// The key of a secret inside its file, such as `rcon.password`.
    SecretKey,
    "secret key",
    check_secret_key,
    json_schema!({
        "description": "Key of the secret inside its file.",
        "type": "string",
        "pattern": "\\S"
    })
);

checked_string!(
    /// A SHA-256 hash, 64 hex digits, kept in lowercase.
    Sha256,
    "sha256",
    check_sha256,
    json_schema!({
        "type": "string",
        "pattern": "^[a-fA-F0-9]{64}$"
    })
);

checked_string!(
    /// The public `http` or `https` origin of a jar.
    Url,
    "url",
    check_url,
    json_schema!({
        "description": "Public origin of the jar.",
        "type": "string",
        "pattern": "^https?://[^\\s]+$"
    })
);

checked_string!(
    /// Free text for people, never empty. mcnet does not interpret it.
    Text,
    "text",
    check_text,
    json_schema!({
        "type": "string",
        "minLength": 1
    })
);

const REL_PATH_PATTERN: &str = "^[^/\\\\:\\u0000-\\u001f]+(/[^/\\\\:\\u0000-\\u001f]+)*$";
const DOT_SEGMENT_PATTERN: &str = "(^|/)\\.\\.?(/|$)";

/// Names Windows keeps for devices: a file or folder cannot use them.
fn is_device_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let bytes = name.as_bytes();
    matches!(name.as_str(), "con" | "prn" | "aux" | "nul")
        || (bytes.len() == 4
            && (name.starts_with("com") || name.starts_with("lpt"))
            && bytes[3].is_ascii_digit())
}

fn check_server_name(name: &str) -> Check {
    let valid = matches!(name.len(), 1..=32)
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !valid {
        return Err(
            "use up to 32 lowercase letters, digits, - and _, starting with a letter or digit",
        );
    }
    if is_device_name(name) {
        return Err("Windows reserves it for a device, so its folder cannot exist there");
    }
    Ok(None)
}

fn check_plugin_name(name: &str) -> Check {
    let valid = !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if !valid {
        return Err("use letters, digits, _, - and dots, not starting or ending with a dot");
    }
    let stem = name.split('.').next().unwrap_or(name);
    if is_device_name(stem) {
        return Err("Windows reserves it for a device, so its manifest cannot exist there");
    }
    Ok(None)
}

pub(crate) fn check_rel_path(path: &str) -> Check {
    if path.is_empty() {
        return Err("the path is empty");
    }
    if path
        .chars()
        .any(|c| c == '\\' || c == ':' || c.is_control())
    {
        return Err("use / as the separator, without : or control characters");
    }
    if path.starts_with('/') {
        return Err("use a path relative to files/");
    }
    if path.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err("use a path without empty, . or .. parts");
    }
    Ok(None)
}

fn check_jar_path(path: &str) -> Check {
    check_rel_path(path)?;
    let valid = path.strip_prefix("plugins/").is_some_and(|file| {
        !file.contains('/')
            && file.len() > ".jar".len()
            && file
                .get(file.len() - ".jar".len()..)
                .is_some_and(|ext| ext.eq_ignore_ascii_case(".jar"))
    });
    if valid {
        Ok(None)
    } else {
        Err("use plugins/<file>.jar")
    }
}

fn check_secret_file(path: &str) -> Check {
    check_rel_path(path)?;
    if path
        .split('/')
        .any(|part| part.eq_ignore_ascii_case(".env") || part.eq_ignore_ascii_case(".git"))
    {
        return Err("the path cannot be inside .git or be a .env file");
    }
    let extension = path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    match extension.as_deref() {
        Some("yaml" | "yml" | "json" | "properties") => Ok(None),
        _ => Err("secrets can only be declared in YAML, JSON or .properties files"),
    }
}

fn check_env_var(name: &str) -> Check {
    let valid = name.starts_with(|c: char| c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    if !valid {
        return Err("use uppercase letters, digits and _, starting with a letter");
    }
    if name.starts_with("MCNET_") {
        return Err("MCNET_ variables are mcnet's own settings and never reach server files");
    }
    Ok(None)
}

fn check_secret_key(key: &str) -> Check {
    if key.trim().is_empty() {
        Err("the key is empty")
    } else {
        Ok(None)
    }
}

fn check_sha256(hash: &str) -> Check {
    if hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(Some(hash.to_ascii_lowercase()))
    } else {
        Err("use 64 hexadecimal digits")
    }
}

fn check_url(url: &str) -> Check {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    match rest {
        Some(rest) if !rest.is_empty() && !url.chars().any(char::is_whitespace) => Ok(None),
        _ => Err("use an http or https address without spaces"),
    }
}

fn check_text(text: &str) -> Check {
    if text.is_empty() {
        Err("the text is empty")
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid<T: FromStr>(values: &[&str]) {
        for value in values {
            assert!(value.parse::<T>().is_ok(), "{value:?} should be valid");
        }
    }

    fn invalid<T: FromStr>(values: &[&str]) {
        for value in values {
            assert!(value.parse::<T>().is_err(), "{value:?} should be invalid");
        }
    }

    #[test]
    fn server_names() {
        valid::<ServerName>(&["survival", "hub-1", "0lobby", "a_b", &"a".repeat(32)]);
        invalid::<ServerName>(&[
            "",
            "Survival",
            "-hub",
            "_hub",
            "hub.1",
            "hub 1",
            &"a".repeat(33),
            "con",
            "nul",
            "com1",
            "lpt9",
        ]);
        valid::<ServerName>(&["com", "console", "com10"]);
    }

    #[test]
    fn plugin_names() {
        valid::<PluginName>(&[
            "LuckPerms",
            "InteractiveChat-PacketEvents",
            "tab",
            "my_plugin.v2",
            "a",
        ]);
        invalid::<PluginName>(&[
            "",
            ".",
            "..",
            ".hidden",
            "trailing.",
            "with space",
            "a/b",
            "a\\b",
            "CON",
            "nul.json",
            "Aux",
        ]);
    }

    #[test]
    fn rel_paths() {
        valid::<RelPath>(&["server.properties", "config/paper-global.yml", "a/b c/d"]);
        invalid::<RelPath>(&[
            "", "/abs", "a//b", "a/", "./a", "a/../b", "..", "a\\b", "C:/x", "a\nb", "a\0b",
        ]);
    }

    #[test]
    fn jar_paths() {
        valid::<JarPath>(&[
            "plugins/LuckPerms.jar",
            "plugins/TAB v6.2.1.jar",
            "plugins/X.JAR",
        ]);
        invalid::<JarPath>(&[
            "LuckPerms.jar",
            "plugins/.jar",
            "plugins/a/b.jar",
            "plugins/a.zip",
            "mods/a.jar",
            "plugins/../a.jar",
        ]);
    }

    #[test]
    fn secret_files() {
        valid::<SecretFile>(&[
            "server.properties",
            "plugins/LuckPerms/config.yml",
            "config/a.yaml",
            "x.JSON",
        ]);
        invalid::<SecretFile>(&[
            "file.txt",
            "../x.yml",
            "C:/x.yml",
            "a\\b.json",
            ".env",
            ".git/config.yml",
            "yml",
        ]);
    }

    #[test]
    fn env_vars() {
        valid::<EnvVar>(&["SURVIVAL_RCON_PASSWORD", "A", "A1_B"]);
        invalid::<EnvVar>(&["", "lower", "1A", "_A", "A-B", "MCNET_BUCKET_NAME"]);
    }

    #[test]
    fn sha256_is_lowercased() {
        let upper = "A".repeat(64);
        assert_eq!(upper.parse::<Sha256>().unwrap().as_str(), "a".repeat(64));
        invalid::<Sha256>(&["", "abc", &"g".repeat(64), &"a".repeat(65)]);
    }

    #[test]
    fn urls_and_text() {
        valid::<Url>(&[
            "https://cdn.modrinth.com/data/x.jar",
            "http://example.com/a",
        ]);
        invalid::<Url>(&[
            "",
            "https://",
            "ftp://x",
            "https://a b",
            "cdn.modrinth.com/x",
        ]);
        valid::<Text>(&["26.3", " "]);
        invalid::<Text>(&[""]);
        invalid::<SecretKey>(&["", "  "]);
    }

    #[test]
    fn error_names_the_value_and_the_reason() {
        let error = "Hub".parse::<ServerName>().unwrap_err();
        assert_eq!(
            error.to_string(),
            "invalid server name \"Hub\": use up to 32 lowercase letters, digits, - and _, starting with a letter or digit"
        );
    }
}
