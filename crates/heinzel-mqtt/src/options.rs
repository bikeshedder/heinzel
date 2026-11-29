//! Connection options.

use std::{fmt, time::Duration};

use serde::{Deserialize, Deserializer};

use crate::LastWill;

/// Options for [`Client::connect`](crate::Client::connect).
///
/// Deserializable from a config file; durations are given in seconds.
/// The last will is set in code, not in the config file.
///
/// ```toml
/// host = "localhost"
/// client_id = "heinzel-keba-p30"
/// username = "heinzel"
/// password = "secret"
/// ```
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    /// Broker host name or address.
    pub host: String,
    /// Broker port. Default: 1883.
    #[serde(default = "default_port")]
    pub port: u16,
    /// Client ID, unique per broker.
    pub client_id: String,
    /// User name, if the broker requires authentication.
    #[serde(default)]
    pub username: Option<String>,
    /// Password, used together with `username`.
    #[serde(default)]
    pub password: Option<String>,
    /// Keep alive interval; zero or at least one second. Default: 30 s.
    #[serde(default = "default_keep_alive", deserialize_with = "seconds")]
    pub keep_alive: Duration,
    /// First delay before reconnecting; doubles after each failed attempt.
    /// Default: 1 s.
    #[serde(default = "default_reconnect_min", deserialize_with = "seconds")]
    pub reconnect_min: Duration,
    /// Upper limit of the reconnect delay. Default: 60 s.
    #[serde(default = "default_reconnect_max", deserialize_with = "seconds")]
    pub reconnect_max: Duration,
    /// Messages buffered per subscription before the oldest are dropped.
    /// Default: 64.
    #[serde(default = "default_queue_capacity")]
    pub queue_capacity: usize,
    /// Outgoing requests buffered while the connection is busy or down;
    /// `publish` waits when the buffer is full. Default: 256.
    #[serde(default = "default_request_capacity")]
    pub request_capacity: usize,
    /// Largest packet sent or accepted, in bytes. Default: 1 MiB.
    #[serde(default = "default_max_packet_size")]
    pub max_packet_size: usize,
    /// Published by the broker when the connection is lost without a clean
    /// disconnect.
    #[serde(skip)]
    pub last_will: Option<LastWill>,
}

impl Options {
    /// Options with the defaults for everything except client ID and host.
    pub fn new(client_id: impl Into<String>, host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port: default_port(),
            client_id: client_id.into(),
            username: None,
            password: None,
            keep_alive: default_keep_alive(),
            reconnect_min: default_reconnect_min(),
            reconnect_max: default_reconnect_max(),
            queue_capacity: default_queue_capacity(),
            request_capacity: default_request_capacity(),
            max_packet_size: default_max_packet_size(),
            last_will: None,
        }
    }

    pub(crate) fn to_rumqttc(&self) -> rumqttc::MqttOptions {
        let mut options = rumqttc::MqttOptions::new(&self.client_id, &self.host, self.port);
        options
            .set_clean_session(true)
            .set_keep_alive(clamp_keep_alive(self.keep_alive))
            .set_max_packet_size(self.max_packet_size, self.max_packet_size);
        if let Some(username) = &self.username {
            options.set_credentials(username, self.password.clone().unwrap_or_default());
        }
        if let Some(will) = &self.last_will {
            options.set_last_will(rumqttc::LastWill::new(
                &will.topic,
                will.payload.to_vec(),
                will.qos.into(),
                will.retain,
            ));
        }
        options
    }
}

/// rumqttc panics on keep alives between zero and one second.
fn clamp_keep_alive(keep_alive: Duration) -> Duration {
    if keep_alive.is_zero() {
        keep_alive
    } else {
        keep_alive.max(Duration::from_secs(1))
    }
}

impl fmt::Debug for Options {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Options")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("client_id", &self.client_id)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("keep_alive", &self.keep_alive)
            .field("reconnect_min", &self.reconnect_min)
            .field("reconnect_max", &self.reconnect_max)
            .field("queue_capacity", &self.queue_capacity)
            .field("request_capacity", &self.request_capacity)
            .field("max_packet_size", &self.max_packet_size)
            .field("last_will", &self.last_will)
            .finish()
    }
}

fn default_port() -> u16 {
    1883
}

fn default_keep_alive() -> Duration {
    Duration::from_secs(30)
}

fn default_reconnect_min() -> Duration {
    Duration::from_secs(1)
}

fn default_reconnect_max() -> Duration {
    Duration::from_secs(60)
}

fn default_queue_capacity() -> usize {
    64
}

fn default_request_capacity() -> usize {
    256
}

fn default_max_packet_size() -> usize {
    1024 * 1024
}

fn seconds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let secs = f64::deserialize(deserializer)?;
    Duration::try_from_secs_f64(secs).map_err(serde::de::Error::custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserialize_defaults() {
        let options: Options =
            serde_json::from_str(r#"{"host": "broker", "client_id": "test"}"#).unwrap();
        assert_eq!(options.port, 1883);
        assert_eq!(options.keep_alive, Duration::from_secs(30));
        assert_eq!(options.reconnect_max, Duration::from_secs(60));
        assert!(options.username.is_none());
    }

    #[test]
    fn deserialize_seconds() {
        let options: Options = serde_json::from_str(
            r#"{"host": "broker", "client_id": "test", "keep_alive": 10, "reconnect_min": 0.5}"#,
        )
        .unwrap();
        assert_eq!(options.keep_alive, Duration::from_secs(10));
        assert_eq!(options.reconnect_min, Duration::from_millis(500));
    }

    #[test]
    fn reject_unknown_fields() {
        assert!(
            serde_json::from_str::<Options>(r#"{"host": "b", "client_id": "c", "prot": 1}"#)
                .is_err()
        );
    }

    #[test]
    fn debug_hides_password() {
        let mut options = Options::new("test", "broker");
        options.password = Some("secret".into());
        assert!(!format!("{options:?}").contains("secret"));
    }

    #[test]
    fn keep_alive_below_one_second() {
        assert_eq!(
            clamp_keep_alive(Duration::from_millis(10)),
            Duration::from_secs(1)
        );
        assert_eq!(clamp_keep_alive(Duration::ZERO), Duration::ZERO);
    }
}
