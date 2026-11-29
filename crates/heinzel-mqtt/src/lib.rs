#![doc = include_str!("../README.md")]
#![warn(missing_docs)]

mod client;
pub mod codec;
mod connection;
mod error;
mod memory;
mod message;
mod options;
mod router;
pub mod topic;

pub use client::{
    Client, ConnectionEvent, ConnectionState, DecodeError, Events, Received, Subscription,
    TypedSubscription,
};
pub use codec::{Codec, CodecError, Json, Plain, Raw};
pub use error::Error;
pub use memory::MemoryBroker;
pub use message::{LastWill, Message, QoS};
pub use options::Options;

/// Re-exported for payloads and [`Raw`].
pub use bytes::Bytes;
