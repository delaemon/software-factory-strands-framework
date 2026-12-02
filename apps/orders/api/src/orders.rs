//! Order operations. No HTTP here, and no clock of its own: `now` is passed in.

use std::collections::BTreeMap;

use orders_core::{CancelReason, LineInput, OrderRequest, OrderState, PricingPolicy, price_order, transition};
use serde_json::Value;

use crate::store::{Order, OrderStore, TransitionRecord};

pub fn new_order(
    id: String,
    req: &OrderRequest,
    catalog: &BTreeMap<String, u64>,
    policy: &PricingPolicy,
    now: i64,
) -> Order {
    let lines: Vec<LineInput> = req
        .lines
        .iter()
        .map(|l| LineInput {
            sku: l.sku.clone(),
            quantity: l.quantity,
            unit_price_cents: catalog.get(&l.sku).copied().unwrap_or(0),
        })
        .collect();
    let priced = price_order(&lines, policy);
    Order {
        id,
        customer_id: req.customer_id.clone(),
        currency: req.currency.clone(),
        lines: priced.lines,
        subtotal_cents: priced.subtotal_cents,
        discount_cents: priced.discount_cents,
        tax_cents: priced.tax_cents,
        total_cents: priced.total_cents,
        state: OrderState::Pending,
        cancel_reason: None,
        version: 0,
        created_at_ms: now,
        updated_at_ms: now,
        history: Vec::new(),
        transition_replays: 0,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionInput {
    pub from: OrderState,
    pub to: OrderState,
    pub reason: Option<CancelReason>,
    pub event_id: String,
    pub attempt: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransitionOutcome {
    Applied(Order),
    Replay(Order),
    Conflict(Order),
    Illegal(Order, String),
    NotFound,
}

/// Compare-and-set transition, idempotent per event.
///
/// - The same `event_id` again (a redelivered message) changes nothing and says
///   so: `Replay`. This is what makes at-least-once delivery exactly-once in
///   effect.
/// - A different event that expected a state the order has left: `Conflict`.
///   The caller lost a race (e.g. the customer cancelled first).
pub fn apply_transition(store: &mut dyn OrderStore, id: &str, input: &TransitionInput, now: i64) -> TransitionOutcome {
    let Some(mut order) = store.get(id) else {
        return TransitionOutcome::NotFound;
    };
    if order.history.iter().any(|h| h.event_id == input.event_id) {
        order.transition_replays += 1;
        store.put(order.clone());
        return TransitionOutcome::Replay(order);
    }
    if order.state != input.from {
        return TransitionOutcome::Conflict(order);
    }
    let reason = match transition(order.state, input.to, input.reason) {
        Ok(r) => r,
        Err(e) => return TransitionOutcome::Illegal(order, e.message),
    };
    order.history.push(TransitionRecord {
        from: order.state,
        to: input.to,
        reason: input.reason,
        event_id: input.event_id.clone(),
        attempt: input.attempt,
        at_ms: now,
    });
    order.state = input.to;
    order.cancel_reason = reason;
    order.version += 1;
    order.updated_at_ms = now;
    store.put(order.clone());
    TransitionOutcome::Applied(order)
}

/// Parse the internal transition body.
pub fn parse_transition_input(body: &Value) -> Result<TransitionInput, String> {
    let b = body.as_object().ok_or("body must be an object")?;
    for k in b.keys() {
        if !["from", "to", "reason", "eventId", "attempt"].contains(&k.as_str()) {
            return Err(format!("unexpected field {k}"));
        }
    }
    let state = |k: &str| b.get(k).and_then(Value::as_str).and_then(OrderState::parse);
    let from = state("from").ok_or("from must be an order state")?;
    let to = state("to").ok_or("to must be an order state")?;
    let reason = match b.get("reason") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_str().and_then(CancelReason::parse).ok_or("reason must be a cancel reason or null")?),
    };
    let event_id = b
        .get("eventId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .ok_or("eventId must be a 1-128 character string")?
        .to_string();
    let attempt = b
        .get("attempt")
        .and_then(Value::as_u64)
        .filter(|a| *a >= 1 && *a <= u64::from(u32::MAX))
        .ok_or("attempt must be an integer >= 1")? as u32;
    Ok(TransitionInput { from, to, reason, event_id, attempt })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{InMemoryOrderStore, OrderFilter};
    use orders_core::OrderLineRequest;
    use serde_json::json;

    fn seeded() -> InMemoryOrderStore {
        let mut store = InMemoryOrderStore::default();
        let catalog: BTreeMap<String, u64> = [("WIDGET".to_string(), 1299)].into();
        let req = OrderRequest {
            customer_id: "c1".into(),
            currency: "USD".into(),
            lines: vec![OrderLineRequest { sku: "WIDGET".into(), quantity: 2 }],
        };
        store.put(new_order("o1".into(), &req, &catalog, &PricingPolicy::default(), 0));
        store
    }

    fn reserve(event: &str) -> TransitionInput {
        TransitionInput {
            from: OrderState::Pending,
            to: OrderState::Reserved,
            reason: None,
            event_id: event.into(),
            attempt: 1,
        }
    }

    #[test]
    fn redelivered_event_is_a_replay_not_a_conflict() {
        let mut store = seeded();
        assert!(matches!(apply_transition(&mut store, "o1", &reserve("m1"), 1), TransitionOutcome::Applied(_)));
        match apply_transition(&mut store, "o1", &reserve("m1"), 2) {
            TransitionOutcome::Replay(o) => {
                assert_eq!(o.history.len(), 1);
                assert_eq!(o.transition_replays, 1);
                assert_eq!(o.version, 1);
            }
            other => panic!("expected replay, got {other:?}"),
        }
    }

    #[test]
    fn a_different_event_from_a_left_state_conflicts() {
        let mut store = seeded();
        apply_transition(&mut store, "o1", &reserve("m1"), 1);
        assert!(matches!(apply_transition(&mut store, "o1", &reserve("m2"), 2), TransitionOutcome::Conflict(_)));
    }

    #[test]
    fn illegal_and_missing() {
        let mut store = seeded();
        let ship = TransitionInput { to: OrderState::Shipped, ..reserve("m1") };
        assert!(matches!(apply_transition(&mut store, "o1", &ship, 1), TransitionOutcome::Illegal(..)));
        assert_eq!(apply_transition(&mut store, "nope", &reserve("m1"), 1), TransitionOutcome::NotFound);
    }

    #[test]
    fn list_filters_by_state() {
        let mut store = seeded();
        let mut o2 = store.get("o1").unwrap();
        o2.id = "o2".into();
        store.put(o2);
        apply_transition(&mut store, "o1", &reserve("m1"), 1);
        let reserved = store.list(&OrderFilter { customer_id: None, state: Some(OrderState::Reserved) });
        assert_eq!(reserved.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), vec!["o1"]);
        assert_eq!(store.list(&OrderFilter { customer_id: Some("c1".into()), state: None }).len(), 2);
    }

    #[test]
    fn parses_transition_bodies() {
        let ok = parse_transition_input(
            &json!({"from": "pending", "to": "cancelled", "reason": "out_of_stock", "eventId": "m", "attempt": 2}),
        )
        .unwrap();
        assert_eq!(ok.reason, Some(CancelReason::OutOfStock));
        assert!(
            parse_transition_input(&json!({"from": "pending", "to": "reserved", "eventId": "m", "attempt": 0}))
                .is_err()
        );
        assert!(parse_transition_input(&json!({"from": "x", "to": "reserved", "eventId": "m", "attempt": 1})).is_err());
        assert!(
            parse_transition_input(
                &json!({"from": "pending", "to": "reserved", "eventId": "m", "attempt": 1, "extra": 1})
            )
            .is_err()
        );
    }
}
