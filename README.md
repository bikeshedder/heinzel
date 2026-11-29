# Heinzel - general purpose home automation system

## About

Heinzel is a set of applications written in the Rust programming language
for automating your home. It started out as an energy management system and
energy management is still one of its main use cases, but the project is not
limited to it: any sensor, actuator or device that can be talked to from a
small Linux box is fair game.

The services typically run on a Raspberry PI with a CAN HAT and some Relais.

All communication is done via MQTT and the services are written following
the [Unix philosophy](https://en.wikipedia.org/wiki/Unix_philosophy).
Devices are exposed to [Home Assistant](https://www.home-assistant.io/) via
MQTT discovery.

## Crates

All crates live in the [`crates/`](crates/) directory:

| Crate | Description |
| --- | --- |
| `heinzel-core` | Core types (units, sensors, actuators, heating) |
| `legacy-mqtt` | Shared MQTT client and configuration (legacy, to be replaced by `heinzel-mqtt`) |
| `legacy-hass` | Home Assistant MQTT discovery and state publishing (legacy, to be replaced by `heinzel-hass`) |
| `heinzel-control` | Control logic (work in progress, not part of the workspace yet) |
| `heinzel-timescaledb` | Records MQTT topics into TimescaleDB |
| `heinzel-bg-etech-ds100` | Adapter for the B+G E-Tech DS100 energy meter |
| `heinzel-sml` | Adapter for SML (Smart Message Language) energy meters |
| `heinzel-sunspec` | Adapter for SunSpec compatible solar inverters |
| `heinzel-keba-p30` | Adapter for the Keba KeContact P30 charging station |
| `heinzel-keba-p30-rest` | REST API for the Keba KeContact P30 (work in progress, not part of the workspace yet) |
| `heinzel-ds18b20` | Adapter for DS18B20 1-Wire temperature sensors |
| `heinzel-waveshare-modbus-rtu-relay-16ch` | Adapter for the Waveshare Modbus RTU Relay 16CH |

## Installation instructions

There are none yet. This project is still very much work in progress.

## My Hardware

- Raspberry PI 4 8 GB
- [Waveshare Isolated RS485 CAN HAT (B)](https://www.amazon.de/dp/B0BKKZG6C4)
- [Waveshare Modbus RTU 16-Ch Relay
  Module](https://www.amazon.de/dp/B0C9M7YL93)
- [Keba KeConnect P30
  x-series](https://www.keba.com/de/emobility/products/x-series/x-serie)
- [SolarEdge
SE25K Inverter](https://www.solaredge.com/en/products/residential/pv-inverters/solaredge-home-wave-inverters)

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
