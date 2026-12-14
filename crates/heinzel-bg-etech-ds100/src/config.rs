//! The configuration file.

use std::time::Duration;

use heinzel_sdk::mqtt::Options;
use serde::{Deserialize, Deserializer};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The device ID: lowercase letters, digits and hyphens, e.g.
    /// `energy-meter-heat-pump`. Prefix of all topics.
    pub id: String,
    /// Human-readable name, e.g. `Heat pump`.
    pub name: String,
    /// Announces the meter to Home Assistant. Default: `true`.
    #[serde(default = "yes")]
    pub home_assistant: bool,
    pub modbus: ModbusConfig,
    pub mqtt: Options,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModbusConfig {
    /// The serial port, e.g. `/dev/ttyACM0`.
    pub device: String,
    /// Default: 9600.
    #[serde(default = "default_baud")]
    pub baud: u32,
    /// Modbus unit ID.
    pub unit: u8,
    /// Seconds between two readings. Default: 0.5.
    #[serde(default = "default_poll_interval", deserialize_with = "seconds")]
    pub poll_interval: Duration,
}

fn yes() -> bool {
    true
}

fn default_baud() -> u32 {
    9600
}

fn default_poll_interval() -> Duration {
    Duration::from_millis(500)
}

fn seconds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let seconds = f64::deserialize(deserializer)?;
    Duration::try_from_secs_f64(seconds).map_err(serde::de::Error::custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_example() {
        let config: Config = toml::from_str(include_str!("../config.example.toml")).unwrap();
        assert_eq!(config.id, "energy-meter-heat-pump");
        assert_eq!(config.modbus.unit, 1);
        assert_eq!(config.modbus.poll_interval, Duration::from_millis(500));
        assert!(config.home_assistant);
    }
}
