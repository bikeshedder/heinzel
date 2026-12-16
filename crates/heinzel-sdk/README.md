# heinzel-sdk

Define a device and its entities once. heinzel derives the MQTT topics, typed
handles for values, typed commands, the device lifecycle and Home Assistant
discovery.

> **Prototype.** The API is under review and will change.

## Example

```rust
use heinzel_sdk::{
    Button, Category, Control, Device, Running, Sensor, Settings,
    mqtt::MemoryBroker,
    vocabulary::unit::{UnitOfElectricCurrent, UnitOfPower},
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum ChargingState {
    Ready,
    Active,
    Suspended,
}

heinzel_sdk::value_enum!(ChargingState {
    Ready => "ready",
    Active => "active",
    Suspended => "suspended",
});

/// What others can ask the wallbox to do.
#[derive(Debug, PartialEq)]
enum Command {
    Enable(bool),
    SetCurrent(u16),
    UnlockPlug,
}

#[derive(Device)]
#[device(manufacturer = "KEBA", model = "P30", command = Command)]
struct Wallbox {
    charging_state: Sensor<ChargingState>,
    #[entity(name = "Power", unit = UnitOfPower::Watt)]
    active_power: Sensor<f64>,
    #[entity(command = Command::Enable, restore_or = true)]
    enabled: Control<bool>,
    #[entity(
        command = Command::SetCurrent,
        unit = UnitOfElectricCurrent::Milliampere,
        range = 6000..=16000,
        step = 100,
        category = Category::Config,
    )]
    charging_current: Control<u16>,
    #[entity(command = Command::UnlockPlug)]
    unlock_plug: Button,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), heinzel_sdk::Error> {
    // Runtime information (configuration, hardware) wins over `#[device]`.
    let builder = Wallbox::builder("keba_garage")
        .name("Wallbox Garage")
        .serial_number("22011234");

    // `Settings::new("localhost")` connects to a broker; tests use one in
    // memory.
    let broker = MemoryBroker::new();
    let Running {
        entities: wallbox,
        mut commands,
        handle,
    } = builder.start(Settings::memory(&broker)).await?;

    // The restored value of `enabled` arrives as the first command.
    assert_eq!(commands.recv().await, Some(Command::Enable(true)));
    wallbox.charging_state.publish(ChargingState::Active);
    wallbox.active_power.publish(11_000.0);
    wallbox.charging_current.publish(16_000);

    // In the integration's main loop:
    // tokio::select! {
    //     Some(command) = commands.recv() => match command {
    //         Command::Enable(on) => { /* apply */ wallbox.enabled.publish(on); }
    //         Command::SetCurrent(ma) => { /* apply */ wallbox.charging_current.publish(ma); }
    //         Command::UnlockPlug => { /* apply */ }
    //     },
    //     _ = poll.tick() => { /* read the hardware, publish */ }
    // }

    handle.stop().await;
    Ok(())
}
```

Two examples run against a broker in memory:

- `cargo run -p heinzel-sdk --example wallbox`: the full
  version of the above.
- `cargo run -p heinzel-sdk --example thermagate`: a gateway
  whose child devices and entities come from a catalog file.

## Devices

A device is a type: `#[derive(Device)]` on a struct of entity handles, or a
unit struct for a device whose entities are all known only at runtime.

- **`#[device(...)]`** holds the static information. `command = Type` sets
  the command type; every other `key = value` is a method of `Info` (`name`,
  `manufacturer`, `model`, `sw_version`, …).
- **`Wallbox::builder(id)`** starts the definition. Runtime information goes
  on the builder, one by one (`.serial_number(…)`) or as an `Info` read from
  the hardware (`.info(info)`), and wins.
- **`start`** takes the `Settings` for the whole tree: the broker
  (`Settings::new(host)`, MQTT `Options` from a configuration file, or
  `Settings::memory(&broker)`), Home Assistant (`.home_assistant()`) and the
  restore timeout. The client ID is the device ID. It returns `Running`:
  the `entities` (the struct), the `commands` and the `handle` to change
  and stop the device. Dropping the handle doesn't stop it.

