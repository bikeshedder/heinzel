# heinzel-mqtt

MQTT transport for heinzel. It knows nothing about devices, Homie or Home
Assistant; those build on top of it.

- **Supervised connection:** never gives up on errors, reconnects with
  exponential backoff and restores all subscriptions after every reconnect.
  Connection state and events (`Connected`, `Disconnected`, `Closed`) tell
  the application when to republish.
- **Last will** set on connect; dropping the client without a clean
  disconnect lets the broker publish it.
- **Routing:** any number of subscriptions, also to overlapping filters.
  Subscriptions to the same filter share one MQTT subscription; the last one
  to be dropped unsubscribes.
- **Backpressure:** each subscription buffers a bounded number of messages
  and drops the oldest when full, so a slow consumer never blocks the
  connection.
- **Codecs:** `Plain` (`Display`/`FromStr`), `Json` (serde) and `Raw`.
- **Retained reads:** `get` waits for the retained message of a topic, with a
  timeout.
- **In-memory broker** for tests, with the same `Client` API.

Built on `rumqttc` (MQTT 3.1.1, clean sessions) and tokio; no `rumqttc` types
in the public API.

## Example

```rust
use std::time::Duration;
use heinzel_mqtt::{MemoryBroker, Options, Plain, QoS};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), heinzel_mqtt::Error> {
    // With a broker: let client = Client::connect(&Options::new("example", "localhost"));
    let broker = MemoryBroker::new();
    let client = broker.connect(&Options::new("example", "memory"));

    let mut power = client.subscribe_value::<Plain<f64>>("meter/+/power", QoS::AtLeastOnce).await?;
    client.publish_value::<Plain<f64>>("meter/main/power", &1234.5, QoS::AtLeastOnce, false).await?;

    let received = power.recv().await.unwrap();
    assert_eq!(received.topic, "meter/main/power");
    assert_eq!(received.value, 1234.5);

    client.publish("wallbox/enabled", "true", QoS::AtLeastOnce, true).await?;
    let enabled = client.get_value::<Plain<bool>>("wallbox/enabled", Duration::from_secs(1)).await?;
    assert_eq!(enabled, Some(true));

    client.disconnect().await;
    Ok(())
}
```

## Configuration

`Options` can be read from a config file; durations are in seconds:

```toml
host = "localhost"
port = 1883
client_id = "heinzel-keba-p30"
username = "heinzel"
password = "secret"
keep_alive = 30
reconnect_min = 1
reconnect_max = 60
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
