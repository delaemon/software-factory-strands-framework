//! The HTTP surface, driven in-process with a fake clock and fake events.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use orders_api::routes::{OrderEvents, router};
use orders_api::state;
use serde_json::{Value, json};
use tower::ServiceExt;

struct Harness {
    app: axum::Router,
    published: Arc<Mutex<Vec<Value>>>,
    fail_events: Arc<Mutex<bool>>,
}

fn harness() -> Harness {
    let published = Arc::new(Mutex::new(Vec::new()));
    let fail_events = Arc::new(Mutex::new(false));
    let (p, f) = (published.clone(), fail_events.clone());
    let events: OrderEvents = Arc::new(move |payload| {
        let (p, f) = (p.clone(), f.clone());
        Box::pin(async move {
            if *f.lock().unwrap() {
                return Err("queue down".to_string());
            }
            p.lock().unwrap().push(payload);
            Ok(())
        })
    });
    let now = Arc::new(AtomicI64::new(1_000));
    let mut n = 0;
    let s = state(events, Arc::new(move || now.load(Ordering::SeqCst)), move || {
        n += 1;
        format!("o{n}")
    });
    Harness { app: router(s), published, fail_events }
}

async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Option<String>) {
    let mut req = Request::builder().method(method).uri(uri).header("content-type", "application/json");
    if let Some(k) = key {
        req = req.header("idempotency-key", k);
    }
    let req = req.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let replayed = res.headers().get("idempotent-replayed").map(|v| v.to_str().unwrap().to_string());
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null), replayed)
}

fn order_body() -> Value {
    json!({"customerId": "c1", "currency": "USD", "lines": [{"sku": "WIDGET", "quantity": 12}]})
}

#[tokio::test]
async fn create_prices_publishes_and_replays() {
    let h = harness();
    let (status, order, replayed) = call(&h.app, "POST", "/orders", Some("k1"), Some(order_body())).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(replayed, None);
    assert_eq!(order["state"], "pending");
    // 12 * 1299 = 15588; units 10..=12 at 5% of 1299 = floor(3*500*1299/10000) = 194
    assert_eq!(order["discountCents"], 194);
    assert_eq!(h.published.lock().unwrap().len(), 1);
    assert_eq!(h.published.lock().unwrap()[0]["type"], "order.created");

    let (status, again, replayed) = call(&h.app, "POST", "/orders", Some("k1"), Some(order_body())).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(replayed.as_deref(), Some("true"));
    assert_eq!(again["id"], order["id"]);
    assert_eq!(h.published.lock().unwrap().len(), 1, "a replay publishes nothing");
}

#[tokio::test]
async fn reused_key_with_another_body_is_refused() {
    let h = harness();
    call(&h.app, "POST", "/orders", Some("k1"), Some(order_body())).await;
    let mut other = order_body();
    other["lines"][0]["quantity"] = json!(1);
    let (status, body, _) = call(&h.app, "POST", "/orders", Some("k1"), Some(other)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["type"], "idempotency_key_reused");
}

#[tokio::test]
async fn missing_key_and_invalid_body() {
    let h = harness();
    let (status, _, _) = call(&h.app, "POST", "/orders", None, Some(order_body())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body, _) = call(&h.app, "POST", "/orders", Some("k2"), Some(json!({"customerId": ""}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["type"], "validation_failed");
    // The key was not remembered: a fixed body under the same key succeeds.
    let (status, _, _) = call(&h.app, "POST", "/orders", Some("k2"), Some(order_body())).await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn no_order_without_its_event() {
    let h = harness();
    *h.fail_events.lock().unwrap() = true;
    let (status, _, _) = call(&h.app, "POST", "/orders", Some("k1"), Some(order_body())).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (_, list, _) = call(&h.app, "GET", "/orders?customerId=c1", None, None).await;
    assert_eq!(list["orders"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn transitions_are_compare_and_set_and_idempotent() {
    let h = harness();
    let (_, order, _) = call(&h.app, "POST", "/orders", Some("k1"), Some(order_body())).await;
    let uri = format!("/internal/orders/{}/transitions", order["id"].as_str().unwrap());
    let t = json!({"from": "pending", "to": "reserved", "reason": null, "eventId": "m1", "attempt": 1});
    let (status, body, _) = call(&h.app, "POST", &uri, None, Some(t.clone())).await;
    assert_eq!((status, body["applied"].clone()), (StatusCode::OK, json!(true)));
    let (status, body, _) = call(&h.app, "POST", &uri, None, Some(t)).await;
    assert_eq!((status, body["applied"].clone()), (StatusCode::OK, json!(false)), "redelivery is a replay");
    assert_eq!(body["order"]["transitionReplays"], 1);
    let other = json!({"from": "pending", "to": "reserved", "reason": null, "eventId": "m2", "attempt": 1});
    let (status, body, _) = call(&h.app, "POST", &uri, None, Some(other)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["type"], "state_conflict");
}

#[tokio::test]
async fn cancel_and_filter_by_state() {
    let h = harness();
    let (_, a, _) = call(&h.app, "POST", "/orders", Some("a"), Some(order_body())).await;
    call(&h.app, "POST", "/orders", Some("b"), Some(order_body())).await;
    let id = a["id"].as_str().unwrap();
    let (status, cancelled, _) = call(&h.app, "POST", &format!("/orders/{id}/cancel"), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cancelled["cancelReason"], "customer");
    let (status, _, _) = call(&h.app, "POST", &format!("/orders/{id}/cancel"), None, None).await;
    assert_eq!(status, StatusCode::OK, "cancelling twice is not an error");

    let (_, list, _) = call(&h.app, "GET", "/orders?state=cancelled", None, None).await;
    let ids: Vec<&str> = list["orders"].as_array().unwrap().iter().map(|o| o["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec![id]);
    let (status, _, _) = call(&h.app, "GET", "/orders?state=bogus", None, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = call(&h.app, "GET", "/orders", None, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
