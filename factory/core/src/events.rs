//! Run telemetry: one JSON object per line in `telemetry/runs/<run_id>.jsonl`.
//! Every node records its role, model, engine, tokens, cost, outcome and
//! attempt, so the analyst can ask "what did a verified change cost, per role
//! and model" with nothing but these files.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Outcome;
use crate::pricing::Usage;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunEvent {
    RunStart {
        run_id: String,
        ts: String,
        flow: String,
        task: Task,
        /// `strands` or `fake`. A fake run is never reported as a real result.
        engine: String,
    },
    NodeStart {
        run_id: String,
        ts: String,
        node: String,
        role: String,
        attempt: u32,
    },
    NodeEnd {
        run_id: String,
        ts: String,
        node: String,
        role: String,
        attempt: u32,
        outcome: Outcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default)]
        usage: Usage,
        /// `None` when the model has no price: unknown, not free.
        #[serde(default)]
        cost_usd: Option<f64>,
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_reason: Option<String>,
    },
    RunEnd {
        run_id: String,
        ts: String,
        outcome: Outcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// The router's choice, when the run reached it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decision: Option<String>,
        cost_usd: f64,
        cost_known: bool,
    },
}

pub fn parse_events(text: &str) -> Vec<RunEvent> {
    text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_with_a_type_tag() {
        let e = RunEvent::RunEnd {
            run_id: "r".into(),
            ts: "t".into(),
            outcome: Outcome::Ask,
            reason: None,
            decision: Some("ask".into()),
            cost_usd: 0.0,
            cost_known: true,
        };
        let line = serde_json::to_string(&e).unwrap();
        assert!(line.starts_with(r#"{"type":"run_end""#));
        assert_eq!(parse_events(&format!("{line}\ngarbage\n")), vec![e]);
    }
}
