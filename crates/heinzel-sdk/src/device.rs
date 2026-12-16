//! Devices: definition, start, commands, changes at runtime and lifecycle.

use std::{
    any::TypeId,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    convert::Infallible,
    fmt,
    ops::{Deref, DerefMut},
    sync::{Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard},
};

use heinzel_mqtt::{Client, ConnectionEvent, ConnectionState, LastWill, QoS};
use tokio::{
    sync::{Notify, mpsc},
    task::JoinHandle,
    time::{Duration, Instant},
};
use tracing::{debug, info, warn};

use crate::{
    EntitySet, Error, Info, Settings,
    drops::DropLog,
    entities::Route,
    entity::{AnyEntity, Link},
    id::Id,
    topics::Topics,
};

/// Commands buffered before the device stops reading from the broker.
const COMMAND_CAPACITY: usize = 64;

/// How often values that couldn't be handed to the client are retried.
const RETRY_INTERVAL: Duration = Duration::from_secs(1);

/// The availability of the root device and its children, published retained;
/// Home Assistant's default payloads.
pub(crate) mod availability {
    /// Up and running: restored and announced.
    pub const ONLINE: &str = "online";
    /// Starting, stopped or the connection lost (the last will).
    pub const OFFLINE: &str = "offline";
}

/// A kind of device: its static information, command type and entities.
///
/// Usually derived (feature `derive`):
///
#[cfg_attr(feature = "derive", doc = "```")]
#[cfg_attr(not(feature = "derive"), doc = "```ignore")]
/// use heinzel_sdk::{Button, Control, Device, Sensor};
///
/// #[derive(Debug)]
/// enum Command {
///     Enable(bool),
///     Unlock,
/// }
///
/// #[derive(Device)]
/// #[device(manufacturer = "KEBA", model = "P30", command = Command)]
/// struct Wallbox {
///     power: Sensor<f64>,
///     #[entity(command = Command::Enable, restore_or = true)]
///     enabled: Control<bool>,
///     #[entity(command = Command::Unlock)]
///     unlock: Button,
/// }
///
/// let builder = Wallbox::builder("keba_garage").name("Wallbox Garage");
/// ```
///
/// `#[device(...)]` sets the command type with `command = Type`; every other
/// `key = value` becomes the builder call `.key(value)`, e.g. `manufacturer`
/// and `model`. Information known only at runtime (name, serial number) is
/// set on the builder and wins. The fields are as in
/// [`Entities`](crate::Entities). A unit struct is a device whose entities
/// are all added at runtime.
///
/// By hand, `builder` calls [`DeviceBuilder::new`].
pub trait Device: Sized {
    /// The type the commands of controls and buttons are mapped to, usually
    /// an enum of the integration. [`Infallible`](std::convert::Infallible)
    /// for a device without controls and buttons.
    type Command: Send + 'static;

    /// Starts the definition of the device `id`.
    ///
    /// The ID must be lowercase letters, digits and single underscores (see
    /// [`Id`](crate::Id)); an invalid one is reported by
    /// [`start`](DeviceBuilder::start).
    fn builder(id: impl Into<String>) -> DeviceBuilder<Self>;
}

/// How long changes at runtime are collected before the Home Assistant
/// discovery of a device is announced again, so that adding many entities
/// sends one discovery message.
const DISCOVERY_DELAY: Duration = Duration::from_millis(150);

/// A device and its children as defined, before the start.
struct Definition<C> {
    id: String,
    key: Option<String>,
    info: Info,
    set: EntitySet<C>,
    children: Vec<Definition<C>>,
}

impl<C: Send + 'static> Definition<C> {
    fn map<D: Send + 'static>(self, map: &Arc<dyn Fn(C) -> D + Send + Sync>) -> Definition<D> {
        Definition {
            id: self.id,
            key: self.key,
            info: self.info,
            set: self.set.map(map),
            children: self
                .children
                .into_iter()
                .map(|child| child.map(map))
                .collect(),
        }
    }
}

/// A started device in the tree: the root or a child.
#[derive(Clone)]
pub(crate) struct Node {
    /// The full ID: `thermagate_hc1` for child `hc1` of `thermagate`.
    pub id: Id,
    /// The ID as defined: `hc1`.
    pub own: Id,
    /// The full key, joined like the full ID: the Home Assistant identifier.
    pub key: Id,
    pub parent: Option<Id>,
    /// The full key of the parent.
    pub parent_key: Option<Id>,
    /// What the generated default entity IDs of its entities start with:
    /// the full ID, with the root's ID replaced by the entity ID prefix.
    pub entity_ids: Id,
    pub info: Info,
    pub topics: Topics,
    pub entities: Vec<Arc<dyn AnyEntity>>,
    /// Entities removed at runtime, by key, with their platform: announced
    /// to Home Assistant as removed components once.
    pub removed: BTreeMap<String, &'static str>,
}

/// A started device: what [`DeviceBuilder::start`] returns.
///
/// ```ignore
/// let Running { entities: wallbox, mut commands, handle } = builder.start(settings).await?;
/// ```
pub struct Running<D: Device> {
    /// The entities: the struct of handles that implements [`Device`].
    pub entities: D,
    /// The commands of the device and its children.
    pub commands: Commands<D::Command>,
    /// To change and stop the device.
    pub handle: DeviceHandle<D::Command>,
}

