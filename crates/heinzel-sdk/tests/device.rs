//! Devices against the in-memory broker.

use std::time::Duration;

use heinzel_sdk::{
    Category, Commands, Device, DeviceBuilder, DynValue, Error, Running, Sensor, Settings, State,
    mqtt::{Client, MemoryBroker, Options, QoS},
    vocabulary::{
        SensorDeviceClass,
        unit::{UnitOfElectricCurrent, UnitOfEnergy, UnitOfPower, UnitOfTemperature},
    },
};
use serde_json::{Value as Json, json};

const SHORT: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Off,
    Eco,
    Boost,
}

heinzel_sdk::value_enum!(Mode {
    Off => "off",
    Eco => "eco",
    Boost => "boost",
});

/// The commands of the test devices.
#[derive(Clone, Debug, PartialEq)]
enum Cmd {
    Current(u16),
    Enabled(bool),
    Mode(Mode),
    Unlock,
}

/// A device whose entities each test adds.
#[derive(Debug)]
struct Dev;

impl Device for Dev {
    type Command = Cmd;

    fn builder(id: impl Into<String>) -> DeviceBuilder<Self> {
        DeviceBuilder::new(id, |_| Dev)
    }
}

/// How the tests start devices.
fn settings(broker: &MemoryBroker) -> Settings {
    Settings::memory(broker).restore_timeout(SHORT)
}

async fn start<D: Device>(builder: DeviceBuilder<D>, broker: &MemoryBroker) -> Running<D> {
    builder.start(settings(broker)).await.unwrap()
}

fn observer(broker: &MemoryBroker) -> Client {
    broker.connect(&Options::new("observer", "memory"))
}

async fn send(broker: &MemoryBroker, messages: &[(&str, &str)], retain: bool) {
    let other = observer(broker);
    for &(topic, payload) in messages {
        other
            .publish(topic, payload.to_owned(), QoS::AtLeastOnce, retain)
            .await
            .unwrap();
    }
}

fn retained(broker: &MemoryBroker, topic: &str) -> Option<String> {
    broker
        .retained(topic)
        .map(|message| String::from_utf8(message.payload.to_vec()).unwrap())
}

/// The commands that arrive within [`SHORT`].
async fn received<C>(commands: &mut Commands<C>) -> Vec<C> {
    let mut received = Vec::new();
    while let Ok(Some(command)) = tokio::time::timeout(SHORT, commands.recv()).await {
        received.push(command);
    }
    received
}

#[tokio::test]
async fn publishes_availability_and_values() {
    let broker = MemoryBroker::new();
    let mut builder = Dev::builder("meter")
        .name("Main meter")
        .manufacturer("Acme");
    let power: State<f64> = builder
        .sensor("power")
        .name("Power")
        .unit(UnitOfPower::Watt)
        .into();
    let energy: State<f64> = builder
        .sensor("energy")
        .unit(UnitOfEnergy::KiloWattHour)
        .into();
    let mode: State<Mode> = builder
        .control("mode", Cmd::Mode)
        .category(Category::Config)
        .into();
    builder
        .button("reset", || Cmd::Unlock)
        .category(Category::Diagnostic);

    // Published before start: sent on start.
    power.publish(100.0);
    let _running = start(builder, &broker).await;

    assert_eq!(retained(&broker, "meter/availability").unwrap(), "online");
    assert_eq!(retained(&broker, "meter/state/power").unwrap(), "100");
    assert_eq!(retained(&broker, "meter/state/energy"), None);

    energy.publish(1234.5);
    mode.publish(Mode::Eco);
    assert_eq!(retained(&broker, "meter/state/energy").unwrap(), "1234.5");
    assert_eq!(retained(&broker, "meter/state/mode").unwrap(), "eco");
}

#[tokio::test]
async fn unchanged_values_are_not_republished() {
    let broker = MemoryBroker::new();
    let mut builder = Dev::builder("meter");
    let power: State<u32> = builder.sensor("power").into();
    let _running = start(builder, &broker).await;
    let mut values = observer(&broker)
        .subscribe("meter/state/power", QoS::AtLeastOnce)
        .await
        .unwrap();

    for value in [1, 1, 2, 2, 2, 1] {
        power.publish(value);
    }
    let mut received = Vec::new();
    while let Ok(Some(message)) = tokio::time::timeout(SHORT, values.recv()).await {
        received.push(String::from_utf8(message.payload.to_vec()).unwrap());
    }
    assert_eq!(received, ["1", "2", "1"]);
    assert_eq!(power.get(), Some(1));
}

#[tokio::test]
async fn clear_deletes_the_retained_value() {
    let broker = MemoryBroker::new();
    let mut builder = Dev::builder("hc1");
    let temperature: State<f64> = builder.sensor("temperature").into();
    let mode: Sensor<String> = builder.sensor("mode").into();
    let _running = start(builder, &broker).await;
    let mut values = observer(&broker)
        .subscribe("hc1/state/temperature", QoS::AtLeastOnce)
        .await
        .unwrap();

    temperature.publish(21.5);
    temperature.clear();
    assert_eq!(temperature.get(), None);
    assert_eq!(retained(&broker, "hc1/state/temperature"), None);
    temperature.clear();
    temperature.publish(21.5);
    let mut received = Vec::new();
    while let Ok(Some(message)) = tokio::time::timeout(SHORT, values.recv()).await {
        received.push(String::from_utf8(message.payload.to_vec()).unwrap());
    }
    assert_eq!(received, ["21.5", "", "21.5"]);
    assert_eq!(temperature.get(), Some(21.5));

    // Every payload of a text is a value.
    mode.publish("auto".to_owned());
    mode.clear();
    assert_eq!(mode.get().as_deref(), Some("auto"));
    tokio::time::sleep(SHORT).await;
    assert_eq!(retained(&broker, "hc1/state/mode").as_deref(), Some("auto"));
}

#[tokio::test]
async fn restores_retained_values_or_defaults_as_commands() {
    let broker = MemoryBroker::new();
    send(
        &broker,
        &[
            ("wallbox/state/enabled", "false"),
            ("wallbox/state/current", "99999"),
            ("wallbox/state/total", "1234.5"),
        ],
        true,
    )
    .await;

    let mut builder = Dev::builder("wallbox");
    let enabled: State<bool> = builder
        .control("enabled", Cmd::Enabled)
        .restore_or(true)
        .into();
    let current: State<u16> = builder
        .control("current", Cmd::Current)
        .range(6000..=16000)
        .restore_or(16000)
        .into();
    let mode: State<Mode> = builder
        .control("mode", Cmd::Mode)
        .restore_or(Mode::Eco)
        .into();
    let plain: State<bool> = builder.control("plain", Cmd::Enabled).into();
    let total: State<f64> = builder.sensor("total").restore().into();
    let Running { mut commands, .. } = start(builder, &broker).await;

    assert_eq!(enabled.get(), Some(false), "retained value");
    assert_eq!(current.get(), Some(16000), "retained value out of range");
    assert_eq!(mode.get(), Some(Mode::Eco), "nothing retained");
    assert_eq!(plain.get(), None, "no restore");
    assert_eq!(total.get(), Some(1234.5), "sensors restore, too");
    // The integration applies restored values like commands.
    assert_eq!(
        received(&mut commands).await,
        [
            Cmd::Enabled(false),
            Cmd::Current(16000),
            Cmd::Mode(Mode::Eco)
        ]
    );
    // Restored values are published again.
    assert_eq!(retained(&broker, "wallbox/state/mode").unwrap(), "eco");
}

