//! Sections for the configuration files of integrations.
//!
//! Each is one table, used as a field of the integration's own `Config`:
//!
//! ```
//! use heinzel_sdk::{DeviceConfig, HomeAssistantConfig, mqtt::Options};
//! use serde::Deserialize;
//!
//! #[derive(Deserialize)]
//! #[serde(deny_unknown_fields)]
//! struct Config {
//!     device: DeviceConfig,
//!     mqtt: Options,
//!     #[serde(default)]
//!     home_assistant: HomeAssistantConfig,
//! }
//!
//! let config: Config = toml::from_str(
//!     r#"
//!     [device]
//!     id = "thermagate"
//!     name = "Thermagate"
//!
//!     [mqtt]
//!     host = "localhost"
//!     client_id = "thermagate"
//!     "#,
//! )
//! .unwrap();
//! assert!(config.home_assistant.enabled);
//! ```

use serde::Deserialize;

use crate::Id;

/// The `[device]` table: the ID and name of the device the integration
/// starts. The ID is checked while the configuration loads.
///
/// ```ignore
/// let builder = Wallbox::builder(config.device.id).name(config.device.name);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceConfig {
    /// The device ID, the first level of its topics, e.g. `keba_garage`.
    pub id: Id,
    /// The name, e.g. `Wallbox Garage`.
    pub name: String,
}

/// The `[home_assistant]` table: whether and how the device is announced to
/// Home Assistant. Every key has a default, so the table can be empty or
/// missing (with `#[serde(default)]` on the field). Applied with
/// [`Settings::home_assistant_config`](crate::Settings::home_assistant_config).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HomeAssistantConfig {
    /// Announces the device to Home Assistant. Default: `true`.
    pub enabled: bool,
    /// Home Assistant's discovery prefix. Default: `homeassistant`.
    pub discovery_prefix: String,
    /// The topic of Home Assistant's birth message, a separate setting in
    /// Home Assistant that doesn't follow the prefix. Default:
    /// `homeassistant/status`.
    pub status_topic: String,
    /// Replaces the device ID at the start of the generated default entity
    /// IDs: `altherma` gives `sensor.altherma_hg1_outside_temp` instead of
    /// `sensor.thermagate_hg1_outside_temp`, e.g. to keep the entity IDs of
    /// an earlier integration. Topics, unique IDs and device identifiers
    /// don't change. Default: none.
    pub entity_id_prefix: Option<Id>,
}

impl Default for HomeAssistantConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            discovery_prefix: heinzel_hass::discovery::DEFAULT_PREFIX.to_owned(),
            status_topic: heinzel_hass::discovery::STATUS_TOPIC.to_owned(),
            entity_id_prefix: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Config {
        device: DeviceConfig,
        #[serde(default)]
        home_assistant: HomeAssistantConfig,
    }

    const DEVICE: &str = "[device]\nid = \"thermagate\"\nname = \"Thermagate\"\n";

    fn parse(toml: &str) -> Result<Config, toml::de::Error> {
        toml::from_str(toml)
    }

    #[test]
    fn home_assistant_defaults() {
        let missing = parse(DEVICE).unwrap();
        let empty = parse(&format!("{DEVICE}[home_assistant]\n")).unwrap();
        assert_eq!(missing.home_assistant, HomeAssistantConfig::default());
        assert_eq!(empty.home_assistant, HomeAssistantConfig::default());
        assert_eq!(
            missing.home_assistant,
            HomeAssistantConfig {
                enabled: true,
                discovery_prefix: "homeassistant".to_owned(),
                status_topic: "homeassistant/status".to_owned(),
                entity_id_prefix: None,
            }
        );
        assert_eq!(missing.device.id.as_str(), "thermagate");
        assert_eq!(missing.device.name, "Thermagate");
    }

    #[test]
    fn home_assistant_settings() {
        let config = parse(&format!(
            "{DEVICE}[home_assistant]\nenabled = false\ndiscovery_prefix = \"ha\"\n\
             status_topic = \"ha_status/online\"\nentity_id_prefix = \"altherma\"\n"
        ))
        .unwrap();
        assert_eq!(
            config.home_assistant,
            HomeAssistantConfig {
                enabled: false,
                discovery_prefix: "ha".to_owned(),
                status_topic: "ha_status/online".to_owned(),
                entity_id_prefix: Some(Id::new("altherma").unwrap()),
            }
        );
    }

    #[test]
    fn rejects_unknown_keys() {
        let err = parse(&format!("{DEVICE}color = \"red\"\n")).unwrap_err();
        assert!(err.to_string().contains("color"), "{err}");
        let err = parse(&format!("{DEVICE}[home_assistant]\nprefix = \"ha\"\n")).unwrap_err();
        assert!(err.to_string().contains("prefix"), "{err}");
    }

    #[test]
    fn rejects_invalid_ids() {
        let err = parse("[device]\nid = \"Bad-ID\"\nname = \"X\"\n").unwrap_err();
        assert!(err.to_string().contains("lowercase letters"), "{err}");
        let err = parse(&format!(
            "{DEVICE}[home_assistant]\nentity_id_prefix = \"a__b\"\n"
        ))
        .unwrap_err();
        assert!(err.to_string().contains("single underscores"), "{err}");
    }
}
