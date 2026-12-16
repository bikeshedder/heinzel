//! How to run a device.

use std::{fmt, time::Duration};

use heinzel_mqtt::{Client, MemoryBroker, Options};

use crate::{HomeAssistantConfig, Id};

/// How long `start` waits for the broker and for retained values by default.
const DEFAULT_RESTORE_TIMEOUT: Duration = Duration::from_secs(2);

/// Creates the MQTT client.
type Connect = Box<dyn FnOnce(&Options) -> Client + Send>;

/// How to run a device and its children: the broker and the settings for
/// the whole tree. Passed to [`DeviceBuilder::start`](crate::DeviceBuilder::start).
///
/// ```
/// # use heinzel_sdk::Settings;
/// let settings = Settings::new("localhost");
/// let settings = settings.home_assistant();
/// ```
///
/// MQTT [`Options`], e.g. from a configuration file, convert into
/// `Settings`.
pub struct Settings {
    pub(crate) options: Options,
    pub(crate) connect: Connect,
    pub(crate) restore_timeout: Duration,
    pub(crate) hass: Option<HomeAssistant>,
}

impl Settings {
    /// Connects to the broker on `host` (port 1883). The client ID is the
    /// device's ID.
    pub fn new(host: impl Into<String>) -> Self {
        Self::from(Options::new("", host))
    }

    /// Connects to `broker`, a broker in memory, e.g. for tests.
    pub fn memory(broker: &MemoryBroker) -> Self {
        let broker = broker.clone();
        Self::new("memory").connect_with(move |options| broker.connect(options))
    }

    /// The broker's port. Default: 1883.
    pub fn port(mut self, port: u16) -> Self {
        self.options.port = port;
        self
    }

    /// Creates the MQTT client with `connect` instead of
    /// [`Client::connect`].
    pub fn connect_with(
        mut self,
        connect: impl FnOnce(&Options) -> Client + Send + 'static,
    ) -> Self {
        self.connect = Box::new(connect);
        self
    }

    /// How long `start` waits for the broker and then for the retained
    /// values of entities with `restore_or`. Default: 2 s.
    pub fn restore_timeout(mut self, timeout: Duration) -> Self {
        self.restore_timeout = timeout;
        self
    }

    /// Also announces the device and its children to Home Assistant (MQTT
    /// device discovery), on start, after every reconnect and whenever Home
    /// Assistant comes online. With Home Assistant's defaults: the discovery
    /// prefix `homeassistant` and the birth message on
    /// `homeassistant/status`.
    pub fn home_assistant(self) -> Self {
        self.home_assistant_with(
            heinzel_hass::discovery::DEFAULT_PREFIX,
            heinzel_hass::discovery::STATUS_TOPIC,
        )
    }

    /// Like [`home_assistant`](Self::home_assistant), for a Home Assistant
    /// whose MQTT integration is configured differently: its discovery
    /// prefix and the topic of its birth message. They are separate settings
    /// in Home Assistant; changing the prefix doesn't move the birth message.
    pub fn home_assistant_with(
        mut self,
        discovery_prefix: impl Into<String>,
        status_topic: impl Into<String>,
    ) -> Self {
        self.hass = Some(HomeAssistant {
            discovery_prefix: discovery_prefix.into(),
            status_topic: status_topic.into(),
            entity_id_prefix: None,
        });
        self
    }

    /// Applies the `[home_assistant]` table of a configuration file: like
    /// [`home_assistant_with`](Self::home_assistant_with), with the entity ID
    /// prefix, if `enabled`; otherwise turns Home Assistant off.
    pub fn home_assistant_config(mut self, config: &HomeAssistantConfig) -> Self {
        self.hass = config.enabled.then(|| HomeAssistant {
            discovery_prefix: config.discovery_prefix.clone(),
            status_topic: config.status_topic.clone(),
            entity_id_prefix: config.entity_id_prefix.clone(),
        });
        self
    }
}

/// Where Home Assistant expects the discovery and announces itself.
#[derive(Clone, Debug)]
pub(crate) struct HomeAssistant {
    pub discovery_prefix: String,
    pub status_topic: String,
    /// Replaces the root's ID in generated default entity IDs.
    pub entity_id_prefix: Option<Id>,
}

/// Connects with `options`. An empty client ID becomes the device's ID.
impl From<Options> for Settings {
    fn from(options: Options) -> Self {
        Self {
            options,
            connect: Box::new(Client::connect),
            restore_timeout: DEFAULT_RESTORE_TIMEOUT,
            hass: None,
        }
    }
}

impl fmt::Debug for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("Settings");
        debug
            .field("host", &self.options.host)
            .field("port", &self.options.port)
            .field("restore_timeout", &self.restore_timeout);
        debug.field("hass", &self.hass);
        // The options may hold credentials.
        debug.finish_non_exhaustive()
    }
}
