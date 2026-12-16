# heinzel-bg-etech-ds100

Integration for the B+G E-Tech DS100 energy meter: reads it via Modbus RTU
and runs it as a heinzel device, announced to Home Assistant.

```sh
heinzel-bg-etech-ds100 heinzel-bg-etech-ds100.toml
```

The configuration is described in [`config.example.toml`](config.example.toml).
`RUST_LOG` sets the log level (default `info`).

## Entities

Topics start with the device ID (`id` in `[device]` in the configuration). Payloads are
plain numbers.

| Entity | Topic | Unit | Register |
|---|---|---|---|
| Energy | `<id>/state/energy` | Wh | `0x010E` (10 Wh) |
| Power | `<id>/state/power` | W | `0x0420` |

Only changes are published. The integration exits on a Modbus error, after
publishing `offline`; the supervisor (systemd) restarts it.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE)
or [MIT license](LICENSE-MIT) at your option.
