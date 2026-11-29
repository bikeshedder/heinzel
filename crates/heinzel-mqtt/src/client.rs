//! The client handle, subscriptions and connection events.

use std::{fmt, marker::PhantomData, sync::Arc, time::Duration};

use bytes::Bytes;
use tokio::sync::{broadcast, watch};
use tracing::{debug, warn};

use crate::{
    Error, Message, Options, QoS,
    codec::{Codec, CodecError},
    connection::{self, Control},
    memory::Session,
    router::{Queue, Router},
    topic,
};

/// How long [`Client::disconnect`] waits for the broker before closing the
/// connection anyway.
const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// State of the connection to the broker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    /// Not connected yet.
    Connecting,
    /// Connected.
    Connected,
    /// The connection was lost; reconnecting.
    Disconnected,
    /// Closed by [`Client::disconnect`]; the client is unusable.
    Closed,
}

/// Change of the connection state, from [`Client::events`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionEvent {
    /// Connected or reconnected. Subscriptions are being restored; retained
    /// messages on the client's own topics may be gone if the broker lost
    /// them, so republish what other clients rely on.
    Connected {
        /// Whether the broker resumed an existing session (always `false`,
        /// the client uses clean sessions).
        session_present: bool,
    },
    /// The connection was lost; the client reconnects on its own.
    Disconnected {
        /// Why the connection was lost.
        reason: String,
    },
    /// Closed by [`Client::disconnect`]; no more events follow.
    Closed,
}

/// Handle to an MQTT connection. Cheap to clone; all clones share the
/// connection.
///
/// The connection is supervised: it reconnects with exponential backoff and
/// restores all subscriptions after every reconnect. When the last handle
/// (including [`Subscription`]s) is dropped, the connection is closed without
/// a clean disconnect, so the broker publishes the last will. Call
/// [`disconnect`](Client::disconnect) for a clean shutdown.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

struct Inner {
    client_id: String,
    backend: Backend,
    router: Arc<Router>,
    state: watch::Receiver<ConnectionState>,
    events: broadcast::Sender<ConnectionEvent>,
}

enum Backend {
    Mqtt {
        client: rumqttc::AsyncClient,
        control: Control,
    },
    Memory {
        session: Session,
        state: watch::Sender<ConnectionState>,
    },
}

impl Client {
    /// Connects to the broker in the background and returns immediately.
    ///
    /// Requests made before the connection is up are queued (see
    /// [`Options::request_capacity`]). Use [`wait_connected`](Self::wait_connected)
    /// to wait for it.
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime.
    pub fn connect(options: &Options) -> Self {
        let router = Arc::new(Router::new(options.queue_capacity));
        let (state_tx, state) = watch::channel(ConnectionState::Connecting);
        let (events, _) = broadcast::channel(16);
        let (client, control) =
            connection::spawn(options, router.clone(), state_tx, events.clone());
        Self {
            inner: Arc::new(Inner {
                client_id: options.client_id.clone(),
                backend: Backend::Mqtt { client, control },
                router,
                state,
                events,
            }),
        }
    }

    pub(crate) fn memory(options: &Options, router: Arc<Router>, session: Session) -> Self {
        let (state_tx, state) = watch::channel(ConnectionState::Connected);
        let (events, _) = broadcast::channel(16);
        Self {
            inner: Arc::new(Inner {
                client_id: options.client_id.clone(),
                backend: Backend::Memory {
                    session,
                    state: state_tx,
                },
                router,
                state,
                events,
            }),
        }
    }

    /// The client ID.
    pub fn client_id(&self) -> &str {
        &self.inner.client_id
    }

    /// The current connection state.
    pub fn state(&self) -> ConnectionState {
        *self.inner.state.borrow()
    }

    /// Waits until the client is connected. Fails if it is closed.
    pub async fn wait_connected(&self) -> Result<(), Error> {
        let mut state = self.inner.state.clone();
        let reached = state
            .wait_for(|s| matches!(s, ConnectionState::Connected | ConnectionState::Closed))
            .await
            .map(|s| *s);
        match reached {
            Ok(ConnectionState::Connected) => Ok(()),
            _ => Err(Error::Closed),
        }
    }

    /// Connection events from now on.
    pub fn events(&self) -> Events {
        Events {
            receiver: self.inner.events.subscribe(),
        }
    }

