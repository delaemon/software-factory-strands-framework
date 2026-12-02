//! The API's HTTP surface.
//!
//! ```text
//! POST /orders                            (Idempotency-Key) -> 201 Order
//! GET  /orders?customerId=&state=                           -> 200 {orders}
//! GET  /orders/:id                                          -> 200 Order | 404
//! POST /orders/:id/cancel                                   -> 200 Order | 404 | 409
//! POST /internal/orders/:id/transitions                     -> 200 {applied, order} | 400 | 404 | 409 | 422
//! GET  /healthz
//! ```
//!
//! Errors are `application/problem+json`: `{"type": <code>, "title": <detail>, ...}`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures::future::BoxFuture;
use orders_core::state::ORDER_STATES;
use orders_core::{
    CancelReason, IdempotencyLedger, IdempotencyOutcome, OrderState, PricingPolicy, check_idempotency_key, fingerprint,
    validate_order_request,
};
use orders_queue::Clock;
use serde_json::{Value, json};

use crate::orders::{TransitionInput, TransitionOutcome, apply_transition, new_order, parse_transition_input};
use crate::store::{Order, OrderFilter, OrderStore};

pub const SERVICE_NAME: &str = "orders-api";
pub const ORDER_CREATED: &str = "order.created";

/// Publishes `order.created`. Production: the queue client; tests: a fake.
pub type OrderEvents = Arc<dyn Fn(Value) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;

/// A response the idempotency ledger can store and replay.
#[derive(Debug, Clone)]
pub struct Res {
    pub status: u16,
    pub body: Value,
    pub headers: Vec<(&'static str, String)>,
}

impl IntoResponse for Res {
    fn into_response(self) -> Response {
        let mut r = (StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), Json(self.body))
            .into_response();
        for (k, v) in self.headers {
            if let Ok(v) = HeaderValue::from_str(&v) {
                r.headers_mut().insert(k, v);
            }
        }
        r
    }
}

fn json_res(status: u16, body: impl serde::Serialize) -> Res {
    Res { status, body: serde_json::to_value(body).unwrap_or(Value::Null), headers: vec![] }
}

pub fn problem(status: u16, code: &str, detail: &str, extra: Value) -> Res {
    let mut body = json!({ "type": code, "title": detail, "status": status });
    if let (Some(b), Some(e)) = (body.as_object_mut(), extra.as_object()) {
        b.extend(e.clone());
    }
    Res { status, body, headers: vec![("content-type", "application/problem+json".into())] }
}

pub struct ApiInner {
    pub store: Box<dyn OrderStore>,
    pub ledger: IdempotencyLedger<Res>,
}

#[derive(Clone)]
pub struct ApiState {
    pub inner: Arc<Mutex<ApiInner>>,
    pub events: OrderEvents,
    pub clock: Clock,
    pub new_id: Arc<Mutex<dyn FnMut() -> String + Send>>,
    pub catalog: Arc<BTreeMap<String, u64>>,
    pub policy: Arc<PricingPolicy>,
}

pub fn default_catalog() -> BTreeMap<String, u64> {
    [("WIDGET", 1299), ("GADGET", 2450), ("GIZMO", 899), ("DOOHICKEY", 15000), ("RARE-ITEM", 49999)]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
}

/// The message body published for each new order.
pub fn order_created_payload(order: &Order) -> Value {
    json!({
        "type": ORDER_CREATED,
        "orderId": order.id,
        "customerId": order.customer_id,
        "currency": order.currency,
        "lines": order.lines.iter().map(|l| json!({"sku": l.sku, "quantity": l.quantity})).collect::<Vec<_>>(),
        "totalCents": order.total_cents,
    })
}

