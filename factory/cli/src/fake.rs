//! The fake engine's script: one plausible verdict per role, delivered through
//! the Strands structured-output tool exactly as a real model would deliver it.
//!
//! A scenario file (`--fake-scenario path.json`, `{"<role>": <verdict>}`)
//! overrides a role's verdict, so tests can drive the router down every path.
//! The fake implementer changes nothing; the fake QA says plainly that nothing
//! was run. None of it is ever reported as a real result.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use strands::ContentBlock;
use strands::models::streaming::Usage;
use strands::testing::{MockModel, MockTurn};
use strands::tools::STRUCTURED_OUTPUT_TOOL_NAME;
use strands::types::ToolUseBlock;

/// Synthetic token counts, so the telemetry path is exercised. Priced at 0 (`fake` in pricing.json).
pub const FAKE_USAGE: (u64, u64) = (1000, 200);

pub fn default_verdict(role: &str) -> Value {
    match role {
        "triage" => {
            json!({"kind": "chore", "risk": "low", "summary": "fake triage: the task is taken as written", "actionable": true})
        }
        "planner" => {
            json!({"summary": "fake plan", "steps": ["make the change the task asks for"], "files": [], "acceptance": ["gates pass"], "risk": "low"})
        }
        "implementer" => {
            json!({"status": "done", "summary": "fake implementer: no files were changed", "files_changed": []})
        }
        "qa" => {
            json!({"verified": true, "summary": "fake qa", "evidence": [{"command": "(fake engine)", "result": "nothing was run: this is a fake result"}]})
        }
        "reviewer" => json!({"verdict": "approve", "risk": "low", "weakens_guard": false, "findings": []}),
        "analyst" => json!({"summary": "fake analysis", "failure_classes": []}),
        "improvement-planner" => json!({"edits": []}),
        _ => json!({"status": "pass", "summary": "fake"}),
    }
}

pub fn model_for(role: &str, scenario: &BTreeMap<String, Value>) -> MockModel {
    let verdict = scenario.get(role).cloned().unwrap_or_else(|| default_verdict(role));
    let (input, output) = FAKE_USAGE;
    MockModel::from_turns([
        MockTurn::content([ContentBlock::from(ToolUseBlock::new(
            STRUCTURED_OUTPUT_TOOL_NAME,
            "fake-verdict",
            verdict,
        ))])
        .with_usage(Usage::new(input, output, input + output)),
        MockTurn::text("done"),
    ])
}
