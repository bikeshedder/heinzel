# heinzel-sunspec

Integration for SunSpec inverters: reads the inverter model (103) via Modbus
TCP and runs the inverter as a heinzel device, announced to Home Assistant.
Manufacturer, model, serial number and firmware version come from the
inverter's common model (1).

```sh
heinzel-sunspec heinzel-sunspec.toml
```

The configuration is described in [`config.example.toml`](config.example.toml).
`RUST_LOG` sets the log level (default `info`).

## Entities

Topics start with the device ID (`id` in `[device]` in the configuration). Payloads are
plain numbers.

| Entity | Topic | Unit | Point |
|---|---|---|---|
| Energy | `<id>/state/energy` | Wh | `WH` (lifetime production) |
| Power | `<id>/state/power` | W | `W` (AC power) |

Points the inverter doesn't implement are not published. Only changes are
published. The integration exits on a Modbus error, after publishing
`offline`; the supervisor (systemd) restarts it.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE)
or [MIT license](LICENSE-MIT) at your option.
