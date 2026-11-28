//! Discovery topics, Home Assistant's status topic, and device-based discovery
//! (one message that announces a device with all of its components).
//!
//! <https://www.home-assistant.io/integrations/mqtt/#mqtt-discovery>

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    common::{
        availability::{Availability, AvailabilityMode},
        device::Device,
        message_expiry_interval::MessageExpiryInterval,
        origin::Origin,
        qos::Qos,
    },
    component::{Component, Platform},
};

/// The default discovery prefix.
pub const DEFAULT_PREFIX: &str = "homeassistant";

/// The topic Home Assistant publishes its birth and last will messages to, by
/// default. Devices should subscribe to it and publish their discovery
/// payloads again when [`STATUS_ONLINE`] arrives.
pub const STATUS_TOPIC: &str = "homeassistant/status";

/// Home Assistant's default birth payload on [`STATUS_TOPIC`].
pub const STATUS_ONLINE: &str = "online";

/// Home Assistant's default last will payload on [`STATUS_TOPIC`].
pub const STATUS_OFFLINE: &str = "offline";

/// Returns the discovery topic
/// `<prefix>/<component>/[<node_id>/]<object_id>/config`, where `component` is
/// a platform like `sensor` or `device` for device-based discovery.
///
/// `node_id` and `object_id` must only contain `[a-zA-Z0-9_-]` (see
/// [`is_valid_id`]); Home Assistant ignores messages on other topics. This
/// function does not check them.
pub fn discovery_topic(
    prefix: &str,
    component: &str,
    node_id: Option<&str>,
    object_id: &str,
) -> String {
    match node_id {
        Some(node_id) => format!("{prefix}/{component}/{node_id}/{object_id}/config"),
        None => format!("{prefix}/{component}/{object_id}/config"),
    }
}

/// Returns the single component discovery topic for `config`, e.g.
/// `homeassistant/sensor/garden/temperature/config`. See [`discovery_topic`].
pub fn component_topic<P: Platform>(
    prefix: &str,
    _config: &P,
    node_id: Option<&str>,
    object_id: &str,
) -> String {
    discovery_topic(prefix, P::PLATFORM, node_id, object_id)
}

/// Returns the device discovery topic, e.g.
/// `homeassistant/device/kitchen/config`. See [`discovery_topic`].
pub fn device_topic(prefix: &str, node_id: Option<&str>, object_id: &str) -> String {
    discovery_topic(prefix, "device", node_id, object_id)
}

/// Returns whether `id` is a valid `node_id` or `object_id`: not empty and only
/// `[a-zA-Z0-9_-]`.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A device discovery payload, published to
/// `<discovery_prefix>/device/[<node_id>/]<object_id>/config`.
///
/// Serializing always works. Deserializing needs the `json` feature (see
/// [`Component`]). When reading, the shared options are copied into every
/// component that does not set them, including the components of child
/// devices, as Home Assistant does, so a payload that relies on a shared
/// `state_topic` still yields complete components. A value whose components
/// leave shared options unset therefore reads back with them set.
///
/// When writing, each component must be complete on its own: a
/// [`Sensor`](crate::sensor::Sensor) in `components` needs its own
/// `state_topic`, even if `shared.state_topic` is set.
///
/// The builder checks the rules of the docs: at least one of `components` and
/// `child_devices`, component IDs unique across the device and its child
/// devices, child device identifiers unique and different from the device's,
/// no `child_device` in `device`, and only entities in child devices.
/// Deserialization does not.
///
/// <https://www.home-assistant.io/integrations/mqtt/#device-discovery-payload>
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "builder", derive(derive_builder::Builder))]
#[cfg_attr(
    feature = "builder",
    builder(setter(into), build_fn(validate = "Self::validate"))
)]
pub struct DeviceDiscovery {
    /// Child devices of the device, each with its own components. Optional
    /// when `components` is set.
    ///
    /// <https://www.home-assistant.io/integrations/mqtt/#device-configuration-with-device-discovery>
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub child_devices: Vec<DiscoveryChildDevice>,
    /// The components of the device, keyed by an ID that is unique within the
    /// device and its child devices. Optional when `child_devices` is set.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub components: BTreeMap<String, Component>,
    /// The device. Required. Must not have a `child_device`.
    pub device: Device,
    /// The application that sent the message. Required.
    pub origin: Origin,
    /// Options inherited by all components that do not set them.
    #[serde(flatten)]
    #[cfg_attr(feature = "builder", builder(default))]
    pub shared: SharedOptions,
}

