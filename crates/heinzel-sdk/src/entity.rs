//! Entities, their builders and their handles.
//!
//! An entity is one value of a device: a [`Sensor`] is read-only, a
//! [`Control`] can also be set by others, a [`Button`] only triggers. The
//! [`DeviceBuilder`](crate::DeviceBuilder) creates an [`EntityBuilder`] for
//! each, which configures it and then turns into its handle with `.into()`.
//! Handles only publish and read values and are cheap to clone. Commands
//! don't arrive at the handles but at the device's
//! [`Commands`](crate::Commands).

use std::{
    fmt,
    marker::PhantomData,
    ops::RangeInclusive,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use heinzel_hass::{StateClass, Unit};
use heinzel_mqtt::{Client, QoS};
use tokio::sync::Notify;
use tracing::{debug, warn};

use crate::{
    drops::DropLog,
    value::{Datatype, DeviceClass, DynValue, InvalidValue, NoDeviceClass, Numeric, Value},
};

/// What kind of entity it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Sensor,
    Control,
    Button,
}

/// What an entity is for, beyond its value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Category {
    /// A primary value of the device (default).
    #[default]
    Primary,
    /// A setting that changes how the device works, e.g. a maximum current.
    Config,
    /// Information about the device itself, e.g. signal strength or firmware.
    Diagnostic,
}

pub(crate) type HassHook = Box<dyn Fn(&mut heinzel_hass::Component) + Send + Sync>;

/// The configuration of an entity, frozen when the device starts.
pub(crate) struct Spec {
    pub kind: Kind,
    pub datatype: Datatype,
    pub name: Option<String>,
    pub category: Category,
    pub unit: Option<Unit>,
    pub device_class: Option<String>,
    pub state_class: Option<StateClass>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub hass: Option<HassHook>,
    /// Replaces the generated default entity ID, `platform.object_id`.
    pub default_entity_id: Option<String>,
    /// The Home Assistant key: decides the unique ID instead of the ID.
    pub key: Option<String>,
}

impl Spec {
    fn new(kind: Kind, datatype: Datatype) -> Self {
        Self {
            kind,
            datatype,
            name: None,
            category: Category::Primary,
            unit: None,
            device_class: None,
            state_class: None,
            min: None,
            max: None,
            step: None,
            hass: None,
            default_entity_id: None,
            key: None,
        }
    }

    /// The device class: the explicit one, or the one the unit implies.
    pub fn device_class(&self) -> Option<&str> {
        self.device_class
            .as_deref()
            .or_else(|| self.unit.as_ref().and_then(crate::units::device_class))
    }

    /// The state class of a numeric sensor: the explicit one, `total_increasing`
    /// for energy, `measurement` otherwise.
    pub fn state_class(&self) -> Option<StateClass> {
        if self.kind != Kind::Sensor || !self.datatype.is_numeric() {
            return self.state_class.clone();
        }
        Some(
            self.state_class
                .clone()
                .unwrap_or_else(|| match self.device_class() {
                    Some("energy") => StateClass::TotalIncreasing,
                    _ => StateClass::Measurement,
                }),
        )
    }

