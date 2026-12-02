//! One delivery, start to finish. No timers: `run` in lib.rs owns the polling loop.
//!
//! ```text
//!   lease -> decode -> reserve stock -> POST transition (from: pending)
//!         -> 200 applied | 200 replay   : ack
//!         -> 409 state_conflict         : release stock, ack (someone got there first)
//!         -> 404 / undecodable / 4xx    : reject (dead-letter now; retrying cannot help)
//!         -> 5xx / network error        : nack (retry with backoff, DLQ after N)
//! ```
//!
//! State changes go through the API's internal endpoint, never a shared store:
//! the API stays the only writer of orders, and its compare-and-set with the
//! message id as `eventId` is what turns at-least-once delivery into exactly one
//! transition.

use std::future::Future;
use std::sync::Mutex;

use orders_queue::broker::{Delivery, NackOptions};
use serde_json::{Value, json};

use crate::inventory::{Inventory, ReserveResult};
use crate::messages::decode_order_created;

pub const TOPIC: &str = "order.created";

/// The slice of the queue the worker uses.
pub trait QueuePort: Send + Sync {
    fn lease(
        &self,
        topic: &str,
        max: usize,
        visibility_ms: i64,
    ) -> impl Future<Output = Result<Vec<Delivery>, String>> + Send;
    fn ack(&self, lease_id: &str) -> impl Future<Output = Result<String, String>> + Send;
    fn nack(&self, lease_id: &str, opts: NackOptions) -> impl Future<Output = Result<String, String>> + Send;
}

/// The slice of the API the worker uses. `Ok(status, body)`, or `Err` when there was no answer.
pub trait ApiPort: Send + Sync {
    fn transition(&self, order_id: &str, body: Value) -> impl Future<Output = Result<(u16, Value), String>> + Send;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Outcome {
    Reserved,
    CancelledOutOfStock,
    Replay,
    Conflict,
    Rejected,
    Retry,
    /// Fault injection only: the worker "died" between the transition and the ack.
    Crashed,
}

/// Fault injection: called after the transition succeeded and before the ack.
/// Returning false simulates a crash in exactly the window that makes
/// redelivery dangerous: nothing is acked, the lease expires, the message comes
/// back.
pub type BeforeAck = Box<dyn Fn(&Delivery) -> bool + Send + Sync>;

pub struct WorkerDeps<Q: QueuePort, A: ApiPort> {
    pub queue: Q,
    pub api: A,
    pub inventory: Mutex<Inventory>,
    pub visibility_ms: i64,
    pub batch: usize,
    pub before_ack: Option<BeforeAck>,
}

impl<Q: QueuePort, A: ApiPort> WorkerDeps<Q, A> {
    fn reserve(&self, order_id: &str, lines: &[crate::messages::Line]) -> bool {
        let mut inv = self.inventory.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        inv.reserve(order_id, lines) == ReserveResult::Reserved
    }

