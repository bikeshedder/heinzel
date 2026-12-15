//! SunSpec inverter integration: reads the inverter model (103) via Modbus
//! TCP and announces the inverter as a heinzel device.

use std::{convert::Infallible, fs, path::PathBuf};

use clap::Parser;
use heinzel_sdk::{
    Device, DeviceBuilder, Running, Sensor, Settings,
    hass::Component,
    vocabulary::unit::{UnitOfEnergy, UnitOfPower},
};
use sunspec::{
    client::AsyncClient,
    models::{model1::Model1, model103::Model103},
};
use tokio::{
    signal::unix::{SignalKind, signal},
    time::{MissedTickBehavior, interval},
};
use tokio_modbus::{Slave, client::tcp::connect_slave};
use tracing::{debug, error, info};
use tracing_subscriber::EnvFilter;

use crate::config::Config;

mod config;

/// The value of a SunSpec point that isn't implemented (`0x8000`), also for
/// scale factors.
const NOT_IMPLEMENTED: i16 = i16::MIN;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// The configuration file, see `config.example.toml`.
    config_file: PathBuf,
}

struct Inverter {
    /// Lifetime energy production, in Wh.
    energy: Sensor<f64>,
    /// AC power, in W.
    power: Sensor<f64>,
}

impl Device for Inverter {
    type Command = Infallible;

    fn builder(id: impl Into<String>) -> DeviceBuilder<Self> {
        DeviceBuilder::new(id, |b| Inverter {
            energy: b
                .sensor("energy")
                .name("Energy")
                .unit(UnitOfEnergy::WattHour)
                .hass(icon("mdi:solar-panel-large"))
                .into(),
            power: b
                .sensor("power")
                .name("Power")
                .unit(UnitOfPower::Watt)
                .hass(icon("mdi:solar-panel-large"))
                .into(),
        })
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

    info!(addr = %config.modbus.addr, "connecting");
    let client = AsyncClient::new(
        connect_slave(config.modbus.addr, Slave(config.modbus.unit)).await?,
        sunspec::client::Config::default(),
    );
    let device = client.device(0).await?;
    let common: Model1 = device.read_model().await?;
    info!(
        manufacturer = common.mn,
        model = common.md,
        serial_number = common.sn,
        version = common.vr,
        "connected"
    );

    let mut settings = Settings::from(config.mqtt);
    if config.home_assistant {
        settings = settings.home_assistant();
    }
    let mut builder = Inverter::builder(config.id)
        .name(config.name)
        .manufacturer(common.mn)
        .model(common.md)
        .serial_number(common.sn);
    if let Some(version) = common.vr {
        builder = builder.sw_version(version);
    }
    // An inverter has no commands; `_commands` only ends with the device.
    let Running {
        entities: inverter,
        commands: _commands,
        handle,
    } = builder.start(settings).await?;

    let mut terminate = signal(SignalKind::terminate())?;
    let mut poll = interval(config.modbus.poll_interval);
    poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let result = loop {
        tokio::select! {
            _ = poll.tick() => {
                match device.read_model::<Model103>().await {
                    Ok(model) => update(&model, &inverter),
                    Err(err) => break Err(err.into()),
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

/// Publishes the values of the inverter model that are implemented.
fn update(model: &Model103, inverter: &Inverter) {
    let power = (model.w != NOT_IMPLEMENTED)
        .then(|| scale(f64::from(model.w), model.w_sf))
        .flatten();
    // An accumulator of 0 means "not accumulated".
    let energy = (model.wh != 0)
        .then(|| scale(f64::from(model.wh), model.wh_sf))
        .flatten();
    debug!(?power, ?energy, "read");
    if let Some(power) = power {
        inverter.power.publish(power);
    }
    if let Some(energy) = energy {
        inverter.energy.publish(energy);
    }
}

/// `value * 10^sf`, or `None` if the scale factor isn't implemented.
/// Dividing by `10^-sf` instead of multiplying by `10^sf` keeps e.g.
/// `1234567 * 10^-1` at `123456.7`.
fn scale(value: f64, sf: i16) -> Option<f64> {
    if sf == NOT_IMPLEMENTED {
        return None;
    }
    let sf = i32::from(sf);
    Some(if sf < 0 {
        value / 10f64.powi(-sf)
    } else {
        value * 10f64.powi(sf)
    })
}

#[cfg(test)]
mod tests {
    use heinzel_sdk::mqtt::MemoryBroker;

    use super::*;

    #[test]
    fn scales_exactly() {
        assert_eq!(scale(1234567.0, -1), Some(123456.7));
        assert_eq!(scale(78912345.0, 0), Some(78912345.0));
        assert_eq!(scale(4321.0, 1), Some(43210.0));
        assert_eq!(scale(1.0, NOT_IMPLEMENTED), None);
    }

    /// The discovery: unique IDs, classes and the information from the
    /// common model.
    #[tokio::test]
    async fn announces_the_inverter() {
        let broker = MemoryBroker::new();
        let Running { handle, .. } = Inverter::builder("solar_inverter")
            .name("Solar inverter")
            .manufacturer("Fronius")
            .serial_number("12345678")
            .start(Settings::memory(&broker).home_assistant())
            .await
            .unwrap();
        let payload = broker
            .retained("homeassistant/device/solar_inverter/config")
            .expect("discovery")
            .payload;
        let payload: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(payload["device"]["manufacturer"], "Fronius");
        assert_eq!(payload["device"]["serial_number"], "12345678");
        for (entity, device_class, state_class, unit) in [
            ("energy", "energy", "total_increasing", "Wh"),
            ("power", "power", "measurement", "W"),
        ] {
            let component = &payload["components"][entity];
            assert_eq!(
                component["unique_id"],
                format!("solar_inverter_{entity}").as_str()
            );
            assert_eq!(
                component["default_entity_id"],
                format!("sensor.solar_inverter_{entity}").as_str()
            );
            assert_eq!(component["device_class"], device_class);
            assert_eq!(component["state_class"], state_class);
            assert_eq!(component["unit_of_measurement"], unit);
        }
        handle.stop().await;
    }
}