    /// What no type can rule out, e.g. a range whose minimum is above its
    /// maximum.
    fn check(&self) -> Result<(), String> {
        if let (Some(min), Some(max)) = (self.min, self.max)
            && min.partial_cmp(&max).is_none_or(std::cmp::Ordering::is_gt)
        {
            return Err(format!("the range {min}..={max} is empty"));
        }
        if let Some(step) = self.step
            && step.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater)
        {
            return Err(format!("the step {step} is not positive"));
        }
        if let Datatype::Enum(options) = &self.datatype {
            if options.is_empty() {
                return Err("no options".to_owned());
            }
            for (index, option) in options.iter().enumerate() {
                if options[..index].contains(option) {
                    return Err(format!("duplicate option {option:?}"));
                }
                if option.eq_ignore_ascii_case("none") {
                    return Err(format!(
                        "the option {option:?} means unknown to Home Assistant"
                    ));
                }
            }
        }
        if let Some(id) = &self.default_entity_id {
            let platform = self.platform();
            let valid = id
                .split_once('.')
                .is_some_and(|(p, object_id)| p == platform && crate::Id::new(object_id).is_ok());
            if !valid {
                return Err(format!(
                    "the default entity ID {id:?} is not `{platform}.<object ID>` with an object ID of lowercase letters, digits and single underscores"
                ));
            }
        }
        Ok(())
    }

    /// The Home Assistant platform of the entity.
    pub fn platform(&self) -> &'static str {
        match (self.kind, &self.datatype) {
            (Kind::Sensor, Datatype::Boolean) => "binary_sensor",
            (Kind::Sensor, _) => "sensor",
            (Kind::Control, Datatype::Boolean) => "switch",
            (Kind::Control, Datatype::Integer | Datatype::Float) => "number",
            (Kind::Control, Datatype::Enum(_)) => "select",
            (Kind::Control, Datatype::String) => "text",
            (Kind::Button, _) => "button",
        }
    }
}

/// Where an attached entity publishes.
pub(crate) struct Link {
    pub client: Client,
    pub topic: String,
    /// Shared by the device tree.
    pub drops: Arc<DropLog>,
    /// Wakes the task that retries dropped values.
    pub retry: Arc<Notify>,
}

impl Link {
    /// Hands `payload` to the client; whether it was queued.
    fn send(&self, payload: String) -> bool {
        match self
            .client
            .try_publish(self.topic.clone(), payload, QoS::AtLeastOnce, true)
        {
            Ok(()) => {
                self.drops.sent();
                true
            }
            Err(err) => {
                self.drops.dropped(&self.topic, &err);
                false
            }
        }
    }
}

/// A value to send again, see [`AnyEntity::retry`].
pub(crate) struct Retry {
    pub client: Client,
    pub topic: String,
    pub payload: String,
    pub version: u64,
}

/// Why a command or a retained value was not accepted.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Rejected {
    #[error(transparent)]
    Invalid(#[from] InvalidValue),
    #[error("{payload:?} is out of range {min}..={max}")]
    OutOfRange { payload: String, min: f64, max: f64 },
}

type Validator<T> = Box<dyn Fn(&T) -> bool + Send + Sync>;

/// Whether an entity takes its value from the broker on start.
enum Restore<T> {
    No,
    /// Waiting for the broker; the default if nothing is retained.
    Pending(T),
    Done,
}

/// Shared state behind the handles of one entity.
pub(crate) struct Entity<T> {
    id: String,
    /// `Some` until the device starts.
    building: Mutex<Option<Spec>>,
    spec: OnceLock<Spec>,
    state: Mutex<EntityState<T>>,
    /// Checks the range.
    validate: Mutex<Option<Validator<T>>>,
    link: OnceLock<Link>,
    /// The last value couldn't be handed to the client; retried.
    dirty: AtomicBool,
    /// Removed from its device: publishing does nothing.
    detached: AtomicBool,
}

/// The value of an entity.
enum Current<T> {
    /// Never published: nothing is sent.
    Unset,
    /// Published as unknown (`clear`): the retained value is deleted.
    Unknown,
    Value(T),
}

impl<T: Value> Current<T> {
    fn value(&self) -> Option<&T> {
        match self {
            Self::Value(value) => Some(value),
            Self::Unset | Self::Unknown => None,
        }
    }

    /// The payload; empty for unknown, which deletes the retained value.
    fn payload(&self) -> Option<String> {
        match self {
            Self::Unset => None,
            Self::Unknown => Some(String::new()),
            Self::Value(value) => Some(value.encode()),
        }
    }
}

