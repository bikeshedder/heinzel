//! SML electricity meter integration: reads the meter's telegrams from an
//! optical reading head and announces it as a heinzel device.

use std::{fs, io, path::PathBuf};

use clap::Parser;
use heinzel_sdk::{Device, Running, Settings};
use sml_rs::{
    parser::complete::{self, MessageBody},
    transport::Decoder,
    util::ArrayBuf,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, BufReader},
    signal::unix::{SignalKind, signal},
};
use tokio_serial::SerialStream;
use tracing::{debug, error, info, warn};
use tracing_subscriber::EnvFilter;

use crate::{
    config::Config,
    meter::{Meter, reading},
};

mod config;
mod meter;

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

    info!(device = config.serial.device, "opening the reading head");
    let serial = SerialStream::open(&tokio_serial::new(
        &config.serial.device,
        config.serial.baud,
    ))?;

    let builder = Meter::builder(config.id).name(config.name);
    let mut settings = Settings::from(config.mqtt);
    if config.home_assistant {
        settings = settings.home_assistant();
    }
    // A meter has no commands; `_commands` only ends with the device.
    let Running {
        entities: meter,
        commands: _commands,
        handle,
    } = builder.start(settings).await?;

    let mut terminate = signal(SignalKind::terminate())?;
    let result = tokio::select! {
        result = read(serial, &meter) => result,
        _ = tokio::signal::ctrl_c() => Ok(()),
        _ = terminate.recv() => Ok(()),
    };
    // Publishes `offline`; the supervisor restarts the integration after an
    // error.
    handle.stop().await;
    if let Err(err) = &result {
        error!(%err, "stopped");
    }
    Ok(result?)
}

/// Decodes the telegrams from `input` and publishes their readings. Returns
/// only when reading fails.
async fn read(input: impl AsyncRead + Unpin, meter: &Meter) -> io::Result<()> {
    let mut input = BufReader::new(input);
    let mut decoder = Decoder::<ArrayBuf<2048>>::new();
    loop {
        let byte = input.read_u8().await?;
        let telegram = match decoder.push_byte(byte) {
            Ok(None) => continue,
            Ok(Some(telegram)) => telegram,
            Err(err) => {
                warn!(?err, "invalid telegram");
                continue;
            }
        };
        let file = match complete::parse(telegram) {
            Ok(file) => file,
            Err(err) => {
                warn!(?err, "cannot parse telegram");
                continue;
            }
        };
        for message in &file.messages {
            let MessageBody::GetListResponse(list) = &message.message_body else {
                continue;
            };
            for entry in &list.val_list {
                match reading(entry) {
                    Ok(Some(reading)) => {
                        debug!(?reading);
                        meter.publish(reading);
                    }
                    Ok(None) => {}
                    Err(entry) => warn!(?entry, "unsupported value"),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use heinzel_sdk::mqtt::MemoryBroker;

    use super::*;

    /// Decodes a real telegram and publishes its readings.
    #[tokio::test]
    async fn publishes_the_readings_of_a_telegram() {
        let broker = MemoryBroker::new();
        let Running {
            entities: meter,
            handle,
            ..
        } = Meter::builder("meter")
            .start(Settings::memory(&broker))
            .await
            .unwrap();
        let telegram: &[u8] = include_bytes!("../tests/fixtures/sml-rs-sample.bin");
        let err = read(telegram, &meter).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let value = |entity: &str| {
            broker
                .retained(&format!("meter/state/{entity}"))
                .map(|message| String::from_utf8_lossy(&message.payload).into_owned())
        };
        assert_eq!(value("energy_import").as_deref(), Some("8189594.9"));
        assert_eq!(value("power").as_deref(), Some("613"));
        // This meter sends no 2.8.0.
        assert_eq!(value("energy_export"), None);
        handle.stop().await;
    }
}
