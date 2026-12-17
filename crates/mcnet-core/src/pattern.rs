//! Rule patterns: `*`, `?` and `**`, ported from the Go version of mcnet.
//!
//! A pattern is a path relative to a server's `files/` folder, with `/`
//! separators. In a pattern, `*` matches any run of characters inside one
//! folder or file name and `?` matches one character inside it. A whole
//! `**` part matches any number of folders, none included, but a trailing
//! `**` needs at least one more part: `plugins/A/**` matches what is inside
//! `plugins/A`, not `plugins/A` itself.
//!
//! `[`, `]` and `\` are invalid in a pattern, so the rules and the
//! generated `.gitignore`, where they have a special meaning, always agree.

use crate::model::Check;

checked_string!(
    /// A validated rule pattern.
    Pattern,
    "rule path",
    check_pattern,
    schemars::json_schema!({
        "description": "Path relative to files/, with / separators. * and ? match inside one name; a whole ** part matches any number of folders.",
        "type": "string",
        "pattern": "^[^/\\\\:\\[\\]\\u0000-\\u001f]+(/[^/\\\\:\\[\\]\\u0000-\\u001f]+)*$",
        "not": { "pattern": "(^|/)\\.\\.?(/|$)" }
    })
);

impl Pattern {
    /// Whether `path`, relative to `files/` with `/` separators, matches.
    pub fn matches(&self, path: &str) -> bool {
        let pattern: Vec<&str> = self.0.split('/').collect();
        let path: Vec<&str> = path.split('/').collect();
        match_parts(&pattern, &path)
    }
}

fn check_pattern(pattern: &str) -> Check {
    if pattern.contains(['[', ']']) {
        return Err("[ and ] are not supported, use * or ? instead");
    }
    crate::model::check_rel_path(pattern)
}

fn match_parts(mut pattern: &[&str], mut path: &[&str]) -> bool {
    while let Some((&first, rest)) = pattern.split_first() {
        if first == "**" {
            if rest.is_empty() {
                return !path.is_empty();
            }
            return (0..=path.len()).any(|skip| match_parts(rest, &path[skip..]));
        }
        let Some((&name, path_rest)) = path.split_first() else {
            return false;
        };
        if !match_name(first, name) {
            return false;
        }
        pattern = rest;
        path = path_rest;
    }
    path.is_empty()
}

/// Matches one name against one part of a pattern, where `*` matches any
/// run of characters and `?` matches one character.
fn match_name(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    let (mut p, mut n) = (0, 0);
    // The position after the last `*` and the name position it resumes from.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                p += 1;
                star = Some((p, n));
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((after_star, from)) => {
                    p = after_star;
                    n = from + 1;
                    star = Some((after_star, from + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(pattern: &str, path: &str) -> bool {
        pattern.parse::<Pattern>().unwrap().matches(path)
    }

    /// The cases of `TestMatch` in the Go version.
    #[test]
    fn go_match_cases() {
        let cases = [
            ("plugins/A/config.yml", "plugins/A/config.yml", true),
            ("plugins/A/config.yml", "plugins/A/other.yml", false),
            ("plugins/A/*.yml", "plugins/A/config.yml", true),
            ("plugins/A/*.yml", "plugins/A/lang/en.yml", false),
            ("plugins/A/**", "plugins/A/lang/en.yml", true),
            ("plugins/A/**", "plugins/A", false),
            ("plugins/A/**/*.db", "plugins/A/data.db", true),
            ("plugins/A/**/*.db", "plugins/A/x/y/data.db", true),
            ("plugins/A/**/*.db", "plugins/A/x/y/data.db.bak", false),
            ("plugins/A/userdata/**", "plugins/A/userdata/1234.yml", true),
            ("plugins/A/**", "plugins/B/config.yml", false),
        ];
        for (pattern, path, want) in cases {
            assert_eq!(matches(pattern, path), want, "{pattern} against {path}");
        }
    }

    #[test]
    fn star_and_question_mark_stay_inside_one_name() {
        let cases = [
            ("*", "server.properties", true),
            ("*", "config/paper.yml", false),
            ("*.yml", ".yml", true),
            ("world*", "world", true),
            ("world*", "world_nether", true),
            ("*a*b*", "xaybz", true),
            ("*a*b*", "xbya", false),
            ("a*b*c", "abbbc", true),
            ("a*b*c", "abcb", false),
            ("messages*.properties", "messages_es.properties", true),
            ("?.yml", "a.yml", true),
            ("?.yml", "ab.yml", false),
            ("?.yml", ".yml", false),
            ("??", "ñé", true),
            ("a**b", "axxb", true),
            ("a**b", "a/b", false),
            ("plugins/*", "plugins/A/b", false),
        ];
        for (pattern, path, want) in cases {
            assert_eq!(matches(pattern, path), want, "{pattern} against {path}");
        }
    }

    #[test]
    fn double_star_matches_any_number_of_folders() {
        let cases = [
            ("**", "a", true),
            ("**", "a/b/c", true),
            ("**/session.lock", "session.lock", true),
            ("**/session.lock", "world/session.lock", true),
            ("**/session.lock", "world/a/session.lock", true),
            ("world*/**/paper-world.yml", "world/paper-world.yml", true),
            (
                "world*/**/paper-world.yml",
                "world_nether/DIM-1/paper-world.yml",
                true,
            ),
            ("world*/**/paper-world.yml", "paper-world.yml", false),
            ("a/**/b/**/c", "a/b/c", true),
            ("a/**/b/**/c", "a/x/b/y/z/c", true),
            ("a/**/b/**/c", "a/x/c", false),
            ("a/**/**", "a/b", true),
            ("a/**/**", "a", false),
        ];
        for (pattern, path, want) in cases {
            assert_eq!(matches(pattern, path), want, "{pattern} against {path}");
        }
    }

    #[test]
    fn matching_is_case_sensitive() {
        assert!(!matches("Config.yml", "config.yml"));
        assert!(!matches("*.JAR", "a.jar"));
    }

    #[test]
    fn invalid_patterns() {
        for pattern in [
            "", "/abs", "a//b", "a/", "../a", "a/./b", "a\\b", "C:/x", "a\nb", "[ab].yml", "a]",
        ] {
            assert!(
                pattern.parse::<Pattern>().is_err(),
                "{pattern:?} should be invalid"
            );
        }
    }
}