## Configuration

Integrations read the same settings from their configuration files, one
table each, as fields of their own `Config`:

```rust,ignore
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    device: heinzel_sdk::DeviceConfig,
    mqtt: heinzel_sdk::mqtt::Options,
    #[serde(default)]
    home_assistant: heinzel_sdk::HomeAssistantConfig,
    // the integration's own tables
}

let settings = Settings::from(config.mqtt).home_assistant_config(&config.home_assistant);
let running = Wallbox::builder(config.device.id).name(config.device.name).start(settings).await?;
```

```toml
[device]
id = "thermagate"        # checked while loading: an invalid ID fails here
name = "Thermagate"

[mqtt]
host = "localhost"
client_id = "thermagate"

[home_assistant]         # optional; every key has a default
enabled = true
discovery_prefix = "homeassistant"
status_topic = "homeassistant/status"
entity_id_prefix = "altherma"   # default: none
```

`[home_assistant]` is described [below](#home-assistant).

## IDs and keys

Device and entity IDs are lowercase letters, digits and single
underscores (`keba_garage`, `active_power`). An ID is used unchanged in
the topics and in Home Assistant's entity IDs, which allow nothing else.

Home Assistant's identity of a device or entity comes from its **key**,
which is its ID unless set with `.key(…)` on the device or entity builder.
Keys follow the rules of IDs. A key gives a stable identity to something
whose name may change, e.g. a fixed bus address or parameter number: the ID
can then be renamed, and Home Assistant keeps the entity with its history.

| | Built from | Example |
|---|---|---|
| Topics | IDs | `thermagate/state/hg1/holiday_begin_day` |
| Default entity ID | IDs | `sensor.thermagate_hg1_holiday_begin_day` |
| Device identifier, discovery topic | keys | `thermagate_0180` |
| Unique ID | keys | `thermagate_0180_011b` |

Generated IDs join IDs or keys with `_`. Child `hg1` of `thermagate` is
`thermagate_hg1`. Without keys, the unique ID of its entity `pressure` is
`thermagate_hg1_pressure`, and so is the object ID of its default entity ID
(`sensor.thermagate_hg1_pressure`). Keys can't repeat within a device, nor
among the children of a device. Choose names that can't collide that
way: if child `hg1` has an entity `pressure`, its parent must not have an
entity `hg1_pressure`. `start` warns about such collisions within a device
and its children, but it can't see other devices: a separate device
`thermagate_hg1` would collide, too.

## Entities

| Handle | Others can | Home Assistant |
|---|---|---|
| `Sensor<T>` | read | `sensor`, `binary_sensor` for `bool` |
| `Control<T>` | read and set | `switch` (`bool`), `number` (numbers), `select` (enums), `text` (`String`) |
| `Button` | press | `button` |

`T` is a `Value`: `bool`, the integer types, `f32`, `f64`, `String`, or an
enum with `value_enum!`. Payloads are plain text (`21.5`, `true`, `active`).

The kind of each field comes from its type, the entity ID is its name
(`charging_current`). One `#[entity(...)]` per field
configures it: every `key = value` becomes the call `.key(value)` on the
entity's builder, so the keys are its methods and a typo is a compile error
at the key. Two keys are special: `command = …` (controls and buttons need
it) and `id = "…"`.

- **Configuration only while defining.** `builder.sensor(id)` returns an
  `EntityBuilder` with the configuration methods; `.into()` turns it into the
  handle, which only has `publish`, `get` and `id`. The builder borrows the
  device builder, so configuring after the start doesn't compile.
- **Units imply device classes** where that is unambiguous (W → `power`,
  mA → `current`, kWh → `energy`); `device_class` overrides. Numeric sensors
  get the state class `measurement`, energy `total_increasing`. The
  vocabulary is Home Assistant's (`heinzel_sdk::vocabulary`).
- **`publish` never blocks** and only sends changes. Values published before
  the start or while disconnected are sent when the device (re)connects;
  values the client's outgoing queue couldn't take are sent again within a
  second. An outage is logged once, when it starts and when it ends.
- **`clear()`** publishes that a value is unknown, e.g. a sensor that isn't
  connected: it deletes the retained value, so nothing stale stays on the
  broker, and Home Assistant shows the entity as unknown (its components
  turn an empty payload into `None`). A text, a `String` without options,
  has no unknown state: every payload is a value, the empty one, too.
- **`restore_or(default)`** (or `restore()` for `T::default()`) takes the
  value from the broker on start, the retained value of the previous run, or
  the default. Restored values of controls arrive as commands, so the
  integration applies them like any other. If the broker is unreachable, the
  device starts with the default and takes the retained value once
  connected; the default never overwrites it.
- **`start` checks** what no type can: IDs (lowercase letters, digits and
  single underscores, unique), empty ranges, non-positive steps, restore defaults
  outside the range, empty or duplicate options.

`#[derive(Entities)]` (with `#[entities(command = Type)]`) makes a reusable
group of entities: `builder.entities::<Socket>()`, or
`builder.entities_with::<Socket>(Command::Left)` to wrap its commands into
the device's.

## Commands

The integration's own type, usually an enum. `command = Command::SetCurrent`
maps each value of a control (any `Fn(T) -> Command`); a button makes its
command on each press (`Fn() -> Command`), so commands needn't be `Clone`.
All commands of a device and its children arrive at one `Commands`, already
decoded and checked against the range and options. Invalid, out-of-range
and retained commands are logged and dropped. Commands don't change the
state: the integration applies them and publishes the result.

## Entities known at runtime

When a catalog file decides the entities, the integration matches on the
catalog's type once and uses the typed builders from there, so the
configuration is checked as for static devices (`range` on a `bool` doesn't
compile). `State<DynValue>` holds the state of an entity of any type, for one
list of all parameters. `control_dyn` maps commands as `DynValue`s together
with the control's state, so a command carries what to publish once it is
applied. `.options(…)` restricts a `String` entity to options from the
catalog, and `.maybe(…)` applies optional settings:

```rust,ignore
let write = move |state, value| Write { address: address.clone(), value, state };
let state: State<DynValue> = match (&param.kind, param.writable) {
    (Kind::Float, false) => builder.sensor::<f64>(id).maybe(unit, |s, unit| s.unit(unit)).into(),
    (Kind::Float, true) => builder
        .control_dyn::<f64>(id, write)
        .maybe(range, |c, (min, max)| c.range(min..=max))
        .into(),
    (Kind::Enum(options), true) => builder.control_dyn::<String>(id, write).options(options.clone()).into(),
    // …
};
```

## Child devices

A device can have children, e.g. a heat pump gateway with its heating
circuits: `gateway.child(Circuit::builder("hc1").name("Heating circuit 1"))`
adds the child and returns its struct. Children:

- are devices of their own, with their ID prefixed by the parent's
  (`thermagate_hc1`) and, in Home Assistant, their own device linked to the
  parent (`via_device`);
- publish below the parent's topics (`thermagate/state/hc1/<entity>`);
- share the connection and the lifecycle of the started device: only it has
  an availability, and the children are available while it is `online`;
- send their commands to its `Commands` (`child_with` maps them);
- can have children.

## Changes at runtime

The handle adds and removes entities and children of the running device,
e.g. when the user changes which parameters are published. It names the
devices of the tree by their full ID:

```rust,ignore
let pump: Sensor<f64> = handle
    .add_entities("thermagate_hg1", |set| set.sensor("pump_speed").name("Pump speed").into())
    .await?;
let hc3: Circuit = handle.add_child("thermagate", Circuit::builder("hc3")).await?;
handle.remove_entity("thermagate_hc2", "room_setpoint").await?;
handle.remove_child("thermagate_hc3").await?; // and its children
```

- `add_entities` hands out the same `EntitySet` the builder derefs to, so
  runtime entities are configured and checked like the others. An invalid
  change fails and changes nothing. Runtime entities can't be restored
  (`restore_or`).
- Removing deletes the retained values, ignores the commands from then on
  and tells Home Assistant: a removed entity is announced as removed once, a
  removed child's discovery is deleted. The handles stay usable, but
  publishing does nothing.
- Home Assistant gets one discovery message per changed device, shortly
  after the changes, however many there are; reconnects announce the tree as
  it is.
- `Commands` stays open while the device runs, so controls can be added
  later, unless the command type is `Infallible`.

## Without the derive

The derive only calls the builder:

```rust,ignore
impl Device for Wallbox {
    type Command = Command;

    fn builder(id: impl Into<String>) -> DeviceBuilder<Self> {
        DeviceBuilder::new(id, |builder| Wallbox {
            power: builder.sensor("active_power").unit(UnitOfPower::Watt).into(),
            enabled: builder.control("enabled", Command::Enable).restore_or(true).into(),
            unlock: builder.button("unlock_plug", || Command::UnlockPlug).into(),
        })
        .info(Info::new().manufacturer("KEBA"))
    }
}
```

## Lifecycle and topics

`start` sets the last will, restores values, subscribes to commands and
publishes all values, the Home Assistant discovery (if enabled) and
`online`. After every reconnect it publishes everything again; `stop`
publishes `offline` and ends `Commands`.

```text
<device>/availability                   online | offline (retained)
<device>/state/<entity>                 value (retained)
<device>/command/<entity>               commands
<device>/state/<child>/<entity>         a child's value
<device>/command/<child>/<entity>       a child's commands
```

States and commands each have a subtree, like Home Assistant's
`state_topic` and `command_topic`; below them, the path follows the
children (`thermagate/state/hc1/valve/position`). IDs never share a level
with `availability`, `state` or `command`, so no ID is reserved; an entity
just can't have the ID of a child of its device.

One subscription receives the commands of the whole tree
(`<device>/command/#`). With a broker that checks access, devices need to
write `<device>/#`, and whoever sends commands, e.g. Home Assistant, to write
`+/command/#`. Topics have no global prefix, and the availability uses Home
Assistant's default payloads.

## Home Assistant

With `.home_assistant()` in the `Settings`, the device and its children are
announced via MQTT device discovery, again after reconnects and when Home
Assistant comes online. Names, units, classes and categories of entities and
the `Info` of devices go there. `.hass(|component| …)` on an entity adjusts
the generated component. `.default_entity_id("sensor.old_name")` keeps an
existing entity ID, and with it the history, when migrating from another
integration; the unique ID stays heinzel's.

Device identifiers have no prefix (`thermagate_0180`), like the unique IDs:
the root ID already sets them apart, and a library name in Home
Assistant's data would turn a rename of the library into new devices.

`.home_assistant()` uses Home Assistant's defaults: the discovery prefix
`homeassistant` and its birth message on `homeassistant/status`. For an MQTT
integration configured otherwise, `.home_assistant_with(prefix,
status_topic)` sets both; they are separate settings in Home Assistant.

`.home_assistant_config(&config)` applies a `[home_assistant]` table:

- **`enabled`**: announce the device (default `true`); `false` turns Home
  Assistant off.
- **`discovery_prefix`**, **`status_topic`**: as for
  `.home_assistant_with`.
- **`entity_id_prefix`** replaces the device ID at the start of the
  generated default entity IDs, e.g. to keep those of an earlier
  integration: with `altherma`, entity `outside_temp` of child `hg1` of
  `thermagate` gets `sensor.altherma_hg1_outside_temp`, and a root entity
  `sensor.altherma_<entity>`. An entity's own `.default_entity_id(…)` still
  wins. Topics, unique IDs and device identifiers don't change.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
