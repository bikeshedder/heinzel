# heinzel-sml

Integration for electricity meters that send SML telegrams (most German
smart meters), read with an optical reading head on a serial port. Runs the
meter as a heinzel device, announced to Home Assistant.

```sh
heinzel-sml heinzel-sml.toml
```

The configuration is described in [`config.example.toml`](config.example.toml).
`RUST_LOG` sets the log level (default `info`).

## Entities

Topics start with the device ID (`id` in `[device]` in the configuration). Payloads are
plain numbers.

| Entity | Topic | OBIS | Unit |
|---|---|---|---|
| Energy import | `<id>/state/energy_import` | 1.8.0 | Wh |
| Energy export | `<id>/state/energy_export` | 2.8.0 | Wh |
| Power | `<id>/state/power` | 16.7.0 | W, negative while feeding in |

Values are scaled with the scaler the meter sends. Only changes are
published. Meters that don't send a value (e.g. 2.8.0 without a feed-in)
leave its topic empty.

The integration exits when the serial port fails, after publishing
`offline`; the supervisor (systemd) restarts it.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE)
or [MIT license](LICENSE-MIT) at your option.
