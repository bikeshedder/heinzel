//! B+G E-Tech DS100 energy meter integration: reads the meter via Modbus
//! RTU and announces it as a heinzel device.

use std::{convert::Infallible, fs, path::PathBuf};

use clap::Parser;
use heinzel_sdk::{
    Device, DeviceBuilder, Running, Sensor, Settings,
    hass::Component,
    vocabulary::unit::{UnitOfEnergy, UnitOfPower},
};
use tokio::{
    signal::unix::{SignalKind, signal},
    time::{MissedTickBehavior, interval},
};
use tokio_modbus::{
    Slave,
    client::{Context, Reader},
};
use tokio_serial::SerialStream;
use tracing::{debug, error, info};
use tracing_subscriber::EnvFilter;

use crate::config::Config;

mod config;

/// Active power, in W.
const POWER: u16 = 0x0420;
/// Total active energy, in 10 Wh.
const ENERGY: u16 = 0x010E;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// The configuration file, see `config.example.toml`.
    config_file: PathBuf,
}

struct Meter {
    /// In Wh.
    energy: Sensor<f64>,
    /// In W.
    power: Sensor<f64>,
}

impl Device for Meter {
    type Command = Infallible;

    fn builder(id: impl Into<String>) -> DeviceBuilder<Self> {
        DeviceBuilder::new(id, |b| Meter {
            energy: b
                .sensor("energy")
                .name("Energy")
                .unit(UnitOfEnergy::WattHour)
                .hass(icon("mdi:heat-pump-outline"))
                .into(),
            power: b
                .sensor("power")
                .name("Power")
                .unit(UnitOfPower::Watt)
                .hass(icon("mdi:home-lightning-bolt-outline"))
                .into(),
        })
        .manufacturer("B+G E-Tech")
        .model("DS100")
    }
}

/// Sets the icon of a sensor.
fn icon(icon: &'static str) -> impl Fn(&mut Component) + Send + Sync + 'static {
    move |component| {
        if let Component::Sensor(sensor) = component {
            sensor.icon = Some(icon.to_owned());
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let args = Args::parse();
    let config: Config = toml::from_str(&fs::read_to_string(&args.config_file)?)?;

    info!(device = config.modbus.device, "opening the serial port");
    let serial = SerialStream::open(&tokio_serial::new(
        &config.modbus.device,
        config.modbus.baud,
    ))?;
    let mut ctx = tokio_modbus::client::rtu::attach_slave(serial, Slave(config.modbus.unit));

    let mut settings = Settings::from(config.mqtt);
    if config.home_assistant {
        settings = settings.home_assistant();
    }
    // A meter has no commands; `_commands` only ends with the device.
    let Running {
        entities: meter,
        commands: _commands,
        handle,
    } = Meter::builder(config.id)
        .name(config.name)
        .start(settings)
        .await?;

    let mut terminate = signal(SignalKind::terminate())?;
    let mut poll = interval(config.modbus.poll_interval);
    poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let result = loop {
        tokio::select! {
            _ = poll.tick() => {
                if let Err(err) = update(&mut ctx, &meter).await {
                    break Err(err);
                }
            }
            _ = tokio::signal::ctrl_c() => break Ok(()),
            _ = terminate.recv() => break Ok(()),
        }
    };
    // Publishes `offline`; the supervisor restarts the integration after an
    // error.
    handle.stop().await;
    if let Err(err) = &result {
        error!(%err, "stopped");
    }
    result
}

/// Reads the meter and publishes its values.
async fn update(ctx: &mut Context, meter: &Meter) -> Result<(), Box<dyn std::error::Error>> {
    let watts = read_u32(ctx, POWER).await?;
    let ten_wh = read_u32(ctx, ENERGY).await?;
    debug!(watts, ten_wh, "read");
    meter.power.publish(f64::from(watts));
    meter.energy.publish(f64::from(ten_wh) * 10.0);
    Ok(())
}

async fn read_u32(ctx: &mut Context, addr: u16) -> Result<u32, Box<dyn std::error::Error>> {
    let words = ctx.read_holding_registers(addr, 2).await??;
    decode_u32(&words).ok_or_else(|| format!("register {addr:#06x}: {words:?}").into())
}

/// Two registers, high word first.
fn decode_u32(words: &[u16]) -> Option<u32> {
    let [high, low] = *words else { return None };
    Some((u32::from(high) << 16) | u32::from(low))
}

#[cfg(test)]
mod tests {
    use heinzel_sdk::mqtt::MemoryBroker;

    use super::*;

    #[test]
    fn decodes_two_registers() {
        assert_eq!(decode_u32(&[0x0001, 0x0002]), Some(0x0001_0002));
        assert_eq!(decode_u32(&[1]), None);
    }

    /// The discovery: unique IDs and classes.
    #[tokio::test]
    async fn announces_the_meter() {
        let broker = MemoryBroker::new();
        let Running { handle, .. } = Meter::builder("energy_meter_heat_pump")
            .name("Heat pump")
            .start(Settings::memory(&broker).home_assistant())
            .await
            .unwrap();
        let payload = broker
            .retained("homeassistant/device/energy_meter_heat_pump/config")
            .expect("discovery")
            .payload;
        let payload: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        for (entity, device_class, state_class, unit) in [
            ("energy", "energy", "total_increasing", "Wh"),
            ("power", "power", "measurement", "W"),
        ] {
            let component = &payload["components"][entity];
            assert_eq!(
                component["unique_id"],
                format!("energy_meter_heat_pump_{entity}").as_str()
            );
            assert_eq!(component["device_class"], device_class);
            assert_eq!(component["state_class"], state_class);
            assert_eq!(component["unit_of_measurement"], unit);
        }
        handle.stop().await;
    }
}
