use orders_api::{queue_events, routes::router, state};
use orders_queue::client::QueueClient;
use orders_queue::{id_generator, system_clock};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let port = std::env::var("PORT").unwrap_or_else(|_| "4000".into());
    let queue_url = std::env::var("QUEUE_URL").unwrap_or_else(|_| "http://127.0.0.1:4001".into());
    let s = state(queue_events(QueueClient::new(&queue_url)), system_clock(), id_generator("ord"));
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await?;
    eprintln!("orders-api listening on {}", listener.local_addr()?);
    axum::serve(listener, router(s)).await
}
