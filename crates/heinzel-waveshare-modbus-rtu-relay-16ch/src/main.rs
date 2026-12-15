//! Waveshare Modbus RTU Relay 16CH integration: switches the relays via
//! Modbus RTU and announces them as one heinzel device.

use std::{fs, path::PathBuf};

use clap::Parser;
use heinzel_sdk::{Control, Device, DeviceBuilder, Running, Settings};
use tokio::{
    signal::unix::{SignalKind, signal},
    time::{MissedTickBehavior, interval},
};
use tokio_modbus::{
    Slave,
    client::{Context, Reader, Writer},
};
use tokio_serial::SerialStream;
use tracing::{debug, error, info};
use tracing_subscriber::EnvFilter;

use crate::config::{CHANNELS, Channel, Config, RelayConfig};

mod config;

/// The firmware version, e.g. 100 for 1.00.
const VERSION: u16 = 0x8000;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// The configuration file, see `config.example.toml`.
    config_file: PathBuf,
}

/// Switches a relay.
#[derive(Debug, PartialEq)]
struct Switch {
    channel: Channel,
    on: bool,
}

/// The configured relays.
struct Board {
    relays: Vec<(Channel, Control<bool>)>,
}

impl Device for Board {
    type Command = Switch;

    fn builder(id: impl Into<String>) -> DeviceBuilder<Self> {
        Self::define(id, &[])
    }
}

impl Board {
    /// Defines the device `id` with one switch per entry of `relays`.
    fn define(id: impl Into<String>, relays: &[RelayConfig]) -> DeviceBuilder<Self> {
        DeviceBuilder::new(id, |b| Board {
            relays: relays
                .iter()
                .map(|relay| {
                    let channel = relay.channel;
                    let control = b
                        .control(relay.entity_id(), move |on| Switch { channel, on })
                        .name(relay.name.as_str())
                        .into();
                    (channel, control)
                })
                .collect(),
        })
        .manufacturer("Waveshare")
        .model("Modbus RTU Relay 16CH")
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
    let version = ctx.read_holding_registers(VERSION, 1).await??;
    let version = version
        .first()
        .map(|v| format!("{}.{:02}", v / 100, v % 100))
        .ok_or("no firmware version")?;
    info!(version, "connected");

    let mut settings = Settings::from(config.mqtt.clone());
    if config.home_assistant {
        settings = settings.home_assistant();
    }
    let Running {
        entities: board,
        mut commands,
        handle,
    } = Board::define(config.id.clone(), &config.relays())
        .name(config.name.clone())
        .sw_version(version)
        .start(settings)
        .await?;

    let mut terminate = signal(SignalKind::terminate())?;
    let mut poll = interval(config.modbus.poll_interval);
    poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let result: Result<(), Box<dyn std::error::Error>> = loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(Switch { channel, on }) => {
                    info!(channel = channel.number(), on, "command");
                    if let Err(err) = switch(&mut ctx, &board, channel, on).await {
                        break Err(err);
                    }
                }
                None => break Ok(()),
            },
            _ = poll.tick() => {
                if let Err(err) = update(&mut ctx, &board).await {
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

/// Switches the relay `channel` and publishes its new state.
async fn switch(
    ctx: &mut Context,
    board: &Board,
    channel: Channel,
    on: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    ctx.write_single_coil(channel.coil(), on).await??;
    for (_, control) in board.relays.iter().filter(|(c, _)| *c == channel) {
        control.publish(on);
    }
    Ok(())
}

/// Reads the relays' states and publishes them, so that the states follow
/// the board, e.g. after a power cut switched all relays off.
async fn update(ctx: &mut Context, board: &Board) -> Result<(), Box<dyn std::error::Error>> {
    let coils = ctx.read_coils(0, u16::from(CHANNELS)).await??;
    debug!(?coils, "read");
    for (channel, control) in &board.relays {
        let on = coils
            .get(usize::from(channel.coil()))
            .copied()
            .ok_or_else(|| format!("{} coils instead of {CHANNELS}", coils.len()))?;
        control.publish(on);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use heinzel_sdk::mqtt::{MemoryBroker, Options, QoS};

    use super::*;

    /// The discovery: one switch per configured relay, with unique and
    /// default entity IDs.
    #[tokio::test]
    async fn announces_the_relays() {
        let config: Config = toml::from_str(include_str!("../config.example.toml")).unwrap();
        let broker = MemoryBroker::new();
        let Running { handle, .. } = Board::define("relays", &config.relays())
            .name("Relays")
            .start(Settings::memory(&broker).home_assistant())
            .await
            .unwrap();
        let payload = broker
            .retained("homeassistant/device/relays/config")
            .expect("discovery")
            .payload;
        let payload: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        let components = payload["components"].as_object().unwrap();
        assert_eq!(components.len(), 2);
        for (entity, name) in [
            ("garden_pump", "Garden pump"),
            ("relay_2", "Outdoor lights"),
        ] {
            let component = &components[entity];
            assert_eq!(component["platform"], "switch");
            assert_eq!(component["name"], name);
            assert_eq!(component["unique_id"], format!("relays_{entity}").as_str());
            assert_eq!(
                component["command_topic"],
                format!("relays/command/{entity}").as_str()
            );
        }
        handle.stop().await;
    }

    /// A command for channel 2 becomes `Switch` with coil 1.
    #[tokio::test]
    async fn maps_commands_to_channels() {
        let config: Config = toml::from_str(include_str!("../config.example.toml")).unwrap();
        let broker = MemoryBroker::new();
        let Running {
            mut commands,
            handle,
            ..
        } = Board::define("relays", &config.relays())
            .start(Settings::memory(&broker))
            .await
            .unwrap();
        broker
            .connect(&Options::new("observer", "memory"))
            .publish("relays/command/relay_2", "true", QoS::AtLeastOnce, false)
            .await
            .unwrap();
        let Switch { channel, on } = commands.recv().await.unwrap();
        assert_eq!((channel.coil(), on), (1, true));
        handle.stop().await;
    }
}
