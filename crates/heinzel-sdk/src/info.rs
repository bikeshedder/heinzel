//! Information about a device.

/// Information about a device: name, manufacturer, model, versions.
///
/// Static information usually comes from `#[device(...)]`, whose keys are
/// these methods; information known only at runtime goes on the builder,
/// either one by one (`builder.serial_number(…)`) or as an `Info`, e.g. read
/// from the hardware:
///
/// ```
/// # use heinzel_sdk::Info;
/// let info = Info::new().serial_number("22011234").sw_version("3.10.57");
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub(crate) name: Option<String>,
    pub(crate) manufacturer: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) serial_number: Option<String>,
    pub(crate) hw_version: Option<String>,
    pub(crate) sw_version: Option<String>,
    pub(crate) configuration_url: Option<String>,
}

/// Defines the fields' setters on `Info`, the shortcuts on `DeviceBuilder`
/// and `Info::merge`.
macro_rules! fields {
    ($($(#[$meta:meta])* $field:ident),* $(,)?) => {
        impl Info {
            $(
                $(#[$meta])*
                pub fn $field(mut self, $field: impl Into<String>) -> Self {
                    self.$field = Some($field.into());
                    self
                }
            )*

            /// Takes the fields that are set in `other`.
            pub(crate) fn merge(&mut self, other: Info) {
                $(
                    if other.$field.is_some() {
                        self.$field = other.$field;
                    }
                )*
            }
        }

        impl<D: crate::Device> crate::DeviceBuilder<D> {
            $(
                $(#[$meta])*
                pub fn $field(self, $field: impl Into<String>) -> Self {
                    self.info(Info::new().$field($field))
                }
            )*
        }
    };
}

fields!(
    /// Human-readable name, e.g. `"Wallbox Garage"`.
    name,
    /// Manufacturer, e.g. `"KEBA"`.
    manufacturer,
    /// Model, e.g. `"P30 X"`.
    model,
    /// Serial number.
    serial_number,
    /// Hardware version.
    hw_version,
    /// Firmware or software version.
    sw_version,
    /// URL of the device's own web interface.
    configuration_url,
);

impl Info {
    /// No information.
    pub fn new() -> Self {
        Self::default()
    }
}
