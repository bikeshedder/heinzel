//! `#[derive(Device)]` and `#[derive(Entities)]` against the in-memory
//! broker.
#![cfg(feature = "derive")]
// Not every handle is used by the tests.
#![allow(dead_code)]

use std::time::Duration;

use heinzel_sdk::{
    Button, Category, Commands, Control, Device, DeviceBuilder, Entities, Info, Running, Sensor,
    Settings,
    mqtt::{Client, MemoryBroker, Options, QoS},
    vocabulary::unit::{UnitOfElectricCurrent, UnitOfPower, UnitOfTemperature},
};
use serde_json::{Value as Json, json};

const SHORT: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq)]
enum ChargingState {
    Ready,
    Active,
}

heinzel_sdk::value_enum!(ChargingState {
    Ready => "ready",
    Active => "active",
});

#[derive(Debug, PartialEq)]
enum WallboxCommand {
    Enable(bool),
    SetCurrent(u16),
    Unlock,
}

#[derive(Device)]
#[device(manufacturer = "KEBA", model = "P30", command = WallboxCommand)]
struct Wallbox {
    charging_state: Sensor<ChargingState>,
    #[entity(name = "Power", unit = UnitOfPower::Watt)]
    power: Sensor<f64>,
    #[entity(command = WallboxCommand::Enable, restore_or = true)]
    enabled: Control<bool>,
    #[entity(
        command = WallboxCommand::SetCurrent,
        unit = UnitOfElectricCurrent::Milliampere,
        range = 6000..=16000,
        step = 100,
        category = Category::Config,
    )]
    charging_current: Control<u16>,
    #[entity(id = "unlock", name = "Unlock plug", command = WallboxCommand::Unlock)]
    unlock_plug: Button,
}

/// A group without commands.
#[derive(Entities)]
struct Thermometer {
    #[entity(unit = UnitOfTemperature::Celsius)]
    temperature: Sensor<f64>,
}

#[derive(Debug, PartialEq)]
enum Relay {
    One(bool),
    Two(bool),
    /// Not from an entity: the integration's own.
    Poll,
}

/// A group with commands.
#[derive(Entities)]
#[entities(command = Relay)]
struct Relays {
    #[entity(command = Relay::One)]
    relay_1: Control<bool>,
    #[entity(command = |on: bool| Relay::Two(!on), name = "Relay 2 (inverted)")]
    relay_2: Control<bool>,
}

async fn start<D: Device>(builder: DeviceBuilder<D>, broker: &MemoryBroker) -> Running<D> {
    let settings = Settings::memory(broker).restore_timeout(SHORT);
    let settings = settings.home_assistant();
    builder.start(settings).await.unwrap()
}

async fn send(broker: &MemoryBroker, messages: &[(&str, &str)]) {
    let other: Client = broker.connect(&Options::new("observer", "memory"));
    for &(topic, payload) in messages {
        other
            .publish(topic, payload.to_owned(), QoS::AtLeastOnce, false)
            .await
            .unwrap();
    }
}

async fn received<C>(commands: &mut Commands<C>) -> Vec<C> {
    let mut received = Vec::new();
    while let Ok(Some(command)) = tokio::time::timeout(SHORT, commands.recv()).await {
        received.push(command);
    }
    received
}

/// The Home Assistant discovery payload of a device.
fn discovery(broker: &MemoryBroker, device: &str) -> Json {
    let message = broker
        .retained(&format!("homeassistant/device/{device}/config"))
        .unwrap();
    serde_json::from_slice(&message.payload).unwrap()
}

