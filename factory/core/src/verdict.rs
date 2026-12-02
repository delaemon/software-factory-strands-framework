//! Structured verdicts from agent nodes.
//!
//! Each role answers with one JSON object. The schema below is handed to the
//! Strands agent as its structured-output schema, so the SDK validates the
//! reply and asks the model to fix it; this module then checks it again and
//! maps it to an outcome. The mapping lives in code, not in the prompt.
//! Anything that does not parse or validate is outcome `error`, never `pass`:
//! an agent saying "done" licenses nothing.

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Outcome;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Low,
    Medium,
    High,
}

impl Risk {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Feature,
    Bug,
    Chore,
    Question,
}

/// Classify the task.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Triage {
    pub kind: TaskKind,
    pub risk: Risk,
    /// One sentence: what the task asks for.
    pub summary: String,
    /// False when the task cannot be acted on as written.
    pub actionable: bool,
}

/// The plan the implementer follows.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Planner {
    pub summary: String,
    /// Ordered steps, at least one.
    pub steps: Vec<String>,
    /// Paths the change is expected to touch.
    pub files: Vec<String>,
    /// How a reviewer can tell the change is done.
    #[serde(default)]
    pub acceptance: Vec<String>,
    pub risk: Risk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImplStatus {
    Done,
    Blocked,
}

/// What the implementer did.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Implementer {
    pub status: ImplStatus,
    pub summary: String,
    pub files_changed: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Evidence {
    /// The command that was run.
    pub command: String,
    /// What it printed or how it ended.
    pub result: String,
}

