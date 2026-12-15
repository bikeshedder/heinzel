use crate::id::InvalidId;

/// Errors from starting or changing a device.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A device or entity ID breaks the rules of [`Id`](crate::Id).
    #[error(transparent)]
    InvalidId(#[from] InvalidId),
    /// Two devices (a device and its children) have the same ID.
    #[error("duplicate device ID {0:?}")]
    DuplicateDevice(String),
    /// Two devices of the tree have the same full key, e.g. two children of
    /// a device with the same key.
    #[error("duplicate device key {0:?}")]
    DuplicateDeviceKey(String),
    /// Two entities of a device have the same ID.
    #[error("duplicate entity ID {entity:?} in device {device:?}")]
    DuplicateEntity {
        /// The device.
        device: String,
        /// The entity.
        entity: String,
    },
    /// An entity is configured in a way no type rules out, e.g. with an
    /// empty range or a restore default outside its range.
    #[error("invalid entity {entity:?} in device {device:?}: {reason}")]
    InvalidEntity {
        /// The device.
        device: String,
        /// The entity.
        entity: String,
        /// What is wrong.
        reason: String,
    },
    /// No device of the tree has this full ID.
    #[error("unknown device {0:?}")]
    UnknownDevice(String),
    /// The device has no entity with this ID.
    #[error("unknown entity {entity:?} in device {device:?}")]
    UnknownEntity {
        /// The device.
        device: String,
        /// The entity.
        entity: String,
    },
    /// The root device can't be removed, only stopped.
    #[error("device {0:?} is the root, not a child")]
    RootDevice(String),
    /// The MQTT client is closed.
    #[error(transparent)]
    Mqtt(#[from] heinzel_mqtt::Error),
}