struct EntityState<T> {
    value: Current<T>,
    /// Counts the changes of `value`, so a retry can tell whether it sent
    /// the current one.
    version: u64,
    restore: Restore<T>,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl<T: Value> Entity<T> {
    pub fn new(id: String, kind: Kind) -> Arc<Self> {
        Arc::new(Self {
            id,
            building: Mutex::new(Some(Spec::new(kind, T::datatype()))),
            spec: OnceLock::new(),
            state: Mutex::new(EntityState {
                value: Current::Unset,
                version: 0,
                restore: Restore::No,
            }),
            validate: Mutex::new(None),
            link: OnceLock::new(),
            dirty: AtomicBool::new(false),
            detached: AtomicBool::new(false),
        })
    }

    /// Only called by an [`EntityBuilder`], which can't outlive the start.
    fn configure(&self, f: impl FnOnce(&mut Spec)) {
        let mut building = lock(&self.building);
        f(building
            .as_mut()
            .expect("entity builders end before the start"));
    }

    fn publish(&self, value: T) {
        let mut state = lock(&self.state);
        if self.is_detached() {
            return;
        }
        if state.value.value() == Some(&value) && !self.dirty.load(Ordering::Acquire) {
            return;
        }
        // Sent under the lock, so concurrent publishes reach the broker in
        // the order they are cached.
        self.send(value.encode(), true);
        state.value = Current::Value(value);
        state.version += 1;
    }

    /// Publishes unknown: deletes the retained value. Not for text, where
    /// every payload is a value.
    fn clear(&self) {
        if self.is_text() {
            warn!(entity = %self.id, "a text has no unknown state, not cleared");
            return;
        }
        let mut state = lock(&self.state);
        if self.is_detached() {
            return;
        }
        if matches!(state.value, Current::Unknown) && !self.dirty.load(Ordering::Acquire) {
            return;
        }
        self.send(String::new(), true);
        state.value = Current::Unknown;
        state.version += 1;
    }

    /// Hands `payload` to the client if attached; marks the entity dirty if
    /// that fails, and with `wake`, wakes the retry task. Called under the
    /// state lock. Whether it is dirty now.
    fn send(&self, payload: String, wake: bool) -> bool {
        let Some(link) = self.link.get() else {
            return false;
        };
        let dropped = !link.send(payload);
        self.dirty.store(dropped, Ordering::Release);
        if dropped && wake {
            link.retry.notify_one();
        }
        dropped
    }

    /// Whether the entity was removed from its device; logs it.
    fn is_detached(&self) -> bool {
        let detached = self.detached.load(Ordering::Acquire);
        if detached {
            debug!(entity = %self.id, "removed from its device, not published");
        }
        detached
    }

    /// Whether the entity is free text, frozen or not.
    fn is_text(&self) -> bool {
        match self.spec.get() {
            Some(spec) => spec.datatype == Datatype::String,
            None => lock(&self.building)
                .as_ref()
                .is_some_and(|spec| spec.datatype == Datatype::String),
        }
    }

    fn get(&self) -> Option<T> {
        lock(&self.state).value.value().cloned()
    }

    /// Decodes and checks a payload (a command or a retained value). Only
    /// called once the device started.
    pub fn parse(&self, payload: &str) -> Result<T, Rejected> {
        let spec = self.spec();
        let value = T::decode(payload)?;
        if let Datatype::Enum(options) = &spec.datatype
            && !options.iter().any(|option| *option == value.encode())
        {
            return Err(InvalidValue::one_of(payload, options).into());
        }
        let valid = lock(&self.validate)
            .as_ref()
            .is_none_or(|valid| valid(&value));
        if !valid {
            return Err(Rejected::OutOfRange {
                payload: payload.to_owned(),
                min: spec.min.unwrap_or(f64::NEG_INFINITY),
                max: spec.max.unwrap_or(f64::INFINITY),
            });
        }
        Ok(value)
    }
}

/// Type-erased access for the device.
pub(crate) trait AnyEntity: Send + Sync {
    fn id(&self) -> &str;
    /// Freezes the configuration and checks it; `spec` works from now on.
    fn freeze(&self) -> Result<(), String>;
    fn spec(&self) -> &Spec;
    /// The key: decides the Home Assistant identity; the ID if not set.
    /// Frozen.
    fn key(&self) -> &str;
    /// The current value as payload, empty for unknown; `None` if never
    /// published or while it waits for the broker.
    fn payload(&self) -> Option<String>;
    /// Whether it still waits for its retained value.
    fn restore_pending(&self) -> bool;
    /// Takes the value from the retained payload if it is valid, or the
    /// default if there is no value yet. With `done`, stops waiting for the
    /// broker. Returns the new payload if the value changed.
    fn restore(&self, retained: Option<&str>, done: bool) -> Option<String>;
    fn attach(&self, link: Link);
    /// Attaches an entity added to a running device and publishes its value,
    /// if it has one.
    fn attach_and_publish(&self, link: Link);
    /// Detaches an entity removed from its device: publishing does nothing
    /// from now on.
    fn detach(&self);
    /// The current value to send again if the last one was dropped.
    fn retry(&self) -> Option<Retry>;
    /// The value of `retry` with `version` was sent (`sent`) or not; whether
    /// the entity needs another retry.
    fn retried(&self, version: u64, sent: bool) -> bool;
    /// Forgets that the last value was dropped, before announcing the
    /// current one.
    fn take_dirty(&self);
}

impl<T: Value> AnyEntity for Entity<T> {
    fn id(&self) -> &str {
        &self.id
    }