#[tokio::test]
async fn fields_become_entities_and_commands() {
    let broker = MemoryBroker::new();
    let builder = Wallbox::builder("wallbox").info(Info::new().model("P30 X"));
    let Running {
        entities: wallbox,
        mut commands,
        ..
    } = start(builder, &broker).await;

    assert_eq!(wallbox.enabled.get(), Some(true), "restored default");
    assert_eq!(
        received(&mut commands).await,
        [WallboxCommand::Enable(true)]
    );
    wallbox.charging_state.publish(ChargingState::Ready);
    assert_eq!(wallbox.unlock_plug.id(), "unlock");

    send(
        &broker,
        &[
            ("wallbox/command/enabled", "false"),
            ("wallbox/command/charging_current", "20000"),
            ("wallbox/command/charging_current", "10000"),
            ("wallbox/command/unlock", "PRESS"),
        ],
    )
    .await;
    assert_eq!(
        received(&mut commands).await,
        [
            WallboxCommand::Enable(false),
            WallboxCommand::SetCurrent(10000),
            WallboxCommand::Unlock,
        ]
    );

    {
        let discovery = discovery(&broker, "wallbox");
        assert_eq!(discovery["device"]["manufacturer"], "KEBA");
        assert_eq!(discovery["device"]["model"], "P30 X", "the builder wins");
        let components = &discovery["components"];
        assert_eq!(components["charging_state"]["device_class"], "enum");
        assert_eq!(
            components["charging_state"]["options"],
            json!(["ready", "active"])
        );
        assert_eq!(components["power"]["name"], "Power");
        let current = &components["charging_current"];
        assert_eq!(current["platform"], "number");
        assert_eq!(current["entity_category"], "config");
        assert_eq!(current["unit_of_measurement"], "mA");
        assert_eq!(current["device_class"], "current");
        assert_eq!(
            [&current["min"], &current["max"], &current["step"]],
            [&json!(6000.0), &json!(16000.0), &json!(100.0)]
        );
        assert_eq!(components["unlock"]["name"], "Unlock plug");
    }
}

#[tokio::test]
async fn groups_compose_into_a_device() {
    #[derive(Debug, PartialEq)]
    enum Command {
        Relay(Relay),
    }

    #[derive(Device)]
    #[device(command = Command)]
    struct Board;

    let broker = MemoryBroker::new();
    let mut builder = Board::builder("board");
    let _relays = builder.entities_with::<Relays>(Command::Relay);
    let thermometer = builder.entities_with::<Thermometer>(|never| match never {});
    let Running { mut commands, .. } = start(builder, &broker).await;
    thermometer.temperature.publish(21.5);

    send(
        &broker,
        &[
            ("board/command/relay_1", "true"),
            ("board/command/relay_2", "true"),
        ],
    )
    .await;
    assert_eq!(
        received(&mut commands).await,
        [
            Command::Relay(Relay::One(true)),
            Command::Relay(Relay::Two(false)),
        ]
    );
}

#[tokio::test]
async fn devices_without_commands() {
    #[derive(Device)]
    struct Meter {
        power: Sensor<f64>,
    }

    let broker = MemoryBroker::new();
    let Running {
        entities: meter,
        mut commands,
        ..
    } = start(Meter::builder("meter"), &broker).await;
    meter.power.publish(1.5);
    assert!(commands.recv().await.is_none());
}

#[tokio::test]
async fn derived_children() {
    #[derive(Debug, PartialEq)]
    enum Command {
        Setpoint(f64),
    }

    #[derive(Device)]
    #[device(name = "Gateway", command = Command)]
    struct Gateway;

    #[derive(Device)]
    #[device(command = Command)]
    struct Circuit {
        flow: Sensor<f64>,
        #[entity(command = Command::Setpoint, range = 15.0..=28.0)]
        setpoint: Control<f64>,
    }

    let broker = MemoryBroker::new();
    let mut gateway = Gateway::builder("gateway");
    let hc1 = gateway.child(Circuit::builder("hc1").name("Heating circuit 1"));
    let Running { mut commands, .. } = start(gateway, &broker).await;
    hc1.flow.publish(34.5);

    send(&broker, &[("gateway/command/hc1/setpoint", "21.5")]).await;
    assert_eq!(received(&mut commands).await, [Command::Setpoint(21.5)]);
    assert_eq!(
        discovery(&broker, "gateway_hc1")["device"]["via_device"],
        "heinzel_gateway"
    );
}