impl<D: Device> fmt::Debug for Running<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Running")
            .field("commands", &self.commands)
            .field("handle", &self.handle)
            .finish_non_exhaustive()
    }
}

/// Changes and stops a running device and its children. `C` is the
/// device's command type.
///
/// The device runs in the background until [`stop`](Self::stop) or the end
/// of the program; dropping the handle doesn't stop it.
///
/// Entities and children can be added and removed at runtime, on any device
/// of the tree, which is named by its full ID (`thermagate_hc1`). The
/// changes are checked like the definition: an invalid change fails and
/// leaves the device as it was. Home Assistant learns about them after a
/// short delay, in one discovery message per device.
pub struct DeviceHandle<C> {
    shared: Arc<Shared<C>>,
    tasks: Vec<JoinHandle<()>>,
}

/// The commands of a running device and its children, decoded, checked and
/// mapped to `C`. Part of [`Running`].
///
/// Restored values of controls arrive here, too (see
/// [`restore_or`](crate::EntityBuilder::restore_or)).
pub struct Commands<C> {
    rx: mpsc::Receiver<C>,
}

impl<C> Commands<C> {
    /// The next command. `None` once the device stopped, or right away if
    /// its command type is [`Infallible`].
    ///
    /// Commands queue up while nobody calls this; when the queue is full, the
    /// device stops reading from the broker, which then drops the oldest.
    pub async fn recv(&mut self) -> Option<C> {
        self.rx.recv().await
    }
}

impl<C> fmt::Debug for Commands<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Commands")
            .field("pending", &self.rx.len())
            .finish()
    }
}

/// The devices and routes of a running device, changed at runtime.
struct Tree<C> {
    /// The root first; parents before their children.
    nodes: Vec<Node>,
    /// By command topic.
    routes: HashMap<String, Route<C>>,
}

impl<C> Tree<C> {
    fn index(&self, device: &str) -> Result<usize, Error> {
        self.nodes
            .iter()
            .position(|node| node.id.as_str() == device)
            .ok_or_else(|| Error::UnknownDevice(device.to_owned()))
    }

    fn entities(&self) -> impl Iterator<Item = (&Node, &Arc<dyn AnyEntity>)> {
        entities_of(&self.nodes)
    }
}

fn entities_of(nodes: &[Node]) -> impl Iterator<Item = (&Node, &Arc<dyn AnyEntity>)> {
    nodes
        .iter()
        .flat_map(|node| node.entities.iter().map(move |entity| (node, entity)))
}

/// What the background tasks and the handle need.
struct Shared<C> {
    client: Client,
    /// The ID of the root.
    root: Id,
    /// The topics of the root.
    topics: Topics,
    tree: RwLock<Tree<C>>,
    /// `None` if the command type is `Infallible`, so that `Commands` ends.
    commands: Option<mpsc::Sender<C>>,
    restore_timeout: Duration,
    hass: Option<crate::settings::HomeAssistant>,
    drops: Arc<DropLog>,
    /// Wakes [`retry_dropped`] when a value was dropped.
    retry: Arc<Notify>,
    /// Held while announcing and while removing, so that values or a
    /// discovery read before a removal aren't published after it.
    publishing: tokio::sync::Mutex<()>,
    /// The devices whose discovery changed at runtime, announced by
    /// [`announce_changes`].
    changed: Mutex<BTreeSet<Id>>,
    /// Wakes [`announce_changes`].
    discovery: Notify,
}

impl<C> Shared<C> {
    fn read(&self) -> RwLockReadGuard<'_, Tree<C>> {
        self.tree.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, Tree<C>> {
        self.tree.write().unwrap_or_else(|e| e.into_inner())
    }

    /// A copy of the devices, to publish without holding the lock.
    fn nodes(&self) -> Vec<Node> {
        self.read().nodes.clone()
    }

    fn route(&self, topic: &str) -> Option<Route<C>> {
        self.read().routes.get(topic).cloned()
    }
}

/// Defines a device of type `D`: its information, entities and children.
/// Created by [`Device::builder`].
///
/// The entities are added with the methods of [`EntitySet`], which the
/// builder derefs to: [`sensor`](EntitySet::sensor),
/// [`control`](EntitySet::control), [`button`](EntitySet::button), …
/// Every control and button maps its commands to `D::Command`, and the
/// commands of the device and all its children arrive at the one
/// [`Commands`] that [`start`](Self::start) returns.
pub struct DeviceBuilder<D: Device> {
    definition: Definition<D::Command>,
    /// Set by `new` once `define` returned.
    device: Option<D>,
}

impl<D: Device> Deref for DeviceBuilder<D> {
    type Target = EntitySet<D::Command>;

    fn deref(&self) -> &Self::Target {
        &self.definition.set
    }
}

impl<D: Device> DerefMut for DeviceBuilder<D> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.definition.set
    }
}

impl<D: Device> DeviceBuilder<D> {
    /// Starts the definition of the device `id`; `define` adds the entities
    /// of `D` and returns it. For implementations of
    /// [`Device::builder`]; `#[derive(Device)]` calls it, too.
    pub fn new(id: impl Into<String>, define: impl FnOnce(&mut Self) -> D) -> Self {
        let mut builder = Self {
            definition: Definition {
                id: id.into(),
                key: None,
                info: Info::default(),
                set: EntitySet::new(),
                children: Vec::new(),
            },
            device: None,
        };
        builder.device = Some(define(&mut builder));
        builder
    }

