//! A simulated KEBA P30 wallbox, defined with heinzel-sdk.
//!
//! Runs against an in-memory broker and sends itself a few commands. Set
//! `MQTT_HOST` (and optionally `MQTT_PORT`) to use a real broker instead and
//! watch it with
//! `mosquitto_sub -v -t 'keba_garage/#' -t 'homeassistant/#'`.
//!
//! ```sh
//! cargo run -p heinzel-sdk --example wallbox
//! ```

use std::time::Duration;

use heinzel_sdk::{
    Button, Category, Control, Device, Info, Running, Sensor, Settings,
    mqtt::{Client, MemoryBroker, QoS},
    vocabulary::unit::{UnitOfElectricCurrent, UnitOfEnergy, UnitOfPower},
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum ChargingState {
    StartUp,
    NotReady,
    Ready,
    Active,
    Error,
    Suspended,
}

heinzel_sdk::value_enum!(ChargingState {
    StartUp => "start-up",
    NotReady => "not-ready",
    Ready => "ready",
    Active => "active",
    Error => "error",
    Suspended => "suspended",
});

/// What others can ask the wallbox to do.
#[derive(Debug, PartialEq)]
enum WallboxCommand {
    /// Allow charging at all.
    Enable(bool),
    /// The maximum charging current.
    SetCurrent(u16),
    /// Release the plug.
    UnlockPlug,
}

/// The wallbox: static information and entities, once, typed, no topics.
#[derive(Device)]
#[device(manufacturer = "KEBA", model = "P30", command = WallboxCommand)]
struct Wallbox {
    #[entity(name = "Charging state")]
    charging_state: Sensor<ChargingState>,
    #[entity(name = "Power", unit = UnitOfPower::Watt)]
    active_power: Sensor<f64>,
    #[entity(name = "Total energy", unit = UnitOfEnergy::KiloWattHour)]
    total_energy: Sensor<f64>,
    #[entity(name = "Charging enabled", command = WallboxCommand::Enable, restore_or = true)]
    enabled: Control<bool>,
    #[entity(
        name = "Charging current",
        command = WallboxCommand::SetCurrent,
        restore_or = 16000,
        unit = UnitOfElectricCurrent::Milliampere,
        range = 6000..=16000,
        step = 100,
        category = Category::Config,
    )]
    charging_current: Control<u16>,
    #[entity(name = "Unlock plug", command = WallboxCommand::UnlockPlug)]
    unlock_plug: Button,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    // Information known only at runtime, from the configuration and the
    // hardware (its report 1). It wins over `#[device(...)]`.
    let hardware = Info::new()
        .model("P30 X")
        .serial_number("22011234")
        .sw_version("3.10.57");
    let builder = Wallbox::builder("keba_garage")
        .name("Wallbox Garage")
        .configuration_url("http://192.0.2.10/")
        .info(hardware);

    // Start: connect, restore, subscribe, announce.
    let broker = MemoryBroker::new();
    let settings = match std::env::var("MQTT_HOST") {
        Ok(host) => match std::env::var("MQTT_PORT") {
            Ok(port) => Settings::new(host).port(port.parse()?),
            Err(_) => Settings::new(host),
        },
        Err(_) => Settings::memory(&broker),
    };
    let Running {
        entities: wallbox,
        mut commands,
        handle,
    } = builder.start(settings.home_assistant()).await?;

    // Someone else (Home Assistant, a controller, mosquitto_pub) sends
    // commands.
    let remote = handle.client().clone();
    tokio::spawn(async move {
        for (topic, payload) in [
            ("keba_garage/command/charging_current", "10000"),
            ("keba_garage/command/charging_current", "20000"),
            ("keba_garage/command/enabled", "false"),
            ("keba_garage/command/unlock_plug", "PRESS"),
        ] {
            tokio::time::sleep(Duration::from_millis(300)).await;
            println!("> {topic} {payload}");
            let _ = remote
                .publish(topic, payload, QoS::AtLeastOnce, false)
                .await;
        }
    });

    // The integration loop: poll the hardware, apply commands. The restored
    // values of `enabled` and `charging_current` arrive first.
    let mut poll = tokio::time::interval(Duration::from_millis(200));
    let mut kwh = 1234.5;
    let deadline = tokio::time::sleep(Duration::from_secs(2));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = poll.tick() => {
                let on = wallbox.enabled.get() == Some(true);
                let watts = if on { 11_000.0 } else { 0.0 };
                kwh += watts / 1000.0 / 3600.0 * 0.2;
                wallbox.charging_state.publish(if on { ChargingState::Active } else { ChargingState::Suspended });
                wallbox.active_power.publish(watts);
                wallbox.total_energy.publish((kwh * 1000.0_f64).round() / 1000.0);
            }
            Some(command) = commands.recv() => match command {
                WallboxCommand::Enable(on) => {
                    println!("< enable = {on}");
                    // write_register(ENABLE_CHARGING_STATION, on) …
                    wallbox.enabled.publish(on);
                }
                WallboxCommand::SetCurrent(milliamps) => {
                    println!("< charging current = {milliamps} mA");
                    // write_register(SET_CHARGING_CURRENT, milliamps) …
                    wallbox.charging_current.publish(milliamps);
                }
                WallboxCommand::UnlockPlug => println!("< unlock plug"),
            },
            _ = &mut deadline => break,
        }
    }

    show_retained(handle.client(), "keba_garage").await;
    handle.stop().await;
    Ok(())
}

/// Prints what other programs see on the broker.
async fn show_retained(client: &Client, device: &str) {
    let mut all = client
        .subscribe(format!("{device}/#"), QoS::AtLeastOnce)
        .await
        .expect("subscribe");
    println!("\nretained on the broker:");
    while let Ok(Some(message)) = tokio::time::timeout(Duration::from_millis(100), all.recv()).await
    {
        let payload = String::from_utf8_lossy(&message.payload);
        let shown = if payload.len() > 120 {
            format!("{}…", &payload[..120])
        } else {
            payload.into_owned()
        };
        println!("  {} = {shown}", message.topic);
    }
}
