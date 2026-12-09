//! The topic layout of a device.
//!
//! ```text
//! <device>/availability       online | offline (retained, root only)
//! <device>/<entity>           value (retained)
//! <device>/<entity>/set       commands (not retained)
//! ```
//!
//! Topics have no global prefix, like those of ESPHome or zigbee2mqtt. The
//! availability uses Home Assistant's default payloads. Everything
//! topic-related lives here.

use crate::id::Id;

/// The last level of the availability topic, so no entity ID.
pub(crate) const AVAILABILITY: &str = "availability";

pub(crate) struct Topics {
    /// `<device>/`
    prefix: String,
}

impl Topics {
    pub fn new(device: &Id) -> Self {
        Self {
            prefix: format!("{device}/"),
        }
    }

    pub fn availability(&self) -> String {
        format!("{}{AVAILABILITY}", self.prefix)
    }

    pub fn entity(&self, entity: &str) -> String {
        format!("{}{entity}", self.prefix)
    }

    pub fn command(&self, entity: &str) -> String {
        format!("{}{entity}/set", self.prefix)
    }

    /// Filter for the values of all entities (and the availability).
    pub fn values(&self) -> String {
        format!("{}+", self.prefix)
    }

    /// Filter for the commands of all entities.
    pub fn commands(&self) -> String {
        format!("{}+/set", self.prefix)
    }

    /// The entity ID of a value topic.
    pub fn entity_id<'a>(&self, topic: &'a str) -> Option<&'a str> {
        topic
            .strip_prefix(&self.prefix)
            .filter(|id| *id != AVAILABILITY && !id.contains('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout() {
        let topics = Topics::new(&Id::new("keba").unwrap());
        assert_eq!(topics.availability(), "keba/availability");
        assert_eq!(topics.entity("power"), "keba/power");
        assert_eq!(topics.command("enabled"), "keba/enabled/set");
        assert_eq!(topics.entity_id("keba/power"), Some("power"));
        assert_eq!(topics.entity_id("keba/availability"), None);
        assert_eq!(topics.entity_id("other/power"), None);
    }
}