    /// Sets the fields that are set in `info`, e.g. information read from
    /// the hardware. `#[device(...)]` sets its information first, so the
    /// builder wins.
    pub fn info(mut self, info: Info) -> Self {
        self.definition.info.merge(info);
        self
    }

    /// The key of the device, which decides its Home Assistant identity
    /// instead of its ID, e.g. a fixed bus address like `0180`. The ID can
    /// then change without Home Assistant seeing a new device. Same rules as
    /// an [`Id`]; the ID if not set. The full key joins the keys of the path
    /// like the full ID: `thermagate_0180`.
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.definition.key = Some(key.into());
        self
    }

    /// Adds `child` as a child device and returns its entities. Its ID is
    /// prefixed with this device's: child `hc1` of `thermagate` is
    /// `thermagate_hc1`. Children run on the connection of the started
    /// device, which carries the availability for all of them; their
    /// commands arrive at its [`Commands`]. Children can have children.
    pub fn child<K: Device<Command = D::Command>>(&mut self, child: DeviceBuilder<K>) -> K {
        let (definition, device) = child.into_parts();
        self.definition.children.push(definition);
        device
    }

    /// Like [`child`](Self::child), for a child with another command type:
    /// `command` maps its commands, e.g. to wrap them in a variant.
    pub fn child_with<K: Device>(
        &mut self,
        child: DeviceBuilder<K>,
        command: impl Fn(K::Command) -> D::Command + Send + Sync + 'static,
    ) -> K {
        let (definition, device) = child.into_parts();
        let command: Arc<dyn Fn(K::Command) -> D::Command + Send + Sync> = Arc::new(command);
        self.definition.children.push(definition.map(&command));
        device
    }

    fn into_parts(self) -> (Definition<D::Command>, D) {
        let device = self.device.expect("set by `DeviceBuilder::new`");
        (self.definition, device)
    }

    /// Connects to the broker and starts the device and its children.
    /// Returns its entities (`D`), its commands and the handle to change and
    /// stop it.
    ///
    /// Sets the last will (the device becomes `offline`), restores values,
    /// subscribes to commands, publishes all values, the Home Assistant
    /// discovery and finally `online`. After a reconnect it publishes
    /// everything again.
    ///
    /// Fails on invalid or duplicate IDs and on configurations no type
    /// rules out, e.g. an empty range. Waits for the broker only to restore
    /// values, at most for the
    /// [`restore_timeout`](Settings::restore_timeout): if it is unreachable,
    /// the device runs with its defaults and catches up once connected.
    pub async fn start(self, settings: impl Into<Settings>) -> Result<Running<D>, Error> {
        let Settings {
            mut options,
            connect,
            restore_timeout,
            hass,
        } = settings.into();
        let (definition, device) = self.into_parts();
        let mut nodes = Vec::new();
        let mut routes = HashMap::new();
        let entity_id_prefix = hass
            .as_ref()
            .and_then(|hass| hass.entity_id_prefix.as_ref());
        flatten(
            definition,
            Place::Root { entity_id_prefix },
            None,
            &mut nodes,
            &mut routes,
        )?;
        warn_collisions(std::iter::empty(), entities_of(&nodes));

        let root = nodes[0].id.clone();
        let topics = nodes[0].topics.clone();
        if options.client_id.is_empty() {
            options.client_id = root.to_string();
        }
        options.last_will = Some(LastWill::new(
            topics.availability(),
            availability::OFFLINE,
            QoS::AtLeastOnce,
            true,
        ));
        let client = connect(&options);
        let events = client.events();
        // If the client is already connected, its first event was missed and
        // the next one is a real reconnect.
        let initial_connect_pending = client.state() != ConnectionState::Connected;
        // Until restored and announced, in case a previous run wasn't
        // noticed to be gone yet.
        client
            .publish(
                topics.availability(),
                availability::OFFLINE,
                QoS::AtLeastOnce,
                true,
            )
            .await?;

        // Restored values arrive as commands before anyone reads them.
        let restoring = entities_of(&nodes)
            .filter(|(_, entity)| entity.restore_pending())
            .count();
        let (tx, rx) = mpsc::channel(COMMAND_CAPACITY + restoring);
        // Controls and buttons can be added at runtime, unless there can't
        // be any commands.
        let has_commands = TypeId::of::<D::Command>() != TypeId::of::<Infallible>();
        let shared = Arc::new(Shared {
            client: client.clone(),
            drops: Arc::new(DropLog::new(root.clone(), client.clone())),
            root,
            topics,
            tree: RwLock::new(Tree { nodes, routes }),
            commands: has_commands.then_some(tx),
            restore_timeout,
            hass,
            retry: Arc::new(Notify::new()),
            publishing: tokio::sync::Mutex::new(()),
            changed: Mutex::new(BTreeSet::new()),
            discovery: Notify::new(),
        });
        for node in &shared.read().nodes {
            for entity in node.entities.iter().filter(|e| !e.restore_pending()) {
                entity.attach(shared.link(&node.topics, &**entity));
            }
        }
        if restoring > 0 {
            match tokio::time::timeout(restore_timeout, shared.client.wait_connected()).await {
                Ok(connected) => {
                    connected?;
                    shared.restore().await?;
                }
                Err(_) => {
                    warn!(device = %shared.root, "broker unreachable, starting with the defaults");
                    shared.restore_defaults().await;
                }
            }
        }

        // One subscription for the commands of the whole tree, also of
        // children added later.
        let commands = match &shared.commands {
            None => None,
            Some(_) => Some(
                shared
                    .client
                    .subscribe(shared.topics.commands(), QoS::AtLeastOnce)
                    .await?,
            ),
        };
        let hass_status = match &shared.hass {
            Some(hass) => Some(
                shared
                    .client
                    .subscribe(&*hass.status_topic, QoS::AtLeastOnce)
                    .await?,
            ),
            None => None,
        };

        shared.announce().await;
        info!(device = %shared.root, "ready");

        let mut tasks = vec![
            tokio::spawn(follow_connection(
                shared.clone(),
                events,
                initial_connect_pending,
            )),
            tokio::spawn(retry_dropped(shared.clone())),
        ];
        if let Some(subscription) = commands {
            tasks.push(tokio::spawn(route_commands(shared.clone(), subscription)));
        }
        if let Some(status) = hass_status {
            tasks.push(tokio::spawn(reannounce_to_hass(shared.clone(), status)));
            tasks.push(tokio::spawn(announce_changes(shared.clone())));
        }
        Ok(Running {
            entities: device,
            commands: Commands { rx },
            handle: DeviceHandle { shared, tasks },
        })
    }
}

