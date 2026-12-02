//! Flows: graphs whose nodes are roles, gates, the router and actions, and whose
//! edges are outcomes. Loading, validation and edge selection. See
//! docs/CONTRACT.md "Flow contract".

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Outcome;
use crate::gates::Tier;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Agent,
    Gates,
    Route,
    Action,
    End,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FlowNode {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<NodeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<Tier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// Include the working-tree diff in the prompt.
    #[serde(default)]
    pub diff: bool,
    /// Named inputs the shell resolves into the prompt (e.g. `analysis_report`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
}

impl FlowNode {
    pub fn kind(&self) -> NodeKind {
        self.kind.unwrap_or(if self.role.is_some() { NodeKind::Agent } else { NodeKind::End })
    }
}

/// Which outcome of `from` takes an edge. Absent = `pass` only; `*` = any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    Pass,
    Is(Outcome),
    Any,
}

impl Serialize for When {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Pass => s.serialize_str("pass"),
            Self::Is(o) => s.serialize_str(o.as_str()),
            Self::Any => s.serialize_str("*"),
        }
    }
}

impl<'de> Deserialize<'de> for When {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if s == "*" {
            return Ok(Self::Any);
        }
        let o: Outcome = serde_json::from_value(serde_json::Value::String(s.clone()))
            .map_err(|_| serde::de::Error::custom(format!("bad when {s}")))?;
        Ok(Self::Is(o))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowEdge {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<When>,
    /// Route instead once `to` has already run this many times.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_attempts: Option<u32>,
}

impl FlowEdge {
    fn when(&self) -> When {
        self.when.unwrap_or(When::Pass)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flow {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub start: String,
    pub nodes: BTreeMap<String, FlowNode>,
    pub edges: Vec<FlowEdge>,
}

pub fn parse_flow(text: &str, source: &str) -> Result<Flow, String> {
    let f: Flow = serde_json::from_str(text).map_err(|e| format!("{source}: {e}"))?;
    let err = |m: String| Err(format!("{source}: {m}"));
    if !f.nodes.contains_key(&f.start) {
        return err(format!("start node \"{}\" not defined", f.start));
    }
    for (id, n) in &f.nodes {
        match n.kind() {
            NodeKind::Agent if n.role.is_none() => return err(format!("node {id}: agent without role")),
            NodeKind::Gates if n.tier.is_none() => return err(format!("node {id}: gates without tier")),
            NodeKind::Action if n.action.is_none() => return err(format!("node {id}: action without action name")),
            _ => {}
        }
    }
    let routes = f.nodes.values().filter(|n| n.kind() == NodeKind::Route).count();
    if routes > 1 {
        return err("more than one route node".into());
    }
    for e in &f.edges {
        if !f.nodes.contains_key(&e.from) {
            return err(format!("edge from unknown node {}", e.from));
        }
        if !f.nodes.contains_key(&e.to) {
            return err(format!("edge to unknown node {}", e.to));
        }
        if e.max_attempts == Some(0) {
            return err(format!("edge {}->{}: bad maxAttempts", e.from, e.to));
        }
        if e.max_attempts.is_some() && routes == 0 {
            return err(format!("edge {}->{}: maxAttempts needs a route node", e.from, e.to));
        }
    }
    Ok(f)
}

pub fn route_node_of(flow: &Flow) -> Option<&str> {
    flow.nodes.iter().find(|(_, n)| n.kind() == NodeKind::Route).map(|(id, _)| id.as_str())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Next {
    pub to: Option<String>,
    pub reason: Option<String>,
}

/// Which node runs after `from` finished with `outcome`.
///  - an edge whose `when` equals the outcome wins, then a default edge (no
///    `when`, which matches `pass` only -- so an `error` can never fall through
///    to the next step), then a `*` edge;
///  - an edge whose target already ran `maxAttempts` times routes instead,
///    reason `attempts_exhausted`;
///  - no edge: route with `unhandled_outcome`, unless the route already ran.
pub fn pick_next(flow: &Flow, from: &str, outcome: Outcome, visits: &BTreeMap<String, u32>) -> Next {
    if flow.nodes.get(from).is_none_or(|n| n.kind() == NodeKind::End) {
        return Next { to: None, reason: None };
    }
    let out: Vec<&FlowEdge> = flow.edges.iter().filter(|e| e.from == from).collect();
    let edge = out
        .iter()
        .find(|e| e.when == Some(When::Is(outcome)))
        .or_else(|| if outcome == Outcome::Pass { out.iter().find(|e| e.when() == When::Pass) } else { None })
        .or_else(|| out.iter().find(|e| e.when() == When::Any));
    let route = route_node_of(flow);
    let to_route = |reason: String| match route {
        Some(r) if r != from && visits.get(r).copied().unwrap_or(0) == 0 => {
            Next { to: Some(r.to_string()), reason: Some(reason) }
        }
        _ => Next { to: None, reason: Some(reason) },
    };
    let Some(edge) = edge else {
        return to_route(format!("unhandled_outcome:{from}:{}", outcome.as_str()));
    };
    if let Some(max) = edge.max_attempts
        && visits.get(&edge.to).copied().unwrap_or(0) >= max
    {
        return to_route(format!("attempts_exhausted:{}", edge.to));
    }
    Next { to: Some(edge.to.clone()), reason: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLOW: &str = r#"{
      "name": "t", "start": "a",
      "nodes": {"a": {"role": "implementer"}, "g": {"kind": "gates", "tier": "quick"},
                "route": {"kind": "route"}, "end": {"kind": "end"}},
      "edges": [
        {"from": "a", "to": "g"},
        {"from": "g", "to": "route"},
        {"from": "g", "to": "a", "when": "fail", "maxAttempts": 2},
        {"from": "route", "to": "end", "when": "*"}
      ]}"#;

    fn visits(pairs: &[(&str, u32)]) -> BTreeMap<String, u32> {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn default_edge_matches_pass_only() {
        let f = parse_flow(FLOW, "t").unwrap();
        assert_eq!(pick_next(&f, "a", Outcome::Pass, &visits(&[])).to.as_deref(), Some("g"));
        let n = pick_next(&f, "a", Outcome::Error, &visits(&[("a", 1)]));
        assert_eq!(n.to.as_deref(), Some("route"), "an error never falls through to the next step");
        assert_eq!(n.reason.as_deref(), Some("unhandled_outcome:a:error"));
    }

    #[test]
    fn retries_until_max_attempts_then_routes() {
        let f = parse_flow(FLOW, "t").unwrap();
        assert_eq!(pick_next(&f, "g", Outcome::Fail, &visits(&[("a", 1)])).to.as_deref(), Some("a"));
        let n = pick_next(&f, "g", Outcome::Fail, &visits(&[("a", 2)]));
        assert_eq!((n.to.as_deref(), n.reason.as_deref()), (Some("route"), Some("attempts_exhausted:a")));
    }

    #[test]
    fn route_runs_once_and_end_stops() {
        let f = parse_flow(FLOW, "t").unwrap();
        assert_eq!(pick_next(&f, "route", Outcome::Ask, &visits(&[("route", 1)])).to.as_deref(), Some("end"));
        assert_eq!(pick_next(&f, "end", Outcome::Pass, &visits(&[])).to, None);
        let n = pick_next(&f, "a", Outcome::Error, &visits(&[("route", 1)]));
        assert_eq!(n.to, None, "the route never runs twice");
    }

    #[test]
    fn validation() {
        assert!(
            parse_flow(r#"{"name":"x","start":"nope","nodes":{},"edges":[]}"#, "x").unwrap_err().contains("start node")
        );
        assert!(
            parse_flow(r#"{"name":"x","start":"a","nodes":{"a":{"kind":"gates"}},"edges":[]}"#, "x")
                .unwrap_err()
                .contains("gates without tier")
        );
        assert!(
            parse_flow(r#"{"name":"x","start":"a","nodes":{"a":{"role":"r"}},"edges":[{"from":"a","to":"a","when":"fail","maxAttempts":2}]}"#, "x")
                .unwrap_err()
                .contains("needs a route node")
        );
        assert!(
            parse_flow(r#"{"name":"x","start":"a","nodes":{"a":{"role":"r"}},"edges":[{"from":"a","to":"b"}]}"#, "x")
                .unwrap_err()
                .contains("unknown node b")
        );
        assert!(
            parse_flow(
                r#"{"name":"x","start":"a","nodes":{"a":{"role":"r"}},"edges":[{"from":"a","to":"a","when":"maybe"}]}"#,
                "x"
            )
            .is_err()
        );
    }
}