    fn freeze(&self) -> Result<(), String> {
        if let Some(spec) = lock(&self.building).take() {
            let _ = self.spec.set(spec);
        }
        self.spec().check()?;
        if let Restore::Pending(default) = &lock(&self.state).restore {
            self.parse(&default.encode())
                .map_err(|err| format!("invalid restore default: {err}"))?;
        }
        Ok(())
    }

    fn spec(&self) -> &Spec {
        self.spec.get().expect("entity not frozen")
    }

    fn key(&self) -> &str {
        self.spec().key.as_deref().unwrap_or(&self.id)
    }

    fn payload(&self) -> Option<String> {
        let state = lock(&self.state);
        if self.detached.load(Ordering::Acquire) {
            return None;
        }
        match state.restore {
            Restore::Pending(_) => None,
            Restore::No | Restore::Done => state.value.payload(),
        }
    }

    fn restore_pending(&self) -> bool {
        matches!(lock(&self.state).restore, Restore::Pending(_))
    }

    fn restore(&self, retained: Option<&str>, done: bool) -> Option<String> {
        let mut state = lock(&self.state);
        let Restore::Pending(default) = &state.restore else {
            return None;
        };
        let restored = retained.and_then(|payload| match self.parse(payload) {
            Ok(value) => Some(value),
            Err(err) => {
                warn!(entity = %self.id, %err, "cannot restore the retained value");
                None
            }
        });
        let value = match restored {
            Some(value) => Some(value),
            None if matches!(state.value, Current::Unset) => {
                debug!(entity = %self.id, "nothing to restore, using the default");
                Some(default.clone())
            }
            None => None,
        };
        if done {
            state.restore = Restore::Done;
        }
        let value = value.filter(|value| state.value.value() != Some(value))?;
        let payload = value.encode();
        state.value = Current::Value(value);
        state.version += 1;
        Some(payload)
    }

    fn attach(&self, link: Link) {
        let _ = self.link.set(link);
    }

    fn attach_and_publish(&self, link: Link) {
        let state = lock(&self.state);
        let _ = self.link.set(link);
        if let Some(payload) = state.value.payload() {
            self.send(payload, true);
        }
    }

    fn detach(&self) {
        let _state = lock(&self.state);
        self.detached.store(true, Ordering::Release);
        self.dirty.store(false, Ordering::Release);
    }

    fn retry(&self) -> Option<Retry> {
        if !self.dirty.load(Ordering::Acquire) || self.detached.load(Ordering::Acquire) {
            return None;
        }
        let link = self.link.get()?;
        let state = lock(&self.state);
        Some(Retry {
            client: link.client.clone(),
            topic: link.topic.clone(),
            payload: state.value.payload().unwrap_or_default(),
            version: state.version,
        })
    }

    fn retried(&self, version: u64, sent: bool) -> bool {
        let state = lock(&self.state);
        // A newer value may have been sent before the retried one: send it
        // again, too.
        let dirty = !sent || state.version != version;
        self.dirty.store(dirty, Ordering::Release);
        dirty
    }

