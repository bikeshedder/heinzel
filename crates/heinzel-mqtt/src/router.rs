//! Routes incoming messages to subscriptions.
//!
//! Subscriptions to the same filter share one MQTT subscription; the router
//! counts them so the last one to go away unsubscribes. Every subscription
//! has its own bounded queue that drops the oldest message when full, so a
//! slow subscriber never blocks the connection.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
};

use tokio::sync::Notify;
use tracing::warn;

use crate::{Message, QoS, topic};

pub(crate) struct Router {
    state: Mutex<RouterState>,
    capacity: usize,
}

#[derive(Default)]
struct RouterState {
    next_id: u64,
    filters: HashMap<String, Filter>,
    closed: bool,
}

struct Filter {
    qos: QoS,
    queues: Vec<(u64, Arc<Queue>)>,
}

/// A new entry in the router.
pub(crate) struct Added {
    pub id: u64,
    pub queue: Arc<Queue>,
    /// QoS to subscribe the filter with: the highest of all its subscriptions.
    pub qos: QoS,
}

impl Router {
    pub fn new(capacity: usize) -> Self {
        Self {
            state: Mutex::default(),
            capacity: capacity.max(1),
        }
    }

    fn lock(&self) -> MutexGuard<'_, RouterState> {
        // The state stays consistent even if a holder panicked.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds a subscription; `None` if the router is closed.
    pub fn add(&self, filter: &str, qos: QoS) -> Option<Added> {
        let mut state = self.lock();
        if state.closed {
            return None;
        }
        let id = state.next_id;
        state.next_id += 1;
        let queue = Arc::new(Queue::new(filter, self.capacity));
        let entry = state.filters.entry(filter.to_owned()).or_insert(Filter {
            qos,
            queues: Vec::new(),
        });
        entry.qos = entry.qos.max(qos);
        entry.queues.push((id, queue.clone()));
        Some(Added {
            id,
            queue,
            qos: entry.qos,
        })
    }

    /// Removes a subscription. If it was the last one for its filter, calls
    /// `unsubscribe` while still holding the lock, so that a concurrent
    /// [`add`](Self::add) for the same filter subscribes after it.
    pub fn remove(&self, filter: &str, id: u64, unsubscribe: impl FnOnce()) {
        let mut state = self.lock();
        let Some(entry) = state.filters.get_mut(filter) else {
            return;
        };
        entry.queues.retain(|(queue_id, _)| *queue_id != id);
        if entry.queues.is_empty() {
            state.filters.remove(filter);
            unsubscribe();
        }
    }

    /// Hands `message` to every subscription whose filter matches.
    pub fn dispatch(&self, message: &Message) {
        let state = self.lock();
        for (filter, entry) in &state.filters {
            if topic::matches(filter, &message.topic) {
                for (_, queue) in &entry.queues {
                    queue.push(message.clone());
                }
            }
        }
    }

    /// All filters with the QoS to subscribe them with.
    pub fn filters(&self) -> Vec<(String, QoS)> {
        let state = self.lock();
        state
            .filters
            .iter()
            .map(|(filter, entry)| (filter.clone(), entry.qos))
            .collect()
    }

    /// Ends all subscriptions; `add` fails from now on.
    pub fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        for entry in state.filters.values() {
            for (_, queue) in &entry.queues {
                queue.close();
            }
        }
    }
}

/// Bounded single-consumer queue that drops the oldest message when full.
pub(crate) struct Queue {
    filter: String,
    capacity: usize,
    state: Mutex<QueueState>,
    notify: Notify,
}

#[derive(Default)]
struct QueueState {
    messages: VecDeque<Message>,
    closed: bool,
}

