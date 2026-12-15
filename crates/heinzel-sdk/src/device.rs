//! Devices: definition, start, commands and lifecycle.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::Arc,
};

use heinzel_mqtt::{Client, ConnectionEvent, ConnectionState, LastWill, QoS};
use tokio::{
    sync::{Notify, mpsc},
    task::JoinHandle,
    time::{Duration, Instant},
};
use tracing::{debug, info, warn};

use crate::{
    Error, Info, Settings,
    drops::DropLog,
    entity::{
        AnyEntity, Button, Control, Entity, EntityBuilder, Kind, Link, Press, Rejected, Sensor,
        State,
    },
    id::Id,
    topics::Topics,
    value::{DynValue, Value},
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

/// Turns the payload of a command into a command of the integration.
type Route<C> = Box<dyn Fn(&str) -> Result<C, Rejected> + Send + Sync>;

/// A device and its children as defined, before the start.
struct Definition<C> {
    id: String,
    info: Info,
    entities: Vec<Arc<dyn AnyEntity>>,
    /// Entity ID and route of each control and button.
    routes: Vec<(String, Route<C>)>,
    children: Vec<Definition<C>>,
}

impl<C: Send + 'static> Definition<C> {
    fn map<D: Send + 'static>(self, map: &Arc<dyn Fn(C) -> D + Send + Sync>) -> Definition<D> {
        Definition {
            id: self.id,
            info: self.info,
            entities: self.entities,
            routes: self
                .routes
                .into_iter()
                .map(|(id, route)| {
                    let map = map.clone();
                    let route: Route<D> = Box::new(move |payload| route(payload).map(|c| map(c)));
                    (id, route)
                })
                .collect(),
            children: self
                .children
                .into_iter()
                .map(|child| child.map(map))
                .collect(),
        }
    }
}

/// A started device in the tree: the root or a child.
pub(crate) struct Node {
    pub id: Id,
    pub parent: Option<Id>,
    pub children: Vec<Id>,
    pub info: Info,
    pub topics: Topics,
    pub entities: Vec<Arc<dyn AnyEntity>>,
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
    /// To stop the device.
    pub handle: DeviceHandle,
}

impl<D: Device> fmt::Debug for Running<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Running")
            .field("commands", &self.commands)
            .field("handle", &self.handle)
            .finish_non_exhaustive()
    }
}

