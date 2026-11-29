//! The supervised rumqttc event loop.
//!
//! Never stops on errors: reconnects with exponential backoff, restores the
//! subscriptions after every ConnAck and reports state changes. Stops only on
//! a clean disconnect or when every [`Client`](crate::Client) handle is gone.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use rumqttc::{AsyncClient, Event, EventLoop, Outgoing, Packet, SubscribeFilter};
use tokio::{
    sync::{broadcast, watch},
    time::Instant,
};
use tracing::{info, warn};

use crate::{ConnectionEvent, ConnectionState, Message, Options, router::Router};

/// Lower bound of the reconnect delay, so a zero delay can't spin.
const MIN_DELAY: Duration = Duration::from_millis(10);

/// How long to wait for the broker to close the connection after DISCONNECT.
const LINGER: Duration = Duration::from_secs(1);

/// Held by the client to stop the event loop. Dropping it stops the loop
/// without a clean disconnect.
pub(crate) struct Control {
    disconnecting: Arc<AtomicBool>,
    close: watch::Sender<()>,
}

impl Control {
    /// Marks the disconnect as intended, so errors no longer reconnect.
    pub fn start_disconnect(&self) {
        self.disconnecting.store(true, Ordering::SeqCst);
    }

    /// Stops the event loop now.
    pub fn close(&self) {
        self.close.send_replace(());
    }
}

pub(crate) fn spawn(
    options: &Options,
    router: Arc<Router>,
    state: watch::Sender<ConnectionState>,
    events: broadcast::Sender<ConnectionEvent>,
) -> (AsyncClient, Control) {
    let (client, eventloop) =
        AsyncClient::new(options.to_rumqttc(), options.request_capacity.max(1));
    let disconnecting = Arc::new(AtomicBool::new(false));
    let (close, closed) = watch::channel(());
    let reconnect_min = options.reconnect_min.max(MIN_DELAY);
    let driver = Driver {
        client_id: options.client_id.clone(),
        eventloop,
        client: client.clone(),
        router,
        state,
        events,
        disconnecting: disconnecting.clone(),
        closed,
        reconnect_min,
        reconnect_max: options.reconnect_max.max(reconnect_min),
    };
    tokio::spawn(driver.run());
    (
        client,
        Control {
            disconnecting,
            close,
        },
    )
}

struct Driver {
    client_id: String,
    eventloop: EventLoop,
    client: AsyncClient,
    router: Arc<Router>,
    state: watch::Sender<ConnectionState>,
    events: broadcast::Sender<ConnectionEvent>,
    disconnecting: Arc<AtomicBool>,
    closed: watch::Receiver<()>,
    reconnect_min: Duration,
    reconnect_max: Duration,
}

impl Driver {
    async fn run(mut self) {
        let mut delay = self.reconnect_min;
        let mut connected = false;
        // Set once the DISCONNECT is sent: until then, keep reading so the
        // socket is not closed with unread data. Linux then resets the
        // connection, the broker may drop the DISCONNECT and publish the
        // last will.
        let mut linger: Option<Instant> = None;
        loop {
            let event = tokio::select! {
                // `close` was called or the client is gone.
                _ = self.closed.changed() => break,
                _ = sleep_until_some(linger) => break,
                event = self.eventloop.poll() => event,
            };
            match event {
                Ok(Event::Incoming(Packet::ConnAck(ack))) => {
                    info!(client_id = %self.client_id, "connected to the MQTT broker");
                    connected = true;
                    delay = self.reconnect_min;
                    self.resubscribe();
                    self.state.send_replace(ConnectionState::Connected);
                    let _ = self.events.send(ConnectionEvent::Connected {
                        session_present: ack.session_present,
                    });
                }
                Ok(Event::Incoming(Packet::Publish(publish))) => {
                    self.router.dispatch(&Message {
                        topic: publish.topic,
                        payload: publish.payload,
                        qos: publish.qos.into(),
                        retain: publish.retain,
                    });
                }
                Ok(Event::Outgoing(Outgoing::Disconnect)) if self.is_disconnecting() => {
                    // The broker closes the connection; wait for that.
                    linger = Some(Instant::now() + LINGER);
                }
                Ok(_) => {}
                Err(err) => {
                    if self.is_disconnecting() {
                        break;
                    }
                    if connected {
                        connected = false;
                        warn!(client_id = %self.client_id, %err, "lost the connection to the MQTT broker");
                        self.state.send_replace(ConnectionState::Disconnected);
                        let _ = self.events.send(ConnectionEvent::Disconnected {
                            reason: err.to_string(),
                        });
                    } else {
                        warn!(client_id = %self.client_id, %err, ?delay, "cannot connect to the MQTT broker, retrying");
                    }
                    tokio::select! {
                        _ = self.closed.changed() => break,
                        _ = tokio::time::sleep(delay) => {}
                    }
                    delay = (delay * 2).min(self.reconnect_max);
                }
            }
        }
        self.router.close();
        self.state.send_replace(ConnectionState::Closed);
        let _ = self.events.send(ConnectionEvent::Closed);
    }

    fn is_disconnecting(&self) -> bool {
        self.disconnecting.load(Ordering::SeqCst)
    }

    /// Subscribes all filters again; the broker forgot them with the old
    /// session. Runs in its own task because the request channel is only
    /// drained while this loop polls.
    fn resubscribe(&self) {
        let filters: Vec<_> = self
            .router
            .filters()
            .into_iter()
            .map(|(filter, qos)| SubscribeFilter::new(filter, qos.into()))
            .collect();
        if filters.is_empty() {
            return;
        }
        let client = self.client.clone();
        tokio::spawn(async move {
            if client.subscribe_many(filters).await.is_err() {
                warn!("cannot restore subscriptions, the connection is closed");
            }
        });
    }
}

/// Sleeps until `deadline`, or forever if there is none.
async fn sleep_until_some(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}