#[tokio::test]
async fn unreachable_broker_starts_with_defaults_without_publishing_them() {
    let mut builder = Dev::builder("wallbox");
    let enabled: State<bool> = builder
        .control("enabled", Cmd::Enabled)
        .restore_or(true)
        .into();
    // Nothing listens on port 1.
    let settings = Settings::new("127.0.0.1").port(1).restore_timeout(SHORT);
    let Running { mut commands, .. } = builder.start(settings).await.unwrap();

    assert_eq!(enabled.get(), Some(true));
    assert_eq!(received(&mut commands).await, [Cmd::Enabled(true)]);
}

#[tokio::test]
async fn commands_are_decoded_checked_and_mapped() {
    let broker = MemoryBroker::new();
    let mut builder = Dev::builder("wallbox");
    let current: State<u16> = builder
        .control("current", Cmd::Current)
        .unit(UnitOfElectricCurrent::Milliampere)
        .range(6000..=16000)
        .step(100)
        .into();
    builder.control("mode", Cmd::Mode);
    let power: State<f64> = builder.sensor("power").into();
    builder.button("unlock", || Cmd::Unlock);
    let Running { mut commands, .. } = start(builder, &broker).await;

    send(
        &broker,
        &[
            ("wallbox/command/current", "99999"),
            ("wallbox/command/current", "abc"),
            ("wallbox/command/current", "10000"),
            ("wallbox/command/mode", "turbo"),
            ("wallbox/command/mode", "boost"),
            ("wallbox/command/power", "1"),
            ("wallbox/command/unknown", "1"),
            ("wallbox/command/unlock", "PRESS"),
        ],
        false,
    )
    .await;

    assert_eq!(
        received(&mut commands).await,
        [Cmd::Current(10000), Cmd::Mode(Mode::Boost), Cmd::Unlock]
    );
    // Commands don't change the state; the device confirms them.
    assert_eq!(current.get(), None);
    assert_eq!(power.get(), None);
}

#[tokio::test]
async fn dynamic_entities() {
    /// A parameter of a catalog as an integration might load it at runtime.
    enum Kind {
        Float { min: f64, max: f64 },
        Enum(Vec<String>),
    }
    struct Param {
        number: u16,
        id: &'static str,
        kind: Kind,
        writable: bool,
    }

    /// The command carries the entity's state.
    struct Write {
        param: u16,
        state: State<DynValue>,
        value: DynValue,
    }

    struct HeatPump;

    impl Device for HeatPump {
        type Command = Write;

        fn builder(id: impl Into<String>) -> DeviceBuilder<Self> {
            DeviceBuilder::new(id, |_| HeatPump)
        }
    }

    let catalog = [
        Param {
            number: 0x0e,
            id: "flow_temperature",
            kind: Kind::Float {
                min: -20.0,
                max: 90.0,
            },
            writable: false,
        },
        Param {
            number: 0x13,
            id: "hot_water_setpoint",
            kind: Kind::Float {
                min: 35.0,
                max: 70.0,
            },
            writable: true,
        },
        Param {
            number: 0x112,
            id: "operating_mode",
            kind: Kind::Enum(vec!["standby".into(), "heating".into(), "cooling".into()]),
            writable: true,
        },
    ];

    let broker = MemoryBroker::new();
    let mut builder = HeatPump::builder("heat_pump");
    let mut states: Vec<(u16, State<DynValue>)> = Vec::new();
    for param in &catalog {
        let number = param.number;
        let write = move |state, value| Write {
            param: number,
            state,
            value,
        };
        let state = match &param.kind {
            Kind::Float { min, max } if param.writable => builder
                .control_dyn::<f64>(param.id, write)
                .unit(UnitOfTemperature::Celsius)
                .range(*min..=*max)
                .into(),
            Kind::Float { .. } => builder
                .sensor::<f64>(param.id)
                .unit(UnitOfTemperature::Celsius)
                .into(),
            Kind::Enum(options) if param.writable => builder
                .control_dyn::<String>(param.id, write)
                .options(options.clone())
                .into(),
            Kind::Enum(options) => builder
                .sensor::<String>(param.id)
                .options(options.clone())
                .into(),
        };
        states.push((number, state));
    }
    let Running { mut commands, .. } = start(builder, &broker).await;

    states[0].1.publish(DynValue::Float(31.5));
    states[2].1.publish("heating".into());
    states[0].1.publish("warm".into());
    assert_eq!(
        retained(&broker, "heat_pump/state/flow_temperature").unwrap(),
        "31.5"
    );
    assert_eq!(
        retained(&broker, "heat_pump/state/operating_mode").unwrap(),
        "heating"
    );
    assert_eq!(states[0].1.get(), Some(DynValue::Float(31.5)));

    send(
        &broker,
        &[
            ("heat_pump/command/hot_water_setpoint", "90"),
            ("heat_pump/command/hot_water_setpoint", "warm"),
            ("heat_pump/command/hot_water_setpoint", "48.5"),
            ("heat_pump/command/operating_mode", "turbo"),
            ("heat_pump/command/operating_mode", "cooling"),
            ("heat_pump/command/flow_temperature", "20"),
        ],
        false,
    )
    .await;
    let received = received(&mut commands).await;
    let summary: Vec<_> = received
        .iter()
        .map(|write| (write.param, write.state.id(), write.value.clone()))
        .collect();
    assert_eq!(
        summary,
        [
            (0x13, "hot_water_setpoint", DynValue::Float(48.5)),
            (0x112, "operating_mode", "cooling".into()),
        ]
    );
    // Applying a command: publish through the state it carries.
    for write in received {
        write.state.publish(write.value);
    }
    assert_eq!(
        retained(&broker, "heat_pump/state/hot_water_setpoint").unwrap(),
        "48.5"
    );
    assert_eq!(
        retained(&broker, "heat_pump/state/operating_mode").unwrap(),
        "cooling"
    );
}

#[tokio::test]
async fn retained_commands_are_ignored() {
    let broker = MemoryBroker::new();
    send(&broker, &[("lamp/command/on", "true")], true).await;
    let mut builder = Dev::builder("lamp");
    builder.control("on", Cmd::Enabled);
    let Running { mut commands, .. } = start(builder, &broker).await;
    assert_eq!(received(&mut commands).await, []);
}

