# heinzel-ds18b20

Integration for DS18B20 1-Wire thermometers: reads them through the Linux
`w1` driver and runs them as one heinzel device, announced to Home Assistant.

```sh
heinzel-ds18b20 heinzel-ds18b20.toml
```

The configuration is described in [`config.example.toml`](config.example.toml).
`RUST_LOG` sets the log level (default `info`).

## Entities

Topics start with the device ID (`id` in `[device]` in the configuration). Each configured
sensor is one entity, `<id>/state/<entity ID>`, whose entity ID is the sensor's
serial number unless set with `id`. Payloads are plain numbers in °C.

Every `interval` the integration starts a conversion of all sensors on the
bus master (`therm_bulk_read`) and then reads each sensor's `temperature`.
A sensor that can't be read is logged and skipped; the others are still
published.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE)
or [MIT license](LICENSE-MIT) at your option.