    /// Publishes `payload` to `topic`. Waits while the outgoing queue is
    /// full, e.g. during a long disconnect.
    pub async fn publish(
        &self,
        topic: impl Into<String>,
        payload: impl Into<Bytes>,
        qos: QoS,
        retain: bool,
    ) -> Result<(), Error> {
        let topic = topic.into();
        topic::validate_topic(&topic)?;
        let payload = payload.into();
        match &self.inner.backend {
            Backend::Mqtt { client, .. } => client
                .publish_bytes(topic, qos.into(), retain, payload)
                .await
                .map_err(|_| Error::Closed),
            Backend::Memory { session, .. } => session.publish(Message {
                topic,
                payload,
                qos,
                retain,
            }),
        }
    }

    /// Like [`publish`](Self::publish), but fails with [`Error::QueueFull`]
    /// instead of waiting.
    pub fn try_publish(
        &self,
        topic: impl Into<String>,
        payload: impl Into<Bytes>,
        qos: QoS,
        retain: bool,
    ) -> Result<(), Error> {
        let topic = topic.into();
        topic::validate_topic(&topic)?;
        let payload = payload.into();
        match &self.inner.backend {
            Backend::Mqtt { client, .. } => client
                .try_publish(topic, qos.into(), retain, payload.to_vec())
                .map_err(|_| match self.state() {
                    ConnectionState::Closed => Error::Closed,
                    _ => Error::QueueFull,
                }),
            Backend::Memory { session, .. } => session.publish(Message {
                topic,
                payload,
                qos,
                retain,
            }),
        }
    }

    /// Encodes `value` with the codec `C` and publishes it.
    pub async fn publish_value<C: Codec>(
        &self,
        topic: impl Into<String>,
        value: &C::Value,
        qos: QoS,
        retain: bool,
    ) -> Result<(), Error> {
        let payload = C::encode(value).map_err(Error::Encode)?;
        self.publish(topic, payload, qos, retain).await
    }

    /// Subscribes to `filter`.
    ///
    /// Subscriptions to the same filter share one MQTT subscription, which
    /// is subscribed with the highest QoS asked for. Every call sends a
    /// SUBSCRIBE, so the new subscription receives the retained messages; as
    /// a side effect, existing subscriptions to the same filter receive them
    /// again.
    pub async fn subscribe(
        &self,
        filter: impl Into<String>,
        qos: QoS,
    ) -> Result<Subscription, Error> {
        let filter = filter.into();
        topic::validate_filter(&filter)?;
        let added = self.inner.router.add(&filter, qos).ok_or(Error::Closed)?;
        // Dropping it on error removes the router entry again.
        let subscription = Subscription {
            inner: self.inner.clone(),
            filter,
            id: added.id,
            queue: added.queue,
        };
        match &self.inner.backend {
            Backend::Mqtt { client, .. } => client
                .subscribe(subscription.filter.clone(), added.qos.into())
                .await
                .map_err(|_| Error::Closed)?,
            Backend::Memory { session, .. } => {
                session.subscribe(&subscription.filter, added.qos)?
            }
        }
        Ok(subscription)
    }

    /// Subscribes to `filter` and decodes the payloads with the codec `C`.
    pub async fn subscribe_value<C: Codec>(
        &self,
        filter: impl Into<String>,
        qos: QoS,
    ) -> Result<TypedSubscription<C>, Error> {
        Ok(self.subscribe(filter, qos).await?.decode())
    }

    /// Reads the retained message of `topic`: subscribes, waits up to
    /// `timeout` for the first message and unsubscribes. `None` if nothing
    /// arrived in time, i.e. there is no retained message (or the client is
    /// not connected).
    pub async fn get(&self, topic: &str, timeout: Duration) -> Result<Option<Message>, Error> {
        topic::validate_topic(topic)?;
        let mut subscription = self.subscribe(topic, QoS::AtLeastOnce).await?;
        match tokio::time::timeout(timeout, subscription.recv()).await {
            Ok(Some(message)) => Ok(Some(message)),
            Ok(None) => Err(Error::Closed),
            Err(_) => Ok(None),
        }
    }

    /// Like [`get`](Self::get), decoding the payload with the codec `C`.
    pub async fn get_value<C: Codec>(
        &self,
        topic: &str,
        timeout: Duration,
    ) -> Result<Option<C::Value>, Error> {
        let Some(message) = self.get(topic, timeout).await? else {
            return Ok(None);
        };
        C::decode(&message.payload)
            .map(Some)
            .map_err(|source| Error::Decode {
                topic: message.topic,
                source,
            })
    }