    fn take_dirty(&self) {
        self.dirty.store(false, Ordering::Release);
    }
}

/// Publishing and reading a state, behind [`State`].
trait StateAccess<T>: Send + Sync {
    fn id(&self) -> &str;
    fn publish(&self, value: T);
    fn clear(&self);
    fn get(&self) -> Option<T>;
}

impl<T: Value> StateAccess<T> for Entity<T> {
    fn id(&self) -> &str {
        &self.id
    }

    fn publish(&self, value: T) {
        Entity::publish(self, value);
    }

    fn clear(&self) {
        Entity::clear(self);
    }

    fn get(&self) -> Option<T> {
        Entity::get(self)
    }
}

/// An entity of any value type, as [`DynValue`]s.
struct Dyn<T>(Arc<Entity<T>>);

impl<T: Value> StateAccess<DynValue> for Dyn<T> {
    fn id(&self) -> &str {
        &self.0.id
    }

    fn publish(&self, value: DynValue) {
        match value.to::<T>() {
            Ok(value) => self.0.publish(value),
            Err(err) => warn!(entity = %self.0.id, %err, "cannot publish"),
        }
    }

    fn clear(&self) {
        self.0.clear();
    }

    fn get(&self) -> Option<DynValue> {
        self.0.get().map(|value| DynValue::of(&value))
    }
}

/// Methods for entities with a state.
macro_rules! state_methods {
    () => {
        /// The entity ID, unique within the device.
        pub fn id(&self) -> &str {
            &self.entity.id
        }

        /// Publishes `value` if it differs from the current one. Never
        /// blocks; values published before the device starts or while it is
        /// disconnected are sent when it (re)connects.
        pub fn publish(&self, value: T) {
            self.entity.publish(value);
        }

        /// Publishes that the value is unknown, e.g. a sensor that isn't
        /// connected: deletes the retained value, and Home Assistant shows
        /// the entity as unknown. [`get`](Self::get) returns `None` until the
        /// next [`publish`](Self::publish). Never blocks. A text (a `String`
        /// without options) has no unknown state; clearing it logs a warning.
        pub fn clear(&self) {
            self.entity.clear();
        }

        /// The current value: the last one published or restored; `None`
        /// if there is none or it was cleared.
        pub fn get(&self) -> Option<T> {
            self.entity.get()
        }
    };
}

/// A read-only value of a device, e.g. a power reading or an operating
/// state.
pub struct Sensor<T> {
    entity: Arc<Entity<T>>,
}

impl<T: Value> Sensor<T> {
    pub(crate) fn new(entity: Arc<Entity<T>>) -> Self {
        Self { entity }
    }

    state_methods!();
}

/// A value of a device that others can set, e.g. a switch or a maximum
/// current.
///
/// Commands arrive at the device's [`Commands`](crate::Commands), mapped to
/// the type of the integration. The integration applies them and then
/// publishes the resulting state; nothing changes on its own.
pub struct Control<T> {
    entity: Arc<Entity<T>>,
}

impl<T: Value> Control<T> {
    pub(crate) fn new(entity: Arc<Entity<T>>) -> Self {
        Self { entity }
    }

    state_methods!();
}

/// The state of a [`Sensor`] or [`Control`], to publish and read it without
/// knowing which of them it is.
///
/// A `State<DynValue>` holds the state of an entity of any value type, e.g.
/// for a map of entities from a catalog file. Publishing a value of the
/// wrong type logs a warning.
pub struct State<T> {
    inner: Arc<dyn StateAccess<T>>,
}

impl<T> State<T> {
    /// The entity ID, unique within the device.
    pub fn id(&self) -> &str {
        self.inner.id()
    }

    /// Publishes `value` if it differs from the current one. Never blocks;
    /// values published before the device starts or while it is
    /// disconnected are sent when it (re)connects.
    pub fn publish(&self, value: T) {
        self.inner.publish(value);
    }

    /// Publishes that the value is unknown; see [`Sensor::clear`].
    pub fn clear(&self) {
        self.inner.clear();
    }