#[cfg(feature = "builder")]
impl DeviceDiscovery {
    /// Returns a builder for [`DeviceDiscovery`].
    pub fn builder() -> DeviceDiscoveryBuilder {
        DeviceDiscoveryBuilder::default()
    }
}

#[cfg(feature = "builder")]
impl DeviceDiscoveryBuilder {
    /// Like `validate_device_discovery_components` in Home Assistant's
    /// `mqtt/schemas.py`, plus the rules of the child device schema.
    fn validate(&self) -> Result<(), String> {
        use std::collections::BTreeSet;

        let no_children = Vec::new();
        let children = self.child_devices.as_ref().unwrap_or(&no_children);
        let no_components = BTreeMap::new();
        let components = self.components.as_ref().unwrap_or(&no_components);
        if components.is_empty() && children.is_empty() {
            return Err("at least one of `components` or `child_devices` must be set".into());
        }
        if self
            .device
            .as_ref()
            .is_some_and(|device| device.child_device.is_some())
        {
            return Err(
                "`device` must not have a `child_device`; use `child_devices` instead".into(),
            );
        }
        let mut component_ids: BTreeSet<&str> = components.keys().map(String::as_str).collect();
        let mut child_identifiers = BTreeSet::new();
        for child in children {
            for (id, component) in &child.components {
                if !component_ids.insert(id) {
                    return Err(format!("duplicate component ID `{id}`"));
                }
                if NOT_IN_CHILD_DEVICES.contains(&component.platform()) {
                    return Err(format!(
                        "component `{id}`: child devices only support entities, not `{}`",
                        component.platform()
                    ));
                }
            }
            for identifier in &child.identifiers {
                if !child_identifiers.insert(identifier.as_str()) {
                    return Err(format!("duplicate child device identifier `{identifier}`"));
                }
                if self
                    .device
                    .as_ref()
                    .is_some_and(|device| device.identifiers.contains(identifier))
                {
                    return Err(format!(
                        "child device identifier `{identifier}` is also an identifier of the device"
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Platforms that are not entities and cannot be part of a child device.
#[cfg(feature = "builder")]
const NOT_IN_CHILD_DEVICES: &[&str] = &["device_automation", "tag"];

/// A child device in a [`DeviceDiscovery`] payload: a part of the device with
/// its own name and components. Deserializing needs the `json` feature (see
/// [`Component`]).
///
/// <https://www.home-assistant.io/integrations/mqtt/#device-configuration-with-device-discovery>
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "json", derive(Deserialize))]
#[cfg_attr(feature = "builder", derive(derive_builder::Builder))]
#[cfg_attr(
    feature = "builder",
    builder(setter(into, strip_option), build_fn(validate = "Self::validate"))
)]
pub struct DiscoveryChildDevice {
    /// The components of the child device, keyed by an ID that is unique
    /// within the device and its child devices. Only entities, no device
    /// triggers or tags. Required.
    pub components: BTreeMap<String, Component>,
    /// IDs that uniquely identify the child device. Required, must not be
    /// empty, and must differ from the identifiers of the device and of the
    /// other child devices. Home Assistant also accepts a single string, which
    /// is read as a list of one.
    #[serde(deserialize_with = "crate::common::one_or_many::deserialize")]
    #[cfg_attr(
        feature = "builder",
        builder(default, setter(each(name = "identifier", into)))
    )]
    pub identifiers: Vec<String>,
    /// Name of the child device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub name: Option<String>,
}

#[cfg(feature = "builder")]
impl DiscoveryChildDevice {
    /// Returns a builder for [`DiscoveryChildDevice`].
    pub fn builder() -> DiscoveryChildDeviceBuilder {
        DiscoveryChildDeviceBuilder::default()
    }
}

#[cfg(feature = "builder")]
impl DiscoveryChildDeviceBuilder {
    fn validate(&self) -> Result<(), String> {
        if self.identifiers.as_ref().is_none_or(Vec::is_empty) {
            return Err("`identifiers` must be set".into());
        }
        Ok(())
    }
}

/// Options at the root of a [`DeviceDiscovery`] payload that every component
/// inherits unless it sets them itself.
///
/// The docs list the availability options, `command_topic`, `encoding`, `qos`
/// and `state_topic`; Home Assistant also shares `message_expiry_interval`.
///
/// <https://www.home-assistant.io/integrations/mqtt/#device-discovery-payload>
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "builder", derive(derive_builder::Builder))]
#[cfg_attr(feature = "builder", builder(default, setter(into, strip_option)))]
pub struct SharedOptions {
    /// Topics that report the availability of the components.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub availability: Vec<Availability>,
    /// How the `availability` topics are combined. Default: `latest`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub availability_mode: Option<AvailabilityMode>,
    /// Topic to publish commands to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_topic: Option<String>,
    /// Encoding of payloads. Default: `utf-8`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    /// Message expiry interval for command payloads. Not in the docs' list of
    /// shared options; shared by Home Assistant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_expiry_interval: Option<MessageExpiryInterval>,
    /// QoS level. Default: `0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qos: Option<Qos>,
    /// Topic to receive state updates from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_topic: Option<String>,
}