impl<D: Device> fmt::Debug for DeviceBuilder<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceBuilder")
            .field("id", &self.definition.id)
            .field("info", &self.definition.info)
            .finish_non_exhaustive()
    }
}

/// Where [`flatten`] puts a device.
enum Place<'a> {
    /// At the root. The generated default entity IDs start with its ID,
    /// unless `entity_id_prefix` replaces it.
    Root { entity_id_prefix: Option<&'a Id> },
    /// Below the device with this full ID, full key, start of entity IDs
    /// ([`Node::entity_ids`]) and topics.
    Child {
        id: &'a Id,
        key: &'a Id,
        entity_ids: &'a Id,
        topics: &'a Topics,
    },
}

/// Checks the IDs and the entities of `definition` and its descendants and
/// appends them to `nodes`, their routes to `routes` by command topic.
/// `running` holds the devices of the running tree for a child added at
/// runtime. Returns the full ID.
fn flatten<C>(
    definition: Definition<C>,
    place: Place<'_>,
    running: Option<&[Node]>,
    nodes: &mut Vec<Node>,
    routes: &mut HashMap<String, Route<C>>,
) -> Result<Id, Error> {
    let own = Id::new(definition.id)?;
    let own_key = match definition.key {
        Some(key) => Id::new(key)?,
        None => own.clone(),
    };
    let (id, key, entity_ids, topics) = match place {
        Place::Root { entity_id_prefix } => (
            own.clone(),
            own_key,
            entity_id_prefix.unwrap_or(&own).clone(),
            Topics::root(&own),
        ),
        Place::Child {
            id,
            key,
            entity_ids,
            topics,
        } => (
            Id::new(format!("{id}_{own}"))?,
            Id::new(format!("{key}_{own_key}"))?,
            Id::new(format!("{entity_ids}_{own}"))?,
            topics.child(&own),
        ),
    };
    let parent = match place {
        Place::Root { .. } => None,
        Place::Child { id, key, .. } => Some((id.clone(), key.clone())),
    };
    let mut others = running.unwrap_or_default().iter().chain(nodes.iter());
    // Also two devices in different places (`hc1_valve` and child `valve` of
    // `hc1`): their topics differ, but not their default entity IDs.
    if others.clone().any(|node| node.id == id) {
        return Err(Error::DuplicateDevice(id.to_string()));
    }
    // The Home Assistant identifier and discovery topic.
    if others.any(|node| node.key == key) {
        return Err(Error::DuplicateDeviceKey(key.to_string()));
    }
    check_entities(
        &id,
        &definition.set.entities,
        &[],
        |entity| definition.children.iter().any(|child| child.id == entity),
        running.is_some(),
    )?;

    for (entity, route) in definition.set.routes {
        routes.insert(topics.command(&entity), route);
    }
    nodes.push(Node {
        id: id.clone(),
        own,
        key: key.clone(),
        parent_key: parent.as_ref().map(|(_, key)| key.clone()),
        parent: parent.map(|(id, _)| id),
        entity_ids: entity_ids.clone(),
        info: definition.info,
        topics: topics.clone(),
        entities: definition.set.entities,
        removed: BTreeMap::new(),
    });
    for child in definition.children {
        let place = Place::Child {
            id: &id,
            key: &key,
            entity_ids: &entity_ids,
            topics: &topics,
        };
        flatten(child, place, running, nodes, routes)?;
    }
    Ok(id)
}

