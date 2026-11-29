//! Payload codecs.
//!
//! A [`Codec`] turns a value into a payload and back. [`Plain`] uses
//! `Display`/`FromStr` (`21.5`, `true`, `Active`), [`Json`] uses serde and
//! [`Raw`] passes the bytes through.

use std::{fmt::Display, marker::PhantomData, str::FromStr};

use bytes::Bytes;
use serde::{Serialize, de::DeserializeOwned};

/// Encodes values into payloads and decodes payloads into values.
pub trait Codec {
    /// The value type.
    type Value;

    /// Encodes `value` into a payload.
    fn encode(value: &Self::Value) -> Result<Bytes, CodecError>;

    /// Decodes `payload` into a value.
    fn decode(payload: &Bytes) -> Result<Self::Value, CodecError>;
}

/// Error from encoding or decoding a payload.
#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    /// The payload is not valid UTF-8.
    #[error("payload is not valid UTF-8: {0}")]
    Utf8(#[from] std::str::Utf8Error),
    /// `FromStr` rejected the payload.
    #[error("cannot parse payload {payload:?}: {message}")]
    Parse {
        /// The payload as text.
        payload: String,
        /// The error message of `FromStr`.
        message: String,
    },
    /// serde_json rejected the value or payload.
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// Plain text: `Display` to encode, `FromStr` to decode.
pub struct Plain<T>(PhantomData<fn() -> T>);

impl<T> Codec for Plain<T>
where
    T: Display + FromStr,
    T::Err: Display,
{
    type Value = T;

    fn encode(value: &T) -> Result<Bytes, CodecError> {
        Ok(Bytes::from(value.to_string()))
    }

    fn decode(payload: &Bytes) -> Result<T, CodecError> {
        let text = std::str::from_utf8(payload)?;
        text.parse().map_err(|err: T::Err| CodecError::Parse {
            payload: text.to_owned(),
            message: err.to_string(),
        })
    }
}

/// JSON via serde.
pub struct Json<T>(PhantomData<fn() -> T>);

impl<T> Codec for Json<T>
where
    T: Serialize + DeserializeOwned,
{
    type Value = T;

    fn encode(value: &T) -> Result<Bytes, CodecError> {
        Ok(Bytes::from(serde_json::to_vec(value)?))
    }

    fn decode(payload: &Bytes) -> Result<T, CodecError> {
        Ok(serde_json::from_slice(payload)?)
    }
}

/// The payload bytes, unchanged.
pub struct Raw;

impl Codec for Raw {
    type Value = Bytes;

    fn encode(value: &Bytes) -> Result<Bytes, CodecError> {
        Ok(value.clone())
    }

    fn decode(payload: &Bytes) -> Result<Bytes, CodecError> {
        Ok(payload.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain() {
        assert_eq!(Plain::<f64>::encode(&21.5).unwrap(), "21.5");
        assert_eq!(Plain::<bool>::encode(&true).unwrap(), "true");
        assert_eq!(Plain::<u16>::decode(&Bytes::from("6000")).unwrap(), 6000);
        assert!(matches!(
            Plain::<u16>::decode(&Bytes::from("x")),
            Err(CodecError::Parse { .. })
        ));
        assert!(matches!(
            Plain::<String>::decode(&Bytes::from_static(&[0xff])),
            Err(CodecError::Utf8(_))
        ));
    }

    #[test]
    fn json() {
        let payload = Json::<Vec<u8>>::encode(&vec![1, 2]).unwrap();
        assert_eq!(payload, "[1,2]");
        assert_eq!(Json::<Vec<u8>>::decode(&payload).unwrap(), vec![1, 2]);
        assert!(Json::<u8>::decode(&Bytes::from("\"a\"")).is_err());
    }

    #[test]
    fn raw() {
        let payload = Bytes::from_static(&[0, 255]);
        assert_eq!(
            Raw::decode(&Raw::encode(&payload).unwrap()).unwrap(),
            payload
        );
    }
}