/// Stops a running device and its children.
///
/// The device runs in the background until [`stop`](Self::stop) or the end
/// of the program; dropping the handle doesn't stop it.
pub struct DeviceHandle {
    client: Client,
    id: Id,
    availability_topic: String,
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
    /// The next command. `None` once the device stopped, or right away if it
    /// has no controls and buttons.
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

/// What the background tasks need.
struct Shared<C> {
    client: Client,
    /// The root first, then its descendants.
    nodes: Vec<Node>,
    /// By command topic.
    routes: HashMap<String, Route<C>>,
    /// `None` without controls and buttons, so that `Commands` ends.
    commands: Option<mpsc::Sender<C>>,
    restore_timeout: Duration,
    hass: Option<crate::settings::HomeAssistant>,
    drops: Arc<DropLog>,
    /// Wakes [`retry_dropped`] when a value was dropped.
    retry: Arc<Notify>,
}

impl<C> Shared<C> {
    fn root(&self) -> &Node {
        &self.nodes[0]
    }
}

/// Defines a device of type `D`: its information, entities and children.
/// Created by [`Device::builder`].
///
/// Every [`control`](Self::control) and [`button`](Self::button) maps its
/// commands to `D::Command`, and the commands of the device and all its
/// children arrive at the one [`Commands`] that [`start`](Self::start)
/// returns.
pub struct DeviceBuilder<D: Device> {
    definition: Definition<D::Command>,
    /// Set by `new` once `define` returned.
    device: Option<D>,
}

impl<D: Device> DeviceBuilder<D> {
    /// Starts the definition of the device `id`; `define` adds the entities
    /// of `D` and returns it. For implementations of
    /// [`Device::builder`]; `#[derive(Device)]` calls it, too.
    pub fn new(id: impl Into<String>, define: impl FnOnce(&mut Self) -> D) -> Self {
        let mut builder = Self {
            definition: Definition {
                id: id.into(),
                info: Info::default(),
                entities: Vec::new(),
                routes: Vec::new(),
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
        command: impl Fn(T) -> D::Command + Send + Sync + 'static,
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
        command: impl Fn(State<DynValue>, DynValue) -> D::Command + Send + Sync + 'static,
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
        command: impl Fn() -> D::Command + Send + Sync + 'static,
    ) -> EntityBuilder<'_, Button> {
        let entity: Arc<Entity<Press>> = self.add(id.into(), Kind::Button);
        self.route(&entity, move |_| Ok(command()));
        EntityBuilder::new(Button::new(entity))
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

    fn add<T: Value>(&mut self, id: String, kind: Kind) -> Arc<Entity<T>> {
        let entity = Entity::new(id, kind);
        self.definition.entities.push(entity.clone());
        entity
    }

    fn route<T: Value>(
        &mut self,
        entity: &Arc<Entity<T>>,
        route: impl Fn(&str) -> Result<D::Command, Rejected> + Send + Sync + 'static,
    ) {
        let id = AnyEntity::id(&**entity).to_owned();
        self.definition.routes.push((id, Box::new(route)));
    }

    /// Connects to the broker and starts the device and its children.
    /// Returns its entities (`D`), its commands and the handle to stop it.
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
        flatten(definition, None, &mut nodes, &mut routes)?;
        warn_collisions(&nodes);

        let root = &nodes[0];
        if options.client_id.is_empty() {
            options.client_id = root.id.to_string();
        }
        options.last_will = Some(LastWill::new(
            root.topics.availability(),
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
                root.topics.availability(),
                availability::OFFLINE,
                QoS::AtLeastOnce,
                true,
            )
            .await?;

        // Restored values arrive as commands before anyone reads them.
        let root_id = nodes[0].id.clone();
        let restoring = nodes
            .iter()
            .flat_map(|node| &node.entities)
            .filter(|entity| entity.restore_pending())
            .count();
        let (tx, rx) = mpsc::channel(COMMAND_CAPACITY + restoring);
        let shared = Arc::new(Shared {
            client: client.clone(),
            commands: (!routes.is_empty()).then_some(tx),
            routes,
            nodes,
            restore_timeout,
            hass,
            drops: Arc::new(DropLog::new(root_id, client)),
            retry: Arc::new(Notify::new()),
        });
        for node in &shared.nodes {
            for entity in node.entities.iter().filter(|e| !e.restore_pending()) {
                shared.attach(node, &**entity);
            }
        }
        if restoring > 0 {
            match tokio::time::timeout(restore_timeout, shared.client.wait_connected()).await {
                Ok(connected) => {
                    connected?;
                    shared.restore().await?;
                }
                Err(_) => {
                    warn!(device = %shared.root().id, "broker unreachable, starting with the defaults");
                    shared.restore_defaults().await;
                }
            }
        }

        // One subscription for the commands of the whole tree.
        let commands = match shared.routes.is_empty() {
            true => None,
            false => Some(
                shared
                    .client
                    .subscribe(shared.root().topics.commands(), QoS::AtLeastOnce)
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
        info!(device = %shared.root().id, "ready");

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
        }
        let handle = DeviceHandle {
            client: shared.client.clone(),
            id: shared.root().id.clone(),
            availability_topic: shared.root().topics.availability(),
            tasks,
        };
        Ok(Running {
            entities: device,
            commands: Commands { rx },
            handle,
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

/// Checks the IDs and the entities of `definition` and its descendants and
/// appends them to `nodes`, their routes to `routes` by command topic.
/// `parent` is the index of the parent in `nodes`. Returns the full ID.
fn flatten<C>(
    definition: Definition<C>,
    parent: Option<usize>,
    nodes: &mut Vec<Node>,
    routes: &mut HashMap<String, Route<C>>,
) -> Result<Id, Error> {
    let own = Id::new(definition.id)?;
    let (id, topics) = match parent {
        None => (own.clone(), Topics::root(&own)),
        Some(parent) => {
            let parent = &nodes[parent];
            (
                Id::new(format!("{}_{own}", parent.id))?,
                parent.topics.child(&own),
            )
        }
    };
    // Also two devices in different places (`hc1_valve` and child `valve` of
    // `hc1`): their topics differ, but not their Home Assistant discovery.
    if nodes.iter().any(|node| node.id == id) {
        return Err(Error::DuplicateDevice(id.to_string()));
    }
    let mut seen = HashSet::new();
    for entity in &definition.entities {
        Id::new(entity.id())?;
        if !seen.insert(entity.id()) {
            return Err(Error::DuplicateEntity {
                device: id.to_string(),
                entity: entity.id().to_owned(),
            });
        }
        if definition
            .children
            .iter()
            .any(|child| child.id == entity.id())
        {
            return Err(Error::InvalidEntity {
                device: id.to_string(),
                entity: entity.id().to_owned(),
                reason: "a child device has the same ID, and its topics start with the entity's"
                    .to_owned(),
            });
        }
        entity.freeze().map_err(|reason| Error::InvalidEntity {
            device: id.to_string(),
            entity: entity.id().to_owned(),
            reason,
        })?;
    }

    for (entity, route) in definition.routes {
        routes.insert(topics.command(&entity), route);
    }
    let index = nodes.len();
    nodes.push(Node {
        id: id.clone(),
        parent: parent.map(|parent| nodes[parent].id.clone()),
        children: Vec::new(),
        info: definition.info,
        topics,
        entities: definition.entities,
    });
    for child in definition.children {
        let child = flatten(child, Some(index), nodes, routes)?;
        nodes[index].children.push(child);
    }
    Ok(id)
}

/// Warns about entities whose Home Assistant IDs collide, e.g. entity
/// `hg1_pressure` of `thermagate` and entity `pressure` of its child `hg1`
/// (the same unique ID), or an overridden default entity ID that another
/// entity has, too. Home Assistant would keep only one of them, or rename
/// one. The entities are frozen.
fn warn_collisions(nodes: &[Node]) {
    let mut unique_ids = HashMap::new();
    let mut entity_ids = HashMap::new();
    for node in nodes {
        for entity in &node.entities {
            let this = (&node.id, entity.id());
            let unique_id = crate::discovery::unique_id(&node.id, entity.id());
            let entity_id =
                crate::discovery::default_entity_id(&node.id, entity.id(), entity.spec());
            let mut warned = false;
            for (kind, id, seen) in [
                ("unique ID", unique_id, &mut unique_ids),
                ("entity ID", entity_id, &mut entity_ids),
            ] {
                if let Some((device, other)) = seen.insert(id.clone(), this)
                    && !std::mem::replace(&mut warned, true)
                {
                    warn!(
                        "entity {:?} of {:?} and entity {:?} of {:?} get the same Home Assistant {kind} {id:?}; rename one of them",
                        other,
                        device.as_str(),
                        entity.id(),
                        node.id.as_str(),
                    );
                }
            }
        }
    }
}

impl DeviceHandle {
    /// The ID of the device (the root of its children).
    pub fn id(&self) -> &Id {
        &self.id
    }

    /// The MQTT client of the device, e.g. to talk to other devices.
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Stops the device and its children: ends [`Commands`], publishes
    /// `offline` and disconnects cleanly.
    pub async fn stop(self) {
        for task in &self.tasks {
            task.abort();
        }
        if let Err(err) = self
            .client
            .publish(
                &*self.availability_topic,
                availability::OFFLINE,
                QoS::AtLeastOnce,
                true,
            )
            .await
        {
            debug!(%err, "cannot publish the availability");
        }
        self.client.disconnect().await;
        info!(device = %self.id, "stopped");
    }
}

impl fmt::Debug for DeviceHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceHandle")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl<C: Send + 'static> Shared<C> {
    /// Lets `entity` publish its values.
    fn attach(&self, node: &Node, entity: &dyn AnyEntity) {
        entity.attach(Link {
            client: self.client.clone(),
            topic: node.topics.state(entity.id()),
            drops: self.drops.clone(),
            retry: self.retry.clone(),
        });
    }

    fn restore_pending(&self) -> bool {
        self.nodes
            .iter()
            .flat_map(|node| &node.entities)
            .any(|entity| entity.restore_pending())
    }

    /// Takes the values of the entities that wait for the broker from their
    /// retained values or their defaults; controls send them as commands.
    /// Needs the connection.
    async fn restore(&self) -> Result<(), Error> {
        // In the order of the definition, with their state topics.
        let pending: Vec<(String, &Node, &Arc<dyn AnyEntity>)> = self
            .nodes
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
            .subscribe(self.root().topics.states(), QoS::AtLeastOnce)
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
            self.attach(node, &***entity);
        }
        Ok(())
    }

    /// Starts the entities that wait for the broker with their defaults,
    /// without publishing them; [`restore`](Self::restore) follows once
    /// connected.
    async fn restore_defaults(&self) {
        for node in &self.nodes {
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
            self.routes.get(&node.topics.command(entity.id())),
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
        let root = self.root();
        let result = async {
            let client = &self.client;
            for node in &self.nodes {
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
            self.announce_to_hass().await?;
            client
                .publish(
                    root.topics.availability(),
                    availability::ONLINE,
                    QoS::AtLeastOnce,
                    true,
                )
                .await
        }
        .await;
        match result {
            Ok(()) => self.drops.sent(),
            Err(err) => warn!(device = %root.id, %err, "cannot announce the device"),
        }
    }

    async fn announce_to_hass(&self) -> Result<(), heinzel_mqtt::Error> {
        let Some(hass) = &self.hass else {
            return Ok(());
        };
        for node in &self.nodes {
            let (topic, payload) =
                crate::discovery::discovery(&hass.discovery_prefix, node, self.root());
            self.client
                .publish(topic, payload, QoS::AtLeastOnce, true)
                .await?;
        }
        Ok(())
    }
}

/// Routes the commands of one device.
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
        let Some(route) = shared.routes.get(&*message.topic) else {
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
            let mut dropped = false;
            for entity in shared.nodes.iter().flat_map(|node| &node.entities) {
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
                warn!(device = %shared.root().id, %err, "cannot restore");
            }
            if !initial || restore {
                info!(device = %shared.root().id, "connected, announcing again");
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
            info!(device = %shared.root().id, "Home Assistant is online, announcing again");
            if let Err(err) = shared.announce_to_hass().await {
                warn!(device = %shared.root().id, %err, "cannot announce to Home Assistant");
            }
        }
    }
}
