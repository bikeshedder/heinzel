# heinzel-hass

`heinzel-hass` contains typed Rust structs for the
[Home Assistant MQTT discovery](https://www.home-assistant.io/integrations/mqtt/)
payloads, with `serde` support. Nothing more: no MQTT client, no async runtime,
no opinions about how you talk to your broker.

Use it to announce devices to Home Assistant from any MQTT client, or to parse and
inspect discovery payloads.

It covers every platform of Home Assistant's MQTT discovery (sensor, light,
climate, device triggers, …), for single-component and device-based discovery.

## Example

```rust
use heinzel_hass::{Device, sensor::{Sensor, SensorDeviceClass}, StateClass, unit::UnitOfPower};

fn main() -> Result<(), serde_json::Error> {
    let sensor = Sensor {
        name: Some("Power".into()),
        unique_id: Some("wallbox_garage_power".into()),
        state_topic: "wallbox/garage/power".into(),
        device_class: Some(SensorDeviceClass::Power),
        state_class: Some(StateClass::Measurement),
        unit_of_measurement: Some(UnitOfPower::Watt.into()),
        device: Some(Device {
            identifiers: vec!["wallbox_garage".into()],
            name: Some("Wallbox Garage".into()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let topic = heinzel_hass::discovery::component_topic("homeassistant", &sensor, None, "wallbox_garage_power");
    let payload = serde_json::to_string(&sensor)?;
    // publish `payload` retained on `topic` with the MQTT client of your choice
    Ok(())
}
```

## Features

| Feature   | Default | Description |
|-----------|---------|-------------|
| `builder` | yes     | `derive_builder` builders for all structs |
| `json`    | no      | Reading device discovery payloads, expanding abbreviated keys (`stat_t`, `dev_cla`, …) and the `~` base topic |

## Comparison with other crates

Other crates on crates.io that produce Home Assistant MQTT discovery payloads:

| Crate | Platforms | Brings its own MQTT client / runtime | `no_std` | Last release |
|-------|-----------|--------------------------------------|----------|--------------|
| **heinzel-hass** | all | no | no | unreleased |
| [hass-mqtt-discovery] | 7 | no | no | 2022 |
| [homeassistant-agent] | 4 | yes (`rumqttc`, `tokio`) | no | 2024 |
| [hamqtt] | sensors only | no | yes | 2025 |
| [embassy-ha] | 6 | yes (Embassy) | yes | 2026 |
| [myrtio-mqtt-homeassistant] | 2 | yes (`myrtio-mqtt`, Embassy) | yes | 2026 |

Choose `heinzel-hass` if you want complete, typed payloads and already have an MQTT
client. If you're on a microcontroller without `std`, use `embassy-ha` or
`hamqtt` instead.

[hass-mqtt-discovery]: https://crates.io/crates/hass-mqtt-discovery
[homeassistant-agent]: https://crates.io/crates/homeassistant-agent
[hamqtt]: https://crates.io/crates/hamqtt
[embassy-ha]: https://crates.io/crates/embassy-ha
[myrtio-mqtt-homeassistant]: https://crates.io/crates/myrtio-mqtt-homeassistant

## Part of heinzel

`heinzel-hass` is the Home Assistant types crate of
[heinzel](https://github.com/bikeshedder/heinzel), but depends on nothing else
from it.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
