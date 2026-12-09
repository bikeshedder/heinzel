//! How to run a device.

use std::{fmt, time::Duration};

use heinzel_mqtt::{Client, MemoryBroker, Options};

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
    pub(crate) hass_prefix: Option<String>,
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
    /// Assistant comes online.
    pub fn home_assistant(mut self) -> Self {
        self.hass_prefix = Some(heinzel_hass::discovery::DEFAULT_PREFIX.to_owned());
        self
    }
}

/// Connects with `options`. An empty client ID becomes the device's ID.
impl From<Options> for Settings {
    fn from(options: Options) -> Self {
        Self {
            options,
            connect: Box::new(Client::connect),
            restore_timeout: DEFAULT_RESTORE_TIMEOUT,
            hass_prefix: None,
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
        debug.field("hass_prefix", &self.hass_prefix);
        // The options may hold credentials.
        debug.finish_non_exhaustive()
    }
}
