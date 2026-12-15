//! Devices against a real broker: starts a `mosquitto` per test on a free
//! port. Skipped if `mosquitto` is not installed, unless
//! `HEINZEL_REQUIRE_MOSQUITTO` is set (as in CI).

use std::{
    collections::HashMap,
    future::Future,
    net::TcpListener,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use heinzel_sdk::{
    Commands, Device, DeviceBuilder, Running, Settings, State,
    mqtt::{Client, Options, QoS},
};
use tokio::{
    net::TcpStream,
    process::{Child, Command},
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(10);

/// A broker, killed when dropped.
struct Mosquitto {
    port: u16,
    _child: Child,
}

impl Mosquitto {
    /// Starts a broker on `port`; `None` if mosquitto is not installed.
    async fn start_on(port: u16) -> Option<Self> {
        let Some(binary) = mosquitto_binary() else {
            if std::env::var_os("HEINZEL_REQUIRE_MOSQUITTO").is_some() {
                panic!("mosquitto is not installed");
            }
            eprintln!("skipping: mosquitto is not installed");
            return None;
        };
        let child = Command::new(binary)
            .args(["-p", &port.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("cannot start mosquitto");
        within(async {
            while TcpStream::connect(("127.0.0.1", port)).await.is_err() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        Some(Self {
            port,
            _child: child,
        })
    }

    async fn connect(&self, client_id: &str) -> Client {
        let client = Client::connect(&options(client_id, self.port));
        within(client.wait_connected()).await.unwrap();
        client
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn options(client_id: &str, port: u16) -> Options {
    let mut options = Options::new(client_id, "127.0.0.1");
    options.port = port;
    options
}

/// A private copy of the mosquitto binary, as in heinzel-mqtt's tests:
/// AppArmor profiles attached to `/usr/sbin/mosquitto` can refuse the
/// signals that stop it.
fn mosquitto_binary() -> Option<&'static Path> {
    static BINARY: OnceLock<Option<PathBuf>> = OnceLock::new();
    BINARY
        .get_or_init(|| {
            let installed = std::env::var_os("PATH")
                .iter()
                .flat_map(std::env::split_paths)
                .chain([PathBuf::from("/usr/sbin")])
                .map(|dir| dir.join("mosquitto"))
                .find(|path| path.is_file())?;
            let dir = std::env::temp_dir().join("heinzel-sdk-test");
            std::fs::create_dir_all(&dir).ok()?;
            let partial = dir.join(format!("mosquitto.{}", std::process::id()));
            let copy = dir.join("mosquitto");
            std::fs::copy(&installed, &partial).ok()?;
            std::fs::rename(&partial, &copy).ok()?;
            Some(copy)
        })
        .as_deref()
}

async fn within<F: Future>(future: F) -> F::Output {
    timeout(WAIT, future).await.expect("timed out")
}

#[derive(Debug, PartialEq)]
enum Cmd {
    Enabled(bool),
}

struct Lamp;

impl Device for Lamp {
    type Command = Cmd;

    fn builder(id: impl Into<String>) -> DeviceBuilder<Self> {
        DeviceBuilder::new(id, |_| Lamp)
    }
}

async fn next(commands: &mut Commands<Cmd>) -> Cmd {
    within(commands.recv()).await.unwrap()
}

/// A broker that comes up after the device started: the device runs with
/// its default, then takes the retained value without overwriting it.
#[tokio::test]
async fn restores_once_the_broker_is_reachable() {
    let port = free_port();
    let mut builder = Lamp::builder("lamp");
    let on: State<bool> = builder.control("on", Cmd::Enabled).restore_or(true).into();
    let mut device_options = options("", port);
    // Long enough to put the retained value on the broker before the
    // device retries.
    device_options.reconnect_min = Duration::from_millis(800);
    let settings = Settings::from(device_options).restore_timeout(Duration::from_millis(50));
    let Running { mut commands, .. } = builder.start(settings).await.unwrap();
    assert_eq!(next(&mut commands).await, Cmd::Enabled(true), "the default");

    let Some(broker) = Mosquitto::start_on(port).await else {
        return;
    };
    let observer = broker.connect("observer").await;
    observer
        .publish("lamp/state/on", "false", QoS::AtLeastOnce, true)
        .await
        .unwrap();

    assert_eq!(
        next(&mut commands).await,
        Cmd::Enabled(false),
        "the retained value"
    );
    assert_eq!(on.get(), Some(false));
    let mut state = observer
        .subscribe("lamp/availability", QoS::AtLeastOnce)
        .await
        .unwrap();
    within(async { while state.recv().await.unwrap().payload != "online" {} }).await;
    let value = within(observer.get("lamp/state/on", Duration::from_secs(1)))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        value.payload, "false",
        "the default never reached the broker"
    );
}

/// The log of the current thread, i.e. of a test and its device.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    /// Captures the log until the guard is dropped.
    fn capture(&self) -> tracing::subscriber::DefaultGuard {
        let log = self.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || log.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .finish();
        tracing::subscriber::set_default(subscriber)
    }

    fn count(&self, text: &str) -> usize {
        String::from_utf8_lossy(&self.0.lock().unwrap())
            .matches(text)
            .count()
    }
}

/// The retained values of a device by topic.
async fn retained_values(observer: &Client, device: &str) -> HashMap<String, String> {
    let mut values = observer
        .subscribe(format!("{device}/state/#"), QoS::AtLeastOnce)
        .await
        .unwrap();
    let mut retained = HashMap::new();
    while let Ok(Some(message)) = timeout(Duration::from_millis(200), values.recv()).await {
        if message.retain {
            let payload = String::from_utf8(message.payload.to_vec()).unwrap();
            retained.insert(message.topic.to_string(), payload);
        }
    }
    retained
}

/// Waits until all `sensors` of `lamp` have `value` on the broker.
async fn wait_for_retained(observer: &Client, sensors: usize, value: &str) {
    within(async {
        loop {
            let retained = retained_values(observer, "lamp").await;
            if (0..sensors).all(|i| {
                retained
                    .get(&format!("lamp/state/s{i}"))
                    .map(String::as_str)
                    == Some(value)
            }) {
                break;
            }
        }
    })
    .await;
}

/// A lamp with `count` sensors and a tiny outgoing queue.
async fn many_sensors(port: u16, count: usize) -> (Vec<State<u32>>, Running<Lamp>) {
    let mut builder = Lamp::builder("lamp");
    let sensors = (0..count)
        .map(|i| builder.sensor(format!("s{i}")).into())
        .collect();
    let mut device_options = options("", port);
    device_options.request_capacity = 2;
    device_options.reconnect_min = Duration::from_millis(100);
    let running = builder.start(Settings::from(device_options)).await.unwrap();
    (sensors, running)
}

/// A burst larger than the outgoing queue while connected: the dropped
/// values are sent again, and the outage is logged once.
#[tokio::test]
async fn retries_values_dropped_by_a_full_queue() {
    let log = Log::default();
    let _capture = log.capture();
    let port = free_port();
    let Some(broker) = Mosquitto::start_on(port).await else {
        return;
    };
    let (sensors, Running { handle, .. }) = many_sensors(port, 20).await;
    let observer = broker.connect("observer").await;

    // Without yielding, so the client can't send anything in between.
    for round in 0..10 {
        for sensor in &sensors {
            sensor.publish(round);
        }
    }
    wait_for_retained(&observer, sensors.len(), "9").await;
    assert_eq!(log.count("dropping values until it works again"), 1);
    assert_eq!(log.count("publishing resumed"), 1);
    handle.stop().await;
}

/// Values published while the broker is down reach it after the reconnect.
#[tokio::test]
async fn publishes_the_current_values_after_an_outage() {
    let log = Log::default();
    let _capture = log.capture();
    let port = free_port();
    let Some(broker) = Mosquitto::start_on(port).await else {
        return;
    };
    let (sensors, Running { handle, .. }) = many_sensors(port, 20).await;
    for sensor in &sensors {
        sensor.publish(1);
    }

    drop(broker);
    tokio::time::sleep(Duration::from_millis(200)).await;
    for sensor in &sensors {
        sensor.publish(2);
    }
    let broker = Mosquitto::start_on(port).await.unwrap();
    let observer = broker.connect("observer").await;
    wait_for_retained(&observer, sensors.len(), "2").await;
    assert_eq!(log.count("dropping values until it works again"), 1);
    assert_eq!(log.count("publishing resumed"), 1);
    handle.stop().await;
}

/// After a reconnect, the device announces the tree as changed at runtime.
#[tokio::test]
async fn reconnects_with_the_changed_tree() {
    let port = free_port();
    let Some(broker) = Mosquitto::start_on(port).await else {
        return;
    };
    let mut builder = Lamp::builder("lamp");
    let power: State<f64> = builder.sensor("power").into();
    builder.child(Lamp::builder("bulb"));
    let mut device_options = options("", port);
    device_options.reconnect_min = Duration::from_millis(100);
    let settings = Settings::from(device_options).home_assistant();
    let Running { handle, .. } = builder.start(settings).await.unwrap();
    power.publish(5.0);
    let level: State<u8> = handle
        .add_entities("lamp", |set| set.sensor("level").into())
        .await
        .unwrap();
    level.publish(3);
    handle.remove_entity("lamp", "power").await.unwrap();
    handle.remove_child("lamp_bulb").await.unwrap();

    // A new broker, without the retained messages of the old one.
    drop(broker);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let broker = Mosquitto::start_on(port).await.unwrap();
    let observer = broker.connect("observer").await;
    let values = within(async {
        loop {
            let values = retained_values(&observer, "lamp").await;
            if !values.is_empty() {
                break values;
            }
        }
    })
    .await;
    assert_eq!(
        values,
        HashMap::from([("lamp/state/level".to_owned(), "3".to_owned())])
    );
    let discovery =
        within(observer.get("homeassistant/device/lamp/config", Duration::from_secs(1)))
            .await
            .unwrap()
            .unwrap();
    let discovery: serde_json::Value = serde_json::from_slice(&discovery.payload).unwrap();
    let components = discovery["components"].as_object().unwrap();
    assert!(components.contains_key("level"));
    assert!(
        !components.contains_key("power") || components["power"]["platform"] == "sensor",
        "{components:?}"
    );
    let bulb = observer
        .get(
            "homeassistant/device/lamp_bulb/config",
            Duration::from_millis(200),
        )
        .await
        .unwrap();
    assert!(bulb.is_none(), "{bulb:?}");
    handle.stop().await;
}
