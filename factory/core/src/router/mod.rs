//! The ask-vs-automate router, its policy, and how it learns.
//!
//! - `route`: features + policy + history -> decision. Hard rules first (failed
//!   work, guards), then a soft score compared with a learned threshold.
//! - `policy`: the thresholds, readable and editable (`decisions/policy.json`).
//! - `learn`: moves a bucket's threshold one step, from resolved decisions.
//! - `resolve`: records how a human (or an outcome) answered a decision.

pub mod decision;
pub mod learn;
pub mod policy;
pub mod resolve;
pub mod route;

pub use decision::{DecisionRecord, Resolution, ResolutionVerdict};
pub use policy::Policy;
pub use route::{Choice, RouteFeatures, RouteOptions, RouteResult, route};
