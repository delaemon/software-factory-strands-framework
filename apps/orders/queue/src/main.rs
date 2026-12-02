use std::sync::{Arc, Mutex};

use orders_queue::broker::{Broker, BrokerOptions};
use orders_queue::http::{QueueState, router};
use orders_queue::{id_generator, system_clock};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let port = std::env::var("PORT").unwrap_or_else(|_| "4001".into());
    let state = QueueState {
        broker: Arc::new(Mutex::new(Broker::new(BrokerOptions::new(id_generator("msg"))))),
        clock: system_clock(),
    };
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await?;
    eprintln!("orders-queue listening on {}", listener.local_addr()?);
    axum::serve(listener, router(state)).await
}
