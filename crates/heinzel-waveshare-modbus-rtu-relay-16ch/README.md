# heinzel-waveshare-modbus-rtu-relay-16ch

Integration for the [Waveshare Modbus RTU Relay 16CH][product]: switches its
relays via Modbus RTU and runs the board as a heinzel device, announced to
Home Assistant with one switch per relay.

```sh
heinzel-waveshare-modbus-rtu-relay-16ch heinzel-waveshare-modbus-rtu-relay-16ch.toml
```

The configuration is described in [`config.example.toml`](config.example.toml).
`RUST_LOG` sets the log level (default `info`).

## Entities

Topics start with the device ID (`id` in `[device]` in the configuration). Each configured
relay is one switch, `<id>/state/<entity ID>`, with the payloads `true` and
`false`; commands go to `<id>/command/<entity ID>`. The entity ID is
`relay_<channel>` unless set with `id`. Without relays in the configuration,
all 16 are announced.

A command switches the relay right away. The states are read from the board
every `poll_interval`, so they follow the board, e.g. when a power cut
switched all relays off. The integration exits on a Modbus error, after
publishing `offline`; the supervisor (systemd) restarts it.

The board's registers are described in the [Waveshare wiki][wiki].

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE)
or [MIT license](LICENSE-MIT) at your option.

[product]: https://www.waveshare.com/Modbus-RTU-Relay-16CH.htm
[wiki]: https://www.waveshare.com/wiki/Modbus_RTU_Relay_16CH
