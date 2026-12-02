//! orders-api: the only writer of orders.
//!
//! The worker never touches the store: it asks for a transition through
//! `/internal/orders/:id/transitions`, which is compare-and-set on `from` and
//! idempotent on `eventId` (the queue message id). A redelivered message is
//! answered `200 {applied: false}` -- at-least-once delivery, exactly-once
//! effect.

pub mod orders;
pub mod routes;
pub mod store;

use std::sync::{Arc, Mutex};

use orders_core::{IdempotencyLedger, PricingPolicy};
use orders_queue::Clock;
use orders_queue::client::QueueClient;

use crate::routes::{ApiInner, ApiState, OrderEvents, default_catalog};
use crate::store::InMemoryOrderStore;

pub const DAY_MS: i64 = 24 * 3600 * 1000;

pub fn state(events: OrderEvents, clock: Clock, new_id: impl FnMut() -> String + Send + 'static) -> ApiState {
    ApiState {
        inner: Arc::new(Mutex::new(ApiInner {
            store: Box::new(InMemoryOrderStore::default()),
            ledger: IdempotencyLedger::new(DAY_MS),
        })),
        events,
        clock,
        new_id: Arc::new(Mutex::new(new_id)),
        catalog: Arc::new(default_catalog()),
        policy: Arc::new(PricingPolicy::default()),
    }
}

/// Events that go to the queue's `order.created` topic.
pub fn queue_events(queue: QueueClient) -> OrderEvents {
    Arc::new(move |payload| {
        let queue = queue.clone();
        Box::pin(async move { queue.publish(routes::ORDER_CREATED, payload, Default::default()).await.map(|_| ()) })
    })
}