    /// The current value: the last one published or restored; `None` if
    /// there is none or it was cleared.
    pub fn get(&self) -> Option<T> {
        self.inner.get()
    }
}

impl State<DynValue> {
    /// The state of `entity` as dynamic values.
    pub(crate) fn of<T: Value>(entity: Arc<Entity<T>>) -> Self {
        Self {
            inner: Arc::new(Dyn(entity)),
        }
    }
}

/// The state of a button, which has none.
#[derive(Clone, Debug, PartialEq)]
pub struct Press;

impl Value for Press {
    type SensorClass = NoDeviceClass;
    type ControlClass = NoDeviceClass;

    fn datatype() -> Datatype {
        Datatype::String
    }

    fn encode(&self) -> String {
        String::new()
    }

    fn decode(_: &str) -> Result<Self, InvalidValue> {
        Ok(Press)
    }
}

/// A trigger without state, e.g. "unlock plug" or "restart". Presses arrive
/// at the device's [`Commands`](crate::Commands).
pub struct Button {
    entity: Arc<Entity<Press>>,
}

impl Button {
    pub(crate) fn new(entity: Arc<Entity<Press>>) -> Self {
        Self { entity }
    }

    /// The entity ID, unique within the device.
    pub fn id(&self) -> &str {
        &self.entity.id
    }
}

mod sealed {
    use super::{Entity, Value};

    /// The handles an [`EntityBuilder`](super::EntityBuilder) makes.
    pub trait Handle {
        type Value: Value;

        #[allow(private_interfaces)]
        fn entity(&self) -> &Entity<Self::Value>;
    }
}

use sealed::Handle;

/// Configures a new entity: a [`Sensor`], [`Control`] or [`Button`] (`H`).
/// Created by an [`EntitySet`](crate::EntitySet), e.g. with
/// [`sensor`](crate::EntitySet::sensor).
///
/// Every method configures the entity and returns the builder. `.into()`
/// turns it into the handle `H`, or into a [`State`] of the same or a
/// dynamic value:
///
/// ```
/// # use heinzel_sdk::{Device, DeviceBuilder, DynValue, Sensor, State};
/// # use heinzel_sdk::vocabulary::unit::UnitOfPower;
/// # struct Meter;
/// # impl Device for Meter {
/// #     type Command = std::convert::Infallible;
/// #     fn builder(id: impl Into<String>) -> DeviceBuilder<Self> {
/// #         DeviceBuilder::new(id, |_| Meter)
/// #     }
/// # }
/// # let mut builder = Meter::builder("meter");
/// let power: Sensor<f64> = builder.sensor("power").unit(UnitOfPower::Watt).into();
/// let energy: State<DynValue> = builder.sensor::<f64>("energy").into();
/// ```
///
/// The builder borrows the device builder, so the configuration is done
/// before the device starts; the handles have no configuration methods.
/// Dropping the builder keeps the entity, e.g. for a button whose handle
/// isn't needed.
pub struct EntityBuilder<'a, H> {
    handle: H,
    /// Borrows the device builder until the entity is configured.
    device: PhantomData<&'a mut ()>,
}