impl ApiState {
    fn lock(&self) -> std::sync::MutexGuard<'_, ApiInner> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

async fn create_order(State(s): State<ApiState>, headers: HeaderMap, Json(body): Json<Value>) -> Res {
    let key = headers.get("idempotency-key").and_then(|v| v.to_str().ok()).map(str::to_string);
    if let Some(p) = check_idempotency_key(key.as_deref()) {
        return problem(400, "idempotency_key_required", &p, json!({}));
    }
    let key = key.unwrap_or_default();
    let now = (s.clock)();
    let order = {
        let mut inner = s.lock();
        inner.ledger.sweep(now);
        match inner.ledger.begin(&key, &fingerprint(&body), now) {
            IdempotencyOutcome::Replay(mut res) => {
                res.headers.push(("idempotent-replayed", "true".into()));
                return res;
            }
            IdempotencyOutcome::Mismatch => {
                return problem(
                    422,
                    "idempotency_key_reused",
                    "this Idempotency-Key was used with a different body",
                    json!({}),
                );
            }
            IdempotencyOutcome::InProgress => {
                return problem(
                    409,
                    "request_in_progress",
                    "a request with this Idempotency-Key is still being processed",
                    json!({}),
                );
            }
            IdempotencyOutcome::New => {}
        }
        let req = match validate_order_request(&body, &s.catalog) {
            Ok(r) => r,
            Err(errors) => {
                // Not remembered: the client may fix the body and retry under the same key.
                inner.ledger.abort(&key);
                return problem(422, "validation_failed", "the order is invalid", json!({ "details": errors }));
            }
        };
        let id = (s.new_id.lock().unwrap_or_else(std::sync::PoisonError::into_inner))();
        let order = new_order(id, &req, &s.catalog, &s.policy, now);
        inner.store.put(order.clone());
        order
    };
    if let Err(e) = (s.events)(order_created_payload(&order)).await {
        // No order without its event: undo, and let the client retry.
        let mut inner = s.lock();
        inner.store.delete(&order.id);
        inner.ledger.abort(&key);
        return problem(503, "queue_unavailable", &e, json!({}));
    }
    let mut res = json_res(201, &order);
    res.headers.push(("location", format!("/orders/{}", order.id)));
    let mut inner = s.lock();
    if let Err(e) = inner.ledger.complete(&key, res.clone(), (s.clock)()) {
        return problem(500, "ledger_error", &e, json!({}));
    }
    res
}

async fn list_orders(State(s): State<ApiState>, Query(q): Query<HashMap<String, String>>) -> Res {
    let customer_id = q.get("customerId").filter(|c| !c.is_empty()).cloned();
    let state = match q.get("state") {
        None => None,
        Some(st) => match OrderState::parse(st) {
            Some(st) => Some(st),
            None => {
                let names: Vec<&str> = ORDER_STATES.iter().map(|s| s.as_str()).collect();
                return problem(
                    400,
                    "invalid_request",
                    "unknown state",
                    json!({"details": [{"path": "state", "message": format!("must be one of {}", names.join(", "))}]}),
                );
            }
        },
    };
    if customer_id.is_none() && state.is_none() {
        return problem(400, "invalid_request", "customerId or state query parameter is required", json!({}));
    }
    let orders = s.lock().store.list(&OrderFilter { customer_id, state });
    json_res(200, json!({ "orders": orders }))
}

async fn get_order(State(s): State<ApiState>, Path(id): Path<String>) -> Res {
    match s.lock().store.get(&id) {
        Some(o) => json_res(200, o),
        None => problem(404, "order_not_found", "no such order", json!({})),
    }
}

async fn cancel_order(State(s): State<ApiState>, Path(id): Path<String>) -> Res {
    let now = (s.clock)();
    let mut inner = s.lock();
    let Some(current) = inner.store.get(&id) else {
        return problem(404, "order_not_found", "no such order", json!({}));
    };
    if current.state == OrderState::Cancelled {
        return json_res(200, current); // cancelling twice is not an error
    }
    let input = TransitionInput {
        from: current.state,
        to: OrderState::Cancelled,
        reason: Some(CancelReason::Customer),
        event_id: format!("cancel:{id}"),
        attempt: 1,
    };
    match apply_transition(inner.store.as_mut(), &id, &input, now) {
        TransitionOutcome::Applied(o) | TransitionOutcome::Replay(o) => json_res(200, o),
        TransitionOutcome::NotFound => problem(404, "order_not_found", "no such order", json!({})),
        _ => problem(
            409,
            "cannot_cancel",
            &format!("a {} order cannot be cancelled", current.state),
            json!({"state": current.state}),
        ),
    }
}

async fn internal_transition(State(s): State<ApiState>, Path(id): Path<String>, Json(body): Json<Value>) -> Res {
    let input = match parse_transition_input(&body) {
        Ok(i) => i,
        Err(e) => return problem(400, "invalid_request", &e, json!({})),
    };
    let now = (s.clock)();
    let mut inner = s.lock();
    match apply_transition(inner.store.as_mut(), &id, &input, now) {
        TransitionOutcome::Applied(o) => json_res(200, json!({"applied": true, "order": o})),
        TransitionOutcome::Replay(o) => json_res(200, json!({"applied": false, "order": o})),
        TransitionOutcome::Conflict(o) => problem(
            409,
            "state_conflict",
            &format!("order is {}, not {}", o.state, input.from),
            json!({"state": o.state}),
        ),
        TransitionOutcome::Illegal(o, msg) => problem(422, "illegal_transition", &msg, json!({"state": o.state})),
        TransitionOutcome::NotFound => problem(404, "order_not_found", "no such order", json!({})),
    }
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { Json(json!({"status": "ok", "service": SERVICE_NAME})) }))
        .route("/orders", post(create_order).get(list_orders))
        .route("/orders/{id}", get(get_order))
        .route("/orders/{id}/cancel", post(cancel_order))
        .route("/internal/orders/{id}/transitions", post(internal_transition))
        .with_state(state)
}