/// Checks the entities `new` of `device` against each other and against
/// its `existing` ones, and freezes them. `is_child` tells whether an ID is
/// the ID of a child of the device. `runtime` for entities added at runtime.
fn check_entities(
    device: &Id,
    new: &[Arc<dyn AnyEntity>],
    existing: &[Arc<dyn AnyEntity>],
    is_child: impl Fn(&str) -> bool,
    runtime: bool,
) -> Result<(), Error> {
    let invalid = |entity: &dyn AnyEntity, reason: String| Error::InvalidEntity {
        device: device.to_string(),
        entity: entity.id().to_owned(),
        reason,
    };
    let mut seen: HashSet<&str> = existing.iter().map(|entity| entity.id()).collect();
    let mut keys: HashSet<&str> = existing.iter().map(|entity| entity.key()).collect();
    for entity in new {
        Id::new(entity.id())?;
        if !seen.insert(entity.id()) {
            return Err(Error::DuplicateEntity {
                device: device.to_string(),
                entity: entity.id().to_owned(),
            });
        }
        if is_child(entity.id()) {
            return Err(invalid(
                &**entity,
                "a child device has the same ID, and its topics start with the entity's".to_owned(),
            ));
        }
        entity
            .freeze()
            .map_err(|reason| invalid(&**entity, reason))?;
        let key = entity.key();
        Id::new(key)?;
        if !keys.insert(key) {
            return Err(invalid(
                &**entity,
                format!("another entity of the device has the key {key:?}"),
            ));
        }
        if runtime && entity.restore_pending() {
            return Err(invalid(
                &**entity,
                "entities added at runtime can't be restored".to_owned(),
            ));
        }
    }
    Ok(())
}

/// Warns about entities whose Home Assistant IDs collide, e.g. entity
/// `hg1_pressure` of `thermagate` and entity `pressure` of its child `hg1`
/// (the same unique ID), or an overridden default entity ID that another
/// entity has, too. Home Assistant would keep only one of them, or rename
/// one. Only collisions of the `new` entities with each other or with the
/// `existing` ones are reported. The entities are frozen.
fn warn_collisions<'a>(
    existing: impl Iterator<Item = (&'a Node, &'a Arc<dyn AnyEntity>)>,
    new: impl Iterator<Item = (&'a Node, &'a Arc<dyn AnyEntity>)>,
) {
    let ids = |device: &Node, entity: &dyn AnyEntity| {
        [
            ("unique ID", crate::discovery::unique_id(device, entity)),
            (
                "entity ID",
                crate::discovery::default_entity_id(device, entity),
            ),
        ]
    };
    let mut seen = HashMap::new();
    for (device, entity) in existing {
        for (kind, id) in ids(device, &**entity) {
            seen.insert((kind, id), (&device.id, entity.id()));
        }
    }
    for (device, entity) in new {
        let mut warned = false;
        for (kind, id) in ids(device, &**entity) {
            if let Some((other_device, other)) =
                seen.insert((kind, id.clone()), (&device.id, entity.id()))
                && !std::mem::replace(&mut warned, true)
            {
                warn!(
                    "entity {:?} of {:?} and entity {:?} of {:?} get the same Home Assistant {kind} {id:?}; rename one of them",
                    other,
                    other_device.as_str(),
                    entity.id(),
                    device.id.as_str(),
                );
            }
        }
    }
}

impl<C: Send + 'static> DeviceHandle<C> {
    /// The ID of the device (the root of its children).
    pub fn id(&self) -> &Id {
        &self.shared.root
    }

    /// The MQTT client of the device, e.g. to talk to other devices.
    pub fn client(&self) -> &Client {
        &self.shared.client
    }

    /// Adds entities to the running `device` (its full ID, e.g.
    /// `thermagate_hc1`) and returns what `define` returns, usually their
    /// handles. `define` adds them like the definition does, and they are
    /// checked the same way. They can't be restored: an entity with
    /// [`restore_or`](crate::EntityBuilder::restore_or) is invalid.
    ///
    /// Values published in `define` are published right away. Fails on an
    /// unknown device and on invalid entities, without adding any.
    pub async fn add_entities<R>(
        &self,
        device: &str,
        define: impl FnOnce(&mut EntitySet<C>) -> R,
    ) -> Result<R, Error> {
        let mut set = EntitySet::new();
        let entities = define(&mut set);
        self.shared.add_entities(device, set)?;
        Ok(entities)
    }

    /// Adds `child` to the running `parent` (its full ID) and returns the
    /// child's entities, like [`DeviceBuilder::child`]. Its entities can't
    /// be restored, as with [`add_entities`](Self::add_entities). Fails on
    /// an unknown parent and on an invalid child, without adding anything.
    pub async fn add_child<K: Device<Command = C>>(
        &self,
        parent: &str,
        child: DeviceBuilder<K>,
    ) -> Result<K, Error> {
        let (definition, device) = child.into_parts();
        self.shared.add_child(parent, definition)?;
        Ok(device)
    }

    /// Like [`add_child`](Self::add_child), for a child with another command
    /// type, like [`DeviceBuilder::child_with`].
    pub async fn add_child_with<K: Device>(
        &self,
        parent: &str,
        child: DeviceBuilder<K>,
        command: impl Fn(K::Command) -> C + Send + Sync + 'static,
    ) -> Result<K, Error> {
        let (definition, device) = child.into_parts();
        let command: Arc<dyn Fn(K::Command) -> C + Send + Sync> = Arc::new(command);
        self.shared.add_child(parent, definition.map(&command))?;
        Ok(device)
    }

    /// Removes `entity` from `device` (its full ID): deletes its retained
    /// value, ignores its commands and tells Home Assistant it is gone. Its
    /// handles stay usable, but publishing does nothing.
    pub async fn remove_entity(&self, device: &str, entity: &str) -> Result<(), Error> {
        self.shared.remove_entity(device, entity).await
    }

    /// Removes the child `device` (its full ID) and its children: deletes
    /// their retained values and their Home Assistant discovery, and ignores
    /// their commands. Their handles stay usable, but publishing does
    /// nothing. The root can't be removed; [`stop`](Self::stop) it instead.
    pub async fn remove_child(&self, device: &str) -> Result<(), Error> {
        self.shared.remove_child(device).await
    }

    /// Stops the device and its children: ends [`Commands`], publishes
    /// `offline` and disconnects cleanly.
    pub async fn stop(self) {
        for task in &self.tasks {
            task.abort();
        }
        let client = &self.shared.client;
        if let Err(err) = client
            .publish(
                self.shared.topics.availability(),
                availability::OFFLINE,
                QoS::AtLeastOnce,
                true,
            )
            .await
        {
            debug!(%err, "cannot publish the availability");
        }
        client.disconnect().await;
        info!(device = %self.shared.root, "stopped");
    }
}

