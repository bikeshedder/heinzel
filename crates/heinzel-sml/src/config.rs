//! The configuration file.

use heinzel_sdk::{DeviceConfig, HomeAssistantConfig, mqtt::Options};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub device: DeviceConfig,
    #[serde(default)]
    pub home_assistant: HomeAssistantConfig,
    pub serial: SerialConfig,
    pub mqtt: Options,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialConfig {
    /// The reading head, e.g. `/dev/ttyUSB0`.
    pub device: String,
    /// Default: 9600.
    #[serde(default = "default_baud")]
    pub baud: u32,
}

fn default_baud() -> u32 {
    9600
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_example() {
        let config: Config = toml::from_str(include_str!("../config.example.toml")).unwrap();
        assert_eq!(config.device.id.as_str(), "energy_meter_main");
        assert_eq!(config.serial.baud, 9600);
        assert!(config.home_assistant.enabled);
    }
}
