use std::sync::Mutex;
use std::time::Duration;

use orders_queue::client::QueueClient;
use orders_worker::inventory::{Inventory, default_stock};
use orders_worker::worker::WorkerDeps;
use orders_worker::{HttpApi, run};

#[tokio::main]
async fn main() {
    let queue_url = std::env::var("QUEUE_URL").unwrap_or_else(|_| "http://127.0.0.1:4001".into());
    let api_url = std::env::var("API_URL").unwrap_or_else(|_| "http://127.0.0.1:4000".into());
    let deps = WorkerDeps {
        queue: QueueClient::new(&queue_url),
        api: HttpApi::new(&api_url),
        inventory: Mutex::new(Inventory::new(default_stock())),
        visibility_ms: 30_000,
        batch: 10,
        before_ack: None,
    };
    eprintln!("orders-worker polling {queue_url}");
    run(&deps, Duration::from_millis(200), async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await;
}