#[tokio::test]
async fn commands_stay_open_without_controls() {
    // Controls can be added at runtime; `Meter`s in `derive.rs` have
    // `Infallible` commands, which end right away.
    let broker = MemoryBroker::new();
    let mut builder = Dev::builder("thermometer");
    builder.sensor::<f64>("temperature");
    let Running { mut commands, .. } = start(builder, &broker).await;
    assert!(tokio::time::timeout(SHORT, commands.recv()).await.is_err());
}

#[tokio::test]
async fn stop_publishes_offline_and_ends_commands() {
    let broker = MemoryBroker::new();
    let mut builder = Dev::builder("lamp");
    builder.control("on", Cmd::Enabled);
    let Running {
        mut commands,
        handle,
        ..
    } = start(builder, &broker).await;
    handle.stop().await;
    assert_eq!(retained(&broker, "lamp/availability").unwrap(), "offline");
    assert_eq!(commands.recv().await, None);
}

#[tokio::test]
async fn dropping_the_handle_keeps_the_device_running() {
    let broker = MemoryBroker::new();
    let mut builder = Dev::builder("lamp");
    builder.control("on", Cmd::Enabled);
    let Running { mut commands, .. } = start(builder, &broker).await;

    send(&broker, &[("lamp/command/on", "true")], false).await;
    assert_eq!(received(&mut commands).await, [Cmd::Enabled(true)]);
    assert_eq!(retained(&broker, "lamp/availability").unwrap(), "online");
}

#[tokio::test]
async fn the_client_id_is_the_device_id() {
    let broker = MemoryBroker::new();
    let Running { handle, .. } = start(Dev::builder("lamp"), &broker).await;
    assert_eq!(handle.client().client_id(), "lamp");
}

#[tokio::test]
async fn rejects_invalid_and_duplicate_ids() {
    let broker = MemoryBroker::new();
    let result = Dev::builder("Bad_ID").start(settings(&broker)).await;
    assert!(matches!(result, Err(Error::InvalidId(_))));

    for id in ["power/total", "active-power", "power__total", "_power"] {
        let mut builder = Dev::builder("ok");
        builder.sensor::<f64>(id);
        let result = builder.start(settings(&broker)).await;
        assert!(matches!(result, Err(Error::InvalidId(_))), "{id}");
    }

    let mut builder = Dev::builder("ok");
    builder.sensor::<u16>("current");
    builder.control("current", Cmd::Current);
    let result = builder.start(settings(&broker)).await;
    assert!(matches!(
        result,
        Err(Error::DuplicateEntity { device, entity }) if device == "ok" && entity == "current"
    ));
}

#[tokio::test]
async fn rejects_invalid_entities() {
    async fn reason(define: impl FnOnce(&mut DeviceBuilder<Dev>)) -> String {
        let mut builder = Dev::builder("dev");
        define(&mut builder);
        match builder.start(settings(&MemoryBroker::new())).await {
            Err(Error::InvalidEntity { reason, .. }) => reason,
            other => panic!("expected an invalid entity, got {other:?}"),
        }
    }

    assert_eq!(
        reason(|b| {
            // From a configuration file, say.
            let (min, max) = (16000, 6000);
            b.control("current", Cmd::Current).range(min..=max);
        })
        .await,
        "the range 16000..=6000 is empty"
    );
    assert_eq!(
        reason(|b| {
            b.control("current", Cmd::Current).step(0);
        })
        .await,
        "the step 0 is not positive"
    );
    assert_eq!(
        reason(|b| {
            b.control("current", Cmd::Current)
                .range(6000..=16000)
                .restore_or(0);
        })
        .await,
        "invalid restore default: \"0\" is out of range 6000..=16000"
    );
    assert_eq!(
        reason(|b| {
            b.sensor::<String>("mode").options(["a", "b", "a"]);
        })
        .await,
        "duplicate option \"a\""
    );
    assert_eq!(
        reason(|b| {
            b.sensor::<String>("mode").options(Vec::<String>::new());
        })
        .await,
        "no options"
    );
    assert_eq!(
        reason(|b| {
            b.sensor::<String>("mode").options(["auto", "None"]);
        })
        .await,
        "the option \"None\" means unknown to Home Assistant"
    );
    assert_eq!(
        reason(|b| {
            b.sensor::<f64>("hc1");
            b.child(Dev::builder("hc1"));
        })
        .await,
        "a child device has the same ID, and its topics start with the entity's"
    );
    for id in [
        "number.outside_temp",
        "sensor.Outside",
        "sensor.a__b",
        "outside_temp",
        "sensor.a.b",
    ] {
        let message = reason(|b| {
            b.sensor::<f64>("outside_temp").default_entity_id(id);
        })
        .await;
        assert!(
            message.starts_with("the default entity ID"),
            "{id}: {message}"
        );
    }
}

#[tokio::test]
async fn no_id_is_reserved() {
    let broker = MemoryBroker::new();
    let mut builder = Dev::builder("dev");
    let entities: Vec<Sensor<bool>> = ["availability", "state", "command"]
        .into_iter()
        .map(|id| builder.sensor(id).into())
        .collect();
    let _running = start(builder, &broker).await;
    for entity in &entities {
        entity.publish(true);
    }
    tokio::time::sleep(SHORT).await;
    assert_eq!(
        retained(&broker, "dev/availability").as_deref(),
        Some("online")
    );
    for id in ["availability", "state", "command"] {
        let topic = format!("dev/state/{id}");
        assert_eq!(retained(&broker, &topic).as_deref(), Some("true"), "{id}");
    }
}

#[tokio::test]
async fn children_are_devices_of_their_own() {
    let broker = MemoryBroker::new();
    let mut gateway = Dev::builder("gateway").name("Gateway");
    gateway.sensor::<bool>("connected");
    let mut circuit = Dev::builder("hc1").name("Heating circuit 1");
    circuit.control("setpoint", Cmd::Current).restore_or(20);
    let mut valve = Dev::builder("valve");
    let valve_position: State<f64> = valve.sensor("position").into();
    circuit.child(valve);
    gateway.child(circuit);
    let mut circuit = Dev::builder("hc2");
    circuit.control("setpoint", Cmd::Current);
    gateway.child(circuit);
    send(&broker, &[("gateway/state/hc1/setpoint", "22")], true).await;
    let Running {
        mut commands,
        handle,
        ..
    } = start(gateway, &broker).await;

    assert_eq!(handle.id().as_str(), "gateway");
    // One availability for all: only the root has one.
    assert_eq!(
        retained(&broker, "gateway/availability").as_deref(),
        Some("online")
    );
    assert_eq!(retained(&broker, "gateway/state/hc1/availability"), None);
    valve_position.publish(0.5);
    assert_eq!(
        retained(&broker, "gateway/state/hc1/valve/position").as_deref(),
        Some("0.5")
    );
    // Restored from the child's own topic.
    assert_eq!(
        retained(&broker, "gateway/state/hc1/setpoint").as_deref(),
        Some("22")
    );
    assert_eq!(received(&mut commands).await, [Cmd::Current(22)]);

    send(
        &broker,
        &[
            ("gateway/command/hc2/setpoint", "18"),
            ("gateway/command/hc1/setpoint", "21"),
        ],
        false,
    )
    .await;
    let mut received = received(&mut commands).await;
    received.sort_by_key(|command| format!("{command:?}"));
    assert_eq!(received, [Cmd::Current(18), Cmd::Current(21)]);
}

