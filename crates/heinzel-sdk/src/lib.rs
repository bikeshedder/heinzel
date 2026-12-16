#![cfg_attr(feature = "derive", doc = include_str!("../README.md"))]
#![cfg_attr(
    not(feature = "derive"),
    doc = "Define a device and its entities once. The `README.md` (and these docs with the `derive` feature) explains it."
)]
#![warn(missing_docs)]

mod config;
mod device;
mod discovery;
mod drops;
mod entities;
mod entity;
mod error;
mod id;
mod info;
mod settings;
mod topics;
mod units;
mod value;

pub use config::{DeviceConfig, HomeAssistantConfig};
pub use device::{Commands, Device, DeviceBuilder, DeviceHandle, Running};
pub use entities::EntitySet;
#[doc(hidden)]
pub use entities::derive as __derive;
pub use entities::{CommandMap, Entities};
pub use entity::{Button, Category, Control, EntityBuilder, Sensor, State};
pub use error::Error;
/// Derives [`Device`](trait@Device) and [`Entities`](trait@Entities).
#[cfg(feature = "derive")]
pub use heinzel_sdk_macros::{Device, Entities};
pub use id::{Id, InvalidId};
pub use info::Info;
pub use settings::Settings;
pub use value::{Datatype, DeviceClass, DynValue, InvalidValue, NoDeviceClass, Numeric, Value};

/// The vocabulary for units, device and state classes, shared with Home
/// Assistant.
pub mod vocabulary {
    pub use heinzel_hass::{
        StateClass, Unit, binary_sensor::BinarySensorDeviceClass, number::NumberDeviceClass,
        sensor::SensorDeviceClass, switch::SwitchDeviceClass, unit,
    };
}

pub use heinzel_mqtt as mqtt;

/// Home Assistant discovery types, for [`EntityBuilder::hass`].
pub use heinzel_hass as hass;