    fn release(&self, order_id: &str) {
        self.inventory.lock().unwrap_or_else(std::sync::PoisonError::into_inner).release(order_id);
    }
}

pub async fn process_delivery<Q: QueuePort, A: ApiPort>(d: &Delivery, deps: &WorkerDeps<Q, A>) -> Outcome {
    let Some(msg) = decode_order_created(&d.payload) else {
        let _ = deps.queue.nack(&d.lease_id, NackOptions { delay_ms: None, reject: true }).await;
        return Outcome::Rejected;
    };
    let reserved = deps.reserve(&msg.order_id, &msg.lines);
    let body = if reserved {
        json!({"from": "pending", "to": "reserved", "reason": null, "eventId": d.id, "attempt": d.attempt})
    } else {
        json!({"from": "pending", "to": "cancelled", "reason": "out_of_stock", "eventId": d.id, "attempt": d.attempt})
    };
    let (status, res_body) = deps.api.transition(&msg.order_id, body).await.unwrap_or((0, Value::Null));

    if status == 200 {
        if let Some(hook) = &deps.before_ack
            && !hook(d)
        {
            return Outcome::Crashed;
        }
        let _ = deps.queue.ack(&d.lease_id).await;
        if res_body["applied"] != json!(true) {
            return Outcome::Replay;
        }
        return if reserved { Outcome::Reserved } else { Outcome::CancelledOutOfStock };
    }
    if status == 409 {
        if reserved {
            deps.release(&msg.order_id);
        }
        let _ = deps.queue.ack(&d.lease_id).await;
        return Outcome::Conflict;
    }
    if (400..500).contains(&status) {
        if reserved {
            deps.release(&msg.order_id);
        }
        let _ = deps.queue.nack(&d.lease_id, NackOptions { delay_ms: None, reject: true }).await;
        return Outcome::Rejected;
    }
    // 5xx or no answer: the transition may or may not have happened. Keep the
    // reservation (reserve is idempotent per order) and retry later.
    let _ = deps.queue.nack(&d.lease_id, NackOptions::default()).await;
    Outcome::Retry
}

/// Lease a batch and process it. Returns the outcomes, in delivery order.
pub async fn poll_once<Q: QueuePort, A: ApiPort>(deps: &WorkerDeps<Q, A>) -> Result<Vec<Outcome>, String> {
    let deliveries = deps.queue.lease(TOPIC, deps.batch, deps.visibility_ms).await?;
    let mut out = Vec::with_capacity(deliveries.len());
    for d in &deliveries {
        out.push(process_delivery(d, deps).await);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex as StdMutex;

    #[derive(Default)]
    struct FakeQueue {
        calls: StdMutex<Vec<String>>,
    }

    impl QueuePort for FakeQueue {
        async fn lease(&self, _: &str, _: usize, _: i64) -> Result<Vec<Delivery>, String> {
            Ok(vec![])
        }
        async fn ack(&self, lease_id: &str) -> Result<String, String> {
            self.calls.lock().unwrap().push(format!("ack {lease_id}"));
            Ok("acked".into())
        }
        async fn nack(&self, lease_id: &str, opts: NackOptions) -> Result<String, String> {
            self.calls.lock().unwrap().push(format!("nack {lease_id} reject={}", opts.reject));
            Ok("requeued".into())
        }
    }

    struct FakeApi(Result<(u16, Value), String>);

    impl ApiPort for FakeApi {
        async fn transition(&self, _: &str, _: Value) -> Result<(u16, Value), String> {
            self.0.clone()
        }
    }

    fn deps(api: Result<(u16, Value), String>) -> WorkerDeps<FakeQueue, FakeApi> {
        WorkerDeps {
            queue: FakeQueue::default(),
            api: FakeApi(api),
            inventory: Mutex::new(Inventory::new(crate::inventory::default_stock())),
            visibility_ms: 1000,
            batch: 10,
            before_ack: None,
        }
    }

    fn delivery(sku: &str) -> Delivery {
        Delivery {
            lease_id: "L".into(),
            id: "m1".into(),
            topic: TOPIC.into(),
            payload: json!({"type": "order.created", "orderId": "o1", "lines": [{"sku": sku, "quantity": 1}]}),
            headers: BTreeMap::new(),
            attempt: 1,
            lease_expires_at: 0,
        }
    }

    fn calls(d: &WorkerDeps<FakeQueue, FakeApi>) -> Vec<String> {
        d.queue.calls.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn applied_is_acked() {
        let d = deps(Ok((200, json!({"applied": true}))));
        assert_eq!(process_delivery(&delivery("WIDGET"), &d).await, Outcome::Reserved);
        assert_eq!(calls(&d), vec!["ack L"]);
    }

    #[tokio::test]
    async fn out_of_stock_cancels() {
        let d = deps(Ok((200, json!({"applied": true}))));
        assert_eq!(process_delivery(&delivery("RARE-ITEM"), &d).await, Outcome::CancelledOutOfStock);
    }

    #[tokio::test]
    async fn replay_is_acked() {
        let d = deps(Ok((200, json!({"applied": false}))));
        assert_eq!(process_delivery(&delivery("WIDGET"), &d).await, Outcome::Replay);
        assert_eq!(calls(&d), vec!["ack L"]);
    }

    #[tokio::test]
    async fn conflict_releases_and_acks() {
        let d = deps(Ok((409, json!({}))));
        assert_eq!(process_delivery(&delivery("WIDGET"), &d).await, Outcome::Conflict);
        assert_eq!(calls(&d), vec!["ack L"]);
        assert_eq!(d.inventory.lock().unwrap().available("WIDGET"), 1_000_000);
    }

    #[tokio::test]
    async fn client_error_rejects() {
        let d = deps(Ok((404, json!({}))));
        assert_eq!(process_delivery(&delivery("WIDGET"), &d).await, Outcome::Rejected);
        assert_eq!(calls(&d), vec!["nack L reject=true"]);
    }

    #[tokio::test]
    async fn server_error_or_no_answer_is_retried_not_acked() {
        for api in [Ok((503, json!({}))), Err("connection refused".to_string())] {
            let d = deps(api);
            assert_eq!(process_delivery(&delivery("WIDGET"), &d).await, Outcome::Retry);
            assert_eq!(calls(&d), vec!["nack L reject=false"], "a 5xx must never be acked");
        }
    }

    #[tokio::test]
    async fn undecodable_is_rejected() {
        let d = deps(Ok((200, json!({}))));
        let mut bad = delivery("WIDGET");
        bad.payload = json!({"type": "nope"});
        assert_eq!(process_delivery(&bad, &d).await, Outcome::Rejected);
    }

    #[tokio::test]
    async fn crash_before_ack_leaves_the_message_leased() {
        let mut d = deps(Ok((200, json!({"applied": true}))));
        d.before_ack = Some(Box::new(|_| false));
        assert_eq!(process_delivery(&delivery("WIDGET"), &d).await, Outcome::Crashed);
        assert!(calls(&d).is_empty());
    }
}
