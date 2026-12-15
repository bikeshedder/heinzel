//! A simulated heat pump gateway like thermagate: the gateway is a device,
//! and the devices of the heat pump (heat generator, heating circuits, hot
//! water) are its children. Which devices exist and which parameters they
//! have comes from a catalog file, so entities and children are only known
//! at runtime. After a second, the configuration changes: one parameter is
//! published from then on, another one no longer.
//!
//! ```sh
//! cargo run -p heinzel-sdk --example thermagate
//! ```

use std::{collections::HashMap, time::Duration};

use heinzel_sdk::{
    Category, Device, DynValue, EntitySet, Running, Sensor, Settings, State,
    mqtt::{MemoryBroker, QoS},
    vocabulary::Unit,
};

/// The only command: write a parameter of a device.
#[derive(Debug)]
struct Write {
    address: Address,
    value: DynValue,
    /// The parameter's state, to publish the value once it is written.
    state: State<DynValue>,
}

/// Where a parameter lives: device (`None` for the gateway) and number.
type Address = (Option<String>, u16);

/// The gateway: fixed entities, plus the parameters of the catalog.
#[derive(Device)]
#[device(name = "thermagate", sw_version = env!("CARGO_PKG_VERSION"), command = Write)]
struct Gateway {
    #[entity(name = "Bus connected", category = Category::Diagnostic)]
    bus_connected: Sensor<bool>,
}

/// A device of the heat pump (heat generator, heating circuit, …): only
/// parameters of the catalog.
#[derive(Device)]
#[device(command = Write)]
struct Subdevice;

/// The devices of the heat pump, from the configuration, with their bus
/// addresses.
const DEVICES: [(&str, u16, &str); 4] = [
    ("hg1", 0x180, "Heat generator"),
    ("hc1", 0x300, "Heating circuit 1"),
    ("hc2", 0x301, "Heating circuit 2"),
    ("dhw1", 0x310, "Hot water"),
];

/// A parameter that is published only once the configuration changed.
const LATER: (&str, &str) = ("hg1", "pump_speed");

/// A parameter of the catalog.
struct Param {
    device: Option<String>,
    number: u16,
    id: String,
    name: String,
    kind: Kind,
    unit: Option<Unit>,
    range: Option<(f64, f64)>,
    writable: bool,
}

/// The type of a parameter, as the catalog file has it.
enum Kind {
    Bool,
    Int,
    Float,
    String,
    Enum(Vec<String>),
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let catalog = parse(include_str!("params.csv"))?;
    // What the poll loop reads and publishes.
    let mut params: Vec<(Address, State<DynValue>)> = Vec::new();

    let mut gateway = Gateway::builder("thermagate");
    let initial =
        |param: &&Param| (param.device.as_deref(), param.id.as_str()) != (Some(LATER.0), LATER.1);
    add_params(
        &mut gateway,
        None,
        catalog.iter().filter(initial),
        &mut params,
    )?;
    for (id, address, name) in DEVICES {
        // The names may change, the addresses don't: they are the keys,
        // which Home Assistant knows the devices by.
        let mut device = Subdevice::builder(id)
            .key(format!("{address:04x}"))
            .name(name);
        add_params(
            &mut device,
            Some(id),
            catalog.iter().filter(initial),
            &mut params,
        )?;
        gateway.child(device);
    }

    let broker = MemoryBroker::new();
    let Running {
        entities: gateway,
        mut commands,
        handle,
    } = gateway
        .start(Settings::memory(&broker).home_assistant())
        .await?;
    println!("started with {} parameters", params.len());
    gateway.bus_connected.publish(true);

    // Someone else sends commands. The topics of the children are below
    // the gateway's, e.g. `thermagate/command/hg1/<parameter>`.
    let remote = handle.client().clone();
    tokio::spawn(async move {
        for (topic, payload) in [
            ("thermagate/command/dhw1/hot_water_setpoint", "52.5"),
            ("thermagate/command/dhw1/hot_water_setpoint", "90"),
            ("thermagate/command/hc2/room_setpoint", "22"),
            ("thermagate/command/operating_mode", "heating"),
            ("thermagate/command/operating_mode", "turbo"),
            ("thermagate/command/hg1/quiet_mode", "true"),
            ("thermagate/command/hc1/flow_temperature", "20"),
            // Removed after a second.
            ("thermagate/command/hc2/room_setpoint", "21"),
        ] {
            tokio::time::sleep(Duration::from_millis(200)).await;
            println!("> {topic} = {payload}");
            let _ = remote
                .publish(topic, payload, QoS::AtLeastOnce, false)
                .await;
        }
    });

    // The heat pump's memory, read and written over its bus.
    let mut registers = simulated_registers();
    let mut poll = tokio::time::interval(Duration::from_millis(500));
    let deadline = tokio::time::sleep(Duration::from_secs(2));
    tokio::pin!(deadline);
    let reconfigure = tokio::time::sleep(Duration::from_secs(1));
    tokio::pin!(reconfigure);
    let mut reconfigured = false;
    loop {
        tokio::select! {
            _ = poll.tick() => {
                // query_params: read each parameter, publish what changed.
                for (address, state) in &params {
                    if let Some(value) = registers.get(address) {
                        state.publish(value.clone());
                    }
                }
            }
            Some(Write { address, value, state }) = commands.recv() => {
                let (device, number) = &address;
                println!("< write {}/{number:#06x} = {value}", device.as_deref().unwrap_or("gateway"));
                // can.set(device, number, value).await …
                registers.insert(address, value.clone());
                state.publish(value);
            }
            _ = &mut reconfigure, if !reconfigured => {
                reconfigured = true;
                // The user changed which parameters are published, e.g. in the
                // web UI. Devices are named by their full ID.
                println!("publishing {}/{}", LATER.0, LATER.1);
                let later = catalog
                    .iter()
                    .filter(|param| param.device.as_deref() == Some(LATER.0) && param.id == LATER.1);
                handle
                    .add_entities("thermagate_hg1", |set| add_params(set, Some(LATER.0), later, &mut params))
                    .await??;
                println!("no longer publishing hc2/room_setpoint");
                handle.remove_entity("thermagate_hc2", "room_setpoint").await?;
                params.retain(|(address, _)| *address != (Some("hc2".to_owned()), 0x0012));
            }
            _ = &mut deadline => break,
        }
    }

