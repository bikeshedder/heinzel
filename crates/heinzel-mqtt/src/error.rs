use crate::codec::CodecError;

/// Errors returned by the [`Client`](crate::Client).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The topic name is empty, too long or contains wildcards.
    #[error("invalid topic name {0:?}")]
    InvalidTopic(String),
    /// The topic filter is empty, too long or misuses wildcards.
    #[error("invalid topic filter {0:?}")]
    InvalidFilter(String),
    /// The client was disconnected with [`Client::disconnect`](crate::Client::disconnect).
    #[error("client is closed")]
    Closed,
    /// The outgoing queue is full (only from `try_` methods).
    #[error("outgoing queue is full")]
    QueueFull,
    /// The value could not be encoded.
    #[error("cannot encode payload: {0}")]
    Encode(#[source] CodecError),
    /// A payload read with [`Client::get_value`](crate::Client::get_value)
    /// could not be decoded.
    #[error("cannot decode payload on {topic}: {source}")]
    Decode {
        /// Topic of the message.
        topic: String,
        /// Why it was rejected.
        source: CodecError,
    },
}
