# heinzel-timescaledb

Records the values of MQTT topics in PostgreSQL with the TimescaleDB
extension: one hypertable per series with the time of arrival and the value,
optionally with continuous aggregates of a counter's daily and hourly
increase (`<table>_day_by_day`, `<table>_hour_by_hour`).

```sh
heinzel-timescaledb heinzel-timescaledb.toml
```

The configuration is described in [`config.example.toml`](config.example.toml).
`RUST_LOG` sets the log level (default `info`).

Tables, views and policies are created on start if they don't exist. Only
live messages are recorded: a retained message carries an older value than
the time it would be recorded at, and a payload that isn't a number is
logged and skipped. The service exits on a database error; the supervisor
(systemd) restarts it.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE)
or [MIT license](LICENSE-MIT) at your option.
