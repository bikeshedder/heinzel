//! The configuration file.

use std::time::Duration;

use heinzel_sdk::mqtt::Options;
use serde::{Deserialize, Deserializer};

/// The number of relays on the board.
pub const CHANNELS: u8 = 16;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The device ID: lowercase letters, digits and hyphens, e.g. `relays`.
    /// Prefix of all topics.
    pub id: String,
    /// Human-readable name, e.g. `Relays`.
    pub name: String,
    /// Announces the relays to Home Assistant. Default: `true`.
    #[serde(default = "yes")]
    pub home_assistant: bool,
    pub modbus: ModbusConfig,
    pub mqtt: Options,
    /// The relays to announce; all 16 if empty.
    #[serde(default)]
    relays: Vec<RelayConfig>,
}

impl Config {
    /// The configured relays, or all of them with default names.
    pub fn relays(&self) -> Vec<RelayConfig> {
        if self.relays.is_empty() {
            (1..=CHANNELS)
                .map(|channel| RelayConfig {
                    channel: Channel(channel),
                    name: format!("Relay {channel}"),
                    id: None,
                })
                .collect()
        } else {
            self.relays.clone()
        }
    }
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
    /// Seconds between two readings of the relay states. Default: 1.
    #[serde(default = "default_poll_interval", deserialize_with = "seconds")]
    pub poll_interval: Duration,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayConfig {
    pub channel: Channel,
    pub name: String,
    /// The entity ID; `relay-<channel>` if unset.
    pub id: Option<String>,
}

impl RelayConfig {
    pub fn entity_id(&self) -> String {
        self.id
            .clone()
            .unwrap_or_else(|| format!("relay-{}", self.channel.0))
    }
}

/// A relay's channel, 1 to 16 as printed on the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channel(u8);

impl Channel {
    /// The coil address, 0 to 15.
    pub fn coil(self) -> u16 {
        u16::from(self.0 - 1)
    }

    pub fn number(self) -> u8 {
        self.0
    }
}

impl<'de> Deserialize<'de> for Channel {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let channel = u8::deserialize(deserializer)?;
        if (1..=CHANNELS).contains(&channel) {
            Ok(Self(channel))
        } else {
            Err(serde::de::Error::custom(format!(
                "channel {channel}: must be 1 to {CHANNELS}"
            )))
        }
    }
}

fn yes() -> bool {
    true
}

fn default_baud() -> u32 {
    9600
}

fn default_poll_interval() -> Duration {
    Duration::from_secs(1)
}

fn seconds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let seconds = f64::deserialize(deserializer)?;
    Duration::try_from_secs_f64(seconds).map_err(serde::de::Error::custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"
        id = "relays"
        name = "Relays"
        [modbus]
        device = "/dev/ttyACM0"
        unit = 1
        [mqtt]
        host = "localhost"
        client_id = "relays"
    "#;

    #[test]
    fn parses_the_example() {
        let config: Config = toml::from_str(include_str!("../config.example.toml")).unwrap();
        assert_eq!(config.id, "relays");
        assert_eq!(config.modbus.poll_interval, Duration::from_secs(1));
        assert!(config.home_assistant);
        let relays = config.relays();
        assert_eq!(relays.len(), 2);
        assert_eq!(relays[0].entity_id(), "garden-pump");
        assert_eq!(relays[1].entity_id(), "relay-2");
        assert_eq!(relays[1].channel.coil(), 1);
    }

    #[test]
    fn announces_all_relays_by_default() {
        let config: Config = toml::from_str(MINIMAL).unwrap();
        let relays = config.relays();
        assert_eq!(relays.len(), 16);
        assert_eq!(relays[15].entity_id(), "relay-16");
        assert_eq!(relays[15].name, "Relay 16");
        assert_eq!(relays[15].channel.coil(), 15);
    }

    #[test]
    fn rejects_unknown_channels() {
        for channel in [0, 17] {
            let toml = format!("{MINIMAL}\n[[relays]]\nchannel = {channel}\nname = \"X\"\n");
            assert!(toml::from_str::<Config>(&toml).is_err(), "{channel}");
        }
    }
}