#[tokio::test]
async fn children_map_their_commands() {
    #[derive(Clone, Debug, PartialEq)]
    enum Root {
        Circuit(Cmd),
    }

    struct Gateway;

    impl Device for Gateway {
        type Command = Root;

        fn builder(id: impl Into<String>) -> DeviceBuilder<Self> {
            DeviceBuilder::new(id, |_| Gateway)
        }
    }

    let broker = MemoryBroker::new();
    let mut gateway = Gateway::builder("gateway");
    let mut circuit = Dev::builder("hc1");
    circuit.control("enabled", Cmd::Enabled);
    gateway.child_with(circuit, Root::Circuit);
    let Running { mut commands, .. } = start(gateway, &broker).await;

    send(&broker, &[("gateway/command/hc1/enabled", "true")], false).await;
    assert_eq!(
        received(&mut commands).await,
        [Root::Circuit(Cmd::Enabled(true))]
    );
}

#[tokio::test]
async fn ids_are_used_unchanged() {
    let broker = MemoryBroker::new();
    let mut gateway = Dev::builder("thermagate");
    let mut hg1 = Dev::builder("hg1");
    hg1.sensor::<f64>("energy_hp_total");
    gateway.child(hg1);
    // The same Home Assistant IDs as `energy_hp_total` of `hg1`: a warning,
    // not an error, as the topics differ.
    gateway.sensor::<f64>("hg1_energy_hp_total");
    let _running = gateway
        .start(settings(&broker).home_assistant())
        .await
        .unwrap();

    let topic = "homeassistant/device/thermagate_hg1/config";
    let payload: Json = serde_json::from_str(&retained(&broker, topic).unwrap()).unwrap();
    let component = &payload["components"]["energy_hp_total"];
    assert_eq!(component["unique_id"], "thermagate_hg1_energy_hp_total");
    assert_eq!(
        component["default_entity_id"],
        "sensor.thermagate_hg1_energy_hp_total"
    );
    assert_eq!(payload["device"]["identifiers"], json!(["thermagate_hg1"]));
}

#[tokio::test]
async fn rejects_duplicate_children() {
    let broker = MemoryBroker::new();
    let mut gateway = Dev::builder("gateway");
    gateway.child(Dev::builder("hc1"));
    gateway.child(Dev::builder("hc1"));
    let result = gateway.start(settings(&broker)).await;
    assert!(matches!(result, Err(Error::DuplicateDevice(id)) if id == "gateway_hc1"));
}

mod hass {
    use super::*;

    /// The components of a device's discovery payload.
    fn components(broker: &MemoryBroker, device: &str) -> Json {
        let topic = format!("homeassistant/device/{device}/config");
        let payload: Json = serde_json::from_str(&retained(broker, &topic).unwrap()).unwrap();
        payload["components"].clone()
    }

    #[tokio::test]
    async fn units_imply_classes_unless_explicit() {
        let broker = MemoryBroker::new();
        let mut builder = Dev::builder("battery");
        builder
            .sensor::<f64>("charged")
            .unit(UnitOfEnergy::KiloWattHour);
        builder
            .sensor::<f64>("stored")
            .unit(UnitOfEnergy::KiloWattHour)
            .device_class(SensorDeviceClass::EnergyStorage)
            .state_class(heinzel_sdk::vocabulary::StateClass::Measurement);
        let _running = start(builder, &broker).await;
        let components = components(&broker, "battery");
        assert_eq!(components["charged"]["device_class"], "energy");
        assert_eq!(components["charged"]["state_class"], "total_increasing");
        assert_eq!(components["stored"]["device_class"], "energy_storage");
        assert_eq!(components["stored"]["state_class"], "measurement");
    }