impl<C> fmt::Debug for DeviceHandle<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceHandle")
            .field("id", &self.shared.root)
            .finish_non_exhaustive()
    }
}

impl<C: Send + 'static> Shared<C> {
    /// Where `entity` of the device with `topics` publishes its values.
    fn link(&self, topics: &Topics, entity: &dyn AnyEntity) -> Link {
        Link {
            client: self.client.clone(),
            topic: topics.state(entity.id()),
            drops: self.drops.clone(),
            retry: self.retry.clone(),
        }
    }

    /// Announces the discovery of `devices` after [`DISCOVERY_DELAY`].
    fn discovery_changed(&self, devices: impl IntoIterator<Item = Id>) {
        if self.hass.is_none() {
            return;
        }
        crate::entity::lock(&self.changed).extend(devices);
        self.discovery.notify_one();
    }

    fn add_entities(&self, device: &str, set: EntitySet<C>) -> Result<(), Error> {
        let mut tree = self.write();
        let index = tree.index(device)?;
        let node = &tree.nodes[index];
        check_entities(
            &node.id,
            &set.entities,
            &node.entities,
            |entity| {
                tree.nodes.iter().any(|child| {
                    child.parent.as_ref() == Some(&node.id) && child.own.as_str() == entity
                })
            },
            true,
        )?;
        warn_collisions(
            tree.entities(),
            set.entities.iter().map(|entity| (node, entity)),
        );

        let topics = node.topics.clone();
        let id = node.id.clone();
        for (entity, route) in set.routes {
            tree.routes.insert(topics.command(&entity), route);
        }
        let node = &mut tree.nodes[index];
        for entity in &set.entities {
            node.removed.remove(entity.key());
            entity.attach_and_publish(self.link(&topics, &**entity));
        }
        node.entities.extend(set.entities.iter().cloned());
        drop(tree);
        info!(device = %id, entities = ?set.entities.iter().map(|e| e.id()).collect::<Vec<_>>(), "entities added");
        self.discovery_changed([id]);
        Ok(())
    }

    fn add_child(&self, parent: &str, definition: Definition<C>) -> Result<(), Error> {
        let mut tree = self.write();
        let parent = &tree.nodes[tree.index(parent)?];
        if let Some(entity) = parent
            .entities
            .iter()
            .find(|entity| entity.id() == definition.id)
        {
            return Err(Error::InvalidEntity {
                device: parent.id.to_string(),
                entity: entity.id().to_owned(),
                reason: "the new child device has the same ID, and its topics would start with the entity's"
                    .to_owned(),
            });
        }
        let mut nodes = Vec::new();
        let mut routes = HashMap::new();
        flatten(
            definition,
            Place::Child {
                id: &parent.id,
                key: &parent.key,
                entity_ids: &parent.entity_ids,
                topics: &parent.topics,
            },
            Some(&tree.nodes),
            &mut nodes,
            &mut routes,
        )?;
        warn_collisions(tree.entities(), entities_of(&nodes));

        for node in &nodes {
            for entity in &node.entities {
                entity.attach_and_publish(self.link(&node.topics, &**entity));
            }
        }
        let ids: Vec<Id> = nodes.iter().map(|node| node.id.clone()).collect();
        tree.routes.extend(routes);
        tree.nodes.extend(nodes);
        drop(tree);
        info!(device = %ids[0], "child added");
        self.discovery_changed(ids);
        Ok(())
    }

    async fn remove_entity(&self, device: &str, entity: &str) -> Result<(), Error> {
        let _publishing = self.publishing.lock().await;
        let (id, topic) = {
            let mut tree = self.write();
            let index = tree.index(device)?;
            let node = &mut tree.nodes[index];
            let position = node
                .entities
                .iter()
                .position(|e| e.id() == entity)
                .ok_or_else(|| Error::UnknownEntity {
                    device: device.to_owned(),
                    entity: entity.to_owned(),
                })?;
            let removed = node.entities.remove(position);
            removed.detach();
            if self.hass.is_some() {
                node.removed
                    .insert(removed.key().to_owned(), removed.spec().platform());
            }
            let (id, topics) = (node.id.clone(), node.topics.clone());
            tree.routes.remove(&topics.command(entity));
            (id, topics.state(entity))
        };
        info!(device = %id, entity, "entity removed");
        self.discovery_changed([id]);
        self.client
            .publish(topic, "", QoS::AtLeastOnce, true)
            .await?;
        Ok(())
    }

    async fn remove_child(&self, device: &str) -> Result<(), Error> {
        let _publishing = self.publishing.lock().await;
        let removed = {
            let mut tree = self.write();
            let index = tree.index(device)?;
            if index == 0 {
                return Err(Error::RootDevice(device.to_owned()));
            }
            // Parents come before their children.
            let mut ids = HashSet::from([tree.nodes[index].id.clone()]);
            for node in &tree.nodes[index..] {
                if node
                    .parent
                    .as_ref()
                    .is_some_and(|parent| ids.contains(parent))
                {
                    ids.insert(node.id.clone());
                }
            }
            let (removed, kept) = std::mem::take(&mut tree.nodes)
                .into_iter()
                .partition::<Vec<_>, _>(|node| ids.contains(&node.id));
            tree.nodes = kept;
            for node in &removed {
                for entity in &node.entities {
                    entity.detach();
                    tree.routes.remove(&node.topics.command(entity.id()));
                }
            }
            removed
        };
        crate::entity::lock(&self.changed).retain(|id| removed.iter().all(|node| node.id != *id));
        info!(device, "child removed");
        for node in &removed {
            for entity in &node.entities {
                self.client
                    .publish(node.topics.state(entity.id()), "", QoS::AtLeastOnce, true)
                    .await?;
            }
            if let Some(hass) = &self.hass {
                self.client
                    .publish(
                        crate::discovery::topic(&hass.discovery_prefix, &node.key),
                        "",
                        QoS::AtLeastOnce,
                        true,
                    )
                    .await?;
            }
        }
        Ok(())
    }

    fn restore_pending(&self) -> bool {
        self.read()
            .entities()
            .any(|(_, entity)| entity.restore_pending())
    }

    /// Takes the values of the entities that wait for the broker from their
    /// retained values or their defaults; controls send them as commands.
    /// Needs the connection.
    async fn restore(&self) -> Result<(), Error> {
        let nodes = self.nodes();
        // In the order of the definition, with their state topics.
        let pending: Vec<(String, &Node, &Arc<dyn AnyEntity>)> = nodes
            .iter()
            .flat_map(|node| node.entities.iter().map(move |entity| (node, entity)))
            .filter(|(_, entity)| entity.restore_pending())
            .map(|(node, entity)| (node.topics.state(entity.id()), node, entity))
            .collect();
        if pending.is_empty() {
            return Ok(());
        }
        let mut values = self
            .client
            .subscribe(self.topics.states(), QoS::AtLeastOnce)
            .await?;
        // Retained values arrive right away.
        let deadline = Instant::now() + self.restore_timeout;
        let mut retained = HashMap::new();
        while retained.len() < pending.len() {
            let Ok(Some(message)) = tokio::time::timeout_at(deadline, values.recv()).await else {
                break;
            };
            if message.retain && pending.iter().any(|(topic, ..)| *topic == *message.topic) {
                retained.insert(message.topic.to_string(), message.payload);
            }
        }
        for (topic, node, entity) in &pending {
            let payload = retained
                .get(topic)
                .and_then(|payload| std::str::from_utf8(payload).ok());
            if let Some(payload) = entity.restore(payload, true) {
                self.emit(node, &***entity, &payload).await;
            }
            entity.attach(self.link(&node.topics, &***entity));
        }
        Ok(())
    }

    /// Starts the entities that wait for the broker with their defaults,
    /// without publishing them; [`restore`](Self::restore) follows once
    /// connected.
    async fn restore_defaults(&self) {
        for node in &self.nodes() {
            for entity in &node.entities {
                if let Some(payload) = entity.restore(None, false) {
                    self.emit(node, &**entity, &payload).await;
                }
            }
        }
    }

    /// Sends the restored value of a control as a command.
    async fn emit(&self, node: &Node, entity: &dyn AnyEntity, payload: &str) {
        let (Some(commands), Some(route)) = (
            &self.commands,
            self.route(&node.topics.command(entity.id())),
        ) else {
            return;
        };
        match route(payload) {
            Ok(command) => {
                let _ = commands.send(command).await;
            }
            Err(err) => warn!(entity = entity.id(), %err, "cannot send the restored value"),
        }
    }

    /// Publishes all values, the Home Assistant discovery and `online`.
    async fn announce(&self) {
        let _publishing = self.publishing.lock().await;
        let nodes = self.nodes();
        let result = async {
            let client = &self.client;
            for node in &nodes {
                for entity in &node.entities {
                    // Before reading the value: a value dropped from now on
                    // is retried.
                    entity.take_dirty();
                    if let Some(payload) = entity.payload() {
                        client
                            .publish(
                                node.topics.state(entity.id()),
                                payload,
                                QoS::AtLeastOnce,
                                true,
                            )
                            .await?;
                    }
                }
            }
            for node in &nodes {
                self.announce_discovery(node).await?;
            }
            client
                .publish(
                    self.topics.availability(),
                    availability::ONLINE,
                    QoS::AtLeastOnce,
                    true,
                )
                .await
        }
        .await;
        match result {
            Ok(()) => self.drops.sent(),
            Err(err) => warn!(device = %self.root, %err, "cannot announce the device"),
        }
    }

    /// Publishes the Home Assistant discovery of all devices.
    async fn announce_to_hass(&self) -> Result<(), heinzel_mqtt::Error> {
        let _publishing = self.publishing.lock().await;
        for node in &self.nodes() {
            self.announce_discovery(node).await?;
        }
        Ok(())
    }

    /// Publishes the Home Assistant discovery of `node`, a copy of a device
    /// taken while holding `publishing`; its removed entities once.
    async fn announce_discovery(&self, node: &Node) -> Result<(), heinzel_mqtt::Error> {
        let Some(hass) = &self.hass else {
            return Ok(());
        };
        let (topic, payload) =
            crate::discovery::discovery(&hass.discovery_prefix, node, self.topics.availability());
        self.client
            .publish(topic, payload, QoS::AtLeastOnce, true)
            .await?;
        if !node.removed.is_empty() {
            let mut tree = self.write();
            if let Some(current) = tree.nodes.iter_mut().find(|n| n.id == node.id) {
                current
                    .removed
                    .retain(|entity, _| !node.removed.contains_key(entity));
            }
        }
        Ok(())
    }
}

