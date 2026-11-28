//! The `device` block that ties entities to a device.

use serde::{Deserialize, Serialize};

/// Information about the device an entity belongs to, used to tie it into the
/// device registry. Only works when the entity has a `unique_id`.
///
/// Home Assistant requires at least one of `identifiers` or `connections`. The
/// builder enforces this, and the builders of the types that hold a device
/// enforce where a [`child_device`](Self::child_device) is allowed; deserialization does not, so payloads Home Assistant
/// would reject can still be inspected.
///
/// <https://www.home-assistant.io/integrations/mqtt/#device-configuration-options>
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "builder", derive(derive_builder::Builder))]
#[cfg_attr(
    feature = "builder",
    builder(setter(into, strip_option), build_fn(validate = "Self::validate"))
)]
pub struct Device {
    /// The child device the entity belongs to, a part of this device such as
    /// one outlet of a power strip. Requires the entity's `unique_id`. Not
    /// allowed for device triggers, tags and the device of a
    /// [`DeviceDiscovery`](crate::DeviceDiscovery), which lists its child
    /// devices in `child_devices` instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub child_device: Option<ChildDevice>,
    /// Link to the web page that manages the configuration of this device:
    /// `http://`, `https://` or an internal `homeassistant://` URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub configuration_url: Option<String>,
    /// Connections of the device to the outside world as
    /// `(connection_type, connection_identifier)` pairs, e.g.
    /// `("mac", "02:5b:26:a8:dc:12")`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "builder",
        builder(default, setter(each(name = "connection")))
    )]
    pub connections: Vec<(String, String)>,
    /// Hardware version of the device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub hw_version: Option<String>,
    /// IDs that uniquely identify the device, e.g. a serial number. Home
    /// Assistant also accepts a single string, which is read as a list of one.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::common::one_or_many::deserialize"
    )]
    #[cfg_attr(
        feature = "builder",
        builder(default, setter(each(name = "identifier", into)))
    )]
    pub identifiers: Vec<String>,
    /// Manufacturer of the device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub manufacturer: Option<String>,
    /// Model of the device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub model: Option<String>,
    /// Model identifier of the device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub model_id: Option<String>,
    /// Name of the device. Optional, but the docs recommend always setting
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub name: Option<String>,
    /// Serial number of the device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub serial_number: Option<String>,
    /// Area to suggest if the device is not in one yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub suggested_area: Option<String>,
    /// Firmware version of the device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub sw_version: Option<String>,
    /// Identifier of a device that routes messages between this device and
    /// Home Assistant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "builder", builder(default))]
    pub via_device: Option<String>,
}

#[cfg(feature = "builder")]
impl Device {
    /// Returns a builder for [`Device`].
    pub fn builder() -> DeviceBuilder {
        DeviceBuilder::default()
    }
}

#[cfg(feature = "builder")]
impl DeviceBuilder {
    fn validate(&self) -> Result<(), String> {
        let is_empty = |list: &Option<Vec<_>>| list.as_ref().is_none_or(Vec::is_empty);
        if is_empty(&self.identifiers) && self.connections.as_ref().is_none_or(Vec::is_empty) {
            return Err("at least one of `identifiers` or `connections` must be set".into());
        }
        Ok(())
    }
}

