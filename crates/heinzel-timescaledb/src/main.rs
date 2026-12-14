//! Records the values of MQTT topics in PostgreSQL with TimescaleDB: one
//! hypertable per series, optionally with continuous aggregates of a
//! counter's daily and hourly increase.

use std::{fs, path::PathBuf};

use clap::Parser;
use heinzel_mqtt::{Client, Message, QoS};
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::mpsc,
};
use tokio_postgres::Statement;
use tracing::{debug, error, info, warn};
use tracing_subscriber::EnvFilter;

use crate::config::{Config, TableName};

mod config;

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

    let db = config.postgresql.connect().await?;
    db.simple_query("CREATE EXTENSION IF NOT EXISTS timescaledb;")
        .await?;

    let mut inserts: Vec<(TableName, Statement)> = Vec::with_capacity(config.series.len());
    for (name, series) in &config.series {
        for statement in setup(
            name,
            series.aggregate.day,
            series.aggregate.hour,
            &config.timezone,
        ) {
            db.batch_execute(&statement).await?;
        }
        let insert = db
            .prepare(&format!("INSERT INTO {name} (value) VALUES ($1)"))
            .await?;
        inserts.push((name.clone(), insert));
    }

    let client = Client::connect(&config.mqtt);
    // Every subscription forwards its messages, with the series' index.
    let (tx, mut rx) = mpsc::channel::<(usize, Message)>(64);
    for (index, series) in config.series.values().enumerate() {
        let mut subscription = client.subscribe(&series.topic, QoS::AtLeastOnce).await?;
        let tx = tx.clone();
        tokio::spawn(async move {
            while let Some(message) = subscription.recv().await {
                if tx.send((index, message)).await.is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    info!(series = inserts.len(), "recording");

    let mut terminate = signal(SignalKind::terminate())?;
    let result: Result<(), Box<dyn std::error::Error>> = loop {
        tokio::select! {
            received = rx.recv() => {
                let Some((index, message)) = received else { break Ok(()) };
                let Some(value) = value(&message) else { continue };
                let (name, insert) = &inserts[index];
                debug!(%name, value, "insert");
                if let Err(err) = db.execute(insert, &[&value]).await {
                    break Err(err.into());
                }
            }
            _ = tokio::signal::ctrl_c() => break Ok(()),
            _ = terminate.recv() => break Ok(()),
        }
    };
    client.disconnect().await;
    if let Err(err) = &result {
        error!(%err, "stopped");
    }
    result
}

/// The value to record from `message`: `None` for retained messages, which
/// carry an older value than the time of the insert, and for payloads that
/// aren't numbers.
fn value(message: &Message) -> Option<f64> {
    if message.retain {
        return None;
    }
    let value = std::str::from_utf8(&message.payload)
        .ok()
        .and_then(|payload| payload.trim().parse::<f64>().ok())
        .filter(|value| value.is_finite());
    if value.is_none() {
        warn!(topic = message.topic, payload = ?message.payload, "not a number");
    }
    value
}

/// The statements that create the table `name` and its aggregates, if they
/// don't exist yet.
fn setup(name: &TableName, day: bool, hour: bool, timezone: &str) -> Vec<String> {
    let mut statements = vec![
        format!(
            "CREATE TABLE IF NOT EXISTS {name} (created TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL, value DOUBLE PRECISION NOT NULL)"
        ),
        format!("SELECT create_hypertable('{name}', by_range('created'), if_not_exists => true)"),
    ];
    for (enabled, view, bucket, materialized_only) in [
        (
            day,
            "day_by_day",
            "1 day",
            ", timescaledb.materialized_only = false",
        ),
        (hour, "hour_by_hour", "1 hour", ""),
    ] {
        if !enabled {
            continue;
        }
        statements.push(format!(
            "CREATE MATERIALIZED VIEW IF NOT EXISTS {name}_{view} (time, value) \
             WITH (timescaledb.continuous{materialized_only}) AS \
             SELECT time_bucket('{bucket}', created, '{timezone}') AS time, \
             round((last(value, created) - first(value, created)) * 100.) / 100. AS value \
             FROM {name} GROUP BY 1"
        ));
        statements.push(format!(
            "SELECT add_continuous_aggregate_policy('{name}_{view}', \
             start_offset => NULL, end_offset => INTERVAL '1 hour', \
             schedule_interval => INTERVAL '1 hour', if_not_exists => true)"
        ));
    }
    statements
}

#[cfg(test)]
mod tests {
    use heinzel_mqtt::Bytes;
    use serde::{Deserialize, de::IntoDeserializer};

    use super::*;

    fn message(payload: &'static str, retain: bool) -> Message {
        Message {
            topic: "meter/power".into(),
            payload: Bytes::from_static(payload.as_bytes()),
            qos: QoS::AtLeastOnce,
            retain,
        }
    }

    #[test]
    fn records_live_numbers_only() {
        assert_eq!(value(&message("1234.5", false)), Some(1234.5));
        assert_eq!(value(&message(" 42\n", false)), Some(42.0));
        assert_eq!(value(&message("1234.5", true)), None, "retained");
        assert_eq!(value(&message("unavailable", false)), None);
        assert_eq!(value(&message("NaN", false)), None);
        assert_eq!(value(&message("", false)), None);
    }

    #[test]
    fn sets_up_the_aggregates_asked_for() {
        let name = TableName::deserialize("solar_inverter_energy".into_deserializer())
            .map_err(|_: serde::de::value::Error| ())
            .unwrap();
        assert_eq!(setup(&name, false, false, "UTC").len(), 2);
        let all = setup(&name, true, true, "Europe/Berlin");
        assert_eq!(all.len(), 6);
        assert!(all[2].starts_with(
            "CREATE MATERIALIZED VIEW IF NOT EXISTS solar_inverter_energy_day_by_day"
        ));
        assert!(all[2].contains("time_bucket('1 day', created, 'Europe/Berlin')"));
        assert!(all[2].contains("materialized_only = false"));
        assert!(!all[4].contains("materialized_only"));
    }
}