#[allow(private_bounds)]
impl<H: Handle> EntityBuilder<'_, H> {
    pub(crate) fn new(handle: H) -> Self {
        Self {
            handle,
            device: PhantomData,
        }
    }

    /// Human-readable name, e.g. `"Charging current"`.
    pub fn name(self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.handle
            .entity()
            .configure(|spec| spec.name = Some(name));
        self
    }

    /// What the entity is for; [`Category::Primary`] by default.
    pub fn category(self, category: Category) -> Self {
        self.handle
            .entity()
            .configure(|spec| spec.category = category);
        self
    }

    /// The key of the entity, which decides its Home Assistant identity (the
    /// unique ID) instead of its ID, e.g. a fixed parameter number like
    /// `011b`. The ID can then change without Home Assistant seeing a new
    /// entity. Same rules as an [`Id`](crate::Id); the ID if not set.
    pub fn key(self, key: impl Into<String>) -> Self {
        let key = key.into();
        self.handle.entity().configure(|spec| spec.key = Some(key));
        self
    }

    /// The entity ID Home Assistant gives the entity when it first sees it,
    /// `platform.object_id` (e.g. `sensor.altherma_hg1_outside_temp`),
    /// instead of the generated one, which is the platform and the device
    /// and entity IDs. For migrations, so an entity keeps an existing entity
    /// ID and with it its history; the unique ID doesn't change. `start`
    /// rejects an ID of another platform or with an invalid object ID.
    pub fn default_entity_id(self, id: impl Into<String>) -> Self {
        let id = id.into();
        self.handle
            .entity()
            .configure(|spec| spec.default_entity_id = Some(id));
        self
    }

    /// Adjusts the generated Home Assistant component, e.g. to set an icon.
    /// Runs after everything heinzel fills in. A `value_template` set here
    /// replaces heinzel's, which turns the empty payload of
    /// [`clear`](Sensor::clear) into unknown.
    pub fn hass(self, f: impl Fn(&mut heinzel_hass::Component) + Send + Sync + 'static) -> Self {
        self.handle
            .entity()
            .configure(|spec| spec.hass = Some(Box::new(f)));
        self
    }

    /// Calls `configure` with the value, if there is one, e.g. for optional
    /// settings from a configuration file:
    /// `.maybe(param.unit, |entity, unit| entity.unit(unit))`.
    pub fn maybe<V>(self, value: Option<V>, configure: impl FnOnce(Self, V) -> Self) -> Self {
        match value {
            Some(value) => configure(self, value),
            None => self,
        }
    }
}

macro_rules! handles {
    ($($handle:ident$(<$t:ident>)? => $value:ty),*) => {
        $(
            impl$(<$t: Value>)? Handle for $handle$(<$t>)? {
                type Value = $value;

                #[allow(private_interfaces)]
                fn entity(&self) -> &Entity<$value> {
                    &self.entity
                }
            }

            impl$(<$t: Value>)? From<EntityBuilder<'_, $handle$(<$t>)?>> for $handle$(<$t>)? {
                fn from(builder: EntityBuilder<'_, $handle$(<$t>)?>) -> Self {
                    builder.handle
                }
            }

            impl$(<$t>)? Clone for $handle$(<$t>)? {
                fn clone(&self) -> Self {
                    Self { entity: self.entity.clone() }
                }
            }

            impl$(<$t>)? fmt::Debug for $handle$(<$t>)? {
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.debug_struct(stringify!($handle))
                        .field("id", &self.entity.id)
                        .finish_non_exhaustive()
                }
            }
        )*
    };
}

handles!(Sensor<T> => T, Control<T> => T, Button => Press);

/// `State` from a sensor or control and from their builders.
macro_rules! into_state {
    ($($handle:ident),*) => {
        $(
            impl<T: Value> From<$handle<T>> for State<T> {
                fn from(handle: $handle<T>) -> Self {
                    Self { inner: handle.entity }
                }
            }

            impl<T: Value> From<$handle<T>> for State<DynValue> {
                fn from(handle: $handle<T>) -> Self {
                    State::of(handle.entity)
                }
            }

            impl<T: Value> From<EntityBuilder<'_, $handle<T>>> for State<T> {
                fn from(builder: EntityBuilder<'_, $handle<T>>) -> Self {
                    builder.handle.into()
                }
            }

            impl<T: Value> From<EntityBuilder<'_, $handle<T>>> for State<DynValue> {
                fn from(builder: EntityBuilder<'_, $handle<T>>) -> Self {
                    builder.handle.into()
                }
            }
        )*
    };
}

into_state!(Sensor, Control);

impl<T> Clone for State<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T> fmt::Debug for State<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("State")
            .field("id", &self.inner.id())
            .finish_non_exhaustive()
    }
}

#[allow(private_bounds)]
impl<H: Handle> fmt::Debug for EntityBuilder<'_, H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntityBuilder")
            .field("id", &self.handle.entity().id)
            .finish_non_exhaustive()
    }
}

