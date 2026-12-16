//! IDs of devices and entities.

use std::{fmt, ops::Deref};

/// ID (or key) of a device or entity: lowercase ASCII letters, digits and
/// single underscores, not starting or ending with an underscore
/// (`keba_garage`, `active_power`, `0180`).
///
/// An ID is used unchanged in MQTT topics and in Home Assistant's entity
/// IDs, which allow nothing else. Home Assistant's identity of a device or
/// entity (identifier, unique ID) comes from its key, which is its ID unless
/// set with [`DeviceBuilder::key`](crate::DeviceBuilder::key) or
/// [`EntityBuilder::key`](crate::EntityBuilder::key).
///
/// Home Assistant's entity IDs don't allow `__`, so IDs have single
/// underscores, and joining two of them with `_` gives a valid one again.
///
/// Generated IDs join IDs or keys with `_`: child `hg1` of device
/// `thermagate` is `thermagate_hg1`, and without keys the unique ID of its
/// entity `pressure` is `thermagate_hg1_pressure`. Choose names that can't collide that way: if
/// child `hg1` has an entity `pressure`, its parent must not have an entity
/// `hg1_pressure`. [`start`](crate::DeviceBuilder::start) warns about
/// collisions within a device and its children; it can't see other devices.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id(String);

/// An ID that breaks the rules of [`Id`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid ID {0:?}: use lowercase letters, digits and single underscores, not starting or ending with an underscore"
)]
pub struct InvalidId(pub String);

impl Id {
    /// Checks and wraps `id`.
    pub fn new(id: impl Into<String>) -> Result<Self, InvalidId> {
        let id = id.into();
        let valid = !id.is_empty()
            && !id.starts_with('_')
            && !id.ends_with('_')
            && !id.contains("__")
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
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

impl From<Id> for String {
    fn from(id: Id) -> Self {
        id.0
    }
}

/// Checks the rules, so an invalid ID in a configuration file fails while it
/// loads.
impl<'de> serde::Deserialize<'de> for Id {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let id = String::deserialize(deserializer)?;
        Self::new(id).map_err(serde::de::Error::custom)
    }
}

impl serde::Serialize for Id {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid() {
        for id in ["a", "keba_garage", "energy_hp_total", "0316a2793aff", "x1"] {
            assert!(Id::new(id).is_ok(), "{id}");
        }
    }

    #[test]
    fn invalid() {
        for id in [
            "", "_a", "a_", "a__b", "a-b", "Keba", "a/b", "a b", "ä", "a+", "#",
        ] {
            assert!(Id::new(id).is_err(), "{id}");
        }
    }
}
