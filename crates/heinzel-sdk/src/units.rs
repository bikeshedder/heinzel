//! Device classes implied by units.

use heinzel_hass::Unit;

/// The device class a unit implies, if it is unambiguous: every unit of
/// `UnitOfPower` means `power`, but a unit of `UnitOfVolume` may be `volume`,
/// `volume_storage`, `gas` or `water`, so that one has to be explicit.
///
/// The names are Home Assistant's sensor device classes.
// TODO: generate from `DEVICE_CLASS_UNITS` in Home Assistant's
// `sensor/const.py` (xtask) instead of keeping this list by hand.
pub(crate) fn device_class(unit: &Unit) -> Option<&'static str> {
    Some(match unit {
        Unit::ApparentPower(_) => "apparent_power",
        Unit::Area(_) => "area",
        Unit::BloodGlucoseConcentration(_) => "blood_glucose_concentration",
        Unit::Conductivity(_) => "conductivity",
        Unit::DataRate(_) => "data_rate",
        Unit::ElectricCurrent(_) => "current",
        Unit::ElectricPotential(_) => "voltage",
        // `energy_storage` uses the same units; stored energy has to say so.
        Unit::Energy(_) => "energy",
        Unit::EnergyDistance(_) => "energy_distance",
        Unit::Frequency(_) => "frequency",
        Unit::Information(_) => "data_size",
        Unit::Irradiance(_) => "irradiance",
        Unit::Length(_) => "distance",
        Unit::Mass(_) => "weight",
        Unit::Power(_) => "power",
        Unit::PrecipitationDepth(_) => "precipitation",
        Unit::ReactiveEnergy(_) => "reactive_energy",
        Unit::ReactivePower(_) => "reactive_power",
        Unit::SoundPressure(_) => "sound_pressure",
        Unit::Temperature(_) => "temperature",
        Unit::Time(_) => "duration",
        Unit::VolumeFlowRate(_) => "volume_flow_rate",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use heinzel_hass::{
        sensor::SensorDeviceClass,
        unit::{UnitOfElectricCurrent, UnitOfPower, UnitOfVolume},
    };

    use super::*;

    #[test]
    fn known_to_home_assistant() {
        let units: [Unit; 3] = [
            UnitOfPower::Watt.into(),
            UnitOfElectricCurrent::Milliampere.into(),
            heinzel_hass::unit::UnitOfTemperature::Celsius.into(),
        ];
        for unit in &units {
            let class = device_class(unit).unwrap();
            let parsed: SensorDeviceClass = class.parse().unwrap();
            assert!(
                !matches!(parsed, SensorDeviceClass::Other(_)),
                "{class} is not a sensor device class"
            );
        }
    }

    #[test]
    fn ambiguous_units_imply_nothing() {
        assert_eq!(device_class(&UnitOfVolume::Liters.into()), None);
        assert_eq!(
            device_class(&heinzel_hass::unit::UnitOfRatio::Percentage.into()),
            None
        );
    }
}