    /// Yields to the device's background tasks.
    async fn settle() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    async fn start<D: Device>(builder: DeviceBuilder<D>, broker: &MemoryBroker) -> Running<D> {
        builder
            .start(settings(broker).home_assistant())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn announces_device_discovery() {
        let broker = MemoryBroker::new();
        let mut builder = Dev::builder("wallbox").name("Wallbox").manufacturer("KEBA");
        builder
            .sensor::<f64>("power")
            .name("Power")
            .unit(UnitOfPower::Watt)
            .hass(|component| {
                if let heinzel_sdk::hass::Component::Sensor(sensor) = component {
                    sensor.icon = Some("mdi:ev-station".into());
                }
            });
        builder.sensor::<bool>("plugged");
        builder
            .control("current", Cmd::Current)
            .range(6000..=16000)
            .step(100)
            .unit(UnitOfElectricCurrent::Milliampere)
            .category(Category::Config);
        builder.control("enabled", Cmd::Enabled);
        builder.control("mode", Cmd::Mode);
        builder.sensor::<f64>("limit").category(Category::Config);
        let _running = start(builder, &broker).await;

        let payload: Json = serde_json::from_str(
            &retained(&broker, "homeassistant/device/wallbox/config").unwrap(),
        )
        .unwrap();
        assert_eq!(payload["device"]["identifiers"], json!(["wallbox"]));
        assert_eq!(payload["origin"]["name"], "heinzel");
        assert_eq!(
            payload["availability"],
            json!([{"topic": "wallbox/availability"}])
        );
        let components = &payload["components"];
        assert_eq!(
            components["power"],
            json!({
                "platform": "sensor",
                "name": "Power",
                "unique_id": "wallbox_power",
                "default_entity_id": "sensor.wallbox_power",
                "state_topic": "wallbox/state/power",
                "unit_of_measurement": "W",
                "device_class": "power",
                "state_class": "measurement",
                "icon": "mdi:ev-station",
                "value_template": "{{ value if value else None }}",
            })
        );
        assert_eq!(components["plugged"]["platform"], "binary_sensor");
        assert_eq!(components["plugged"]["payload_on"], "true");
        assert_eq!(components["current"]["platform"], "number");
        assert_eq!(components["current"]["device_class"], "current");
        assert_eq!(components["current"]["entity_category"], "config");
        assert_eq!(components["current"]["min"], 6000.0);
        assert_eq!(
            components["current"]["command_topic"],
            "wallbox/command/current"
        );
        assert_eq!(components["enabled"]["platform"], "switch");
        assert_eq!(components["mode"]["platform"], "select");
        assert_eq!(
            components["mode"]["options"],
            json!(["off", "eco", "boost"])
        );
        // Home Assistant rejects `config` for sensors.
        assert_eq!(components["limit"].get("entity_category"), None);
    }

    #[tokio::test]
    async fn runtime_options_become_selects() {
        let broker = MemoryBroker::new();
        let mut builder = Dev::builder("pump");
        builder
            .control("mode", |mode: String| Cmd::Enabled(mode == "on"))
            .options(["off", "on"]);
        builder
            .sensor::<String>("state")
            .options(["idle", "running"]);
        let _running = start(builder, &broker).await;

        let payload: Json =
            serde_json::from_str(&retained(&broker, "homeassistant/device/pump/config").unwrap())
                .unwrap();
        let components = &payload["components"];
        assert_eq!(components["mode"]["platform"], "select");
        assert_eq!(components["mode"]["options"], json!(["off", "on"]));
        assert_eq!(components["state"]["device_class"], "enum");
    }

    #[tokio::test]
    async fn children_are_linked_to_their_parent() {
        let broker = MemoryBroker::new();
        let mut gateway = Dev::builder("gateway");
        let mut circuit = Dev::builder("hc1");
        circuit.sensor::<f64>("flow");
        circuit.child(Dev::builder("valve"));
        gateway.child(circuit);
        let _running = start(gateway, &broker).await;

        let payload: Json = serde_json::from_str(
            &retained(&broker, "homeassistant/device/gateway_hc1/config").unwrap(),
        )
        .unwrap();
        assert_eq!(payload["device"]["identifiers"], json!(["gateway_hc1"]));
        assert_eq!(payload["device"]["via_device"], "gateway");
        assert_eq!(payload["availability"][0]["topic"], "gateway/availability");
        assert_eq!(
            payload["components"]["flow"]["state_topic"],
            "gateway/state/hc1/flow"
        );
        let valve: Json = serde_json::from_str(
            &retained(&broker, "homeassistant/device/gateway_hc1_valve/config").unwrap(),
        )
        .unwrap();
        assert_eq!(valve["device"]["via_device"], "gateway_hc1");
    }

    #[tokio::test]
    async fn reannounces_when_home_assistant_comes_online() {
        let broker = MemoryBroker::new();
        let mut builder = Dev::builder("lamp");
        builder.control("on", Cmd::Enabled);
        let _running = start(builder, &broker).await;
        let topic = "homeassistant/device/lamp/config";
        send(&broker, &[(topic, "")], true).await;
        assert_eq!(retained(&broker, topic), None);

        send(&broker, &[("homeassistant/status", "online")], false).await;
        settle().await;
        assert!(retained(&broker, topic).is_some());
    }

    #[tokio::test]
    async fn custom_discovery_prefix_and_status_topic() {
        let broker = MemoryBroker::new();
        let mut builder = Dev::builder("lamp");
        builder.control("on", Cmd::Enabled);
        let _running = builder
            .start(settings(&broker).home_assistant_with("ha", "ha/birth"))
            .await
            .unwrap();
        let topic = "ha/device/lamp/config";
        assert!(retained(&broker, topic).is_some());
        assert_eq!(retained(&broker, "homeassistant/device/lamp/config"), None);
        send(&broker, &[(topic, "")], true).await;

        send(&broker, &[("homeassistant/status", "online")], false).await;
        settle().await;
        assert_eq!(retained(&broker, topic), None);

        send(&broker, &[("ha/birth", "online")], false).await;
        settle().await;
        assert!(retained(&broker, topic).is_some());
    }

    #[tokio::test]
    async fn overridden_default_entity_id() {
        let broker = MemoryBroker::new();
        let mut builder = Dev::builder("hg1");
        builder
            .sensor::<f64>("outside_temp")
            .default_entity_id("sensor.altherma_hg1_outside_temp");
        let _running = builder
            .start(settings(&broker).home_assistant())
            .await
            .unwrap();
        let component = &components(&broker, "hg1")["outside_temp"];
        assert_eq!(
            component["default_entity_id"],
            "sensor.altherma_hg1_outside_temp"
        );
        assert_eq!(component["unique_id"], "hg1_outside_temp");
    }

    #[tokio::test]
    async fn empty_payloads_are_unknown_except_for_text() {
        let broker = MemoryBroker::new();
        let mut builder = Dev::builder("dev");
        builder.sensor::<f64>("temperature");
        builder.sensor::<bool>("running");
        builder.sensor::<String>("state").options(["on", "off"]);
        builder.control("mode", Cmd::Mode);
        builder.sensor::<String>("message");
        builder.control_dyn::<String>("label", |_, _| Cmd::Unlock);
        let _running = builder
            .start(settings(&broker).home_assistant())
            .await
            .unwrap();
        let components = components(&broker, "dev");
        for id in ["temperature", "running", "state", "mode"] {
            assert_eq!(
                components[id]["value_template"], "{{ value if value else None }}",
                "{id}"
            );
        }
        for id in ["message", "label"] {
            assert_eq!(components[id]["value_template"], Json::Null, "{id}");
        }
    }
}

/// Entities and children added and removed at runtime.
mod runtime {
    use heinzel_sdk::{Control, mqtt::Subscription};

    use super::*;

    /// Longer than the delay of the discovery after changes.
    const DISCOVERY: Duration = Duration::from_millis(400);

    async fn start<D: Device>(builder: DeviceBuilder<D>, broker: &MemoryBroker) -> Running<D> {
        builder
            .start(settings(broker).home_assistant())
            .await
            .unwrap()
    }

    /// A gateway with the child `hc1`.
    fn gateway() -> DeviceBuilder<Dev> {
        let mut builder = Dev::builder("gateway");
        builder.sensor::<bool>("connected");
        let mut hc1 = Dev::builder("hc1");
        hc1.sensor::<f64>("flow");
        builder.child(hc1);
        builder
    }

    /// Subscribes to the discovery of `device`, past its retained one.
    async fn discoveries(broker: &MemoryBroker, device: &str) -> Subscription {
        let mut subscription = observer(broker)
            .subscribe(
                format!("homeassistant/device/{device}/config"),
                QoS::AtLeastOnce,
            )
            .await
            .unwrap();
        while let Ok(Some(_)) = tokio::time::timeout(SHORT, subscription.recv()).await {}
        subscription
    }

    /// The components of the discovery messages that arrive within
    /// [`DISCOVERY`]; `null` for an empty payload.
    async fn announced(subscription: &mut Subscription) -> Vec<Json> {
        let mut announced = Vec::new();
        while let Ok(Some(message)) = tokio::time::timeout(DISCOVERY, subscription.recv()).await {
            announced.push(match message.payload.is_empty() {
                true => Json::Null,
                false => {
                    serde_json::from_slice::<Json>(&message.payload).unwrap()["components"].clone()
                }
            });
        }
        announced
    }

    fn keys(components: &Json) -> Vec<&str> {
        components
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect()
    }