impl Queue {
    fn new(filter: &str, capacity: usize) -> Self {
        Self {
            filter: filter.to_owned(),
            capacity,
            state: Mutex::default(),
            notify: Notify::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn push(&self, message: Message) {
        {
            let mut state = self.lock();
            if state.closed {
                return;
            }
            if state.messages.len() >= self.capacity
                && let Some(dropped) = state.messages.pop_front()
            {
                warn!(
                    filter = %self.filter,
                    topic = %dropped.topic,
                    "subscription queue full, dropping the oldest message"
                );
            }
            state.messages.push_back(message);
        }
        // Stores a permit if the consumer is not waiting yet, so no wakeup
        // is lost.
        self.notify.notify_one();
    }

    fn close(&self) {
        self.lock().closed = true;
        self.notify.notify_one();
    }

    /// Next message; `None` once the queue is closed and empty.
    pub async fn recv(&self) -> Option<Message> {
        loop {
            {
                let mut state = self.lock();
                if let Some(message) = state.messages.pop_front() {
                    return Some(message);
                }
                if state.closed {
                    return None;
                }
            }
            self.notify.notified().await;
        }
    }

    /// Next message without waiting.
    pub fn try_recv(&self) -> Option<Message> {
        self.lock().messages.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;

    use super::*;

    fn message(topic: &str, payload: &'static str) -> Message {
        Message {
            topic: topic.into(),
            payload: Bytes::from_static(payload.as_bytes()),
            qos: QoS::AtMostOnce,
            retain: false,
        }
    }

    #[test]
    fn reference_counting() {
        let router = Router::new(8);
        let a = router.add("a/#", QoS::AtMostOnce).unwrap();
        let b = router.add("a/#", QoS::AtLeastOnce).unwrap();
        assert_eq!(b.qos, QoS::AtLeastOnce);
        assert_eq!(router.filters(), vec![("a/#".into(), QoS::AtLeastOnce)]);
        let mut unsubscribed = false;
        router.remove("a/#", a.id, || unsubscribed = true);
        assert!(!unsubscribed);
        router.remove("a/#", b.id, || unsubscribed = true);
        assert!(unsubscribed);
        assert!(router.filters().is_empty());
    }

    #[test]
    fn dispatch_to_matching_filters() {
        let router = Router::new(8);
        let all = router.add("#", QoS::AtMostOnce).unwrap();
        let a = router.add("a/+", QoS::AtMostOnce).unwrap();
        let b = router.add("b", QoS::AtMostOnce).unwrap();
        router.dispatch(&message("a/x", "1"));
        assert_eq!(all.queue.try_recv().unwrap().payload, "1");
        assert_eq!(a.queue.try_recv().unwrap().payload, "1");
        assert!(b.queue.try_recv().is_none());
    }

    #[test]
    fn full_queue_drops_oldest() {
        let router = Router::new(2);
        let sub = router.add("t", QoS::AtMostOnce).unwrap();
        for payload in ["1", "2", "3"] {
            router.dispatch(&message("t", payload));
        }
        assert_eq!(sub.queue.try_recv().unwrap().payload, "2");
        assert_eq!(sub.queue.try_recv().unwrap().payload, "3");
        assert!(sub.queue.try_recv().is_none());
    }

    #[tokio::test]
    async fn close_ends_subscriptions() {
        let router = Router::new(8);
        let sub = router.add("t", QoS::AtMostOnce).unwrap();
        router.dispatch(&message("t", "1"));
        router.close();
        assert_eq!(sub.queue.recv().await.unwrap().payload, "1");
        assert!(sub.queue.recv().await.is_none());
        assert!(router.add("t", QoS::AtMostOnce).is_none());
    }

    #[tokio::test]
    async fn recv_waits_for_push() {
        let router = Arc::new(Router::new(8));
        let sub = router.add("t", QoS::AtMostOnce).unwrap();
        let sender = router.clone();
        tokio::spawn(async move {
            tokio::task::yield_now().await;
            sender.dispatch(&message("t", "late"));
        });
        assert_eq!(sub.queue.recv().await.unwrap().payload, "late");
    }
}
