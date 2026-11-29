//! Messages, quality of service and the last will.

use bytes::Bytes;

/// Quality of service of a publish or subscription.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum QoS {
    /// At most once (0): fire and forget.
    #[default]
    AtMostOnce,
    /// At least once (1): acknowledged, may be delivered twice.
    AtLeastOnce,
    /// Exactly once (2).
    ExactlyOnce,
}

impl From<QoS> for rumqttc::QoS {
    fn from(qos: QoS) -> Self {
        match qos {
            QoS::AtMostOnce => rumqttc::QoS::AtMostOnce,
            QoS::AtLeastOnce => rumqttc::QoS::AtLeastOnce,
            QoS::ExactlyOnce => rumqttc::QoS::ExactlyOnce,
        }
    }
}

impl From<rumqttc::QoS> for QoS {
    fn from(qos: rumqttc::QoS) -> Self {
        match qos {
            rumqttc::QoS::AtMostOnce => QoS::AtMostOnce,
            rumqttc::QoS::AtLeastOnce => QoS::AtLeastOnce,
            rumqttc::QoS::ExactlyOnce => QoS::ExactlyOnce,
        }
    }
}

/// A received message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// Topic the message was published to.
    pub topic: String,
    /// Payload, possibly empty.
    pub payload: Bytes,
    /// Quality of service it was delivered with.
    pub qos: QoS,
    /// Set when the broker sent a retained message because of a new
    /// subscription, not for messages forwarded live.
    pub retain: bool,
}

/// Message the broker publishes on behalf of the client when the connection
/// is lost without a clean disconnect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastWill {
    /// Topic to publish to.
    pub topic: String,
    /// Payload.
    pub payload: Bytes,
    /// Quality of service.
    pub qos: QoS,
    /// Whether the broker retains it.
    pub retain: bool,
}

impl LastWill {
    /// Creates a last will.
    pub fn new(
        topic: impl Into<String>,
        payload: impl Into<Bytes>,
        qos: QoS,
        retain: bool,
    ) -> Self {
        Self {
            topic: topic.into(),
            payload: payload.into(),
            qos,
            retain,
        }
    }
}