    handle.stop().await;
    Ok(())
}

/// Adds the parameters of `device` (`None`: the gateway) among `catalog` to
/// `builder`: a device builder before the start, the entities added to a
/// running device after.
fn add_params<'a>(
    builder: &mut EntitySet<Write>,
    device: Option<&str>,
    catalog: impl Iterator<Item = &'a Param>,
    params: &mut Vec<(Address, State<DynValue>)>,
) -> Result<(), String> {
    for param in catalog.filter(|param| param.device.as_deref() == device) {
        let address = (param.device.clone(), param.number);
        let target = address.clone();
        let write = move |state, value| Write {
            address: target.clone(),
            value,
            state,
        };
        let (id, name, unit) = (&param.id, &param.name, param.unit.clone());
        // The parameter number is the key, so a renamed parameter stays the
        // same entity in Home Assistant.
        let key = format!("{:04x}", param.number);
        let range = param.range;
        // The catalog decides the type; from here on, everything is typed.
        let state: State<DynValue> = match (&param.kind, param.writable) {
            (Kind::Bool, false) => builder.sensor::<bool>(id).key(&key).name(name).into(),
            (Kind::Bool, true) => builder
                .control_dyn::<bool>(id, write)
                .key(&key)
                .name(name)
                .category(Category::Config)
                .into(),
            (Kind::Int, false) => builder
                .sensor::<i64>(id)
                .key(&key)
                .name(name)
                .maybe(unit, |sensor, unit| sensor.unit(unit))
                .into(),
            (Kind::Float, false) => builder
                .sensor::<f64>(id)
                .key(&key)
                .name(name)
                .maybe(unit, |sensor, unit| sensor.unit(unit))
                .into(),
            (Kind::Float, true) => builder
                .control_dyn::<f64>(id, write)
                .key(&key)
                .name(name)
                .category(Category::Config)
                .maybe(unit, |control, unit| control.unit(unit))
                .maybe(range, |control, (min, max)| control.range(min..=max))
                .into(),
            (Kind::String, false) => builder.sensor::<String>(id).key(&key).name(name).into(),
            (Kind::Enum(options), true) => builder
                .control_dyn::<String>(id, write)
                .key(&key)
                .name(name)
                .category(Category::Config)
                .options(options.clone())
                .into(),
            (_, writable) => {
                return Err(format!("{id}: unsupported type (writable: {writable})"));
            }
        };
        params.push((address, state));
    }
    Ok(())
}

fn simulated_registers() -> HashMap<Address, DynValue> {
    let device = |device: &str, param, value| ((Some(device.to_owned()), param), value);
    HashMap::from([
        ((None, 0x0112), "automatic".into()),
        ((None, 0x01a0), "1.12".into()),
        device("hg1", 0x0a4c, DynValue::Boolean(true)),
        device("hg1", 0x0a8b, DynValue::Float(1.8)),
        device("hg1", 0x01d6, DynValue::Integer(60)),
        device("hg1", 0x013c, DynValue::Boolean(false)),
        device("hc1", 0x000e, DynValue::Float(34.5)),
        device("hc1", 0x0012, DynValue::Float(21.0)),
        device("hc2", 0x000e, DynValue::Float(41.0)),
        device("hc2", 0x0012, DynValue::Float(20.0)),
        device("dhw1", 0x000f, DynValue::Float(48.2)),
        device("dhw1", 0x0013, DynValue::Float(50.0)),
    ])
}

/// Parses the catalog. A real integration would use the `csv` crate.
fn parse(csv: &str) -> Result<Vec<Param>, Box<dyn std::error::Error>> {
    let optional = |field: &str| (!field.is_empty()).then(|| field.to_owned());
    csv.lines()
        .skip(1)
        .map(|line| {
            let fields: Vec<&str> = line.split(',').collect();
            let [
                device,
                number,
                id,
                name,
                kind,
                unit,
                min,
                max,
                options,
                write,
            ] = fields[..]
            else {
                return Err(format!("malformed line {line:?}").into());
            };
            let kind = match kind {
                "bool" => Kind::Bool,
                "int" => Kind::Int,
                "float" => Kind::Float,
                "string" => Kind::String,
                "enum" => Kind::Enum(options.split('|').map(str::to_owned).collect()),
                other => return Err(format!("unknown type {other:?}").into()),
            };
            let range = match (optional(min), optional(max)) {
                (Some(min), Some(max)) => Some((min.parse()?, max.parse()?)),
                _ => None,
            };
            Ok(Param {
                device: optional(device),
                number: u16::from_str_radix(number.trim_start_matches("0x"), 16)?,
                id: id.to_owned(),
                name: name.to_owned(),
                kind,
                unit: optional(unit).map(|unit| unit.parse()).transpose()?,
                range,
                writable: write == "true",
            })
        })
        .collect()
}
