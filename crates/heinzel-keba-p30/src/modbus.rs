//! Typed access to the holding registers.

use std::marker::PhantomData;

use thiserror::Error;
use tokio_modbus::client::{Context, Reader, Writer};

/// A value stored in one or more registers.
pub trait Type: Sized {
    /// Number of registers.
    const LEN: u16;
    /// Decodes the registers; `None` if the value is not valid.
    fn decode(data: &[u16]) -> Option<Self>;
}

impl Type for u32 {
    const LEN: u16 = 2;
    fn decode(data: &[u16]) -> Option<Self> {
        let [high, low] = *data else { return None };
        Some((u32::from(high) << 16) | u32::from(low))
    }
}

/// A holding register holding a `T`.
#[derive(Debug)]
pub struct Register<T> {
    pub name: &'static str,
    pub addr: u16,
    t: PhantomData<T>,
}

impl<T> Clone for Register<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Register<T> {}

impl<T> Register<T> {
    pub const fn new(name: &'static str, addr: u16) -> Self {
        Self {
            name,
            addr,
            t: PhantomData,
        }
    }
}

#[derive(Debug, Error)]
pub enum ModbusError {
    #[error("Modbus error")]
    Error(#[from] tokio_modbus::Error),
    #[error("Modbus exception")]
    Exception(#[from] tokio_modbus::ExceptionCode),
    #[error("invalid value {data:?} in register {name} ({addr})")]
    InvalidValue {
        name: &'static str,
        addr: u16,
        data: Vec<u16>,
    },
}

pub async fn read<T: Type>(ctx: &mut Context, reg: Register<T>) -> Result<T, ModbusError> {
    let data = ctx.read_holding_registers(reg.addr, T::LEN).await??;
    T::decode(&data).ok_or(ModbusError::InvalidValue {
        name: reg.name,
        addr: reg.addr,
        data,
    })
}

/// Writes a register of the writable range (one register each).
pub async fn write(ctx: &mut Context, reg: Register<u16>, value: u16) -> Result<(), ModbusError> {
    ctx.write_single_register(reg.addr, value).await??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_u32_big_endian_words() {
        assert_eq!(u32::decode(&[0x0001, 0x0002]), Some(0x0001_0002));
        assert_eq!(u32::decode(&[1]), None);
    }
}
