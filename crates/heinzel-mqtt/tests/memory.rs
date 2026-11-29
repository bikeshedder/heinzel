//! The client against the in-memory broker.

use std::time::Duration;

use heinzel_mqtt::{ConnectionState, Error, Json, LastWill, MemoryBroker, Options, Plain, QoS};

const SHORT: Duration = Duration::from_millis(50);

fn options(client_id: &str) -> Options {
    Options::new(client_id, "memory")
}

#[tokio::test]
async fn publish_and_subscribe_with_wildcards() {
    let broker = MemoryBroker::new();
    let a = broker.connect(&options("a"));
    let b = broker.connect(&options("b"));
    let mut sub = a
        .subscribe("meter/+/power", QoS::AtLeastOnce)
        .await
        .unwrap();
    b.publish("meter/main/power", "100", QoS::AtLeastOnce, false)
        .await
        .unwrap();
    b.publish("meter/main/energy", "5", QoS::AtLeastOnce, false)
        .await
        .unwrap();
    let message = sub.recv().await.unwrap();
    assert_eq!(message.topic, "meter/main/power");
    assert_eq!(message.payload, "100");
    assert!(!message.retain);
    assert!(sub.try_recv().is_none());
}

#[tokio::test]
async fn retained_messages() {
    let broker = MemoryBroker::new();
    let client = broker.connect(&options("a"));
    client
        .publish("state", "on", QoS::AtLeastOnce, true)
        .await
        .unwrap();
    assert_eq!(broker.retained("state").unwrap().payload, "on");

    let mut sub = client.subscribe("state", QoS::AtLeastOnce).await.unwrap();
    let message = sub.recv().await.unwrap();
    assert_eq!(message.payload, "on");
    assert!(message.retain, "sent because of the subscription");

    client
        .publish("state", "off", QoS::AtLeastOnce, true)
        .await
        .unwrap();
    let message = sub.recv().await.unwrap();
    assert_eq!(message.payload, "off");
    assert!(!message.retain, "forwarded live");

    // An empty retained payload deletes the retained message.
    client
        .publish("state", "", QoS::AtLeastOnce, true)
        .await
        .unwrap();
    assert!(broker.retained("state").is_none());
}

#[tokio::test]
async fn get_retained_value() {
    let broker = MemoryBroker::new();
    let client = broker.connect(&options("a"));
    assert_eq!(client.get("missing", SHORT).await.unwrap(), None);
    client
        .publish_value::<Plain<u16>>("current", &6000, QoS::AtLeastOnce, true)
        .await
        .unwrap();
    let value = client
        .get_value::<Plain<u16>>("current", SHORT)
        .await
        .unwrap();
    assert_eq!(value, Some(6000));
    assert!(matches!(
        client.get_value::<Plain<bool>>("current", SHORT).await,
        Err(Error::Decode { .. })
    ));
}

#[tokio::test]
async fn typed_subscription_skips_undecodable_payloads() {
    let broker = MemoryBroker::new();
    let client = broker.connect(&options("a"));
    let mut sub = client
        .subscribe_value::<Json<Vec<u8>>>("data", QoS::AtLeastOnce)
        .await
        .unwrap();
    client
        .publish("data", "not json", QoS::AtLeastOnce, false)
        .await
        .unwrap();
    client
        .publish("data", "[1,2]", QoS::AtLeastOnce, false)
        .await
        .unwrap();
    let received = sub.recv().await.unwrap();
    assert_eq!(received.value, vec![1, 2]);

    client
        .publish("data", "x", QoS::AtLeastOnce, false)
        .await
        .unwrap();
    let err = sub.recv_result().await.unwrap().unwrap_err();
    assert_eq!(err.message.payload, "x");
}

#[tokio::test]
async fn shared_filters_unsubscribe_with_the_last_subscription() {
    let broker = MemoryBroker::new();
    let client = broker.connect(&options("a"));
    let first = client.subscribe("t", QoS::AtMostOnce).await.unwrap();
    let mut second = client.subscribe("t", QoS::AtMostOnce).await.unwrap();
    drop(first);
    client
        .publish("t", "1", QoS::AtMostOnce, false)
        .await
        .unwrap();
    assert_eq!(second.recv().await.unwrap().payload, "1");
    drop(second);

    // A new subscription to the same filter works after the last one is
    // gone.
    let mut third = client.subscribe("t", QoS::AtMostOnce).await.unwrap();
    client
        .publish("t", "2", QoS::AtMostOnce, false)
        .await
        .unwrap();
    assert_eq!(third.recv().await.unwrap().payload, "2");
}

#[tokio::test]
async fn last_will_on_drop_but_not_on_disconnect() {
    let broker = MemoryBroker::new();
    let observer = broker.connect(&options("observer"));
    let mut status = observer
        .subscribe("status/+", QoS::AtLeastOnce)
        .await
        .unwrap();

    let mut with_will = options("dropped");
    with_will.last_will = Some(LastWill::new(
        "status/dropped",
        "lost",
        QoS::AtLeastOnce,
        true,
    ));
    drop(broker.connect(&with_will));
    let message = status.recv().await.unwrap();
    assert_eq!(message.topic, "status/dropped");
    assert_eq!(message.payload, "lost");
    assert_eq!(broker.retained("status/dropped").unwrap().payload, "lost");

    let mut with_will = options("clean");
    with_will.last_will = Some(LastWill::new(
        "status/clean",
        "lost",
        QoS::AtLeastOnce,
        true,
    ));
    let client = broker.connect(&with_will);
    client.disconnect().await;
    drop(client);
    assert!(status.try_recv().is_none());
}

#[tokio::test]
async fn disconnect_closes_the_client() {
    let broker = MemoryBroker::new();
    let client = broker.connect(&options("a"));
    let mut sub = client.subscribe("t", QoS::AtMostOnce).await.unwrap();
    client.disconnect().await;
    assert_eq!(client.state(), ConnectionState::Closed);
    assert!(sub.recv().await.is_none());
    assert!(matches!(
        client.publish("t", "1", QoS::AtMostOnce, false).await,
        Err(Error::Closed)
    ));
    assert!(matches!(
        client.subscribe("t", QoS::AtMostOnce).await,
        Err(Error::Closed)
    ));
    assert!(matches!(client.wait_connected().await, Err(Error::Closed)));
}

#[tokio::test]
async fn invalid_topics_and_filters() {
    let broker = MemoryBroker::new();
    let client = broker.connect(&options("a"));
    assert!(matches!(
        client.publish("a/+", "1", QoS::AtMostOnce, false).await,
        Err(Error::InvalidTopic(_))
    ));
    assert!(matches!(
        client.subscribe("a/#/b", QoS::AtMostOnce).await,
        Err(Error::InvalidFilter(_))
    ));
    assert!(matches!(
        client.get("a/+", SHORT).await,
        Err(Error::InvalidTopic(_))
    ));
}