#[cfg(feature = "json")]
impl<'de> Deserialize<'de> for DeviceDiscovery {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        use serde_json::{Map, Value};

        fn take<T: serde::de::DeserializeOwned, E: Error>(
            root: &mut Map<String, Value>,
            key: &'static str,
        ) -> Result<T, E> {
            let value = root.remove(key).ok_or_else(|| E::missing_field(key))?;
            serde_json::from_value(value).map_err(E::custom)
        }

        let mut root = Map::deserialize(deserializer)?;
        let device = take(&mut root, "device")?;
        let origin = take(&mut root, "origin")?;
        let components = root.remove("components");
        let child_devices = root.remove("child_devices");
        let shared: SharedOptions =
            serde_json::from_value(Value::Object(root)).map_err(D::Error::custom)?;

        // Like `_merge_common_device_options` in Home Assistant's
        // `mqtt/discovery.py`; removal entries (only `platform`) are left alone.
        let Value::Object(shared_values) =
            serde_json::to_value(&shared).map_err(D::Error::custom)?
        else {
            return Err(D::Error::custom(
                "shared options must serialize to an object",
            ));
        };
        let merge = |components: &mut Value| {
            let Value::Object(components) = components else {
                return;
            };
            for config in components.values_mut() {
                if let Value::Object(config) = config
                    && config.keys().any(|key| key != "platform")
                {
                    for (key, value) in &shared_values {
                        config.entry(key).or_insert_with(|| value.clone());
                    }
                }
            }
        };

        let components = match components {
            Some(mut components) => {
                merge(&mut components);
                serde_json::from_value(components).map_err(D::Error::custom)?
            }
            None => BTreeMap::new(),
        };
        let child_devices = match child_devices {
            Some(mut child_devices) => {
                if let Value::Array(child_devices) = &mut child_devices {
                    for child_device in child_devices {
                        if let Some(components) = child_device.get_mut("components") {
                            merge(components);
                        }
                    }
                }
                serde_json::from_value(child_devices).map_err(D::Error::custom)?
            }
            None => Vec::new(),
        };

        Ok(Self {
            child_devices,
            components,
            device,
            origin,
            shared,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sensor::Sensor;
    use pretty_assertions::assert_eq;

    #[test]
    fn topics() {
        assert_eq!(
            component_topic(DEFAULT_PREFIX, &Sensor::default(), None, "temp01"),
            "homeassistant/sensor/temp01/config"
        );
        assert_eq!(
            component_topic("ha", &Sensor::default(), Some("garden"), "temp01"),
            "ha/sensor/garden/temp01/config"
        );
        assert_eq!(
            device_topic(DEFAULT_PREFIX, None, "0AFFD2"),
            "homeassistant/device/0AFFD2/config"
        );
        assert_eq!(
            device_topic(DEFAULT_PREFIX, Some("bridge"), "0AFFD2"),
            "homeassistant/device/bridge/0AFFD2/config"
        );
    }

    #[test]
    fn valid_ids() {
        assert!(is_valid_id("garden_01-a"));
        for id in ["", "a b", "a/b", "a.b", "ä", "a+"] {
            assert!(!is_valid_id(id), "{id:?}");
        }
    }
}
