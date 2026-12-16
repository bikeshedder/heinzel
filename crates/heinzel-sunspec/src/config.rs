//! The configuration file.

use std::{net::SocketAddr, time::Duration};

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
    /// Address of the inverter's Modbus TCP server, e.g. `192.168.1.10:502`.
    pub addr: SocketAddr,
    /// Modbus unit ID.
    pub unit: u8,
    /// Seconds between two readings. Default: 5.
    #[serde(default = "default_poll_interval", deserialize_with = "seconds")]
    pub poll_interval: Duration,
}

fn default_poll_interval() -> Duration {
    Duration::from_secs(5)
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
        assert_eq!(config.device.id.as_str(), "solar_inverter");
        assert_eq!(config.modbus.unit, 1);
        assert_eq!(config.modbus.poll_interval, Duration::from_secs(5));
        assert!(config.home_assistant.enabled);
    }
}