    /// Disconnects cleanly (the broker does not publish the last will) and
    /// ends all subscriptions. Gives up waiting for the broker after five
    /// seconds.
    pub async fn disconnect(&self) {
        match &self.inner.backend {
            Backend::Mqtt { client, control } => {
                control.start_disconnect();
                if self.state() != ConnectionState::Connected || client.disconnect().await.is_err()
                {
                    control.close();
                }
                let mut state = self.inner.state.clone();
                let confirmed = tokio::time::timeout(
                    DISCONNECT_TIMEOUT,
                    state.wait_for(|s| *s == ConnectionState::Closed),
                )
                .await
                .is_ok();
                if !confirmed {
                    warn!(client_id = %self.inner.client_id, "broker did not confirm the disconnect");
                    control.close();
                    let _ = state.wait_for(|s| *s == ConnectionState::Closed).await;
                }
            }
            Backend::Memory { session, state } => {
                session.disconnect();
                self.inner.router.close();
                state.send_replace(ConnectionState::Closed);
                let _ = self.inner.events.send(ConnectionEvent::Closed);
            }
        }
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("client_id", &self.inner.client_id)
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

/// Messages matching a topic filter, from [`Client::subscribe`].
///
/// Buffers up to [`Options::queue_capacity`] messages and drops the oldest
/// when full. Dropping it unsubscribes once no other subscription uses the
/// same filter.
pub struct Subscription {
    inner: Arc<Inner>,
    filter: String,
    id: u64,
    queue: Arc<Queue>,
}

impl Subscription {
    /// The topic filter.
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// The next message; `None` once the client is closed.
    pub async fn recv(&mut self) -> Option<Message> {
        self.queue.recv().await
    }

    /// The next message if one is buffered.
    pub fn try_recv(&mut self) -> Option<Message> {
        self.queue.try_recv()
    }

    /// Decodes the payloads with the codec `C`.
    pub fn decode<C: Codec>(self) -> TypedSubscription<C> {
        TypedSubscription {
            subscription: self,
            codec: PhantomData,
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let inner = &self.inner;
        // Runs under the router lock, so a concurrent subscribe to the same
        // filter is queued after this unsubscribe.
        inner
            .router
            .remove(&self.filter, self.id, || match &inner.backend {
                Backend::Mqtt { client, .. } => {
                    if client.try_unsubscribe(self.filter.clone()).is_err() {
                        debug!(filter = %self.filter, "cannot queue unsubscribe");
                    }
                }
                Backend::Memory { session, .. } => session.unsubscribe(&self.filter),
            });
    }
}

impl fmt::Debug for Subscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Subscription")
            .field("filter", &self.filter)
            .finish_non_exhaustive()
    }
}

/// A [`Subscription`] that decodes payloads with the codec `C`.
pub struct TypedSubscription<C> {
    subscription: Subscription,
    codec: PhantomData<fn() -> C>,
}

/// A decoded message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received<T> {
    /// Topic the message was published to.
    pub topic: String,
    /// The decoded payload.
    pub value: T,
    /// Whether it is a retained message sent because of the subscription.
    pub retain: bool,
}

/// A payload the codec rejected.
#[derive(Debug, thiserror::Error)]
#[error("cannot decode payload on {}: {error}", message.topic)]
pub struct DecodeError {
    /// The message.
    pub message: Message,
    /// Why it was rejected.
    #[source]
    pub error: CodecError,
}

impl<C: Codec> TypedSubscription<C> {
    /// The topic filter.
    pub fn filter(&self) -> &str {
        self.subscription.filter()
    }

    /// The next message that decodes; logs and skips the others. `None` once
    /// the client is closed.
    pub async fn recv(&mut self) -> Option<Received<C::Value>> {
        loop {
            match self.recv_result().await? {
                Ok(received) => return Some(received),
                Err(err) => warn!(%err, "skipping message"),
            }
        }
    }

    /// The next message, with the decode error if it does not decode.
    pub async fn recv_result(&mut self) -> Option<Result<Received<C::Value>, DecodeError>> {
        let message = self.subscription.recv().await?;
        Some(match C::decode(&message.payload) {
            Ok(value) => Ok(Received {
                topic: message.topic,
                value,
                retain: message.retain,
            }),
            Err(error) => Err(DecodeError { message, error }),
        })
    }

    /// The undecoded subscription.
    pub fn into_inner(self) -> Subscription {
        self.subscription
    }
}

impl<C> fmt::Debug for TypedSubscription<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypedSubscription")
            .field("filter", &self.subscription.filter)
            .finish_non_exhaustive()
    }
}

/// Connection events, from [`Client::events`].
#[derive(Debug)]
pub struct Events {
    receiver: broadcast::Receiver<ConnectionEvent>,
}

impl Events {
    /// The next event; `None` once the client is gone.
    pub async fn recv(&mut self) -> Option<ConnectionEvent> {
        loop {
            match self.receiver.recv().await {
                Ok(event) => return Some(event),
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    warn!(skipped, "connection events lagged");
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}
