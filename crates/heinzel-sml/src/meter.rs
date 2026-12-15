//! The meter as a heinzel device, and its readings from SML.

use std::convert::Infallible;

use heinzel_sdk::{
    Device, DeviceBuilder, Sensor,
    hass::Component,
    vocabulary::unit::{UnitOfEnergy, UnitOfPower},
};
use sml_rs::parser::common::{ListEntry, Value};

pub struct Meter {
    /// Energy drawn from the grid, in Wh (OBIS 1.8.0).
    pub energy_import: Sensor<f64>,
    /// Energy fed into the grid, in Wh (OBIS 2.8.0).
    pub energy_export: Sensor<f64>,
    /// Current power, in W (OBIS 16.7.0); negative while feeding in.
    pub power: Sensor<f64>,
}

impl Device for Meter {
    type Command = Infallible;

    fn builder(id: impl Into<String>) -> DeviceBuilder<Self> {
        DeviceBuilder::new(id, |b| Meter {
            energy_import: b
                .sensor("energy_import")
                .name("Energy import")
                .unit(UnitOfEnergy::WattHour)
                .hass(icon("mdi:transmission-tower-import"))
                .into(),
            energy_export: b
                .sensor("energy_export")
                .name("Energy export")
                .unit(UnitOfEnergy::WattHour)
                .hass(icon("mdi:transmission-tower-export"))
                .into(),
            power: b
                .sensor("power")
                .name("Power")
                .unit(UnitOfPower::Watt)
                .hass(icon("mdi:home-lightning-bolt-outline"))
                .into(),
        })
    }
}

impl Meter {
    /// Publishes a reading.
    pub fn publish(&self, reading: Reading) {
        match reading {
            Reading::EnergyImport(wh) => self.energy_import.publish(wh),
            Reading::EnergyExport(wh) => self.energy_export.publish(wh),
            Reading::Power(w) => self.power.publish(w),
        }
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

/// A value the meter reports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reading {
    /// Wh.
    EnergyImport(f64),
    /// Wh.
    EnergyExport(f64),
    /// W.
    Power(f64),
}

/// The reading of an SML list entry: `Ok(None)` for entries of no interest,
/// `Err(entry)` for a known entry whose value is not a number.
pub fn reading<'a, 'i>(entry: &'a ListEntry<'i>) -> Result<Option<Reading>, &'a ListEntry<'i>> {
    // OBIS A-B:C.D.E*F; C.D.E identify the value.
    let kind: fn(f64) -> Reading = match entry.obj_name.get(2..5) {
        Some([1, 8, 0]) => Reading::EnergyImport,
        Some([2, 8, 0]) => Reading::EnergyExport,
        Some([16, 7, 0]) => Reading::Power,
        _ => return Ok(None),
    };
    let value = integer(&entry.value).ok_or(entry)?;
    // `value * 10^scaler`. Dividing by `10^-scaler` instead of multiplying
    // by `0.1…` gives the closest `f64`, e.g. `123456.7`, not `…70000000001`.
    let scaler = i32::from(entry.scaler.unwrap_or(0));
    let value = value as f64;
    let value = if scaler < 0 {
        value / 10f64.powi(-scaler)
    } else {
        value * 10f64.powi(scaler)
    };
    Ok(Some(kind(value)))
}

fn integer(value: &Value) -> Option<i64> {
    match value {
        Value::I8(v) => Some((*v).into()),
        Value::I16(v) => Some((*v).into()),
        Value::I32(v) => Some((*v).into()),
        Value::I64(v) => Some(*v),
        Value::U8(v) => Some((*v).into()),
        Value::U16(v) => Some((*v).into()),
        Value::U32(v) => Some((*v).into()),
        Value::U64(v) => (*v).try_into().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use heinzel_sdk::{Running, Settings, mqtt::MemoryBroker};

    use super::*;

    fn entry(obis: &'static [u8], scaler: Option<i8>, value: Value<'static>) -> ListEntry<'static> {
        ListEntry {
            obj_name: obis,
            status: None,
            val_time: None,
            unit: None,
            scaler,
            value,
            value_signature: None,
        }
    }

    #[test]
    fn reads_the_obis_values() {
        let import = entry(&[1, 0, 1, 8, 0, 255], Some(-1), Value::U64(1_234_567));
        assert_eq!(reading(&import), Ok(Some(Reading::EnergyImport(123_456.7))));
        let export = entry(&[1, 0, 2, 8, 0, 255], Some(-1), Value::U64(42));
        assert_eq!(reading(&export), Ok(Some(Reading::EnergyExport(4.2))));
        let power = entry(&[1, 0, 16, 7, 0, 255], Some(0), Value::I32(-850));
        assert_eq!(reading(&power), Ok(Some(Reading::Power(-850.0))));
        let power = entry(&[1, 0, 16, 7, 0, 255], None, Value::I16(300));
        assert_eq!(reading(&power), Ok(Some(Reading::Power(300.0))));
    }

    #[test]
    fn skips_other_entries() {
        let vendor = entry(&[129, 129, 199, 130, 3, 255], None, Value::Bytes(b"EMH"));
        assert_eq!(reading(&vendor), Ok(None));
        let short = entry(&[1, 0], None, Value::U8(1));
        assert_eq!(reading(&short), Ok(None));
        let text = entry(&[1, 0, 1, 8, 0, 255], None, Value::Bytes(b"x"));
        assert!(reading(&text).is_err());
    }

    /// The discovery: unique IDs and classes.
    #[tokio::test]
    async fn announces_the_meter() {
        let broker = MemoryBroker::new();
        let Running { handle, .. } = Meter::builder("energy_meter_main")
            .name("Main meter")
            .start(Settings::memory(&broker).home_assistant())
            .await
            .unwrap();
        let payload = broker
            .retained("homeassistant/device/energy_meter_main/config")
            .expect("discovery")
            .payload;
        let payload: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        for (entity, device_class, state_class) in [
            ("energy_import", "energy", "total_increasing"),
            ("energy_export", "energy", "total_increasing"),
            ("power", "power", "measurement"),
        ] {
            let component = &payload["components"][entity];
            assert_eq!(
                component["unique_id"],
                format!("energy_meter_main_{entity}").as_str()
            );
            assert_eq!(component["device_class"], device_class);
            assert_eq!(component["state_class"], state_class);
        }
        handle.stop().await;
    }
}
