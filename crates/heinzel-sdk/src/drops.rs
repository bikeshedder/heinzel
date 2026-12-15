//! Values that couldn't be published: one log line per outage instead of
//! one per value.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use heinzel_mqtt::{Client, ConnectionState};
use tracing::{debug, info, warn};

use crate::id::Id;

/// Counts the values a device tree couldn't hand to the MQTT client. The
/// first drop after a success logs a warning, every drop is counted, and the
/// next success while connected logs how many were dropped: while
/// disconnected, the client queues a few values, which doesn't end the outage.
#[derive(Debug)]
pub(crate) struct DropLog {
    device: Id,
    client: Client,
    dropping: AtomicBool,
    dropped: AtomicU64,
}

impl DropLog {
    pub fn new(device: Id, client: Client) -> Self {
        Self {
            device,
            client,
            dropping: AtomicBool::new(false),
            dropped: AtomicU64::new(0),
        }
    }

    /// A value to `topic` was dropped because of `err`.
    pub fn dropped(&self, topic: &str, err: &dyn std::fmt::Display) {
        if self.record_drop() {
            warn!(
                device = %self.device,
                "cannot publish to the MQTT broker, dropping values until it works again: {err}"
            );
        }
        debug!(topic, %err, "value dropped");
    }

    /// A value was handed to the client.
    pub fn sent(&self) {
        if !self.dropping.load(Ordering::Acquire)
            || self.client.state() != ConnectionState::Connected
        {
            return;
        }
        if let Some(dropped) = self.record_success() {
            info!(device = %self.device, "publishing resumed, {dropped} values were dropped");
        }
    }

    /// Counts a drop; whether it is the first since the last success.
    fn record_drop(&self) -> bool {
        self.dropped.fetch_add(1, Ordering::Relaxed);
        !self.dropping.swap(true, Ordering::AcqRel)
    }

    /// Ends an outage: how many values were dropped, `None` if none.
    fn record_success(&self) -> Option<u64> {
        // Cheap in the common case: nothing was dropped.
        if !self.dropping.load(Ordering::Acquire) || !self.dropping.swap(false, Ordering::AcqRel) {
            return None;
        }
        Some(self.dropped.swap(0, Ordering::AcqRel))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_line_per_outage() {
        let client =
            heinzel_mqtt::MemoryBroker::new().connect(&heinzel_mqtt::Options::new("dev", ""));
        let log = DropLog::new(Id::new("dev").unwrap(), client);
        assert_eq!(log.record_success(), None, "nothing dropped yet");
        assert!(log.record_drop(), "the first drop is logged");
        assert!(!log.record_drop(), "the second isn't");
        assert_eq!(log.record_success(), Some(2));
        assert_eq!(log.record_success(), None, "logged once");
        assert!(log.record_drop(), "a new outage");
        assert_eq!(log.record_success(), Some(1));
    }
}
