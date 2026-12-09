//! Groups of entities defined as a struct.

use std::sync::Arc;

use crate::{Device, DeviceBuilder};

/// Maps the commands of an [`Entities`] group to the device's command type.
pub type CommandMap<E, C> = Arc<dyn Fn(E) -> C + Send + Sync>;

/// A group of entities defined as a struct, added to a device in one go with
/// [`DeviceBuilder::entities`], e.g. to reuse it in several devices.
///
/// Usually derived (feature `derive`), with fields like those of
/// [`Device`]: each field's kind comes from its type (`Sensor<T>`,
/// `Control<T>`, `Button`) and its ID from its name (`charging_current` →
/// `charging-current`). One `#[entity(...)]` per field configures it: every
/// `key = value` becomes the call `.key(value)` on the handle's builder, so the keys
/// are the methods of its [`EntityBuilder`](crate::EntityBuilder) (`name`,
/// `unit`, `range`, `step`, `category`, `restore_or`, `hass`, …). Two keys are special:
///
/// - `command = …` maps the commands of a control (a function of the value,
///   e.g. `Command::SetCurrent`) or is the command of a button (e.g.
///   `Command::Unlock`). Controls and buttons need it.
/// - `id = "…"` overrides the entity ID.
///
/// `#[entities(command = Type)]` on the struct sets the command type, which
/// groups with controls or buttons need.
///
#[cfg_attr(feature = "derive", doc = "```")]
#[cfg_attr(not(feature = "derive"), doc = "```ignore")]
/// use heinzel_sdk::{Control, Device, Entities, Sensor};
/// use heinzel_sdk::vocabulary::unit::UnitOfPower;
///
/// #[derive(Debug)]
/// enum Relay {
///     Set(bool),
/// }
///
/// #[derive(Entities)]
/// #[entities(command = Relay)]
/// struct Socket {
///     #[entity(name = "Power", unit = UnitOfPower::Watt)]
///     power: Sensor<f64>,
///     #[entity(command = Relay::Set, restore_or = false)]
///     relay: Control<bool>,
/// }
///
/// #[derive(Debug)]
/// enum Command {
///     Left(Relay),
/// }
///
/// #[derive(Device)]
/// #[device(command = Command)]
/// struct Strip;
///
/// let mut builder = Strip::builder("strip");
/// let left = builder.entities_with::<Socket>(Command::Left);
/// left.power.publish(42.0);
/// ```
pub trait Entities: Sized {
    /// The commands of the group: an enum of the integration, or
    /// [`Infallible`](std::convert::Infallible) without controls and
    /// buttons.
    type Command: Send + 'static;

    /// Adds the entities to `builder`; their commands are mapped with
    /// `command`. Called by [`DeviceBuilder::entities`] and
    /// [`DeviceBuilder::entities_with`].
    fn add<D: Device>(
        builder: &mut DeviceBuilder<D>,
        command: CommandMap<Self::Command, D::Command>,
    ) -> Self;
}

impl<D: Device> DeviceBuilder<D> {
    /// Adds the entities of `E`, whose commands are the device's commands.
    pub fn entities<E: Entities<Command = D::Command>>(&mut self) -> E {
        E::add(self, Arc::new(|command| command))
    }

    /// Adds the entities of `E`, mapping their commands with `command`, e.g.
    /// to wrap them in a variant of the device's command enum, or to add a
    /// group without commands (`|never| match never {}`) to a device with
    /// commands.
    pub fn entities_with<E: Entities>(
        &mut self,
        command: impl Fn(E::Command) -> D::Command + Send + Sync + 'static,
    ) -> E {
        E::add(self, Arc::new(command))
    }
}

/// Support for `#[derive(Device)]` and `#[derive(Entities)]`, not part of
/// the API.
///
/// The derives handle `command` and `id` themselves, but also emit the keys
/// as calls to these no-ops, so that editors complete, highlight and
/// document them like the other keys.
#[doc(hidden)]
pub mod derive {
    use crate::{EntityBuilder, Info};

    /// The keys of `#[entity(...)]` that aren't methods of the handle.
    pub trait EntityKeys: Sized {
        /// `id = "…"`: the entity ID instead of the one derived from the
        /// field name (`charging_current` → `charging-current`).
        fn id(self) -> Self {
            self
        }

        /// `command = …`: maps the commands of a control (a function of the
        /// value, e.g. `Command::SetCurrent`) or is the command of a button
        /// (e.g. `Command::Unlock`).
        fn command(self) -> Self {
            self
        }
    }

    impl<H> EntityKeys for EntityBuilder<'_, H> {}

    /// The keys of `#[device(...)]` that aren't methods of [`Info`].
    pub trait DeviceKeys: Sized {
        /// `command = Type`: the type the commands of controls and buttons
        /// are mapped to, usually an enum of the integration.
        fn command(self) -> Self {
            self
        }
    }

    impl DeviceKeys for Info {}

    /// The keys of `#[entities(...)]`.
    pub struct EntitiesKeys;

    impl EntitiesKeys {
        /// `command = Type`: the type of the group's commands, usually an
        /// enum of the integration.
        pub fn command(self) -> Self {
            self
        }
    }

    /// Pins the argument type of a control's command mapping in a group.
    pub fn control<T, E, F: Fn(T) -> E>(command: F) -> F {
        command
    }
}
