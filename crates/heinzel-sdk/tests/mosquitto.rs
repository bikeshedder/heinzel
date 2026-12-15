//! Devices against a real broker: starts a `mosquitto` per test on a free
//! port. Skipped if `mosquitto` is not installed, unless
//! `HEINZEL_REQUIRE_MOSQUITTO` is set (as in CI).

use std::{
    future::Future,
    net::TcpListener,
    path::{Path, PathBuf},
    process::Stdio,
    sync::OnceLock,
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
