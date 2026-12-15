//! The configuration file.

use heinzel_sdk::mqtt::Options;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The device ID: lowercase letters, digits and hyphens, e.g.
    /// `energy_meter_main`. Prefix of all topics.
    pub id: String,
    /// Human-readable name, e.g. `Main meter`.
    pub name: String,
    /// Announces the meter to Home Assistant. Default: `true`.
    #[serde(default = "yes")]
    pub home_assistant: bool,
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

fn yes() -> bool {
    true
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
        assert_eq!(config.id, "energy_meter_main");
        assert_eq!(config.serial.baud, 9600);
        assert!(config.home_assistant);
    }
}