/// Configuration of entities with a state.
macro_rules! state_configuration {
    ($class:ident) => {
        /// On start, takes the value from the broker (the retained value of
        /// the previous run), or `default` if there is none. For a control,
        /// the value also arrives at [`Commands`](crate::Commands) like a
        /// command, so the integration applies it.
        ///
        /// If the broker can't be reached during the start, the device
        /// starts with `default` and takes the retained value once
        /// connected, without overwriting it.
        pub fn restore_or(self, default: T) -> Self {
            lock(&self.handle.entity.state).restore = Restore::Pending(default);
            self
        }

        /// Like [`restore_or`](Self::restore_or) with `T::default()`.
        pub fn restore(self) -> Self
        where
            T: Default,
        {
            self.restore_or(T::default())
        }

        /// What the entity measures or controls, if the unit does not imply
        /// it (`power` for W, `energy` for Wh, …) or implies the wrong one.
        pub fn device_class(self, class: T::$class) -> Self {
            let class = DeviceClass::as_str(&class).to_owned();
            self.handle
                .entity
                .configure(|spec| spec.device_class = Some(class));
            self
        }
    };
}

/// Configuration of numeric entities.
macro_rules! unit_configuration {
    () => {
        /// The unit, e.g. `UnitOfPower::Watt`. Implies the device class
        /// where it is unambiguous.
        pub fn unit(self, unit: impl Into<Unit>) -> Self {
            let unit = unit.into();
            self.handle.entity.configure(|spec| spec.unit = Some(unit));
            self
        }
    };
}

/// Configuration of strings.
macro_rules! options_configuration {
    () => {
        /// Restricts the value to `options`, e.g. from a catalog file. For
        /// options known at compile time, an enum with
        /// [`value_enum!`](crate::value_enum) is the better choice.
        pub fn options<S: Into<String>>(self, options: impl IntoIterator<Item = S>) -> Self {
            let datatype = Datatype::options(options);
            self.handle
                .entity
                .configure(|spec| spec.datatype = datatype);
            self
        }
    };
}

impl<T: Value> EntityBuilder<'_, Sensor<T>> {
    state_configuration!(SensorClass);
}

impl<T: Numeric> EntityBuilder<'_, Sensor<T>> {
    unit_configuration!();

    /// How the value evolves, for statistics. Default: `total_increasing`
    /// for energy, `measurement` for other numbers.
    pub fn state_class(self, state_class: StateClass) -> Self {
        self.handle
            .entity
            .configure(|spec| spec.state_class = Some(state_class));
        self
    }
}

impl EntityBuilder<'_, Sensor<String>> {
    options_configuration!();
}

impl<T: Value> EntityBuilder<'_, Control<T>> {
    state_configuration!(ControlClass);
}

impl<T: Numeric> EntityBuilder<'_, Control<T>> {
    unit_configuration!();

    /// The accepted values; commands outside are ignored.
    pub fn range(self, range: RangeInclusive<T>) -> Self {
        let (min, max) = range.into_inner();
        self.handle.entity.configure(|spec| {
            spec.min = Some(min.to_f64());
            spec.max = Some(max.to_f64());
        });
        *lock(&self.handle.entity.validate) =
            Some(Box::new(move |value| (min..=max).contains(value)));
        self
    }

    /// The step between values, e.g. `100` for a current in mA.
    pub fn step(self, step: T) -> Self {
        self.handle
            .entity
            .configure(|spec| spec.step = Some(step.to_f64()));
        self
    }
}

impl EntityBuilder<'_, Control<String>> {
    options_configuration!();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What every announcement publishes: nothing if never published, the
    /// value, or the empty payload that deletes the retained value again.
    #[test]
    fn announced_payloads() {
        let entity = Entity::<f64>::new("temperature".to_owned(), Kind::Sensor);
        entity.freeze().unwrap();
        assert_eq!(entity.payload(), None);
        entity.publish(21.5);
        assert_eq!(entity.payload().as_deref(), Some("21.5"));
        entity.clear();
        assert_eq!(entity.payload().as_deref(), Some(""));
        assert_eq!(entity.get(), None);
    }
}
