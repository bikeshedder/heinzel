//! The client against a real broker: starts a `mosquitto` per test on a free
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

use heinzel_mqtt::{Client, ConnectionEvent, ConnectionState, LastWill, Options, QoS};
use tokio::{
    net::TcpStream,
    process::{Child, Command},
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(10);

struct Mosquitto {
    port: u16,
    child: Child,
}

impl Mosquitto {
    /// Starts a broker on a free port; `None` if mosquitto is not installed.
    async fn start() -> Option<Self> {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        Self::start_on(port).await
    }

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
        Some(Self { port, child })
    }

    /// Kills the broker without letting it clean up, like a crash.
    async fn kill(mut self) -> u16 {
        self.child.kill().await.unwrap();
        self.port
    }

    fn options(&self, client_id: &str) -> Options {
        let mut options = Options::new(client_id, "127.0.0.1");
        options.port = self.port;
        options.reconnect_min = Duration::from_millis(50);
        options.reconnect_max = Duration::from_millis(200);
        options
    }

    async fn connect(&self, client_id: &str) -> Client {
        let client = Client::connect(&self.options(client_id));
        within(client.wait_connected()).await.unwrap();
        client
    }
}

/// A private copy of the mosquitto binary. Distributions ship an AppArmor
/// profile attached to `/usr/sbin/mosquitto` that refuses signals from some
/// senders (e.g. processes in a crun container), so the tests could neither
/// kill the broker nor clean it up. The profile is attached by path; the
/// copy runs unconfined.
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
            let dir = std::env::temp_dir().join("heinzel-mqtt-test");
            std::fs::create_dir_all(&dir).ok()?;
            // Copy under a unique name and rename, so concurrent test runs
            // never execute a half-written file.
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

#[tokio::test]
async fn publish_subscribe_and_get() {
    let Some(broker) = Mosquitto::start().await else {
        return;
    };
    let a = broker.connect("a").await;
    let b = broker.connect("b").await;

    let mut sub = a.subscribe("t/#", QoS::AtLeastOnce).await.unwrap();
    // The SUBSCRIBE is on its way; publish until it arrives.
    let message = within(async {
        loop {
            b.publish("t/x", "1", QoS::AtLeastOnce, false)
                .await
                .unwrap();
            if let Ok(message) = timeout(Duration::from_millis(100), sub.recv()).await {
                return message.unwrap();
            }
        }
    })
    .await;
    assert_eq!(message.topic, "t/x");
    assert_eq!(message.payload, "1");

    b.publish("retained", "on", QoS::AtLeastOnce, true)
        .await
        .unwrap();
    let message = within(async {
        loop {
            if let Some(message) = a.get("retained", Duration::from_millis(200)).await.unwrap() {
                return message;
            }
        }
    })
    .await;
    assert_eq!(message.payload, "on");
    assert!(message.retain);

    a.disconnect().await;
    b.disconnect().await;
    assert_eq!(a.state(), ConnectionState::Closed);
}

#[tokio::test]
async fn reconnects_and_restores_subscriptions() {
    let Some(broker) = Mosquitto::start().await else {
        return;
    };
    let a = broker.connect("a").await;
    let mut events = a.events();
    let mut sub = a.subscribe("t/#", QoS::AtLeastOnce).await.unwrap();

    let port = broker.kill().await;
    let event = within(events.recv()).await.unwrap();
    assert!(
        matches!(event, ConnectionEvent::Disconnected { .. }),
        "{event:?}"
    );
    assert_eq!(a.state(), ConnectionState::Disconnected);

    // The restarted broker has no session: the subscription must be restored
    // by the client.
    let broker = Mosquitto::start_on(port).await.unwrap();
    let event = within(events.recv()).await.unwrap();
    assert!(
        matches!(event, ConnectionEvent::Connected { .. }),
        "{event:?}"
    );

    let b = broker.connect("b").await;
    let message = within(async {
        loop {
            b.publish("t/after", "2", QoS::AtLeastOnce, false)
                .await
                .unwrap();
            if let Ok(message) = timeout(Duration::from_millis(100), sub.recv()).await {
                return message.unwrap();
            }
        }
    })
    .await;
    assert_eq!(message.payload, "2");
}

#[tokio::test]
async fn last_will_when_dropped() {
    let Some(broker) = Mosquitto::start().await else {
        return;
    };
    let observer = broker.connect("observer").await;
    let mut status = observer
        .subscribe("status/#", QoS::AtLeastOnce)
        .await
        .unwrap();

    let mut options = broker.options("device");
    options.last_will = Some(LastWill::new(
        "status/device",
        "lost",
        QoS::AtLeastOnce,
        false,
    ));
    let device = Client::connect(&options);
    within(device.wait_connected()).await.unwrap();
    // Let the observer's SUBSCRIBE reach the broker.
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(device);

    let message = within(status.recv()).await.unwrap();
    assert_eq!(message.topic, "status/device");
    assert_eq!(message.payload, "lost");
}

/// A clean disconnect must reach the broker even while messages are still
/// arriving: closing a socket with unread data resets the connection, and
/// the broker then drops the DISCONNECT and publishes the last will.
#[tokio::test]
async fn no_last_will_after_disconnect() {
    let Some(broker) = Mosquitto::start().await else {
        return;
    };
    let observer = broker.connect("observer").await;
    let mut status = observer
        .subscribe("status/#", QoS::AtLeastOnce)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    for i in 0..20 {
        let mut options = broker.options("device");
        options.last_will = Some(LastWill::new(
            "status/device",
            "lost",
            QoS::AtLeastOnce,
            false,
        ));
        let device = Client::connect(&options);
        within(device.wait_connected()).await.unwrap();
        let _noise = device.subscribe("noise", QoS::AtMostOnce).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        for _ in 0..20 {
            observer
                .publish("noise", vec![0; 1024], QoS::AtMostOnce, false)
                .await
                .unwrap();
        }
        device
            .publish("status/device", format!("bye {i}"), QoS::AtLeastOnce, false)
            .await
            .unwrap();
        device.disconnect().await;
        drop(device);
        let message = within(status.recv()).await.unwrap();
        assert_eq!(message.payload, format!("bye {i}"));
    }
    // No will may follow any of the clean disconnects.
    let late = timeout(Duration::from_millis(300), status.recv()).await;
    assert!(late.is_err(), "unexpected {late:?}");
}
