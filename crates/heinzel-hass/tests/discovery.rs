mod support;

use std::collections::BTreeMap;

use heinzel_hass::{
    Component, Device, DeviceDiscovery, DiscoveryChildDevice, Origin, Qos, SharedOptions,
    sensor::{Sensor, SensorDeviceClass},
    switch::Switch,
    unit::{UnitOfPower, UnitOfRatio, UnitOfTemperature},
};

/// The device discovery example from
/// <https://www.home-assistant.io/integrations/mqtt/>, written with this crate.
/// Unlike the docs, each sensor repeats the shared `state_topic`, because
/// `Sensor` requires it.
fn kitchen() -> DeviceDiscovery {
    let sensor = |device_class, unit, value, unique_id: &str| {
        Component::from(Sensor {
            device_class: Some(device_class),
            state_topic: "sensorBedroom/state".into(),
            unique_id: Some(unique_id.into()),
            unit_of_measurement: Some(unit),
            value_template: Some(format!("{{{{ value_json.{value}}}}}")),
            ..Default::default()
        })
    };
    DeviceDiscovery {
        child_devices: Vec::new(),
        components: BTreeMap::from([
            (
                "some_unique_component_id1".into(),
                sensor(
                    SensorDeviceClass::Temperature,
                    UnitOfTemperature::Celsius.into(),
                    "temperature",
                    "temp01ae_t",
                ),
            ),
            (
                "some_unique_id2".into(),
                sensor(
                    SensorDeviceClass::Humidity,
                    UnitOfRatio::Percentage.into(),
                    "humidity",
                    "temp01ae_h",
                ),
            ),
        ]),
        device: Device {
            hw_version: Some("1.0rev2".into()),
            identifiers: vec!["ea334450945afc".into()],
            manufacturer: Some("Bla electronics".into()),
            model: Some("xya".into()),
            name: Some("Kitchen".into()),
            serial_number: Some("ea334450945afc".into()),
            sw_version: Some("1.0".into()),
            ..Default::default()
        },
        origin: Origin {
            name: "bla2mqtt".into(),
            support_url: Some("https://bla2mqtt.example.com/support".into()),
            sw_version: Some("2.1".into()),
        },
        shared: SharedOptions {
            qos: Some(Qos::ExactlyOnce),
            state_topic: Some("sensorBedroom/state".into()),
            ..Default::default()
        },
    }
}

#[test]
fn kitchen_snapshot() {
    insta::assert_json_snapshot!(kitchen());
}

/// The child device example from
/// <https://www.home-assistant.io/integrations/mqtt/#device-configuration-with-device-discovery>,
/// written with this crate: a power strip with a power sensor and two outlets
/// as child devices, each with a switch.
fn power_strip() -> DeviceDiscovery {
    let outlet = |n: u8| DiscoveryChildDevice {
        components: BTreeMap::from([(
            format!("outlet_{n}"),
            Component::from(Switch {
                command_topic: format!("power_strip/outlet_{n}/set"),
                name: Some("Switch".into()),
                unique_id: Some(format!("power_strip_outlet_{n}_switch")),
                ..Default::default()
            }),
        )]),
        identifiers: vec![format!("power_strip_outlet_{n}")],
        name: Some(format!("Outlet {n}")),
    };
    DeviceDiscovery {
        child_devices: vec![outlet(1), outlet(2)],
        components: BTreeMap::from([(
            "power".into(),
            Component::from(Sensor {
                device_class: Some(SensorDeviceClass::Power),
                name: Some("Power".into()),
                state_topic: "power_strip/power".into(),
                unique_id: Some("power_strip_power".into()),
                unit_of_measurement: Some(UnitOfPower::Watt.into()),
                ..Default::default()
            }),
        )]),
        device: Device {
            identifiers: vec!["power_strip".into()],
            manufacturer: Some("Bla electronics".into()),
            name: Some("Power strip".into()),
            ..Default::default()
        },
        origin: Origin {
            name: "bla2mqtt".into(),
            ..Default::default()
        },
        shared: SharedOptions::default(),
    }
}

#[test]
fn power_strip_snapshot() {
    insta::assert_json_snapshot!(power_strip());
}

#[cfg(feature = "json")]
mod json {
    use super::*;
    use pretty_assertions::assert_eq;
    use serde_json::json;

    /// [`kitchen`] as it reads back: the sensors inherit the shared `qos`.
    fn kitchen_inherited() -> DeviceDiscovery {
        let mut discovery = kitchen();
        for component in discovery.components.values_mut() {
            if let Component::Sensor(sensor) = component {
                sensor.qos = Some(Qos::ExactlyOnce);
            }
        }
        discovery
    }

    /// The docs example (keys expanded). The sensors have no `state_topic` of
    /// their own; they inherit it, and `qos`, from the shared options.
    #[test]
    fn docs_example_inherits_shared_options() {
        let discovery: DeviceDiscovery = support::from_fixture("device_discovery_kitchen.json");
        assert_eq!(discovery, kitchen_inherited());
    }

    /// Reading copies shared options into the components, so only a value
    /// that already has them survives a round trip unchanged.
    #[test]
    fn round_trip() {
        let json = serde_json::to_string(&kitchen()).unwrap();
        let back: DeviceDiscovery = serde_json::from_str(&json).unwrap();
        assert_eq!(back, kitchen_inherited());
        support::assert_round_trip(&kitchen_inherited());
    }

