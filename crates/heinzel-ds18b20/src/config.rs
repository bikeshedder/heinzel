//! The configuration file.

use std::{path::PathBuf, time::Duration};

use heinzel_sdk::mqtt::Options;
use serde::{Deserialize, Deserializer};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The device ID: lowercase letters, digits and hyphens, e.g. `ds18b20`.
    /// Prefix of all topics.
    pub id: String,
    /// Human-readable name, e.g. `Heating temperatures`.
    pub name: String,
    /// Announces the sensors to Home Assistant. Default: `true`.
    #[serde(default = "yes")]
    pub home_assistant: bool,
    pub w1: W1Config,
    pub mqtt: Options,
    #[serde(default)]
    pub sensors: Vec<SensorConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct W1Config {
    /// Seconds between two readings. Default: 30.
    #[serde(default = "default_interval", deserialize_with = "seconds")]
    pub interval: Duration,
    /// The bus master. Default: `w1_bus_master1`.
    #[serde(default = "default_master")]
    pub master: String,
    /// Where the driver lists the devices. Default: `/sys/bus/w1/devices`.
    #[serde(default = "default_devices")]
    pub devices: PathBuf,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SensorConfig {
    /// The 48-bit serial number in hex, as in `28-<serial>`, e.g.
    /// `00000ff854d3`.
    pub serial: String,
    /// Human-readable name, e.g. `Flow temperature`.
    pub name: String,
    /// The entity ID. Default: the serial number.
    pub id: Option<String>,
}

impl SensorConfig {
    pub fn entity_id(&self) -> &str {
        self.id.as_deref().unwrap_or(&self.serial)
    }
}

fn yes() -> bool {
    true
}

fn default_interval() -> Duration {
    Duration::from_secs(30)
}

fn default_master() -> String {
    "w1_bus_master1".to_owned()
}

fn default_devices() -> PathBuf {
    PathBuf::from("/sys/bus/w1/devices")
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
        assert_eq!(config.id, "ds18b20");
        assert_eq!(config.w1.interval, Duration::from_secs(30));
        assert_eq!(config.w1.master, "w1_bus_master1");
        assert_eq!(config.sensors.len(), 2);
        assert_eq!(config.sensors[0].entity_id(), "00000ff854d3");
        assert_eq!(config.sensors[1].entity_id(), "return");
    }
}
