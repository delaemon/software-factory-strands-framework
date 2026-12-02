//! The factory's pure core.
//!
//! Everything here is a function of its arguments: no clock, no randomness, no
//! file system, no processes, no network. The shell (`factory/cli`) does the
//! I/O and calls in. The `boundary` gate enforces this, and so does the crate's
//! dependency list (serde, serde_json, schemars only).

pub mod analysis;
pub mod config;
pub mod events;
pub mod flow;
pub mod gates;
pub mod models;
pub mod pricing;
pub mod prompt;
pub mod roles;
pub mod router;
pub mod run;
pub mod verdict;

/// How a node finished. Every outcome other than `pass` must be routed
/// explicitly by the flow, or it goes to the router, which asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pass,
    Fail,
    Ask,
    Budget,
    Error,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Ask => "ask",
            Self::Budget => "budget",
            Self::Error => "error",
        }
    }
}