/// Routes the commands of the device and its children.
async fn route_commands<C: Send + 'static>(
    shared: Arc<Shared<C>>,
    mut subscription: heinzel_mqtt::Subscription,
) {
    let Some(commands) = &shared.commands else {
        return;
    };
    while let Some(message) = subscription.recv().await {
        if message.retain {
            // A retained command would be replayed on every start.
            warn!(topic = %message.topic, "ignoring retained command");
            continue;
        }
        let Some(route) = shared.route(&message.topic) else {
            warn!(topic = %message.topic, "ignoring command: no control or button");
            continue;
        };
        let Ok(payload) = std::str::from_utf8(&message.payload) else {
            warn!(topic = %message.topic, "ignoring command: not UTF-8");
            continue;
        };
        match route(payload) {
            Ok(command) => {
                if commands.send(command).await.is_err() {
                    debug!(topic = %message.topic, "nobody receives commands, dropped");
                }
            }
            Err(err) => warn!(topic = %message.topic, %err, "ignoring command"),
        }
    }
}

/// Sends the values that couldn't be handed to the client again, e.g.
/// after a burst larger than the client's queue, waiting for room in the
/// queue; every [`RETRY_INTERVAL`] until all are sent. After a reconnect,
/// `announce` sends them anyway.
async fn retry_dropped<C: Send + 'static>(shared: Arc<Shared<C>>) {
    loop {
        shared.retry.notified().await;
        loop {
            tokio::time::sleep(RETRY_INTERVAL).await;
            let entities: Vec<Arc<dyn AnyEntity>> = shared
                .read()
                .entities()
                .map(|(_, entity)| entity.clone())
                .collect();
            let mut dropped = false;
            for entity in &entities {
                let Some(retry) = entity.retry() else {
                    continue;
                };
                let result = retry
                    .client
                    .publish(&*retry.topic, retry.payload, QoS::AtLeastOnce, true)
                    .await;
                match &result {
                    Ok(()) => shared.drops.sent(),
                    Err(err) => shared.drops.dropped(&retry.topic, err),
                }
                dropped |= entity.retried(retry.version, result.is_ok());
            }
            if !dropped {
                break;
            }
        }
    }
}

