//! KEBA KeContact P30 wallbox integration: reads the wallbox via Modbus TCP
//! and announces it as a heinzel device.

use std::{fs, path::PathBuf};

use clap::Parser;
use heinzel_sdk::{Running, Settings};
use tokio::{
    signal::unix::{SignalKind, signal},
    time::{MissedTickBehavior, interval},
};
use tokio_modbus::{Slave, client::Context};
use tracing::{debug, error, info};
use tracing_subscriber::EnvFilter;

use crate::{
    config::Config,
    modbus::{ModbusError, read, write},
    registers::{
        ACTIVE_POWER, CABLE_STATE, CHARGING_STATE, ChargingState, ENABLE_CHARGING_STATION,
        MAX_SUPPORTED_CURRENT, SERIAL_NUMBER, SET_CHARGING_CURRENT, TOTAL_ENERGY,
    },
    wallbox::{Command, Wallbox, station_switch},
};

mod config;
mod modbus;
mod registers;
mod wallbox;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// The configuration file, see `config.example.toml`.
    config_file: PathBuf,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let args = Args::parse();
    let config: Config = toml::from_str(&fs::read_to_string(&args.config_file)?)?;

    info!(address = %config.modbus.address, "connecting to the wallbox");
    let mut ctx =
        tokio_modbus::client::tcp::connect_slave(config.modbus.address, Slave(config.modbus.unit))
            .await?;
    let max_current = read(&mut ctx, MAX_SUPPORTED_CURRENT).await?;
    let serial_number = read(&mut ctx, SERIAL_NUMBER).await?;
    info!(max_current, serial_number, "connected");

    let builder = Wallbox::define(config.id, u16::try_from(max_current).unwrap_or(u16::MAX))
        .name(config.name)
        .serial_number(serial_number.to_string())
        .configuration_url(format!("http://{}/", config.modbus.address.ip()));
    let mut settings = Settings::from(config.mqtt);
    if config.home_assistant {
        settings = settings.home_assistant();
    }
    let Running {
        entities: wallbox,
        mut commands,
        handle,
    } = builder.start(settings).await?;

    let mut terminate = signal(SignalKind::terminate())?;
    let mut poll = interval(config.modbus.poll_interval);
    poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // Replaced by the restored value, which arrives as the first command.
    let mut enabled = true;
    let mut previous = None;
    let result = loop {
        tokio::select! {
            // Commands first: the restored values arrive before the first
            // reading.
            biased;
            command = commands.recv() => match command {
                Some(Command::Enable(on)) => {
                    info!(enabled = on, "command");
                    enabled = on;
                    wallbox.enabled.publish(on);
                    // Apply it with the next reading, right away.
                    poll.reset_immediately();
                }
                Some(Command::SetChargingCurrent(milliamps)) => {
                    info!(milliamps, "command: charging current");
                    if let Err(err) = write(&mut ctx, SET_CHARGING_CURRENT, milliamps).await {
                        break Err(err);
                    }
                    wallbox.charging_current.publish(milliamps);
                }
                None => break Ok(()),
            },
            _ = poll.tick() => {
                if let Err(err) = update(&mut ctx, &wallbox, enabled, &mut previous).await {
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

/// Reads the wallbox, publishes its state and switches the station on or
/// off as `enabled` asks.
async fn update(
    ctx: &mut Context,
    wallbox: &Wallbox,
    enabled: bool,
    previous: &mut Option<ChargingState>,
) -> Result<(), ModbusError> {
    let charging_state = read(ctx, CHARGING_STATE).await?;
    wallbox.charging_state.publish(charging_state);
    wallbox.cable_state.publish(read(ctx, CABLE_STATE).await?);
    let milliwatts = read(ctx, ACTIVE_POWER).await?;
    wallbox.active_power.publish(f64::from(milliwatts) / 1000.0);
    let tenth_wh = read(ctx, TOTAL_ENERGY).await?;
    wallbox.total_energy.publish(f64::from(tenth_wh) / 10.0);
    debug!(milliwatts, tenth_wh, "read");

    if let Some(on) = station_switch(charging_state, *previous, enabled) {
        info!(?charging_state, on, "switching the charging station");
        write(ctx, ENABLE_CHARGING_STATION, u16::from(on)).await?;
    }
    *previous = Some(charging_state);
    Ok(())
}
