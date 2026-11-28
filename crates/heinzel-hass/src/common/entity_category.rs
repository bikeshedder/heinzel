//! Entity categories.

use crate::string_enum::string_enum;

string_enum! {
    /// The category of an entity. Entities with a category are not exposed to
    /// voice assistants and not included in area-wide actions.
    ///
    /// <https://www.home-assistant.io/integrations/sensor.mqtt/#entity_category>
    pub enum EntityCategory {
        /// An entity that allows changing the configuration of a device.
        Config = "config",
        /// An entity exposing a configuration parameter or diagnostics of a
        /// device.
        Diagnostic = "diagnostic",
    }
}

/// Builder check for platforms that do not support [`EntityCategory::Config`]
/// (`entity_category_without_config` in Home Assistant's `mqtt/util.py`).
#[cfg(feature = "builder")]
pub(crate) fn check_without_config(
    entity_category: &Option<Option<EntityCategory>>,
) -> Result<(), String> {
    if let Some(Some(EntityCategory::Config)) = entity_category {
        return Err("`entity_category` must not be `config` for this platform".into());
    }
    Ok(())
}