/// A child device: a part of a physical device with its own name and
/// entities, such as one outlet of a power strip or one channel of a
/// multi-channel switch. It belongs to its parent device and uses its area
/// unless another one is assigned. Only `identifiers` and `name` can be set;
/// everything else belongs to the parent device.
///
/// <https://www.home-assistant.io/integrations/mqtt/#child-devices>
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "builder", derive(derive_builder::Builder))]
#[cfg_attr(
    feature = "builder",
    builder(setter(into, strip_option), build_fn(validate = "Self::validate"))
)]
pub struct ChildDevice {
    /// IDs that uniquely identify the child device. Required, must not be
    /// empty, and must differ from the identifiers of the parent device. Home
    /// Assistant also accepts a single string, which is read as a list of one.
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
impl ChildDevice {
    /// Returns a builder for [`ChildDevice`].
    pub fn builder() -> ChildDeviceBuilder {
        ChildDeviceBuilder::default()
    }
}

#[cfg(feature = "builder")]
impl ChildDeviceBuilder {
    fn validate(&self) -> Result<(), String> {
        if self.identifiers.as_ref().is_none_or(Vec::is_empty) {
            return Err("`identifiers` must be set".into());
        }
        Ok(())
    }
}

/// Builder check for entities: a child device requires a `unique_id`.
#[cfg(feature = "builder")]
pub(crate) fn check_entity_device(
    device: &Option<Option<Device>>,
    unique_id: &Option<Option<String>>,
) -> Result<(), String> {
    if has_child_device(device) && !matches!(unique_id, Some(Some(_))) {
        return Err("`unique_id` is required when the device has a `child_device`".into());
    }
    Ok(())
}

/// Builder check for device triggers and tags, which do not support child
/// devices.
#[cfg(feature = "builder")]
pub(crate) fn check_no_child_device(device: &Option<Option<Device>>) -> Result<(), String> {
    if has_child_device(device) {
        return Err("`child_device` is not supported here".into());
    }
    Ok(())
}

#[cfg(feature = "builder")]
fn has_child_device(device: &Option<Option<Device>>) -> bool {
    matches!(
        device,
        Some(Some(Device {
            child_device: Some(_),
            ..
        }))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// Device block of the device discovery example in the MQTT docs
    /// (<https://www.home-assistant.io/integrations/mqtt/>), expanded.
    #[test]
    fn identifiers_as_single_string() {
        let device: Device = serde_json::from_str(
            r#"{
                "identifiers": "ea334450945afc",
                "name": "Kitchen",
                "manufacturer": "Bla electronics",
                "model": "xya",
                "sw_version": "1.0",
                "serial_number": "ea334450945afc",
                "hw_version": "1.0rev2"
            }"#,
        )
        .unwrap();
        assert_eq!(device.identifiers, ["ea334450945afc"]);
        assert_eq!(
            serde_json::to_value(&device).unwrap()["identifiers"],
            serde_json::json!(["ea334450945afc"])
        );
    }

    #[test]
    fn connections() {
        let json = r#"{"connections":[["mac","02:5b:26:a8:dc:12"]]}"#;
        let device: Device = serde_json::from_str(json).unwrap();
        assert_eq!(
            device.connections,
            [("mac".to_string(), "02:5b:26:a8:dc:12".to_string())]
        );
        assert_eq!(serde_json::to_string(&device).unwrap(), json);
    }

    /// `device` of the single component discovery example in
    /// <https://www.home-assistant.io/integrations/mqtt/#device-configuration-with-single-component-discovery>,
    /// expanded.
    #[test]
    fn child_device() {
        let json = r#"{
            "child_device": {"identifiers": "power_strip_outlet_1", "name": "Outlet 1"},
            "identifiers": "power_strip",
            "manufacturer": "Bla electronics",
            "name": "Power strip"
        }"#;
        let device: Device = serde_json::from_str(json).unwrap();
        assert_eq!(
            device.child_device,
            Some(ChildDevice {
                identifiers: vec!["power_strip_outlet_1".into()],
                name: Some("Outlet 1".into()),
            })
        );
        assert_eq!(
            serde_json::to_value(&device).unwrap()["child_device"],
            serde_json::json!({"identifiers": ["power_strip_outlet_1"], "name": "Outlet 1"})
        );
        assert!(serde_json::from_str::<ChildDevice>(r#"{"name": "Outlet 1"}"#).is_err());
    }

    #[test]
    fn empty_lists_are_skipped() {
        assert_eq!(serde_json::to_string(&Device::default()).unwrap(), "{}");
    }

    #[cfg(feature = "builder")]
    #[test]
    fn builder_requires_identification() {
        assert!(Device::builder().name("Kitchen").build().is_err());
        assert!(Device::builder().identifier("abc").build().is_ok());
        assert!(ChildDevice::builder().name("Outlet 1").build().is_err());
        assert!(
            ChildDevice::builder()
                .identifier("outlet_1")
                .build()
                .is_ok()
        );
        let device = Device::builder()
            .name("Kitchen")
            .connection(("mac".to_string(), "02:5b:26:a8:dc:12".to_string()))
            .build()
            .unwrap();
        assert_eq!(device.name.as_deref(), Some("Kitchen"));
        assert!(
            Device::builder()
                .name("Kitchen")
                .identifier("abc")
                .build()
                .is_ok()
        );
    }
}
