//! IDs of devices and entities.

use std::{fmt, ops::Deref};

/// ID of a device or entity: lowercase ASCII letters, digits and hyphens, not
/// starting or ending with a hyphen (`keba-garage`, `active-power`).
///
/// The rules are strict on purpose: IDs are used in MQTT topics, Home
/// Assistant object IDs and file names, and are hard to change later.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id(String);

/// An ID that breaks the rules of [`Id`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid ID {0:?}: use lowercase letters, digits and hyphens, not starting or ending with a hyphen"
)]
pub struct InvalidId(pub String);

impl Id {
    /// Checks and wraps `id`.
    pub fn new(id: impl Into<String>) -> Result<Self, InvalidId> {
        let id = id.into();
        let valid = !id.is_empty()
            && !id.starts_with('-')
            && !id.ends_with('-')
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if valid {
            Ok(Self(id))
        } else {
            Err(InvalidId(id))
        }
    }

    /// The ID as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Deref for Id {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<&str> for Id {
    type Error = InvalidId;

    fn try_from(id: &str) -> Result<Self, InvalidId> {
        Self::new(id)
    }
}

impl TryFrom<String> for Id {
    type Error = InvalidId;

    fn try_from(id: String) -> Result<Self, InvalidId> {
        Self::new(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid() {
        for id in ["a", "keba-garage", "28-0316a2793aff", "x1"] {
            assert!(Id::new(id).is_ok(), "{id}");
        }
    }

    #[test]
    fn invalid() {
        for id in ["", "-a", "a-", "Keba", "a_b", "a/b", "a b", "ä", "a+", "#"] {
            assert!(Id::new(id).is_err(), "{id}");
        }
    }
}