/// QA ran the change and attaches what it saw.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Qa {
    pub verified: bool,
    pub summary: String,
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReviewVerdict {
    Approve,
    RequestChanges,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Blocker,
    Major,
    Minor,
    Nit,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Finding {
    pub severity: Severity,
    pub file: String,
    #[serde(default)]
    pub line: u32,
    pub note: String,
}

/// An independent review with a risk rating.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Reviewer {
    pub verdict: ReviewVerdict,
    pub risk: Risk,
    /// True when the change weakens a gate, CI, autonomy setting or the router policy.
    #[serde(default)]
    pub weakens_guard: bool,
    pub findings: Vec<Finding>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FailureClass {
    pub name: String,
    pub frequency: f64,
    pub evidence: Vec<String>,
}

/// What the telemetry says.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Analyst {
    pub summary: String,
    pub failure_classes: Vec<FailureClass>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EditKind {
    Issue,
    Role,
    Skill,
    NewRole,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Edit {
    pub rank: u32,
    pub title: String,
    pub kind: EditKind,
    pub frequency: f64,
    pub evidence: Vec<String>,
    pub proposal: String,
    /// The role or skill to change; empty for a plain issue.
    #[serde(default)]
    pub target: String,
}

/// Ranked changes to the factory itself.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ImprovementPlanner {
    pub edits: Vec<Edit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PassFail {
    Pass,
    Fail,
}

/// Roles without a schema (e.g. a newly proposed one) answer pass or fail.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Generic {
    pub status: PassFail,
    #[serde(default)]
    pub summary: String,
}

/// The JSON schema a role's reply must match.
pub fn schema_for_role(role: &str) -> Value {
    let schema = match role {
        "triage" => schemars::schema_for!(Triage),
        "planner" => schemars::schema_for!(Planner),
        "implementer" => schemars::schema_for!(Implementer),
        "qa" => schemars::schema_for!(Qa),
        "reviewer" => schemars::schema_for!(Reviewer),
        "analyst" => schemars::schema_for!(Analyst),
        "improvement-planner" => schemars::schema_for!(ImprovementPlanner),
        _ => schemars::schema_for!(Generic),
    };
    serde_json::to_value(schema).unwrap_or(Value::Null)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    pub value: Value,
    pub outcome: Outcome,
    pub reason: Option<String>,
}

fn decode<T: DeserializeOwned>(role: &str, v: &Value) -> Result<T, String> {
    serde_json::from_value(v.clone()).map_err(|e| format!("invalid {role} verdict: {e}"))
}

fn nonempty(role: &str, field: &str, s: &str) -> Result<(), String> {
    if s.trim().is_empty() {
        Err(format!("invalid {role} verdict: {field} must be a non-empty string"))
    } else {
        Ok(())
    }
}

fn ok(value: &Value, outcome: Outcome, reason: Option<&str>) -> Checked {
    Checked { value: value.clone(), outcome, reason: reason.map(str::to_string) }
}

/// Validate a role's structured output and map it to an outcome.
/// `None` (no structured output at all) is an error, never a pass.
pub fn check_verdict(role: &str, value: Option<&Value>) -> Result<Checked, String> {
    let v = value.ok_or_else(|| format!("{role}: no structured output in reply"))?;
    if !v.is_object() {
        return Err(format!("{role}: verdict must be a JSON object"));
    }
    match role {
        "triage" => {
            let t: Triage = decode(role, v)?;
            nonempty(role, "summary", &t.summary)?;
            Ok(if t.actionable { ok(v, Outcome::Pass, None) } else { ok(v, Outcome::Fail, Some("not_actionable")) })
        }
        "planner" => {
            let p: Planner = decode(role, v)?;
            nonempty(role, "summary", &p.summary)?;
            if p.steps.is_empty() {
                return Err("invalid planner verdict: steps must be a non-empty array".into());
            }
            Ok(ok(v, Outcome::Pass, None))
        }
        "implementer" => {
            let i: Implementer = decode(role, v)?;
            nonempty(role, "summary", &i.summary)?;
            Ok(match i.status {
                ImplStatus::Done => ok(v, Outcome::Pass, None),
                ImplStatus::Blocked => ok(v, Outcome::Fail, Some("implementer_blocked")),
            })
        }
        "qa" => {
            let q: Qa = decode(role, v)?;
            nonempty(role, "summary", &q.summary)?;
            // "Could not verify", or verified without evidence, is not green.
            Ok(match (q.verified, q.evidence.is_empty()) {
                (true, false) => ok(v, Outcome::Pass, None),
                (true, true) => ok(v, Outcome::Fail, Some("qa_no_evidence")),
                (false, _) => ok(v, Outcome::Fail, Some("qa_not_verified")),
            })
        }
        "reviewer" => {
            let r: Reviewer = decode(role, v)?;
            Ok(match r.verdict {
                ReviewVerdict::Approve => ok(v, Outcome::Pass, None),
                ReviewVerdict::RequestChanges => ok(v, Outcome::Fail, Some("changes_requested")),
            })
        }
        "analyst" => {
            let a: Analyst = decode(role, v)?;
            nonempty(role, "summary", &a.summary)?;
            Ok(ok(v, Outcome::Pass, None))
        }
        "improvement-planner" => {
            let p: ImprovementPlanner = decode(role, v)?;
            for e in &p.edits {
                nonempty(role, "title", &e.title)?;
                if e.kind != EditKind::Issue && e.target.trim().is_empty() {
                    return Err(format!("invalid {role} verdict: edit \"{}\" needs a target", e.title));
                }
            }
            Ok(ok(v, Outcome::Pass, None))
        }
        _ => {
            let g: Generic = decode(role, v)?;
            Ok(match g.status {
                PassFail::Pass => ok(v, Outcome::Pass, None),
                PassFail::Fail => ok(v, Outcome::Fail, None),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn missing_or_malformed_output_is_an_error() {
        assert!(check_verdict("reviewer", None).is_err());
        assert!(check_verdict("reviewer", Some(&json!("approve"))).is_err());
        assert!(check_verdict("reviewer", Some(&json!({"verdict": "lgtm", "risk": "low", "findings": []}))).is_err());
    }

    #[test]
    fn qa_without_evidence_is_not_green() {
        let c = check_verdict("qa", Some(&json!({"verified": true, "summary": "ok", "evidence": []}))).unwrap();
        assert_eq!((c.outcome, c.reason.as_deref()), (Outcome::Fail, Some("qa_no_evidence")));
        let c =
            check_verdict("qa", Some(&json!({"verified": false, "summary": "could not run", "evidence": []}))).unwrap();
        assert_eq!(c.reason.as_deref(), Some("qa_not_verified"));
        let c = check_verdict(
            "qa",
            Some(&json!({"verified": true, "summary": "ok", "evidence": [{"command": "cargo test", "result": "ok"}]})),
        )
        .unwrap();
        assert_eq!(c.outcome, Outcome::Pass);
    }

    #[test]
    fn outcome_mapping() {
        let review = |verdict: &str| {
            check_verdict("reviewer", Some(&json!({"verdict": verdict, "risk": "low", "findings": []})))
                .unwrap()
                .outcome
        };
        assert_eq!(review("approve"), Outcome::Pass);
        assert_eq!(review("request_changes"), Outcome::Fail);
        let t =
            check_verdict("triage", Some(&json!({"kind": "bug", "risk": "low", "summary": "s", "actionable": false})))
                .unwrap();
        assert_eq!(t.reason.as_deref(), Some("not_actionable"));
        assert!(
            check_verdict("planner", Some(&json!({"summary": "s", "steps": [], "files": [], "risk": "low"}))).is_err()
        );
        let i = check_verdict("implementer", Some(&json!({"status": "blocked", "summary": "s", "files_changed": []})))
            .unwrap();
        assert_eq!(i.outcome, Outcome::Fail);
        assert_eq!(check_verdict("brand-new-role", Some(&json!({"status": "pass"}))).unwrap().outcome, Outcome::Pass);
    }

    #[test]
    fn improvement_edits_need_targets() {
        let bad = json!({"edits": [{"rank": 1, "title": "t", "kind": "role", "frequency": 1.0, "evidence": [], "proposal": "p"}]});
        assert!(check_verdict("improvement-planner", Some(&bad)).is_err());
    }

    #[test]
    fn every_role_has_an_object_schema() {
        for role in ["triage", "planner", "implementer", "qa", "reviewer", "analyst", "improvement-planner", "other"] {
            let s = schema_for_role(role);
            assert_eq!(s["type"], "object", "{role}");
            assert!(s["required"].as_array().is_some_and(|r| !r.is_empty()), "{role}");
        }
    }
}
