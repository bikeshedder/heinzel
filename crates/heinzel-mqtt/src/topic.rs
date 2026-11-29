//! Topic names and topic filters (MQTT 3.1.1, section 4.7).

use crate::Error;

/// Maximum length of a topic name or filter in bytes.
const MAX_LEN: usize = 65_535;

/// Checks that `topic` is a valid topic name to publish to: not empty, at
/// most 65535 bytes, no wildcards (`+`, `#`) and no NUL character.
pub fn validate_topic(topic: &str) -> Result<(), Error> {
    if topic.is_empty() || topic.len() > MAX_LEN || topic.contains(['+', '#', '\0']) {
        return Err(Error::InvalidTopic(topic.to_owned()));
    }
    Ok(())
}

/// Checks that `filter` is a valid topic filter to subscribe to: not empty,
/// at most 65535 bytes, no NUL character, `+` and `#` only as whole levels and
/// `#` only as the last level.
pub fn validate_filter(filter: &str) -> Result<(), Error> {
    let invalid = || Error::InvalidFilter(filter.to_owned());
    if filter.is_empty() || filter.len() > MAX_LEN || filter.contains('\0') {
        return Err(invalid());
    }
    let mut levels = filter.split('/').peekable();
    while let Some(level) = levels.next() {
        match level {
            "#" if levels.peek().is_some() => return Err(invalid()),
            "#" | "+" => {}
            _ if level.contains(['+', '#']) => return Err(invalid()),
            _ => {}
        }
    }
    Ok(())
}

/// Returns whether the topic name `topic` matches the topic filter `filter`.
///
/// Both are expected to be valid. `#` also matches the parent level
/// (`a/#` matches `a`), and wildcards in the first level never match topics
/// starting with `$` (such as `$SYS/…`).
pub fn matches(filter: &str, topic: &str) -> bool {
    if topic.starts_with('$') && filter.starts_with(['+', '#']) {
        return false;
    }
    let mut filter_levels = filter.split('/');
    let mut topic_levels = topic.split('/');
    loop {
        match (filter_levels.next(), topic_levels.next()) {
            (Some("#"), _) => return true,
            (Some("+"), Some(_)) => {}
            (Some(f), Some(t)) if f == t => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics() {
        assert!(validate_topic("a").is_ok());
        assert!(validate_topic("a/b/c").is_ok());
        assert!(validate_topic("/").is_ok());
        assert!(validate_topic("$SYS/x").is_ok());
        assert!(validate_topic("").is_err());
        assert!(validate_topic("a/+").is_err());
        assert!(validate_topic("a/#").is_err());
        assert!(validate_topic("a+b").is_err());
        assert!(validate_topic("a\0").is_err());
    }

    #[test]
    fn filters() {
        for ok in ["a", "a/b", "+", "#", "a/+/c", "a/#", "+/+", "/", "$SYS/#"] {
            assert!(validate_filter(ok).is_ok(), "{ok}");
        }
        for err in ["", "a/#/c", "#/a", "a+", "a/b#", "a/+b", "a\0"] {
            assert!(validate_filter(err).is_err(), "{err}");
        }
    }

    #[test]
    fn matching() {
        let cases = [
            ("a/b", "a/b", true),
            ("a/b", "a/c", false),
            ("a/b", "a/b/c", false),
            ("a/+", "a/b", true),
            ("a/+", "a/b/c", false),
            ("a/+", "a", false),
            ("a/+", "a/", true),
            ("+/b", "a/b", true),
            ("a/#", "a", true),
            ("a/#", "a/b/c", true),
            ("a/#", "b/c", false),
            ("#", "a/b", true),
            ("#", "$SYS/x", false),
            ("+/x", "$SYS/x", false),
            ("$SYS/#", "$SYS/x", true),
            ("/+", "/a", true),
            ("+", "/a", false),
        ];
        for (filter, topic, expected) in cases {
            assert_eq!(matches(filter, topic), expected, "{filter} vs {topic}");
        }
    }
}
