//! Values of entities and how they look on the wire.
//!
//! Payloads are plain text (`21.5`, `true`, `active`), so any MQTT tool can
//! read and write them.

use std::fmt;

use heinzel_hass::{
    binary_sensor::BinarySensorDeviceClass, number::NumberDeviceClass, sensor::SensorDeviceClass,
    switch::SwitchDeviceClass,
};

/// A type an entity can hold: its datatype and how it looks on the wire.
///
/// Implemented for `bool`, the integer types, `f32`, `f64` and `String`.
/// Implement it for your own enums with [`value_enum!`](crate::value_enum).
pub trait Value: Clone + PartialEq + fmt::Debug + Send + Sync + 'static {
    /// Device classes a read-only entity of this type can have, e.g.
    /// [`SensorDeviceClass`] for numbers and [`BinarySensorDeviceClass`] for
    /// `bool`.
    type SensorClass: DeviceClass;
    /// Device classes a writable entity of this type can have, e.g.
    /// [`NumberDeviceClass`] for numbers and [`SwitchDeviceClass`] for `bool`.
    type ControlClass: DeviceClass;

    /// The datatype: decides the Home Assistant platform and checks options.
    fn datatype() -> Datatype;

    /// The payload.
    fn encode(&self) -> String;

    /// Parses a payload.
    fn decode(payload: &str) -> Result<Self, InvalidValue>;
}

/// A [`Value`] that is a number: allows ranges, steps and units.
pub trait Numeric: Value + Copy + PartialOrd {
    /// The value as `f64`, for ranges and steps.
    fn to_f64(self) -> f64;
}

/// Datatype of an entity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Datatype {
    /// `true` or `false`.
    Boolean,
    /// A whole number.
    Integer,
    /// A floating point number.
    Float,
    /// Any text.
    String,
    /// One of a fixed set of strings.
    Enum(Vec<String>),
}

impl Datatype {
    /// An enum with the given options.
    pub fn options<S: Into<String>>(options: impl IntoIterator<Item = S>) -> Self {
        Self::Enum(options.into_iter().map(Into::into).collect())
    }

    /// Whether it is [`Integer`](Self::Integer) or [`Float`](Self::Float).
    pub fn is_numeric(&self) -> bool {
        matches!(self, Self::Integer | Self::Float)
    }
}

/// A payload that does not decode as the entity's type.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid payload {payload:?}, expected {expected}")]
pub struct InvalidValue {
    /// The rejected payload.
    pub payload: String,
    /// What would have been accepted, e.g. `"an integer"`.
    pub expected: String,
}

impl InvalidValue {
    /// `payload` is not what was `expected`, e.g. `"a number"`.
    pub fn new(payload: &str, expected: impl Into<String>) -> Self {
        Self {
            payload: payload.to_owned(),
            expected: expected.into(),
        }
    }

    /// `payload` is not one of `options`; the message lists them.
    pub fn one_of<S: AsRef<str>>(payload: &str, options: &[S]) -> Self {
        let options: Vec<String> = options
            .iter()
            .map(|option| format!("`{}`", option.as_ref()))
            .collect();
        Self::new(payload, format!("one of {}", options.join(", ")))
    }
}

/// A value whose type is only known at runtime, e.g. a parameter from a
/// catalog file.
///
/// Entities have a [`Value`] type, but [`State<DynValue>`](crate::State)
/// holds the state of any of them, to keep entities of different types in
/// one map. [`control_dyn`](crate::DeviceBuilder::control_dyn) maps the
/// commands of a control as `DynValue`s.
#[derive(Clone, Debug, PartialEq)]
pub enum DynValue {
    /// A `bool`.
    Boolean(bool),
    /// An integer.
    Integer(i64),
    /// A floating point number.
    Float(f64),
    /// A string, or an option of an enum.
    String(String),
}

