//! Home Assistant device discovery, generated from the device definition.

use std::collections::BTreeMap;

use heinzel_hass::{
    Availability, Component, DeviceDiscovery, EntityCategory, Nullable, Origin, SharedOptions,
    binary_sensor::BinarySensor,
    button::Button,
    number::Number,
    select::Select,
    sensor::{Sensor, SensorDeviceClass},
    switch::Switch,
    text::Text,
};

use crate::{
    device::Node,
    entity::{AnyEntity, Category, Kind},
    id::Id,
    topics::Topics,
    value::Datatype,
};

/// The discovery topic and payload of a device. Children are linked to their
/// parent (`via_device`) and available while the root is.
pub(crate) fn discovery(prefix: &str, node: &Node, availability: String) -> (String, Vec<u8>) {
    let Node {
        key, info, topics, ..
    } = node;
    // By key, so a renamed entity stays the same component.
    let components = node
        .entities
        .iter()
        .map(|entity| (entity.key().to_owned(), component(node, topics, &**entity)))
        .chain(node.removed.iter().map(|(key, platform)| {
            (
                key.clone(),
                Component::Removed {
                    platform: (*platform).to_owned(),
                },
            )
        }))
        .collect::<BTreeMap<_, _>>();
    let discovery = DeviceDiscovery {
        components,
        device: heinzel_hass::Device {
            identifiers: vec![key.to_string()],
            via_device: node.parent_key.as_ref().map(Id::to_string),
            name: info.name.clone(),
            manufacturer: info.manufacturer.clone(),
            model: info.model.clone(),
            serial_number: info.serial_number.clone(),
            hw_version: info.hw_version.clone(),
            sw_version: info.sw_version.clone(),
            configuration_url: info.configuration_url.clone(),
            ..Default::default()
        },
        origin: Origin {
            name: "heinzel".to_owned(),
            sw_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            support_url: Some(env!("CARGO_PKG_REPOSITORY").to_owned()),
        },
        shared: SharedOptions {
            availability: vec![Availability {
                topic: availability,
                ..Default::default()
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    let topic = topic(prefix, key);
    let payload = serde_json::to_vec(&discovery).expect("discovery payloads always serialize");
    (topic, payload)
}

/// The discovery topic of the device with the full key `key`, which is also
/// its Home Assistant identifier, so a renamed device replaces its discovery.
pub(crate) fn topic(prefix: &str, key: &Id) -> String {
    heinzel_hass::discovery::device_topic(prefix, None, key)
}

/// The Home Assistant unique ID of an entity: the full key of its device and
/// its key, joined with `_`.
pub(crate) fn unique_id(device: &Node, entity: &dyn AnyEntity) -> String {
    format!("{}_{}", device.key, entity.key())
}

/// The default entity ID of an entity: the override, or the platform and the
/// full device ID (with the root's ID replaced by the entity ID prefix) and
/// the entity ID, joined with `_`, which satisfies Home Assistant's rules
/// for object IDs.
pub(crate) fn default_entity_id(device: &Node, entity: &dyn AnyEntity) -> String {
    let spec = entity.spec();
    spec.default_entity_id
        .clone()
        .unwrap_or_else(|| format!("{}.{}_{}", spec.platform(), device.entity_ids, entity.id()))
}

/// Fields every component has.
struct Common {
    name: Option<Nullable<String>>,
    unique_id: Option<String>,
    default_entity_id: Option<String>,
    entity_category: Option<EntityCategory>,
}

impl Common {
    fn new(device: &Node, entity: &dyn AnyEntity) -> Self {
        let spec = entity.spec();
        Self {
            name: Some(Nullable::Value(
                spec.name.clone().unwrap_or_else(|| entity.id().to_owned()),
            )),
            default_entity_id: Some(default_entity_id(device, entity)),
            unique_id: Some(unique_id(device, entity)),
            entity_category: match (spec.category, spec.kind) {
                (Category::Primary, _) => None,
                // Home Assistant rejects `config` for read-only entities.
                (Category::Config, Kind::Sensor) => None,
                (Category::Config, _) => Some(EntityCategory::Config),
                (Category::Diagnostic, _) => Some(EntityCategory::Diagnostic),
            },
        }
    }
}

/// Fills the fields of `Common` into a component struct.
macro_rules! with_common {
    ($common:expr, $ty:ident { $($field:ident: $value:expr),* $(,)? }) => {{
        let common = $common;
        $ty {
            name: common.name,
            unique_id: common.unique_id,
            default_entity_id: common.default_entity_id,
            entity_category: common.entity_category,
            $($field: $value,)*
            ..Default::default()
        }
    }};
}

/// Home Assistant's value template that turns an empty payload into unknown.
///
/// `clear` publishes an empty retained payload because it deletes the
/// retained value; `None` would stay on the broker as a value. Home
/// Assistant ignores an empty payload on sensor, binary_sensor, switch,
/// number and select, which would keep the stale state, but shows `None`
/// as unknown on all of them. Text stores both literally.
const UNKNOWN_TEMPLATE: &str = "{{ value if value else None }}";

fn component(device: &Node, topics: &Topics, entity: &dyn AnyEntity) -> Component {
    let spec = entity.spec();
    let id = entity.id();
    let state_topic = topics.state(id);
    let command_topic = topics.command(id);
    // An empty payload (a deleted retained value, see `clear`) becomes
    // `None`, which Home Assistant shows as unknown. Not for text, where
    // every payload is a value.
    let unknown = (spec.datatype != Datatype::String).then(|| UNKNOWN_TEMPLATE.to_owned());
    let mut component = match (spec.kind, &spec.datatype) {
        (Kind::Sensor, Datatype::Boolean) => Component::BinarySensor(with_common!(
            Common::new(device, entity),
            BinarySensor {
                state_topic: state_topic,
                payload_on: Some("true".to_owned()),
                payload_off: Some("false".to_owned()),
                device_class: parse(spec.device_class()),
                value_template: unknown,
            }
        )),
        (Kind::Sensor, Datatype::Enum(options)) => Component::Sensor(with_common!(
            Common::new(device, entity),
            Sensor {
                state_topic: state_topic,
                device_class: Some(SensorDeviceClass::Enum),
                options: Some(options.clone()),
                value_template: unknown,
            }
        )),
        (Kind::Sensor, _) => Component::Sensor(with_common!(
            Common::new(device, entity),
            Sensor {
                state_topic: state_topic,
                unit_of_measurement: spec.unit.clone(),
                device_class: parse(spec.device_class()),
                state_class: spec.state_class(),
                value_template: unknown,
            }
        )),
        (Kind::Control, Datatype::Boolean) => Component::Switch(with_common!(
            Common::new(device, entity),
            Switch {
                command_topic: command_topic,
                state_topic: Some(state_topic),
                payload_on: Some("true".to_owned()),
                payload_off: Some("false".to_owned()),
                state_on: Some("true".to_owned()),
                state_off: Some("false".to_owned()),
                device_class: parse(spec.device_class()),
                value_template: unknown,
            }
        )),
        (Kind::Control, Datatype::Integer | Datatype::Float) => Component::Number(with_common!(
            Common::new(device, entity),
            Number {
                command_topic: command_topic,
                state_topic: Some(state_topic),
                min: spec.min,
                max: spec.max,
                step: spec.step,
                unit_of_measurement: spec.unit.clone(),
                device_class: parse(spec.device_class()),
                value_template: unknown,
            }
        )),
        (Kind::Control, Datatype::Enum(options)) => Component::Select(with_common!(
            Common::new(device, entity),
            Select {
                command_topic: command_topic,
                state_topic: Some(state_topic),
                options: options.clone(),
                value_template: unknown,
            }
        )),
        (Kind::Control, Datatype::String) => Component::Text(with_common!(
            Common::new(device, entity),
            Text {
                command_topic: command_topic,
                state_topic: Some(state_topic),
            }
        )),
        (Kind::Button, _) => Component::Button(with_common!(
            Common::new(device, entity),
            Button {
                command_topic: command_topic,
            }
        )),
    };
    if let Some(hook) = &spec.hass {
        hook(&mut component);
    }
    component
}

/// A platform's device class from its string. Unknown strings become the
/// platform enum's `Other` variant.
fn parse<C: std::str::FromStr<Err = std::convert::Infallible>>(class: Option<&str>) -> Option<C> {
    class.map(|class| match class.parse() {
        Ok(class) => class,
        Err(never) => match never {},
    })
}
