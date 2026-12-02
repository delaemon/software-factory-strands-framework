//! orders-worker: leases `order.created`, reserves stock, and asks the API to
//! move the order on.

pub mod inventory;
pub mod messages;
pub mod worker;

use std::time::Duration;

use orders_queue::broker::{Delivery, NackOptions};
use orders_queue::client::QueueClient;
use serde_json::Value;

use crate::worker::{ApiPort, QueuePort, WorkerDeps, poll_once};

impl QueuePort for QueueClient {
    async fn lease(&self, topic: &str, max: usize, visibility_ms: i64) -> Result<Vec<Delivery>, String> {
        QueueClient::lease(self, topic, max, visibility_ms).await
    }
    async fn ack(&self, lease_id: &str) -> Result<String, String> {
        QueueClient::ack(self, lease_id).await
    }
    async fn nack(&self, lease_id: &str, opts: NackOptions) -> Result<String, String> {
        QueueClient::nack(self, lease_id, opts).await
    }
}

/// The API over HTTP.
#[derive(Clone)]
pub struct HttpApi {
    base: String,
    http: reqwest::Client,
}

impl HttpApi {
    pub fn new(base_url: &str) -> Self {
        Self { base: base_url.trim_end_matches('/').to_string(), http: reqwest::Client::new() }
    }
}

impl ApiPort for HttpApi {
    async fn transition(&self, order_id: &str, body: Value) -> Result<(u16, Value), String> {
        let r = self
            .http
            .post(format!("{}/internal/orders/{order_id}/transitions", self.base))
            .json(&body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = r.status().as_u16();
        Ok((status, r.json().await.unwrap_or(Value::Null)))
    }
}

/// Poll until `stop` resolves. Idle polls wait `idle`; errors are logged and retried.
pub async fn run<Q: QueuePort, A: ApiPort>(
    deps: &WorkerDeps<Q, A>,
    idle: Duration,
    stop: impl std::future::Future<Output = ()>,
) {
    tokio::pin!(stop);
    loop {
        let handled = match poll_once(deps).await {
            Ok(outcomes) => outcomes.len(),
            Err(e) => {
                eprintln!("orders-worker: lease failed: {e}");
                0
            }
        };
        if handled == 0 {
            tokio::select! {
                () = &mut stop => return,
                () = tokio::time::sleep(idle) => {}
            }
        }
    }
}
