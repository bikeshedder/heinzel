//! The configuration file.

use std::{collections::BTreeMap, str::FromStr};

use heinzel_mqtt::Options;
use serde::{Deserialize, Deserializer};
use tokio_postgres::{Client, Config as PgConfig, Error as PgError, NoTls};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Time zone of the aggregates, e.g. `Europe/Berlin`.
    #[serde(deserialize_with = "timezone")]
    pub timezone: String,
    pub postgresql: PostgresqlConfig,
    pub mqtt: Options,
    /// By table name.
    pub series: BTreeMap<TableName, Series>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostgresqlConfig {
    pub url: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub password: Option<String>,
    pub dbname: Option<String>,
}

impl PostgresqlConfig {
    pub fn pg_config(&self) -> Result<PgConfig, PgError> {
        let mut config = match &self.url {
            Some(url) => PgConfig::from_str(url)?,
            None => PgConfig::new(),
        };
        match &self.host {
            Some(host) => config.host(host),
            None => config.host_path("/var/run/postgresql"),
        };
        if let Some(port) = self.port {
            config.port(port);
        }
        if let Some(user) = &self.user {
            config.user(user);
        }
        if let Some(password) = &self.password {
            config.password(password);
        }
        if let Some(dbname) = &self.dbname {
            config.dbname(dbname);
        }
        Ok(config)
    }

    pub async fn connect(&self) -> Result<Client, PgError> {
        let (client, connection) = self.pg_config()?.connect(NoTls).await?;
        tokio::spawn(connection);
        Ok(client)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Series {
    pub topic: String,
    #[serde(default)]
    pub aggregate: Aggregate,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Aggregate {
    #[serde(default)]
    pub day: bool,
    #[serde(default)]
    pub hour: bool,
}

/// A table name that is safe to put into SQL unquoted: lowercase letters,
/// digits and underscores, starting with a letter.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TableName(String);

impl std::fmt::Display for TableName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for TableName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        let valid = name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if valid {
            Ok(Self(name))
        } else {
            Err(serde::de::Error::custom(format!(
                "table name {name:?}: lowercase letters, digits and underscores, starting with a letter"
            )))
        }
    }
}

/// A time zone name that is safe to put into an SQL string literal.
fn timezone<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let timezone = String::deserialize(deserializer)?;
    if !timezone.is_empty()
        && timezone
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_/+-".contains(c))
    {
        Ok(timezone)
    } else {
        Err(serde::de::Error::custom(format!(
            "time zone {timezone:?}: e.g. Europe/Berlin"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_example() {
        let config: Config = toml::from_str(include_str!("../config.example.toml")).unwrap();
        assert_eq!(config.timezone, "Europe/Berlin");
        assert_eq!(config.series.len(), 4);
        let (name, series) = config.series.iter().next().unwrap();
        assert_eq!(name.to_string(), "energy_meter_main_energy_import");
        assert_eq!(series.topic, "energy_meter_main/energy_import");
        assert!(series.aggregate.day && series.aggregate.hour);
    }

    #[test]
    fn rejects_unsafe_names() {
        use serde::de::{IntoDeserializer, value::Error};

        let parse =
            |name: &str| TableName::deserialize(name.into_deserializer()).map_err(|_: Error| ());
        assert!(parse("solar_inverter_w2").is_ok());
        for name in ["Power", "1power", "power; DROP TABLE x", "power-w", ""] {
            assert!(parse(name).is_err(), "{name}");
        }
        for timezone in ["Europe/Berlin", "UTC", "Etc/GMT+1"] {
            assert!(
                super::timezone(timezone.into_deserializer())
                    .map_err(|_: Error| ())
                    .is_ok()
            );
        }
        assert!(
            super::timezone("x'; DROP".into_deserializer())
                .map_err(|_: Error| ())
                .is_err()
        );
    }
}
