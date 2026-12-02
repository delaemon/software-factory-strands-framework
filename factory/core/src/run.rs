//! What a run has learned so far, and the router features derived from it.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::config::FactoryConfig;
use crate::gates::GateRun;
use crate::router::RouteFeatures;
use crate::verdict::Risk;

#[derive(Debug, Clone, Default)]
pub struct RunState {
    pub flow: String,
    pub visits: BTreeMap<String, u32>,
    /// Role -> its last verdict.
    pub outputs: BTreeMap<String, Value>,
    /// The most recent gate run.
    pub gates: Option<GateRun>,
    pub cost_usd: f64,
    /// False once any node's cost could not be priced.
    pub cost_known: bool,
    /// Paths changed in the working tree, as git reports them.
    pub changed_paths: Vec<String>,
    /// Why the graph went to the route node other than a normal pass.
    pub reason_in: Option<String>,
}

impl RunState {
    pub fn new(flow: &str) -> Self {
        Self { flow: flow.to_string(), cost_known: true, ..Self::default() }
    }

    pub fn add_cost(&mut self, cost: Option<f64>) {
        match cost {
            Some(c) => self.cost_usd += c,
            None => self.cost_known = false,
        }
    }

    fn risk_of(&self, role: &str) -> Option<Risk> {
        self.outputs.get(role).and_then(|v| serde_json::from_value(v["risk"].clone()).ok())
    }

    pub fn features(&self, cfg: &FactoryConfig) -> RouteFeatures {
        let mut paths: BTreeSet<String> = self.changed_paths.iter().cloned().collect();
        if let Some(files) = self.outputs.get("implementer").and_then(|v| v["files_changed"].as_array()) {
            paths.extend(files.iter().filter_map(|f| f.as_str().map(str::to_string)));
        }
        let paths: Vec<String> = paths.into_iter().collect();
        let risk = [self.risk_of("triage"), self.risk_of("planner")].into_iter().flatten().max().unwrap_or(Risk::Low);
        let reviewer = self.outputs.get("reviewer");
        let gates = self.gates.as_ref();
        RouteFeatures {
            flow: self.flow.clone(),
            risk,
            touches_factory: paths.iter().any(|p| cfg.is_factory_path(p)),
            weakens_guard: paths.iter().any(|p| cfg.is_guard_path(p))
                || reviewer.is_some_and(|r| r["weakens_guard"] == Value::Bool(true))
                || gates.is_some_and(GateRun::weakens_guard),
            paths,
            gate_failures: gates.map_or(0, |g| g.failed().len() as u32),
            gates_did_not_run: gates.map_or(0, |g| g.did_not_run().len() as u32),
            gates_ran: gates.is_some_and(|g| !g.results.is_empty()),
            attempts: self.visits.get("implement").copied().unwrap_or(0).max(1),
            cost_usd: self.cost_usd,
            cost_known: self.cost_known,
            reviewer_verdict: reviewer.and_then(|r| r["verdict"].as_str()).unwrap_or("none").to_string(),
            reviewer_risk: self.risk_of("reviewer"),
            qa_verified: self.outputs.get("qa").and_then(|q| q["verified"].as_bool()),
            reason_in: self.reason_in.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::{GateExit, GateResult, Tier};
    use serde_json::json;

    fn cfg() -> FactoryConfig {
        crate::config::parse_config(include_str!("../../../factory.config.json")).unwrap()
    }

    #[test]
    fn features_from_a_run() {
        let mut s = RunState::new("change");
        s.outputs.insert("triage".into(), json!({"risk": "low"}));
        s.outputs.insert("planner".into(), json!({"risk": "medium"}));
        s.outputs.insert("implementer".into(), json!({"files_changed": ["apps/orders/core/src/pricing.rs"]}));
        s.outputs.insert("qa".into(), json!({"verified": true}));
        s.outputs.insert("reviewer".into(), json!({"verdict": "approve", "risk": "high", "weakens_guard": false}));
        s.visits.insert("implement".into(), 2);
        s.changed_paths = vec!["factory/agents/qa.md".into()];
        s.gates = Some(GateRun {
            tier: Some(Tier::Full),
            results: vec![GateResult {
                name: "x".into(),
                tier: Tier::Full,
                exit: GateExit::DidNotRun,
                summary: String::new(),
                evidence: vec![],
                weakens_guard: false,
            }],
        });
        s.add_cost(Some(0.25));
        let f = s.features(&cfg());
        assert_eq!(f.risk, Risk::Medium, "the highest of triage and planner");
        assert_eq!(f.reviewer_risk, Some(Risk::High));
        assert_eq!(f.paths, vec!["apps/orders/core/src/pricing.rs", "factory/agents/qa.md"]);
        assert!(f.touches_factory);
        assert!(!f.weakens_guard);
        assert_eq!((f.gates_ran, f.gates_did_not_run, f.attempts), (true, 1, 2));
        assert_eq!(f.qa_verified, Some(true));
        assert!(f.cost_known);
    }

    #[test]
    fn guard_paths_and_unpriced_cost() {
        let mut s = RunState::new("change");
        s.changed_paths = vec!["factory.config.json".into()];
        s.add_cost(None);
        let f = s.features(&cfg());
        assert!(f.weakens_guard);
        assert!(!f.cost_known);
        assert!(!f.gates_ran);
        assert_eq!(f.reviewer_verdict, "none");
        assert_eq!(f.qa_verified, None);
    }
}
