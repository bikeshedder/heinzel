//! An in-memory broker for tests.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::{Client, Error, LastWill, Message, Options, QoS, router::Router, topic};

/// A broker in memory, for testing code that uses a [`Client`] without a
/// real broker.
///
/// Clients connected to it see each other's messages, retained messages
/// work like on a real broker and the last will is published when a client
/// is dropped without [`Client::disconnect`]. Clients are always connected.
/// Cheap to clone; clones are the same broker.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), heinzel_mqtt::Error> {
/// use std::time::Duration;
/// use heinzel_mqtt::{MemoryBroker, Options, QoS};
///
/// let broker = MemoryBroker::new();
/// let client = broker.connect(&Options::new("test", "memory"));
/// client.publish("sensor/temperature", "21.5", QoS::AtLeastOnce, true).await?;
/// let retained = client.get("sensor/temperature", Duration::from_millis(100)).await?;
/// assert_eq!(retained.unwrap().payload, "21.5");
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, Default)]
pub struct MemoryBroker {
    state: Arc<Mutex<BrokerState>>,
}

#[derive(Debug, Default)]
struct BrokerState {
    next_id: u64,
    retained: BTreeMap<String, Message>,
    sessions: HashMap<u64, SessionEntry>,
}

struct SessionEntry {
    router: Weak<Router>,
    filters: HashMap<String, QoS>,
}

impl std::fmt::Debug for SessionEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionEntry")
            .field("filters", &self.filters)
            .finish_non_exhaustive()
    }
}

impl MemoryBroker {
    /// A new, empty broker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Connects a client. Uses `client_id`, `queue_capacity` and `last_will`
    /// from `options`; the network settings are ignored.
    pub fn connect(&self, options: &Options) -> Client {
        let router = Arc::new(Router::new(options.queue_capacity));
        let id = {
            let mut state = self.lock();
            let id = state.next_id;
            state.next_id += 1;
            state.sessions.insert(
                id,
                SessionEntry {
                    router: Arc::downgrade(&router),
                    filters: HashMap::new(),
                },
            );
            id
        };
        let session = Session {
            broker: self.clone(),
            id,
            last_will: options.last_will.clone(),
            closed: AtomicBool::new(false),
        };
        Client::memory(options, router, session)
    }

    /// The retained message of `topic`, if any.
    pub fn retained(&self, topic: &str) -> Option<Message> {
        self.lock().retained.get(topic).cloned()
    }

    fn lock(&self) -> MutexGuard<'_, BrokerState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn publish(&self, message: Message) {
        let routers: Vec<_> = {
            let mut state = self.lock();
            if message.retain {
                if message.payload.is_empty() {
                    state.retained.remove(&message.topic);
                } else {
                    state
                        .retained
                        .insert(message.topic.clone(), message.clone());
                }
            }
            state
                .sessions
                .values()
                .filter(|session| {
                    session
                        .filters
                        .keys()
                        .any(|filter| topic::matches(filter, &message.topic))
                })
                .filter_map(|session| session.router.upgrade())
                .collect()
        };
        // Like a real broker: the retain flag is only set for messages sent
        // because of a new subscription.
        let message = Message {
            retain: false,
            ..message
        };
        for router in routers {
            router.dispatch(&message);
        }
    }
}

/// A client's connection to a [`MemoryBroker`].
pub(crate) struct Session {
    broker: MemoryBroker,
    id: u64,
    last_will: Option<LastWill>,
    closed: AtomicBool,
}

impl Session {
    fn check_open(&self) -> Result<(), Error> {
        if self.closed.load(Ordering::SeqCst) {
            Err(Error::Closed)
        } else {
            Ok(())
        }
    }

    pub fn publish(&self, message: Message) -> Result<(), Error> {
        self.check_open()?;
        self.broker.publish(message);
        Ok(())
    }

    pub fn subscribe(&self, filter: &str, qos: QoS) -> Result<(), Error> {
        self.check_open()?;
        let (router, retained): (_, Vec<_>) = {
            let mut state = self.broker.lock();
            let state = &mut *state;
            let Some(session) = state.sessions.get_mut(&self.id) else {
                return Err(Error::Closed);
            };
            session.filters.insert(filter.to_owned(), qos);
            let retained = state
                .retained
                .values()
                .filter(|message| topic::matches(filter, &message.topic))
                .cloned()
                .collect();
            (session.router.upgrade(), retained)
        };
        if let Some(router) = router {
            for message in &retained {
                router.dispatch(message);
            }
        }
        Ok(())
    }

    pub fn unsubscribe(&self, filter: &str) {
        if let Some(session) = self.broker.lock().sessions.get_mut(&self.id) {
            session.filters.remove(filter);
        }
    }

    /// Clean disconnect: no last will.
    pub fn disconnect(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            self.broker.lock().sessions.remove(&self.id);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.broker.lock().sessions.remove(&self.id);
        if let Some(will) = self.last_will.take() {
            self.broker.publish(Message {
                topic: will.topic,
                payload: will.payload,
                qos: will.qos,
                retain: will.retain,
            });
        }
    }
}