impl DynValue {
    /// The value as `f64`, if it is a number.
    #[allow(clippy::cast_precision_loss)]
    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            Self::Integer(value) => Some(value as f64),
            Self::Float(value) => Some(value),
            _ => None,
        }
    }

    /// The dynamic value of `value`.
    pub(crate) fn of<T: Value>(value: &T) -> Self {
        let payload = value.encode();
        let parsed = match T::datatype() {
            Datatype::Boolean => bool::decode(&payload).ok().map(Self::Boolean),
            Datatype::Integer => i64::decode(&payload).ok().map(Self::Integer),
            Datatype::Float => f64::decode(&payload).ok().map(Self::Float),
            Datatype::String | Datatype::Enum(_) => None,
        };
        parsed.unwrap_or(Self::String(payload))
    }

    /// The value as a `T`, if it is one.
    pub(crate) fn to<T: Value>(&self) -> Result<T, InvalidValue> {
        T::decode(&self.to_string())
    }
}

/// The payload.
impl fmt::Display for DynValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Boolean(value) => value.fmt(f),
            Self::Integer(value) => value.fmt(f),
            Self::Float(value) => value.fmt(f),
            Self::String(value) => value.fmt(f),
        }
    }
}

macro_rules! dyn_from {
    ($($variant:ident($($ty:ty),*)),*) => {
        $($(impl From<$ty> for DynValue {
            fn from(value: $ty) -> Self {
                Self::$variant(value.into())
            }
        })*)*
    };
}

dyn_from!(
    Boolean(bool),
    Integer(i8, i16, i32, i64, u8, u16, u32),
    Float(f32, f64),
    String(String, &str)
);

/// A device class, i.e. what an entity measures or controls (`power`,
/// `window`, `outlet`, …). The vocabulary is Home Assistant's.
pub trait DeviceClass: Send + Sync + 'static {
    /// The device class string, e.g. `"power"`.
    fn as_str(&self) -> &str;
}

/// For value types that have no device classes; has no values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoDeviceClass {}

impl DeviceClass for NoDeviceClass {
    fn as_str(&self) -> &str {
        match *self {}
    }
}

macro_rules! device_class {
    ($($ty:ty),*) => {
        $(impl DeviceClass for $ty {
            fn as_str(&self) -> &str {
                <$ty>::as_str(self)
            }
        })*
    };
}

device_class!(
    SensorDeviceClass,
    BinarySensorDeviceClass,
    NumberDeviceClass,
    SwitchDeviceClass
);

impl Value for bool {
    type SensorClass = BinarySensorDeviceClass;
    type ControlClass = SwitchDeviceClass;

    fn datatype() -> Datatype {
        Datatype::Boolean
    }

    fn encode(&self) -> String {
        self.to_string()
    }

    fn decode(payload: &str) -> Result<Self, InvalidValue> {
        payload
            .parse()
            .map_err(|_| InvalidValue::one_of(payload, &["true", "false"]))
    }
}

impl Value for String {
    type SensorClass = NoDeviceClass;
    type ControlClass = NoDeviceClass;

    fn datatype() -> Datatype {
        Datatype::String
    }

    fn encode(&self) -> String {
        self.clone()
    }

    fn decode(payload: &str) -> Result<Self, InvalidValue> {
        Ok(payload.to_owned())
    }
}

macro_rules! integer {
    ($($ty:ty),*) => {
        $(
            impl Value for $ty {
                type SensorClass = SensorDeviceClass;
                type ControlClass = NumberDeviceClass;

                fn datatype() -> Datatype {
                    Datatype::Integer
                }

                fn encode(&self) -> String {
                    self.to_string()
                }

                fn decode(payload: &str) -> Result<Self, InvalidValue> {
                    payload.trim().parse().map_err(|_| {
                        InvalidValue::new(
                            payload,
                            format!("an integer from {} to {}", <$ty>::MIN, <$ty>::MAX),
                        )
                    })
                }
            }

            impl Numeric for $ty {
                #[allow(clippy::cast_lossless, clippy::cast_precision_loss)]
                fn to_f64(self) -> f64 {
                    self as f64
                }
            }
        )*
    };
}

