//! The order domain, with no I/O, no clock and no randomness of its own.
//!
//! Time arrives as `now` arguments (milliseconds) and randomness as an injected
//! value in `[0, 1)`. The `boundary` gate keeps it that way.

pub mod canonical;
pub mod idempotency;
pub mod pricing;
pub mod prng;
pub mod retry;
pub mod state;
pub mod validation;

pub use canonical::canonical_json;
pub use idempotency::{IdempotencyLedger, IdempotencyOutcome, check_idempotency_key, fingerprint};
pub use pricing::{DiscountTier, LineInput, PricedLine, PricedOrder, PricingPolicy, price_order};
pub use retry::{BackoffPolicy, Jitter, backoff_ms, should_dead_letter};
pub use state::{CancelReason, OrderState, TransitionError, TransitionErrorKind, transition};
pub use validation::{FieldError, OrderLineRequest, OrderRequest, validate_order_request};
