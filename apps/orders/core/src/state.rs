//! The order state machine.
//!
//! ```text
//!   pending --reserve--> reserved --pay--> paid --ship--> shipped
//!      |                    |
//!      +--cancel------------+--cancel--> cancelled
//! ```
//!
//! shipped and cancelled are terminal. A cancel always carries a reason, and
//! the reason must make sense for the state it leaves.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderState {
    Pending,
    Reserved,
    Paid,
    Shipped,
    Cancelled,
}

pub const ORDER_STATES: [OrderState; 5] =
    [OrderState::Pending, OrderState::Reserved, OrderState::Paid, OrderState::Shipped, OrderState::Cancelled];

impl OrderState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Reserved => "reserved",
            Self::Paid => "paid",
            Self::Shipped => "shipped",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        ORDER_STATES.into_iter().find(|st| st.as_str() == s)
    }
}

impl fmt::Display for OrderState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelReason {
    Customer,
    OutOfStock,
    PaymentFailed,
}

impl CancelReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Customer => "customer",
            Self::OutOfStock => "out_of_stock",
            Self::PaymentFailed => "payment_failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Customer, Self::OutOfStock, Self::PaymentFailed].into_iter().find(|r| r.as_str() == s)
    }
}

/// The states `from` may move to.
pub fn next_states(from: OrderState) -> &'static [OrderState] {
    match from {
        OrderState::Pending => &[OrderState::Reserved, OrderState::Cancelled],
        OrderState::Reserved => &[OrderState::Paid, OrderState::Cancelled],
        OrderState::Paid => &[OrderState::Shipped],
        OrderState::Shipped | OrderState::Cancelled => &[],
    }
}

fn cancel_reasons_from(from: OrderState) -> &'static [CancelReason] {
    match from {
        OrderState::Pending => &[CancelReason::Customer, CancelReason::OutOfStock],
        OrderState::Reserved => &[CancelReason::Customer, CancelReason::PaymentFailed],
        _ => &[],
    }
}

pub fn is_terminal(s: OrderState) -> bool {
    next_states(s).is_empty()
}

pub fn can_transition(from: OrderState, to: OrderState) -> bool {
    next_states(from).contains(&to)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionErrorKind {
    IllegalTransition,
    ReasonRequired,
    ReasonNotAllowed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionError {
    pub kind: TransitionErrorKind,
    pub message: String,
}

/// Checks `from -> to` with `reason`. On success returns the cancel reason the
/// order carries afterwards (`Some` only for a cancel).
pub fn transition(
    from: OrderState,
    to: OrderState,
    reason: Option<CancelReason>,
) -> Result<Option<CancelReason>, TransitionError> {
    let err = |kind, message: String| Err(TransitionError { kind, message });
    if !can_transition(from, to) {
        return err(TransitionErrorKind::IllegalTransition, format!("{from} -> {to} is not allowed"));
    }
    if to == OrderState::Cancelled {
        let Some(reason) = reason else {
            return err(TransitionErrorKind::ReasonRequired, "cancelling requires a reason".into());
        };
        if !cancel_reasons_from(from).contains(&reason) {
            return err(
                TransitionErrorKind::ReasonNotAllowed,
                format!("cannot cancel a {from} order for {}", reason.as_str()),
            );
        }
        return Ok(Some(reason));
    }
    if reason.is_some() {
        return err(TransitionErrorKind::ReasonNotAllowed, "only a cancel carries a reason".into());
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use OrderState::*;

    #[test]
    fn happy_path() {
        assert_eq!(transition(Pending, Reserved, None), Ok(None));
        assert_eq!(transition(Reserved, Paid, None), Ok(None));
        assert_eq!(transition(Paid, Shipped, None), Ok(None));
    }

    #[test]
    fn exactly_the_documented_edges_exist() {
        let allowed =
            [(Pending, Reserved), (Pending, Cancelled), (Reserved, Paid), (Reserved, Cancelled), (Paid, Shipped)];
        for from in ORDER_STATES {
            for to in ORDER_STATES {
                assert_eq!(can_transition(from, to), allowed.contains(&(from, to)), "{from} -> {to}");
            }
        }
    }

    #[test]
    fn no_backwards_transition() {
        let e = transition(Reserved, Pending, None).unwrap_err();
        assert_eq!(e.kind, TransitionErrorKind::IllegalTransition);
    }

    #[test]
    fn cancel_needs_a_suitable_reason() {
        assert_eq!(transition(Pending, Cancelled, None).unwrap_err().kind, TransitionErrorKind::ReasonRequired);
        assert_eq!(
            transition(Pending, Cancelled, Some(CancelReason::PaymentFailed)).unwrap_err().kind,
            TransitionErrorKind::ReasonNotAllowed
        );
        assert_eq!(transition(Pending, Cancelled, Some(CancelReason::OutOfStock)), Ok(Some(CancelReason::OutOfStock)));
        assert_eq!(
            transition(Reserved, Cancelled, Some(CancelReason::PaymentFailed)),
            Ok(Some(CancelReason::PaymentFailed))
        );
        assert_eq!(
            transition(Pending, Reserved, Some(CancelReason::Customer)).unwrap_err().kind,
            TransitionErrorKind::ReasonNotAllowed
        );
    }

    #[test]
    fn terminal_states() {
        assert!(is_terminal(Shipped) && is_terminal(Cancelled));
        assert!(!is_terminal(Pending));
    }

    #[test]
    fn names_round_trip() {
        for s in ORDER_STATES {
            assert_eq!(OrderState::parse(s.as_str()), Some(s));
            assert_eq!(serde_json::to_value(s).unwrap(), serde_json::json!(s.as_str()));
        }
        assert_eq!(OrderState::parse("nope"), None);
    }
}
