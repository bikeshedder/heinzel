//! The wallbox as a heinzel device: its entities and commands.

use heinzel_sdk::{
    Control, Device, DeviceBuilder, Sensor,
    hass::{Component, number::NumberMode},
    vocabulary::unit::{UnitOfElectricCurrent, UnitOfEnergy, UnitOfPower},
};

use crate::registers::{CableState, ChargingState};

/// The lowest charging current the P30 accepts, in mA.
pub const MIN_CURRENT: u16 = 6000;

/// Icon of the power and energy sensors.
const ICON: &str = "mdi:ev-plug-type2";

/// What others can ask the wallbox to do.
#[derive(Debug, PartialEq)]
pub enum Command {
    /// Allow charging; while off, a starting charge is suspended.
    Enable(bool),
    /// The charging current in mA.
    SetChargingCurrent(u16),
}

pub struct Wallbox {
    pub charging_state: Sensor<ChargingState>,
    pub cable_state: Sensor<CableState>,
    /// In W.
    pub active_power: Sensor<f64>,
    /// In Wh.
    pub total_energy: Sensor<f64>,
    pub enabled: Control<bool>,
    /// In mA.
    pub charging_current: Control<u16>,
}

/// The highest charging current of a P30 if the wallbox doesn't tell, in mA.
const DEFAULT_MAX_CURRENT: u16 = 16000;

impl Device for Wallbox {
    type Command = Command;

    fn builder(id: impl Into<String>) -> DeviceBuilder<Self> {
        Self::define(id, DEFAULT_MAX_CURRENT)
    }
}

impl Wallbox {
    /// Defines the wallbox `id`; `max_current`, the highest charging current
    /// it supports in mA, is known only at runtime.
    pub fn define(id: impl Into<String>, max_current: u16) -> DeviceBuilder<Self> {
        let max_current = max_current.max(MIN_CURRENT);
        DeviceBuilder::new(id, |b| Wallbox {
            charging_state: b.sensor("charging_state").name("Charging state").into(),
            cable_state: b.sensor("cable_state").name("Cable state").into(),
            active_power: b
                .sensor("active_power")
                .name("Power")
                .unit(UnitOfPower::Watt)
                .hass(sensor_icon)
                .into(),
            total_energy: b
                .sensor("total_energy")
                .name("Total energy")
                .unit(UnitOfEnergy::WattHour)
                .hass(sensor_icon)
                .into(),
            enabled: b
                .control("enabled", Command::Enable)
                .name("Charging enabled")
                .restore_or(true)
                .into(),
            charging_current: b
                .control("charging_current", Command::SetChargingCurrent)
                .name("Charging current")
                .unit(UnitOfElectricCurrent::Milliampere)
                .range(MIN_CURRENT..=max_current)
                .step(100)
                .restore_or(max_current)
                .hass(|component| {
                    if let Component::Number(number) = component {
                        number.mode = Some(NumberMode::Slider);
                    }
                })
                .into(),
        })
        .manufacturer("KEBA")
        .model("P30 X")
    }
}

fn sensor_icon(component: &mut Component) {
    if let Component::Sensor(sensor) = component {
        sensor.icon = Some(ICON.to_owned());
    }
}

/// Whether to switch the charging station on (`Some(true)`) or off
/// (`Some(false)`) after reading `state`: suspend a charge that starts while
/// disabled, resume a suspended one once enabled, and switch the station on
/// whenever the vehicle leaves, so the next one can charge.
pub fn station_switch(
    state: ChargingState,
    previous: Option<ChargingState>,
    enabled: bool,
) -> Option<bool> {
    match state {
        ChargingState::Active if !enabled => Some(false),
        ChargingState::Suspended if enabled => Some(true),
        ChargingState::NotReady if previous != Some(ChargingState::NotReady) => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use heinzel_sdk::{Running, Settings, mqtt::MemoryBroker};

    use super::*;

    #[test]
    fn switches_the_station() {
        use ChargingState::*;
        assert_eq!(station_switch(Active, Some(Ready), false), Some(false));
        assert_eq!(station_switch(Active, Some(Active), true), None);
        assert_eq!(station_switch(Suspended, Some(Active), true), Some(true));
        assert_eq!(station_switch(Suspended, Some(Suspended), false), None);
        assert_eq!(station_switch(NotReady, Some(Active), false), Some(true));
        assert_eq!(station_switch(NotReady, None, false), Some(true));
        assert_eq!(station_switch(NotReady, Some(NotReady), true), None);
        assert_eq!(station_switch(Ready, Some(NotReady), true), None);
    }

    /// The discovery: unique and default entity IDs, the current's range
    /// from the hardware, restored settings.
    #[tokio::test]
    async fn announces_the_wallbox() {
        let broker = MemoryBroker::new();
        let Running {
            mut commands,
            handle,
            ..
        } = Wallbox::define("charging_station_left", 32000)
            .name("Wallbox Left")
            .start(Settings::memory(&broker).home_assistant())
            .await
            .unwrap();
        assert_eq!(commands.recv().await, Some(Command::Enable(true)));
        assert_eq!(
            commands.recv().await,
            Some(Command::SetChargingCurrent(32000))
        );

        let payload = broker
            .retained("homeassistant/device/charging_station_left/config")
            .expect("discovery")
            .payload;
        let payload: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(
            payload["device"]["identifiers"],
            serde_json::json!(["heinzel_charging_station_left"])
        );
        for (entity, platform) in [
            ("charging_state", "sensor"),
            ("cable_state", "sensor"),
            ("active_power", "sensor"),
            ("total_energy", "sensor"),
            ("enabled", "switch"),
            ("charging_current", "number"),
        ] {
            let component = &payload["components"][entity];
            assert_eq!(
                component["unique_id"],
                format!("charging_station_left_{entity}").as_str()
            );
            assert_eq!(
                component["default_entity_id"],
                format!(
                    "{platform}.charging_station_left_{}",
                    entity.replace('-', "_")
                )
                .as_str()
            );
        }
        let current = &payload["components"]["charging_current"];
        assert_eq!(current["device_class"], "current");
        assert_eq!(current["max"], 32000.0);
        assert_eq!(current["mode"], "slider");
        handle.stop().await;
    }
}