    #[tokio::test]
    async fn adds_entities_to_a_child() {
        let broker = MemoryBroker::new();
        let Running {
            mut commands,
            handle,
            ..
        } = start(gateway(), &broker).await;
        let mut discovery = discoveries(&broker, "gateway_hc1").await;

        let (temperature, _mode): (Sensor<f64>, Control<Mode>) = handle
            .add_entities("gateway_hc1", |set| {
                (
                    set.sensor("temperature")
                        .unit(UnitOfTemperature::Celsius)
                        .into(),
                    set.control("mode", Cmd::Mode).into(),
                )
            })
            .await
            .unwrap();
        temperature.publish(21.5);
        assert_eq!(
            retained(&broker, "gateway/state/hc1/temperature").unwrap(),
            "21.5"
        );

        let announced = announced(&mut discovery).await;
        assert_eq!(announced.len(), 1, "one discovery for both entities");
        assert_eq!(keys(&announced[0]), ["flow", "mode", "temperature"]);
        assert_eq!(
            announced[0]["mode"]["command_topic"],
            "gateway/command/hc1/mode"
        );

        send(&broker, &[("gateway/command/hc1/mode", "eco")], false).await;
        assert_eq!(received(&mut commands).await, [Cmd::Mode(Mode::Eco)]);
    }

    #[tokio::test]
    async fn values_published_while_adding_are_published() {
        let broker = MemoryBroker::new();
        let Running { handle, .. } = start(gateway(), &broker).await;
        handle
            .add_entities("gateway", |set| {
                let level: Sensor<u8> = set.sensor("level").into();
                level.publish(3);
            })
            .await
            .unwrap();
        assert_eq!(retained(&broker, "gateway/state/level").unwrap(), "3");
    }

    #[tokio::test]
    async fn removes_entities() {
        let broker = MemoryBroker::new();
        let mut builder = Dev::builder("lamp");
        let power: Sensor<f64> = builder.sensor("power").into();
        builder.sensor::<u8>("level");
        builder.control("on", Cmd::Enabled);
        let Running {
            mut commands,
            handle,
            ..
        } = start(builder, &broker).await;
        power.publish(5.0);
        assert_eq!(retained(&broker, "lamp/state/power").unwrap(), "5");
        let mut discovery = discoveries(&broker, "lamp").await;

        handle.remove_entity("lamp", "power").await.unwrap();
        handle.remove_entity("lamp", "on").await.unwrap();
        assert_eq!(retained(&broker, "lamp/state/power"), None);
        power.publish(6.0);
        assert_eq!(retained(&broker, "lamp/state/power"), None, "detached");
        send(&broker, &[("lamp/command/on", "true")], false).await;
        assert_eq!(received(&mut commands).await, []);

        let announced_once = announced(&mut discovery).await;
        assert_eq!(announced_once.len(), 1, "one discovery for both");
        assert_eq!(announced_once[0]["on"], json!({"platform": "switch"}));
        assert_eq!(announced_once[0]["power"], json!({"platform": "sensor"}));
        assert_eq!(keys(&announced_once[0]), ["level", "on", "power"]);

        // Later announcements leave them out.
        send(&broker, &[("homeassistant/status", "online")], false).await;
        let later = announced(&mut discovery).await;
        assert_eq!(later.len(), 1);
        assert_eq!(keys(&later[0]), ["level"]);

        assert!(matches!(
            handle.remove_entity("lamp", "power").await,
            Err(Error::UnknownEntity { .. })
        ));
    }

    #[tokio::test]
    async fn adds_and_removes_children() {
        let broker = MemoryBroker::new();
        let Running {
            mut commands,
            handle,
            ..
        } = start(gateway(), &broker).await;

        let mut hc2 = Dev::builder("hc2").name("Heating circuit 2");
        let flow: Sensor<f64> = hc2.sensor("flow").into();
        hc2.button("reset", || Cmd::Unlock);
        let mut valve = Dev::builder("valve");
        let position: Sensor<u8> = valve.sensor("position").into();
        hc2.child(valve);
        handle.add_child("gateway", hc2).await.unwrap();
        flow.publish(30.0);
        position.publish(40);
        tokio::time::sleep(DISCOVERY).await;

        let discovery = |device: &str| {
            retained(&broker, &format!("homeassistant/device/{device}/config"))
                .map(|payload| serde_json::from_str::<Json>(&payload).unwrap())
        };
        let hc2 = discovery("gateway_hc2").unwrap();
        assert_eq!(hc2["device"]["via_device"], "gateway");
        assert_eq!(keys(&hc2["components"]), ["flow", "reset"]);
        let valve = discovery("gateway_hc2_valve").unwrap();
        assert_eq!(valve["device"]["via_device"], "gateway_hc2");
        assert_eq!(
            retained(&broker, "gateway/state/hc2/valve/position").unwrap(),
            "40"
        );
        send(&broker, &[("gateway/command/hc2/reset", "PRESS")], false).await;
        assert_eq!(received(&mut commands).await, [Cmd::Unlock]);

        handle.remove_child("gateway_hc2").await.unwrap();
        for device in ["gateway_hc2", "gateway_hc2_valve"] {
            assert_eq!(discovery(device), None, "{device}");
        }
        for topic in ["gateway/state/hc2/flow", "gateway/state/hc2/valve/position"] {
            assert_eq!(retained(&broker, topic), None, "{topic}");
        }
        flow.publish(31.0);
        assert_eq!(retained(&broker, "gateway/state/hc2/flow"), None);
        send(&broker, &[("gateway/command/hc2/reset", "PRESS")], false).await;
        assert_eq!(received(&mut commands).await, []);
        tokio::time::sleep(DISCOVERY).await;
        assert_eq!(discovery("gateway_hc2"), None, "not announced again");
        assert!(discovery("gateway_hc1").is_some());

        assert!(matches!(
            handle.remove_child("gateway").await,
            Err(Error::RootDevice(_))
        ));
        assert!(matches!(
            handle.remove_child("gateway_hc2").await,
            Err(Error::UnknownDevice(_))
        ));
    }