    #[test]
    fn component_options_override_shared_ones() {
        let discovery: DeviceDiscovery = serde_json::from_value(json!({
            "device": {"identifiers": "d1", "name": "D"},
            "origin": {"name": "app"},
            "state_topic": "shared/state",
            "components": {
                "a": {"platform": "sensor"},
                "b": {"platform": "sensor", "state_topic": "own/state"},
                "c": {"platform": "sensor", "unique_id": "c"}
            }
        }))
        .unwrap();
        let state_topic = |id: &str| match &discovery.components[id] {
            Component::Sensor(sensor) => sensor.state_topic.clone(),
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(
            discovery.components["a"],
            Component::Removed {
                platform: "sensor".into()
            }
        );
        assert_eq!(state_topic("b"), "own/state");
        assert_eq!(state_topic("c"), "shared/state");
    }

    /// The docs example (keys expanded).
    #[test]
    fn docs_child_device_example() {
        let discovery: DeviceDiscovery = support::from_fixture("device_discovery_power_strip.json");
        assert_eq!(discovery, power_strip());
        support::assert_round_trip(&power_strip());
    }

    #[test]
    fn child_components_inherit_shared_options() {
        let discovery: DeviceDiscovery = serde_json::from_value(json!({
            "device": {"identifiers": "d1"},
            "origin": {"name": "app"},
            "qos": 1,
            "child_devices": [{
                "identifiers": "d1_c1",
                "components": {
                    "a": {"platform": "switch", "command_topic": "a/set"},
                    "b": {"platform": "switch"}
                }
            }]
        }))
        .unwrap();
        let child = &discovery.child_devices[0];
        assert_eq!(child.identifiers, ["d1_c1"]);
        match &child.components["a"] {
            Component::Switch(switch) => assert_eq!(switch.qos, Some(Qos::AtLeastOnce)),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(
            child.components["b"],
            Component::Removed {
                platform: "switch".into()
            }
        );
        assert!(discovery.components.is_empty());
    }

    /// Only `device` and `origin` are required when reading; the rule that
    /// `components` or `child_devices` must be set is left to the builder.
    #[test]
    fn required_keys() {
        let full = json!({
            "device": {"identifiers": "d1"},
            "origin": {"name": "app"}
        });
        assert!(serde_json::from_value::<DeviceDiscovery>(full.clone()).is_ok());
        for key in ["device", "origin"] {
            let mut value = full.clone();
            value.as_object_mut().unwrap().remove(key);
            let error = serde_json::from_value::<DeviceDiscovery>(value).unwrap_err();
            assert!(error.to_string().contains(key), "{error}");
        }
    }
}

#[cfg(feature = "builder")]
mod builder {
    use super::*;
    use heinzel_hass::ChildDevice;

    fn device() -> Device {
        Device {
            identifiers: vec!["power_strip".into()],
            ..Default::default()
        }
    }

    fn switch(unique_id: &str) -> Component {
        Component::from(Switch {
            command_topic: "t".into(),
            unique_id: Some(unique_id.into()),
            ..Default::default()
        })
    }

    fn child(identifier: &str, component_id: &str) -> DiscoveryChildDevice {
        DiscoveryChildDevice::builder()
            .identifier(identifier)
            .components(BTreeMap::from([(
                component_id.into(),
                switch(component_id),
            )]))
            .build()
            .unwrap()
    }

    fn builder() -> heinzel_hass::discovery::DeviceDiscoveryBuilder {
        DeviceDiscovery::builder()
            .device(device())
            .origin(Origin::default())
            .clone()
    }

    #[test]
    fn requires_device_origin_and_components_or_child_devices() {
        assert!(DeviceDiscovery::builder().device(device()).build().is_err());
        assert!(builder().build().is_err());
        assert!(builder().components(BTreeMap::new()).build().is_err());
        let discovery = builder()
            .components(BTreeMap::from([("a".into(), switch("a"))]))
            .build()
            .unwrap();
        assert_eq!(discovery.shared, SharedOptions::default());
        assert!(
            builder()
                .child_devices(vec![child("c1", "a")])
                .build()
                .is_ok()
        );
    }

    #[test]
    fn checks_child_devices() {
        // Component IDs are unique across the device and its child devices.
        assert!(
            builder()
                .components(BTreeMap::from([("a".into(), switch("a"))]))
                .child_devices(vec![child("c1", "a")])
                .build()
                .is_err()
        );
        assert!(
            builder()
                .child_devices(vec![child("c1", "a"), child("c2", "a")])
                .build()
                .is_err()
        );
        // Child identifiers are unique and differ from the device's.
        assert!(
            builder()
                .child_devices(vec![child("c1", "a"), child("c1", "b")])
                .build()
                .is_err()
        );
        assert!(
            builder()
                .child_devices(vec![child("power_strip", "a")])
                .build()
                .is_err()
        );
        // The root device has no `child_device`.
        let mut with_child = device();
        with_child.child_device = Some(ChildDevice {
            identifiers: vec!["c1".into()],
            name: None,
        });
        assert!(
            builder()
                .device(with_child)
                .components(BTreeMap::from([("a".into(), switch("a"))]))
                .build()
                .is_err()
        );
        // Only entities in child devices, not even as removal entries.
        let mut tag = child("c1", "a");
        tag.components.insert(
            "t".into(),
            Component::Removed {
                platform: "tag".into(),
            },
        );
        assert!(builder().child_devices(vec![tag]).build().is_err());
    }

    #[test]
    fn child_device_requires_identifiers() {
        assert!(
            DiscoveryChildDevice::builder()
                .components(BTreeMap::new())
                .build()
                .is_err()
        );
    }
}
