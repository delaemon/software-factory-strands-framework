//! Order storage behind a trait. The in-memory store is the only
//! implementation; the trait is what a database-backed store would implement.

use std::collections::BTreeMap;

use orders_core::{CancelReason, OrderState, PricedLine};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionRecord {
    pub from: OrderState,
    pub to: OrderState,
    pub reason: Option<CancelReason>,
    /// Who caused it: a queue message id for the worker, `cancel:<id>` for the cancel endpoint.
    pub event_id: String,
    pub attempt: u32,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    pub id: String,
    pub customer_id: String,
    pub currency: String,
    pub lines: Vec<PricedLine>,
    pub subtotal_cents: u64,
    pub discount_cents: u64,
    pub tax_cents: u64,
    pub total_cents: u64,
    pub state: OrderState,
    pub cancel_reason: Option<CancelReason>,
    pub version: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub history: Vec<TransitionRecord>,
    /// Transition requests that repeated an already-applied event (redeliveries).
    pub transition_replays: u64,
}

#[derive(Debug, Clone, Default)]
pub struct OrderFilter {
    pub customer_id: Option<String>,
    pub state: Option<OrderState>,
}

pub trait OrderStore: Send {
    fn get(&self, id: &str) -> Option<Order>;
    fn put(&mut self, order: Order);
    fn delete(&mut self, id: &str);
    /// Orders matching every given filter field; an omitted field matches all.
    fn list(&self, filter: &OrderFilter) -> Vec<Order>;
}

#[derive(Debug, Default)]
pub struct InMemoryOrderStore {
    orders: BTreeMap<String, Order>,
}

impl OrderStore for InMemoryOrderStore {
    fn get(&self, id: &str) -> Option<Order> {
        self.orders.get(id).cloned()
    }

    fn put(&mut self, order: Order) {
        self.orders.insert(order.id.clone(), order);
    }

    fn delete(&mut self, id: &str) {
        self.orders.remove(id);
    }

    fn list(&self, filter: &OrderFilter) -> Vec<Order> {
        self.orders
            .values()
            .filter(|o| filter.customer_id.as_ref().is_none_or(|c| &o.customer_id == c))
            .filter(|o| filter.state.is_none_or(|s| o.state == s))
            .cloned()
            .collect()
    }
}
