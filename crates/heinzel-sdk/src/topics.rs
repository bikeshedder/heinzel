//! The topic layout of a device and its children.
//!
//! ```text
//! <root>/availability                 online | offline (retained)
//! <root>/state/<entity>               value (retained)
//! <root>/command/<entity>             commands (not retained)
//! <root>/state/<child>/<entity>       a child's value
//! <root>/command/<child>/<entity>     a child's commands
//! ```
//!
//! States and commands each have a subtree, like Home Assistant's
//! `state_topic` and `command_topic`; below them, the path follows the tree
//! of devices. IDs never share a level with `availability`, `state` or
//! `command`, so no ID is reserved. Topics have no global prefix, like those
//! of ESPHome or zigbee2mqtt. The availability uses Home Assistant's default
//! payloads. Everything topic-related lives here.

use crate::id::Id;

#[derive(Clone)]
pub(crate) struct Topics {
    /// `<root>/`
    root: String,
    /// The path of the device below the root, `""` for the root itself,
    /// `hc1/valve/` for child `valve` of child `hc1`.
    path: String,
}

impl Topics {
    /// The topics of the root device `root`.
    pub fn root(root: &Id) -> Self {
        Self {
            root: format!("{root}/"),
            path: String::new(),
        }
    }

    /// The topics of `child`, a child of the device of `self`.
    pub fn child(&self, child: &Id) -> Self {
        Self {
            root: self.root.clone(),
            path: format!("{}{child}/", self.path),
        }
    }

    /// The availability of the whole tree.
    pub fn availability(&self) -> String {
        format!("{}availability", self.root)
    }

    pub fn state(&self, entity: &str) -> String {
        format!("{}state/{}{entity}", self.root, self.path)
    }

    pub fn command(&self, entity: &str) -> String {
        format!("{}command/{}{entity}", self.root, self.path)
    }

    /// Filter for the values of the whole tree.
    pub fn states(&self) -> String {
        format!("{}state/#", self.root)
    }

    /// Filter for the commands of the whole tree.
    pub fn commands(&self) -> String {
        format!("{}command/#", self.root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout() {
        let id = |id| Id::new(id).unwrap();
        let root = Topics::root(&id("thermagate"));
        assert_eq!(root.availability(), "thermagate/availability");
        assert_eq!(root.state("bus"), "thermagate/state/bus");
        assert_eq!(root.command("mode"), "thermagate/command/mode");
        assert_eq!(root.states(), "thermagate/state/#");
        assert_eq!(root.commands(), "thermagate/command/#");

        let hc1 = root.child(&id("hc1"));
        assert_eq!(hc1.availability(), "thermagate/availability");
        assert_eq!(hc1.state("flow"), "thermagate/state/hc1/flow");
        assert_eq!(hc1.command("setpoint"), "thermagate/command/hc1/setpoint");
        assert_eq!(hc1.commands(), "thermagate/command/#");

        let valve = hc1.child(&id("valve"));
        assert_eq!(
            valve.state("position"),
            "thermagate/state/hc1/valve/position"
        );
        assert_eq!(
            valve.command("position"),
            "thermagate/command/hc1/valve/position"
        );
    }
}
