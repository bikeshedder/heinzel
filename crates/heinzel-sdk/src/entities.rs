//! Groups of entities defined as a struct.

use std::{fmt, sync::Arc};

use crate::{
    DynValue, Value,
    entity::{
        AnyEntity, Button, Control, Entity, EntityBuilder, Kind, Press, Rejected, Sensor, State,
    },
};

/// Maps the commands of an [`Entities`] group to the device's command type.
pub type CommandMap<E, C> = Arc<dyn Fn(E) -> C + Send + Sync>;

/// A group of entities defined as a struct, added to a device in one go with
/// [`EntitySet::entities`], e.g. to reuse it in several devices.
///
/// Usually derived (feature `derive`), with fields like those of
/// [`Device`](crate::Device): each field's kind comes from its type (`Sensor<T>`,
/// `Control<T>`, `Button`) and its ID is its name (`charging_current`).
/// One `#[entity(...)]` per field configures it: every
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

    /// Adds the entities to `set`; their commands are mapped with
    /// `command`. Called by [`EntitySet::entities`] and
    /// [`EntitySet::entities_with`].
    fn add<C: Send + 'static>(
        set: &mut EntitySet<C>,
        command: CommandMap<Self::Command, C>,
    ) -> Self;
}

/// Turns the payload of a command into a command of the integration.
pub(crate) type Route<C> = Arc<dyn Fn(&str) -> Result<C, Rejected> + Send + Sync>;

/// Entities being defined, whose commands are mapped to `C`: those of a
/// [`DeviceBuilder`](crate::DeviceBuilder), which derefs to it, or those added to a running
/// device with [`DeviceHandle::add_entities`](crate::DeviceHandle::add_entities).
///
/// Every [`control`](Self::control) and [`button`](Self::button) maps its
/// commands to `C`, the device's command type.
pub struct EntitySet<C> {
    pub(crate) entities: Vec<Arc<dyn AnyEntity>>,
    /// Entity ID and route of each control and button.
    pub(crate) routes: Vec<(String, Route<C>)>,
}

impl<C: Send + 'static> EntitySet<C> {
    pub(crate) fn new() -> Self {
        Self {
            entities: Vec::new(),
            routes: Vec::new(),
        }
    }

    /// Adds a read-only entity.
    pub fn sensor<T: Value>(&mut self, id: impl Into<String>) -> EntityBuilder<'_, Sensor<T>> {
        EntityBuilder::new(Sensor::new(self.add(id.into(), Kind::Sensor)))
    }

    /// Adds an entity others can set. `command` maps each command, decoded
    /// and checked, to the device's command type; usually it is a variant of
    /// the integration's command enum, e.g. `Command::SetCurrent`.
    pub fn control<T: Value>(
        &mut self,
        id: impl Into<String>,
        command: impl Fn(T) -> C + Send + Sync + 'static,
    ) -> EntityBuilder<'_, Control<T>> {
        let entity = self.add(id.into(), Kind::Control);
        let routed = entity.clone();
        self.route(&entity, move |payload| routed.parse(payload).map(&command));
        EntityBuilder::new(Control::new(entity))
    }

    /// Like [`control`](Self::control), with the commands as [`DynValue`]s,
    /// together with the control's state, e.g. for entities from a catalog
    /// file: the commands can carry the state to publish once they are
    /// applied.
    pub fn control_dyn<T: Value>(
        &mut self,
        id: impl Into<String>,
        command: impl Fn(State<DynValue>, DynValue) -> C + Send + Sync + 'static,
    ) -> EntityBuilder<'_, Control<T>> {
        let entity = self.add(id.into(), Kind::Control);
        let routed = entity.clone();
        let state = State::of(entity.clone());
        self.route(&entity, move |payload| {
            let value = routed.parse(payload)?;
            Ok(command(state.clone(), DynValue::of(&value)))
        });
        EntityBuilder::new(Control::new(entity))
    }

    /// Adds a button. `command` makes the command of each press, usually
    /// `|| Command::Unlock`.
    pub fn button(
        &mut self,
        id: impl Into<String>,
        command: impl Fn() -> C + Send + Sync + 'static,
    ) -> EntityBuilder<'_, Button> {
        let entity: Arc<Entity<Press>> = self.add(id.into(), Kind::Button);
        self.route(&entity, move |_| Ok(command()));
        EntityBuilder::new(Button::new(entity))
    }

    /// Adds the entities of `E`, whose commands are the device's commands.
    pub fn entities<E: Entities<Command = C>>(&mut self) -> E {
        E::add(self, Arc::new(|command| command))
    }

    /// Adds the entities of `E`, mapping their commands with `command`, e.g.
    /// to wrap them in a variant of the device's command enum, or to add a
    /// group without commands (`|never| match never {}`) to a device with
    /// commands.
    pub fn entities_with<E: Entities>(
        &mut self,
        command: impl Fn(E::Command) -> C + Send + Sync + 'static,
    ) -> E {
        E::add(self, Arc::new(command))
    }

    fn add<T: Value>(&mut self, id: String, kind: Kind) -> Arc<Entity<T>> {
        let entity = Entity::new(id, kind);
        self.entities.push(entity.clone());
        entity
    }

    fn route<T: Value>(
        &mut self,
        entity: &Arc<Entity<T>>,
        route: impl Fn(&str) -> Result<C, Rejected> + Send + Sync + 'static,
    ) {
        let id = AnyEntity::id(&**entity).to_owned();
        self.routes.push((id, Arc::new(route)));
    }

    /// Maps the commands with `map`.
    pub(crate) fn map<D: Send + 'static>(
        self,
        map: &Arc<dyn Fn(C) -> D + Send + Sync>,
    ) -> EntitySet<D> {
        EntitySet {
            entities: self.entities,
            routes: self
                .routes
                .into_iter()
                .map(|(id, route)| {
                    let map = map.clone();
                    let route: Route<D> = Arc::new(move |payload| route(payload).map(|c| map(c)));
                    (id, route)
                })
                .collect(),
        }
    }
}

impl<C> fmt::Debug for EntitySet<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntitySet")
            .field(
                "entities",
                &self.entities.iter().map(|e| e.id()).collect::<Vec<_>>(),
            )
            .finish()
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
        /// `id = "…"`: the entity ID instead of the field name.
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
