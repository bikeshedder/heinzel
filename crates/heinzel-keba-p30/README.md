# heinzel-keba-p30

Integration for the KEBA KeContact P30 wallbox: reads it via Modbus TCP
and runs it as a heinzel device, announced to Home Assistant.

```sh
heinzel-keba-p30 heinzel-keba-p30-left.toml
```

The configuration is described in [`config.example.toml`](config.example.toml).
One process per wallbox. `RUST_LOG` sets the log level (default `info`).

## Entities

Topics start with the device ID (`id` in `[device]` in the configuration). Payloads are
plain text.

| Entity | Topic | Payload |
|---|---|---|
| Charging state | `<id>/state/charging_state` | `start-up`, `not-ready`, `ready`, `active`, `error`, `suspended` |
| Cable state | `<id>/state/cable_state` | `no-cable`, `charging-station`, `charging-station-locked`, `vehicle`, `vehicle-locked` |
| Power | `<id>/state/active_power` | W |
| Total energy | `<id>/state/total_energy` | Wh |
| Charging enabled | `<id>/state/enabled`, set via `<id>/command/enabled` | `true`, `false` |
| Charging current | `<id>/state/charging_current`, set via `<id>/command/charging_current` | mA, 6000 up to the wallbox's maximum, steps of 100 |

`<id>/availability` is `online` while the integration runs.

**Charging enabled** is kept by the integration, not by the wallbox: while
it is `false`, a charge that starts is suspended; once it is `true`, a
suspended charge resumes. When the vehicle leaves, the wallbox is switched
on again. Both settings are restored on start from their retained values;
the defaults are `true` and the wallbox's maximum current. If the broker is
unreachable at start, the defaults are applied until it is reachable.

The integration exits on a Modbus error, after publishing `offline`; the
supervisor (systemd) restarts it.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE)
or [MIT license](LICENSE-MIT) at your option.