macro_rules! float {
    ($($ty:ty),*) => {
        $(
            impl Value for $ty {
                type SensorClass = SensorDeviceClass;
                type ControlClass = NumberDeviceClass;

                fn datatype() -> Datatype {
                    Datatype::Float
                }

                fn encode(&self) -> String {
                    self.to_string()
                }

                fn decode(payload: &str) -> Result<Self, InvalidValue> {
                    payload
                        .trim()
                        .parse()
                        .map_err(|_| InvalidValue::new(payload, "a number"))
                }
            }

            impl Numeric for $ty {
                #[allow(clippy::cast_lossless)]
                fn to_f64(self) -> f64 {
                    self as f64
                }
            }
        )*
    };
}

integer!(i8, i16, i32, i64, u8, u16, u32, u64);
float!(f32, f64);

/// Implements [`Value`] for a fieldless enum, mapping each variant to its
/// payload string.
///
/// ```
/// #[derive(Clone, Copy, Debug, PartialEq)]
/// enum ChargingState {
///     Ready,
///     Active,
///     Suspended,
/// }
///
/// heinzel_sdk::value_enum!(ChargingState {
///     Ready => "ready",
///     Active => "active",
///     Suspended => "suspended",
/// });
///
/// use heinzel_sdk::Value;
/// assert_eq!(ChargingState::Active.encode(), "active");
/// assert_eq!(ChargingState::decode("ready"), Ok(ChargingState::Ready));
/// assert_eq!(
///     ChargingState::decode("idle").unwrap_err().to_string(),
///     "invalid payload \"idle\", expected one of `ready`, `active`, `suspended`",
/// );
/// ```
#[macro_export]
macro_rules! value_enum {
    ($ty:ident { $($variant:ident => $payload:literal),+ $(,)? }) => {
        impl $crate::Value for $ty {
            type SensorClass = $crate::NoDeviceClass;
            type ControlClass = $crate::NoDeviceClass;

            fn datatype() -> $crate::Datatype {
                $crate::Datatype::options([$($payload),+])
            }

            fn encode(&self) -> ::std::string::String {
                ::std::string::String::from(match self {
                    $($ty::$variant => $payload,)+
                })
            }

            fn decode(payload: &str) -> ::core::result::Result<Self, $crate::InvalidValue> {
                match payload {
                    $($payload => ::core::result::Result::Ok($ty::$variant),)+
                    _ => ::core::result::Result::Err(
                        $crate::InvalidValue::one_of(payload, &[$($payload),+]),
                    ),
                }
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_payloads() {
        assert_eq!(true.encode(), "true");
        assert_eq!(bool::decode("false"), Ok(false));
        assert!(bool::decode("on").is_err());
        assert_eq!(21.5f64.encode(), "21.5");
        assert_eq!(u16::decode("6000"), Ok(6000));
        assert_eq!(u16::decode(" 6000\n"), Ok(6000));
        assert_eq!(
            u16::decode("-1").unwrap_err().to_string(),
            "invalid payload \"-1\", expected an integer from 0 to 65535"
        );
        assert_eq!(String::decode("Active"), Ok("Active".to_owned()));
    }

    #[test]
    fn dynamic_values() {
        assert_eq!(DynValue::of(&21u16), DynValue::Integer(21));
        assert_eq!(DynValue::of(&21.5f64), DynValue::Float(21.5));
        assert_eq!(DynValue::of(&true), DynValue::Boolean(true));
        assert_eq!(DynValue::of(&"eco".to_owned()), "eco".into());
        assert_eq!(DynValue::Integer(21).to::<f64>(), Ok(21.0));
        assert!(DynValue::Float(21.5).to::<u16>().is_err());
        assert_eq!(DynValue::Float(45.5).to_string(), "45.5");
    }

    #[test]
    fn device_class_strings() {
        assert_eq!(DeviceClass::as_str(&SensorDeviceClass::Power), "power");
        assert_eq!(DeviceClass::as_str(&SwitchDeviceClass::Outlet), "outlet");
    }
}
