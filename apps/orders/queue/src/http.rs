//! The queue's HTTP surface.
//!
//! ```text
//! POST /topics/:topic/messages   {payload, headers?}            -> 201 StoredMessage
//! POST /topics/:topic/lease      {max?, visibilityMs?}          -> 200 {deliveries}
//! POST /leases/:lease/ack                                       -> 200 {result} | 404
//! POST /leases/:lease/nack       {delayMs?, reject?}            -> 200 {result} | 404
//! GET  /topics/:topic/stats                                     -> 200 TopicStats
//! GET  /topics/:topic/dead-letters                              -> 200 {messages}
//! GET  /healthz
//! ```

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::Clock;
use crate::broker::{AckResult, Broker, NackOptions, NackResult};

#[derive(Clone)]
pub struct QueueState {
    pub broker: Arc<Mutex<Broker>>,
    pub clock: Clock,
}

#[derive(Deserialize)]
struct PublishBody {
    payload: Value,
    #[serde(default)]
    headers: BTreeMap<String, String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct LeaseBody {
    max: Option<usize>,
    visibility_ms: Option<i64>,
}

fn with_broker<T>(s: &QueueState, f: impl FnOnce(&mut Broker, i64) -> T) -> T {
    let now = (s.clock)();
    let mut b = s.broker.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    f(&mut b, now)
}

async fn publish(State(s): State<QueueState>, Path(topic): Path<String>, Json(body): Json<PublishBody>) -> Response {
    let m = with_broker(&s, |b, now| b.publish(&topic, body.payload, body.headers, now));
    (StatusCode::CREATED, Json(m)).into_response()
}

async fn lease(State(s): State<QueueState>, Path(topic): Path<String>, body: Option<Json<LeaseBody>>) -> Response {
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let max = body.max.unwrap_or(1).clamp(1, 100);
    let deliveries = with_broker(&s, |b, now| b.lease(&topic, max, body.visibility_ms, now));
    Json(json!({ "deliveries": deliveries })).into_response()
}

async fn ack(State(s): State<QueueState>, Path(lease_id): Path<String>) -> Response {
    match with_broker(&s, |b, now| b.ack(&lease_id, now)) {
        AckResult::Acked => Json(json!({"result": "acked"})).into_response(),
        AckResult::UnknownLease => (StatusCode::NOT_FOUND, Json(json!({"result": "unknown_lease"}))).into_response(),
    }
}

async fn nack(State(s): State<QueueState>, Path(lease_id): Path<String>, body: Option<Json<NackOptions>>) -> Response {
    let opts = body.map(|Json(b)| b).unwrap_or_default();
    match with_broker(&s, |b, now| b.nack(&lease_id, opts, now)) {
        NackResult::UnknownLease => (StatusCode::NOT_FOUND, Json(json!({"result": "unknown_lease"}))).into_response(),
        r => Json(json!({ "result": r })).into_response(),
    }
}

async fn stats(State(s): State<QueueState>, Path(topic): Path<String>) -> Response {
    Json(with_broker(&s, |b, now| b.stats(&topic, now))).into_response()
}

async fn dead_letters(State(s): State<QueueState>, Path(topic): Path<String>) -> Response {
    Json(json!({ "messages": with_broker(&s, |b, now| b.dead_letters(&topic, now)) })).into_response()
}

pub fn router(state: QueueState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { Json(json!({"status": "ok", "service": "orders-queue"})) }))
        .route("/topics/{topic}/messages", post(publish))
        .route("/topics/{topic}/lease", post(lease))
        .route("/topics/{topic}/stats", get(stats))
        .route("/topics/{topic}/dead-letters", get(dead_letters))
        .route("/leases/{lease}/ack", post(ack))
        .route("/leases/{lease}/nack", post(nack))
        .with_state(state)
}