    #[tokio::test]
    async fn invalid_changes_change_nothing() {
        let broker = MemoryBroker::new();
        let Running { handle, .. } = start(gateway(), &broker).await;
        let mut discovery = discoveries(&broker, "gateway").await;

        let added = handle
            .add_entities("gateway", |set| {
                set.sensor::<f64>("fine");
                set.sensor::<f64>("Not-Fine");
            })
            .await;
        assert!(matches!(added, Err(Error::InvalidId(_))), "{added:?}");
        let added = handle
            .add_entities("gateway", |set| {
                set.sensor::<f64>("connected");
            })
            .await;
        assert!(
            matches!(added, Err(Error::DuplicateEntity { .. })),
            "{added:?}"
        );
        let added = handle
            .add_entities("gateway", |set| {
                set.sensor::<f64>("hc1");
            })
            .await;
        assert!(
            matches!(added, Err(Error::InvalidEntity { .. })),
            "{added:?}"
        );
        let added = handle
            .add_entities("gateway", |set| {
                set.control("current", Cmd::Current).restore_or(6);
            })
            .await;
        assert!(
            matches!(added, Err(Error::InvalidEntity { .. })),
            "{added:?}"
        );
        let added = handle
            .add_entities("gateway_hc9", |set| {
                set.sensor::<f64>("fine");
            })
            .await;
        assert!(matches!(added, Err(Error::UnknownDevice(_))), "{added:?}");
        let added = handle.add_child("gateway", Dev::builder("hc1")).await;
        assert!(matches!(added, Err(Error::DuplicateDevice(_))), "{added:?}");
        let added = handle.add_child("gateway", Dev::builder("connected")).await;
        assert!(
            matches!(added, Err(Error::InvalidEntity { .. })),
            "{added:?}"
        );
        let mut invalid = Dev::builder("hc2");
        invalid.sensor::<f64>("a__b");
        let added = handle.add_child("gateway", invalid).await;
        assert!(matches!(added, Err(Error::InvalidId(_))), "{added:?}");
        assert_eq!(announced(&mut discovery).await, Vec::<Json>::new());

        // None of them was added.
        handle
            .add_entities("gateway", |set| {
                set.sensor::<f64>("fine");
            })
            .await
            .unwrap();
        handle
            .add_child("gateway", Dev::builder("hc2"))
            .await
            .unwrap();
        let announced = announced(&mut discovery).await;
        assert_eq!(announced.len(), 1);
        assert_eq!(keys(&announced[0]), ["connected", "fine"]);
    }

    #[tokio::test]
    async fn home_assistant_gets_the_current_tree() {
        let broker = MemoryBroker::new();
        let Running { handle, .. } = start(gateway(), &broker).await;
        handle
            .add_entities("gateway", |set| {
                set.sensor::<f64>("added");
            })
            .await
            .unwrap();
        handle.remove_child("gateway_hc1").await.unwrap();
        tokio::time::sleep(DISCOVERY).await;
        let topics = [
            "homeassistant/device/gateway/config",
            "homeassistant/device/gateway_hc1/config",
        ];
        send(&broker, &topics.map(|topic| (topic, "")), true).await;

        send(&broker, &[("homeassistant/status", "online")], false).await;
        tokio::time::sleep(SHORT).await;
        let gateway: Json = serde_json::from_str(&retained(&broker, topics[0]).unwrap()).unwrap();
        assert_eq!(keys(&gateway["components"]), ["added", "connected"]);
        assert_eq!(retained(&broker, topics[1]), None);
    }
}

/// Keys: the Home Assistant identity, independent of the IDs.
mod keys {
    use super::*;

    async fn start<D: Device>(
        builder: DeviceBuilder<D>,
        broker: &MemoryBroker,
    ) -> Result<Running<D>, Error> {
        builder.start(settings(broker).home_assistant()).await
    }

    fn discovery(broker: &MemoryBroker, device: &str) -> Json {
        let topic = format!("homeassistant/device/{device}/config");
        serde_json::from_str(&retained(broker, &topic).unwrap()).unwrap()
    }

    /// The thermagate tree: heat generator `hg1` at address `0180` with
    /// parameter `011b`, called `entity`.
    fn thermagate(device: &str, entity: &str) -> (DeviceBuilder<Dev>, Sensor<u8>) {
        let mut gateway = Dev::builder("thermagate");
        let mut hg1 = Dev::builder(device).key("0180");
        let day = hg1.sensor(entity).key("011b").into();
        gateway.child(hg1);
        (gateway, day)
    }

    #[tokio::test]
    async fn keys_decide_the_home_assistant_identity() {
        let broker = MemoryBroker::new();
        let (gateway, day) = thermagate("hg1", "holiday_begin_day");
        let _running = start(gateway, &broker).await.unwrap();
        day.publish(24);

        let payload = discovery(&broker, "thermagate_0180");
        assert_eq!(payload["device"]["identifiers"], json!(["thermagate_0180"]));
        assert_eq!(payload["device"]["via_device"], "thermagate");
        let component = &payload["components"]["011b"];
        assert_eq!(component["unique_id"], "thermagate_0180_011b");
        assert_eq!(
            component["default_entity_id"],
            "sensor.thermagate_hg1_holiday_begin_day"
        );
        assert_eq!(
            component["state_topic"],
            "thermagate/state/hg1/holiday_begin_day"
        );
        assert_eq!(
            retained(&broker, "thermagate/state/hg1/holiday_begin_day").unwrap(),
            "24"
        );
        assert_eq!(
            discovery(&broker, "thermagate")["device"]["identifiers"],
            json!(["thermagate"])
        );
    }

    #[tokio::test]
    async fn renamed_devices_and_entities_keep_their_identity() {
        let broker = MemoryBroker::new();
        let (gateway, _) = thermagate("hg1", "vacation_begin_day");
        let Running { handle, .. } = start(gateway, &broker).await.unwrap();
        handle.stop().await;

        let (gateway, _) = thermagate("heat_generator", "holiday_begin_day");
        let _running = start(gateway, &broker).await.unwrap();
        let payload = discovery(&broker, "thermagate_0180");
        assert_eq!(keys(&payload["components"]), ["011b"]);
        let component = &payload["components"]["011b"];
        assert_eq!(component["unique_id"], "thermagate_0180_011b");
        assert_eq!(
            component["state_topic"],
            "thermagate/state/heat_generator/holiday_begin_day"
        );
    }

    fn keys(components: &Json) -> Vec<&str> {
        components
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect()
    }

    #[tokio::test]
    async fn overridden_default_entity_ids_win() {
        let broker = MemoryBroker::new();
        let mut gateway = Dev::builder("thermagate");
        gateway
            .sensor::<f64>("outside_temperature")
            .key("0c0f")
            .default_entity_id("sensor.altherma_outside_temp");
        let _running = start(gateway, &broker).await.unwrap();
        let component = &discovery(&broker, "thermagate")["components"]["0c0f"];
        assert_eq!(component["unique_id"], "thermagate_0c0f");
        assert_eq!(
            component["default_entity_id"],
            "sensor.altherma_outside_temp"
        );
    }

    #[tokio::test]
    async fn rejects_duplicate_and_invalid_keys() {
        let broker = MemoryBroker::new();

        let mut gateway = Dev::builder("thermagate");
        gateway.sensor::<f64>("a").key("0180");
        gateway.sensor::<f64>("b").key("0180");
        let started = start(gateway, &broker).await;
        assert!(
            matches!(started, Err(Error::InvalidEntity { .. })),
            "{started:?}"
        );

        // A key may not equal another entity's ID, which is its key.
        let mut gateway = Dev::builder("thermagate");
        gateway.sensor::<f64>("a");
        gateway.sensor::<f64>("b").key("a");
        let started = start(gateway, &broker).await;
        assert!(
            matches!(started, Err(Error::InvalidEntity { .. })),
            "{started:?}"
        );

        let mut gateway = Dev::builder("thermagate");
        gateway.child(Dev::builder("hg1").key("0180"));
        gateway.child(Dev::builder("hg2").key("0180"));
        let started = start(gateway, &broker).await;
        assert!(
            matches!(started, Err(Error::DuplicateDeviceKey(ref key)) if key == "thermagate_0180"),
            "{started:?}"
        );

        for key in ["0X180", "_a", "a__b", ""] {
            let mut gateway = Dev::builder("thermagate");
            gateway.sensor::<f64>("a").key(key);
            let started = start(gateway, &broker).await;
            assert!(
                matches!(started, Err(Error::InvalidId(_))),
                "{key}: {started:?}"
            );

            let mut gateway = Dev::builder("thermagate");
            gateway.child(Dev::builder("hg1").key(key));
            let started = start(gateway, &broker).await;
            assert!(
                matches!(started, Err(Error::InvalidId(_))),
                "{key}: {started:?}"
            );
        }
    }

