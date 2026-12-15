//! DS18B20 1-Wire thermometer integration: reads the sensors through the
//! Linux w1 driver and announces them as one heinzel device.

use std::{convert::Infallible, fs, io, path::PathBuf};

use clap::Parser;
use heinzel_sdk::{
    Device, DeviceBuilder, Running, Sensor, Settings, vocabulary::unit::UnitOfTemperature,
};
use tokio::{
    signal::unix::{SignalKind, signal},
    time::{MissedTickBehavior, interval},
};
use tracing::{debug, error, info, warn};
use tracing_subscriber::EnvFilter;

use crate::config::{Config, SensorConfig, W1Config};

mod config;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// The configuration file, see `config.example.toml`.
    config_file: PathBuf,
}

/// The configured sensors, in °C.
struct Thermometers {
    sensors: Vec<(SensorConfig, Sensor<f64>)>,
}

impl Device for Thermometers {
    type Command = Infallible;

    fn builder(id: impl Into<String>) -> DeviceBuilder<Self> {
        Self::define(id, &[])
    }
}

impl Thermometers {
    /// Defines the device `id` with one temperature sensor per entry of
    /// `sensors`.
    fn define(id: impl Into<String>, sensors: &[SensorConfig]) -> DeviceBuilder<Self> {
        DeviceBuilder::new(id, |b| Thermometers {
            sensors: sensors
                .iter()
                .map(|sensor| {
                    let handle = b
                        .sensor(sensor.entity_id())
                        .name(sensor.name.as_str())
                        .unit(UnitOfTemperature::Celsius)
                        .into();
                    (sensor.clone(), handle)
                })
                .collect(),
        })
        .model("DS18B20")
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let args = Args::parse();
    let config: Config = toml::from_str(&fs::read_to_string(&args.config_file)?)?;
    info!(sensors = config.sensors.len(), "starting");

    let mut settings = Settings::from(config.mqtt);
    if config.home_assistant {
        settings = settings.home_assistant();
    }
    // Thermometers have no commands; `_commands` only ends with the device.
    let Running {
        entities: thermometers,
        commands: _commands,
        handle,
    } = Thermometers::define(config.id, &config.sensors)
        .name(config.name)
        .start(settings)
        .await?;

    let mut terminate = signal(SignalKind::terminate())?;
    let mut poll = interval(config.w1.interval);
    poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let result = loop {
        tokio::select! {
            _ = poll.tick() => {
                if let Err(err) = update(&config.w1, &thermometers).await {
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
    Ok(result?)
}

/// Starts a conversion on all sensors at once, then reads and publishes each
/// of them. A sensor that can't be read is skipped (its value stays); only a
/// failing bus master ends the integration.
async fn update(w1: &W1Config, thermometers: &Thermometers) -> io::Result<()> {
    let bulk_read = w1.devices.join(&w1.master).join("therm_bulk_read");
    debug!(?bulk_read, "triggering a conversion");
    tokio::fs::write(&bulk_read, "trigger\n").await?;
    for (config, sensor) in &thermometers.sensors {
        let path = w1
            .devices
            .join(format!("28-{}", config.serial))
            .join("temperature");
        match read_celsius(&path).await {
            Ok(celsius) => {
                debug!(serial = config.serial, celsius);
                sensor.publish(celsius);
            }
            Err(err) => warn!(serial = config.serial, %err, "cannot read the sensor"),
        }
    }
    Ok(())
}

/// Reads a `temperature` file of the w1 driver: millidegrees Celsius.
async fn read_celsius(path: &std::path::Path) -> io::Result<f64> {
    let text = tokio::fs::read_to_string(path).await?;
    parse_millidegrees(&text)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("{text:?}")))
}

fn parse_millidegrees(text: &str) -> Option<f64> {
    let millidegrees: i32 = text.trim().parse().ok()?;
    Some(f64::from(millidegrees) / 1000.0)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use heinzel_sdk::mqtt::MemoryBroker;

    use super::*;

    #[test]
    fn parses_millidegrees() {
        assert_eq!(parse_millidegrees("21562\n"), Some(21.562));
        assert_eq!(parse_millidegrees("-1250"), Some(-1.25));
        assert_eq!(parse_millidegrees(""), None);
    }

    fn sensor(serial: &str, name: &str, id: Option<&str>) -> SensorConfig {
        SensorConfig {
            serial: serial.to_owned(),
            name: name.to_owned(),
            id: id.map(str::to_owned),
        }
    }

    /// Reads a fake sysfs tree, skips the sensor that is missing and
    /// announces one entity per sensor.
    #[tokio::test]
    async fn reads_and_announces_the_sensors() {
        let devices = std::env::temp_dir().join(format!("heinzel-ds18b20-{}", std::process::id()));
        let _ = fs::remove_dir_all(&devices);
        fs::create_dir_all(devices.join("w1_bus_master1")).unwrap();
        fs::create_dir_all(devices.join("28-00000ff854d3")).unwrap();
        fs::write(devices.join("28-00000ff854d3/temperature"), "42125\n").unwrap();
        let w1 = W1Config {
            interval: Duration::from_secs(30),
            master: "w1_bus_master1".to_owned(),
            devices: devices.clone(),
        };

        let broker = MemoryBroker::new();
        let sensors = [
            sensor("00000ff854d3", "Flow", None),
            sensor("00000ff8e614", "Return", Some("return")),
        ];
        let Running {
            entities, handle, ..
        } = Thermometers::define("ds18b20", &sensors)
            .start(Settings::memory(&broker).home_assistant())
            .await
            .unwrap();
        update(&w1, &entities).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;

        assert_eq!(
            fs::read_to_string(devices.join("w1_bus_master1/therm_bulk_read")).unwrap(),
            "trigger\n"
        );
        let value = |topic: &str| {
            broker
                .retained(topic)
                .map(|message| String::from_utf8_lossy(&message.payload).into_owned())
        };
        assert_eq!(
            value("ds18b20/state/00000ff854d3").as_deref(),
            Some("42.125")
        );
        assert_eq!(value("ds18b20/state/return"), None);

        let payload = broker
            .retained("homeassistant/device/ds18b20/config")
            .expect("discovery")
            .payload;
        let payload: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        let flow = &payload["components"]["00000ff854d3"];
        assert_eq!(flow["unique_id"], "ds18b20_00000ff854d3");
        assert_eq!(flow["name"], "Flow");
        assert_eq!(flow["device_class"], "temperature");
        assert_eq!(flow["state_class"], "measurement");
        assert_eq!(
            payload["components"]["return"]["unique_id"],
            "ds18b20_return"
        );

        handle.stop().await;
        fs::remove_dir_all(&devices).unwrap();
    }
}
