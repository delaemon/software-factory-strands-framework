//! The whole pipeline over loopback HTTP: queue, API and worker in one test
//! process, each on its own ephemeral port, with real time.
//!
//! The crash test is the point of the architecture: the worker "dies" after
//! the transition was applied and before the ack, the lease expires, the
//! message is redelivered, and the order still moves exactly once.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use orders_api::queue_events;
use orders_queue::broker::{Broker, BrokerOptions};
use orders_queue::client::QueueClient;
use orders_queue::http::QueueState;
use orders_queue::{id_generator, system_clock};
use orders_worker::inventory::{Inventory, default_stock};
use orders_worker::worker::{BeforeAck, WorkerDeps};
use orders_worker::{HttpApi, run};
use serde_json::{Value, json};

struct Stack {
    api: String,
    queue: QueueClient,
    stop: Arc<tokio::sync::Notify>,
}

async fn serve(app: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

async fn stack(visibility_ms: i64, before_ack: Option<BeforeAck>) -> Stack {
    let queue_state = QueueState {
        broker: Arc::new(Mutex::new(Broker::new(BrokerOptions::new(id_generator("msg"))))),
        clock: system_clock(),
    };
    let queue_url = serve(orders_queue::http::router(queue_state)).await;
    let api_state = orders_api::state(queue_events(QueueClient::new(&queue_url)), system_clock(), id_generator("ord"));
    let api_url = serve(orders_api::routes::router(api_state)).await;

    let stop = Arc::new(tokio::sync::Notify::new());
    let deps = WorkerDeps {
        queue: QueueClient::new(&queue_url),
        api: HttpApi::new(&api_url),
        inventory: Mutex::new(Inventory::new(default_stock())),
        visibility_ms,
        batch: 10,
        before_ack,
    };
    let s = stop.clone();
    tokio::spawn(async move { run(&deps, Duration::from_millis(20), async move { s.notified().await }).await });
    Stack { api: api_url, queue: QueueClient::new(&queue_url), stop }
}

async fn create(stack: &Stack, key: &str, sku: &str) -> Value {
    let r = reqwest::Client::new()
        .post(format!("{}/orders", stack.api))
        .header("idempotency-key", key)
        .json(&json!({"customerId": "c1", "currency": "USD", "lines": [{"sku": sku, "quantity": 2}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 201);
    r.json().await.unwrap()
}

async fn order(stack: &Stack, id: &str) -> Value {
    reqwest::get(format!("{}/orders/{id}", stack.api)).await.unwrap().json().await.unwrap()
}

/// Wait until the order leaves `pending` (or fail after 10s).
async fn settled(stack: &Stack, id: &str) -> Value {
    for _ in 0..500 {
        let o = order(stack, id).await;
        if o["state"] != "pending" {
            return o;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("order {id} never left pending");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_order_is_reserved_end_to_end() {
    let s = stack(30_000, None).await;
    let created = create(&s, "e2e-1", "WIDGET").await;
    let o = settled(&s, created["id"].as_str().unwrap()).await;
    assert_eq!(o["state"], "reserved");
    assert_eq!(o["history"].as_array().unwrap().len(), 1);
    s.stop.notify_one();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn out_of_stock_is_cancelled_with_its_reason() {
    let s = stack(30_000, None).await;
    let created = create(&s, "e2e-2", "RARE-ITEM").await;
    let o = settled(&s, created["id"].as_str().unwrap()).await;
    assert_eq!(o["state"], "cancelled");
    assert_eq!(o["cancelReason"], "out_of_stock");
    s.stop.notify_one();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crash_before_ack_still_moves_the_order_exactly_once() {
    let crashed = Arc::new(AtomicBool::new(false));
    let c = crashed.clone();
    // Crash on the first delivery only.
    let hook: BeforeAck = Box::new(move |_| c.swap(true, Ordering::SeqCst));
    let s = stack(300, Some(hook)).await;
    let created = create(&s, "e2e-3", "GADGET").await;
    let id = created["id"].as_str().unwrap();

    // Applied on the first delivery, then redelivered after the lease expired.
    let mut o = settled(&s, id).await;
    for _ in 0..200 {
        if o["transitionReplays"].as_u64().unwrap_or(0) >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        o = order(&s, id).await;
    }
    assert!(crashed.load(Ordering::SeqCst), "the fault was injected");
    assert_eq!(o["state"], "reserved");
    assert_eq!(o["history"].as_array().unwrap().len(), 1, "exactly one transition");
    assert!(o["transitionReplays"].as_u64().unwrap() >= 1, "the redelivery was recognised as a replay");
    assert_eq!(o["version"], 1);

    // And the redelivery was acked: nothing left in flight, nothing dead.
    let mut stats = s.queue.stats("order.created").await.unwrap();
    for _ in 0..100 {
        if stats.acked == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        stats = s.queue.stats("order.created").await.unwrap();
    }
    assert_eq!((stats.acked, stats.inflight, stats.dead_lettered), (1, 0, 0));
    s.stop.notify_one();
}
