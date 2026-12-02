//! HTTP client for the queue, used by the API (publish) and the worker
//! (lease / ack / nack).

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::broker::{Delivery, NackOptions, TopicStats};

#[derive(Clone)]
pub struct QueueClient {
    base: String,
    http: reqwest::Client,
}

impl QueueClient {
    pub fn new(base_url: &str) -> Self {
        Self { base: base_url.trim_end_matches('/').to_string(), http: reqwest::Client::new() }
    }

    async fn post(&self, path: &str, body: Value) -> Result<(u16, Value), String> {
        let r = self.http.post(format!("{}{path}", self.base)).json(&body).send().await.map_err(|e| e.to_string())?;
        let status = r.status().as_u16();
        let body = r.json::<Value>().await.unwrap_or(Value::Null);
        Ok((status, body))
    }

    pub async fn publish(
        &self,
        topic: &str,
        payload: Value,
        headers: BTreeMap<String, String>,
    ) -> Result<String, String> {
        let (status, body) =
            self.post(&format!("/topics/{topic}/messages"), json!({"payload": payload, "headers": headers})).await?;
        if status != 201 {
            return Err(format!("queue answered {status} to publish"));
        }
        Ok(body["id"].as_str().unwrap_or_default().to_string())
    }

    pub async fn lease(&self, topic: &str, max: usize, visibility_ms: i64) -> Result<Vec<Delivery>, String> {
        let (status, body) =
            self.post(&format!("/topics/{topic}/lease"), json!({"max": max, "visibilityMs": visibility_ms})).await?;
        if status != 200 {
            return Err(format!("queue answered {status} to lease"));
        }
        serde_json::from_value(body["deliveries"].clone()).map_err(|e| e.to_string())
    }

    /// The broker's answer: `acked` or `unknown_lease`.
    pub async fn ack(&self, lease_id: &str) -> Result<String, String> {
        let (_, body) = self.post(&format!("/leases/{lease_id}/ack"), json!({})).await?;
        Ok(body["result"].as_str().unwrap_or("unknown").to_string())
    }

    pub async fn nack(&self, lease_id: &str, opts: NackOptions) -> Result<String, String> {
        let body = serde_json::to_value(opts).map_err(|e| e.to_string())?;
        let (_, body) = self.post(&format!("/leases/{lease_id}/nack"), body).await?;
        Ok(body["result"].as_str().unwrap_or("unknown").to_string())
    }

    pub async fn stats(&self, topic: &str) -> Result<TopicStats, String> {
        let r = self.http.get(format!("{}/topics/{topic}/stats", self.base)).send().await.map_err(|e| e.to_string())?;
        r.json().await.map_err(|e| e.to_string())
    }
}
