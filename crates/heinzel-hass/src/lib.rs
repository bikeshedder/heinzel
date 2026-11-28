//! Typed Home Assistant MQTT discovery payloads.
//!
//! Plain structs and enums with `serde` support that describe the JSON Home
//! Assistant expects on its discovery topics. No MQTT client, no I/O.
//!
//! <https://www.home-assistant.io/integrations/mqtt/>

mod string_enum;

#[cfg(feature = "json")]
pub mod abbreviations;
pub mod common;
pub mod component;
pub mod discovery;

pub use common::unit;
pub use common::{
    availability::{Availability, AvailabilityMode},
    device::{ChildDevice, Device},
    entity_category::EntityCategory,
    message_expiry_interval::{MessageExpiryInterval, TimePeriod},
    nullable::Nullable,
    origin::Origin,
    qos::Qos,
    state_class::StateClass,
    temperature_unit::TemperatureUnit,
    unit::Unit,
};
pub use component::{
    Component, Platform, alarm_control_panel, binary_sensor, button, camera, climate, cover, date,
    datetime, device_tracker, device_trigger, event, fan, humidifier, image, infrared, lawn_mower,
    light, lock, notify, number, scene, select, sensor, siren, switch, tag, text, time, update,
    vacuum, valve, water_heater,
};
pub use discovery::{DeviceDiscovery, DiscoveryChildDevice, SharedOptions};
pub use string_enum::UnknownValue;
