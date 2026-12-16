//! The configuration file.

use std::time::Duration;

use heinzel_sdk::{DeviceConfig, HomeAssistantConfig, mqtt::Options};
use serde::{Deserialize, Deserializer};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub device: DeviceConfig,
    #[serde(default)]
    pub home_assistant: HomeAssistantConfig,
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
        assert_eq!(config.device.id.as_str(), "energy_meter_heat_pump");
        assert_eq!(config.modbus.unit, 1);
        assert_eq!(config.modbus.poll_interval, Duration::from_millis(500));
        assert!(config.home_assistant.enabled);
    }
}