/// Announces the Home Assistant discovery of the devices changed at
/// runtime, once the changes settled for [`DISCOVERY_DELAY`].
async fn announce_changes<C: Send + 'static>(shared: Arc<Shared<C>>) {
    loop {
        shared.discovery.notified().await;
        tokio::time::sleep(DISCOVERY_DELAY).await;
        let _publishing = shared.publishing.lock().await;
        let changed = std::mem::take(&mut *crate::entity::lock(&shared.changed));
        let nodes: Vec<Node> = shared
            .read()
            .nodes
            .iter()
            .filter(|node| changed.contains(&node.id))
            .cloned()
            .collect();
        for node in &nodes {
            if let Err(err) = shared.announce_discovery(node).await {
                warn!(device = %node.id, %err, "cannot announce to Home Assistant");
            }
        }
    }
}

/// Restores what waits for the broker and announces everything again after
/// every reconnect.
async fn follow_connection<C: Send + 'static>(
    shared: Arc<Shared<C>>,
    mut events: heinzel_mqtt::Events,
    mut initial_connect_pending: bool,
) {
    while let Some(event) = events.recv().await {
        if let ConnectionEvent::Connected { .. } = event {
            // The initial connect is announced by `start`, unless values
            // were still waiting for the broker.
            let initial = std::mem::take(&mut initial_connect_pending);
            let restore = shared.restore_pending();
            if restore && let Err(err) = shared.restore().await {
                warn!(device = %shared.root, %err, "cannot restore");
            }
            if !initial || restore {
                info!(device = %shared.root, "connected, announcing again");
                shared.announce().await;
            }
        }
    }
}

async fn reannounce_to_hass<C: Send + 'static>(
    shared: Arc<Shared<C>>,
    mut status: heinzel_mqtt::Subscription,
) {
    while let Some(message) = status.recv().await {
        if !message.retain && message.payload == heinzel_hass::discovery::STATUS_ONLINE {
            info!(device = %shared.root, "Home Assistant is online, announcing again");
            if let Err(err) = shared.announce_to_hass().await {
                warn!(device = %shared.root, %err, "cannot announce to Home Assistant");
            }
        }
    }
}