    #[tokio::test]
    async fn rejects_duplicate_keys_at_runtime() {
        let broker = MemoryBroker::new();
        let (gateway, _) = thermagate("hg1", "holiday_begin_day");
        let Running { handle, .. } = start(gateway, &broker).await.unwrap();

        let added = handle
            .add_entities("thermagate_hg1", |set| {
                set.sensor::<f64>("other_day").key("011b");
            })
            .await;
        assert!(
            matches!(added, Err(Error::InvalidEntity { .. })),
            "{added:?}"
        );
        let added = handle
            .add_child("thermagate", Dev::builder("hg2").key("0180"))
            .await;
        assert!(
            matches!(added, Err(Error::DuplicateDeviceKey(_))),
            "{added:?}"
        );
        let added = handle
            .add_child("thermagate", Dev::builder("hg2").key("0X181"))
            .await;
        assert!(matches!(added, Err(Error::InvalidId(_))), "{added:?}");

        // Nothing was added.
        handle
            .add_entities("thermagate_hg1", |set| {
                set.sensor::<f64>("other_day").key("011c");
            })
            .await
            .unwrap();
        handle
            .add_child("thermagate", Dev::builder("hg2").key("0181"))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        let hg1 = discovery(&broker, "thermagate_0180");
        assert_eq!(keys(&hg1["components"]), ["011b", "011c"]);
        assert_eq!(
            discovery(&broker, "thermagate_0181")["device"]["via_device"],
            "thermagate"
        );
    }
}

mod config {
    use heinzel_sdk::HomeAssistantConfig;

    use super::*;

    fn discovery(broker: &MemoryBroker, topic: &str) -> Option<Json> {
        retained(broker, topic).map(|payload| serde_json::from_str(&payload).unwrap())
    }

    #[tokio::test]
    async fn custom_discovery_prefix_and_status_topic() {
        let broker = MemoryBroker::new();
        let config = HomeAssistantConfig {
            discovery_prefix: "ha".to_owned(),
            status_topic: "ha_status/online".to_owned(),
            ..Default::default()
        };
        let mut builder = Dev::builder("lamp");
        builder.control("on", Cmd::Enabled);
        let _running = builder
            .start(settings(&broker).home_assistant_config(&config))
            .await
            .unwrap();
        let topic = "ha/device/lamp/config";
        assert!(discovery(&broker, topic).is_some());
        assert_eq!(retained(&broker, "homeassistant/device/lamp/config"), None);

        send(&broker, &[(topic, "")], true).await;
        send(&broker, &[("ha_status/online", "online")], false).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(discovery(&broker, topic).is_some());
    }

    #[tokio::test]
    async fn entity_id_prefix_replaces_the_root_id() {
        let broker = MemoryBroker::new();
        let config = HomeAssistantConfig {
            entity_id_prefix: Some("altherma".try_into().unwrap()),
            ..Default::default()
        };
        let mut gateway = Dev::builder("thermagate");
        gateway.sensor::<bool>("bus_connected");
        gateway
            .sensor::<f64>("pressure")
            .default_entity_id("sensor.water_pressure");
        let mut hg1 = Dev::builder("hg1");
        let outside: Sensor<f64> = hg1.sensor("outside_temp").into();
        gateway.child(hg1);
        let Running { handle, .. } = gateway
            .start(settings(&broker).home_assistant_config(&config))
            .await
            .unwrap();
        outside.publish(3.5);

        let root = discovery(&broker, "homeassistant/device/thermagate/config").unwrap();
        let connected = &root["components"]["bus_connected"];
        assert_eq!(
            connected["default_entity_id"],
            "binary_sensor.altherma_bus_connected"
        );
        assert_eq!(connected["unique_id"], "thermagate_bus_connected");
        assert_eq!(connected["state_topic"], "thermagate/state/bus_connected");
        assert_eq!(
            root["components"]["pressure"]["default_entity_id"],
            "sensor.water_pressure"
        );
        assert_eq!(root["device"]["identifiers"], json!(["thermagate"]));

        let child = discovery(&broker, "homeassistant/device/thermagate_hg1/config").unwrap();
        let outside_temp = &child["components"]["outside_temp"];
        assert_eq!(
            outside_temp["default_entity_id"],
            "sensor.altherma_hg1_outside_temp"
        );
        assert_eq!(outside_temp["unique_id"], "thermagate_hg1_outside_temp");
        assert_eq!(
            outside_temp["state_topic"],
            "thermagate/state/hg1/outside_temp"
        );
        assert_eq!(child["device"]["identifiers"], json!(["thermagate_hg1"]));
        assert_eq!(
            retained(&broker, "thermagate/state/hg1/outside_temp").unwrap(),
            "3.5"
        );

        // Children added at runtime, too.
        let mut hc1 = Dev::builder("hc1");
        hc1.sensor::<f64>("flow_temp");
        handle.add_child("thermagate", hc1).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let child = discovery(&broker, "homeassistant/device/thermagate_hc1/config").unwrap();
        assert_eq!(
            child["components"]["flow_temp"]["default_entity_id"],
            "sensor.altherma_hc1_flow_temp"
        );
    }

    #[tokio::test]
    async fn disabled_publishes_no_discovery() {
        let broker = MemoryBroker::new();
        let config = HomeAssistantConfig {
            enabled: false,
            ..Default::default()
        };
        let watcher = observer(&broker);
        let mut discoveries = watcher
            .subscribe("homeassistant/#", QoS::AtLeastOnce)
            .await
            .unwrap();
        let mut builder = Dev::builder("lamp");
        builder.control("on", Cmd::Enabled);
        let _running = builder
            .start(settings(&broker).home_assistant_config(&config))
            .await
            .unwrap();
        send(&broker, &[("homeassistant/status", "online")], false).await;
        let message = tokio::time::timeout(Duration::from_millis(200), discoveries.recv()).await;
        let topic = message.ok().flatten().map(|message| message.topic);
        assert_eq!(topic.as_deref(), Some("homeassistant/status"));
        let message = tokio::time::timeout(Duration::from_millis(200), discoveries.recv()).await;
        assert!(message.is_err(), "{message:?}");
        assert_eq!(retained(&broker, "homeassistant/device/lamp/config"), None);
    }
}
