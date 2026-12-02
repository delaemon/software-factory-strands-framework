//! Router policy: the thresholds the router reads and `learn` rewrites
//! (`decisions/policy.json`). Parsing and defaults only. A router a person can
//! read and edit: this file and policy.json are all of it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BucketPolicy {
    pub threshold: f64,
    /// Decision ids whose evidence already moved this bucket: never counted twice.
    #[serde(default)]
    pub consumed: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Evidence {
    pub unneeded: u32,
    pub needed: u32,
    pub wrong_auto: u32,
    pub ok_auto: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangelogEntry {
    pub ts: String,
    pub bucket: String,
    pub from: f64,
    pub to: f64,
    pub reason: String,
    pub evidence: Evidence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Penalties {
    pub risk_medium: f64,
    pub risk_high: f64,
    pub touches_factory: f64,
    pub extra_attempt: f64,
    pub over_cost: f64,
    pub novel: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Policy {
    pub version: u32,
    /// Ask when confidence (estimated P(auto is safe)) is below the bucket's threshold.
    pub default_threshold: f64,
    pub step: f64,
    pub min_threshold: f64,
    pub max_threshold: f64,
    /// Resolved soft asks needed in a bucket before "mostly unneeded" can lower its threshold.
    pub min_samples: u32,
    /// `wrong_auto` resolutions needed before a bucket's threshold is raised. Safety is asymmetric.
    pub min_samples_wrong_auto: u32,
    /// Fraction of resolved soft asks that must be `unneeded` to ask less.
    pub unneeded_ratio: f64,
    pub base_confidence: f64,
    pub penalties: Penalties,
    pub cost_soft_usd: f64,
    #[serde(default)]
    pub buckets: BTreeMap<String, BucketPolicy>,
    #[serde(default)]
    pub changelog: Vec<ChangelogEntry>,
}

pub fn default_policy(ask_below_confidence: f64, budget_usd_per_run: f64) -> Policy {
    Policy {
        version: 1,
        default_threshold: ask_below_confidence,
        step: 0.05,
        min_threshold: 0.05,
        max_threshold: 0.95,
        min_samples: 5,
        min_samples_wrong_auto: 1,
        unneeded_ratio: 0.8,
        base_confidence: 0.9,
        penalties: Penalties {
            risk_medium: 0.15,
            risk_high: 0.35,
            touches_factory: 0.1,
            extra_attempt: 0.05,
            over_cost: 0.1,
            novel: 0.15,
        },
        cost_soft_usd: budget_usd_per_run / 2.0,
        buckets: BTreeMap::new(),
        changelog: Vec::new(),
    }
}

fn merge(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(k) {
                    Some(slot) if slot.is_object() && v.is_object() => merge(slot, v),
                    _ => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, o) => *b = o.clone(),
    }
}

/// Unknown or missing keys fall back to the defaults field by field: a policy
/// that lost a penalty must not silently score everything as safe.
pub fn parse_policy(text: Option<&str>, fallback: &Policy) -> Result<Policy, String> {
    let Some(text) = text else { return Ok(fallback.clone()) };
    let over: Value = serde_json::from_str(text).map_err(|e| format!("policy.json: {e}"))?;
    let mut base = serde_json::to_value(fallback).map_err(|e| e.to_string())?;
    merge(&mut base, &over);
    serde_json::from_value(base).map_err(|e| format!("policy.json: {e}"))
}

pub fn threshold_for(policy: &Policy, bucket: &str) -> f64 {
    policy.buckets.get(bucket).map_or(policy.default_threshold, |b| b.threshold)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_policy_keeps_default_penalties() {
        let base = default_policy(0.55, 5.0);
        let p = parse_policy(Some(r#"{"penalties": {"novel": 0.2}, "default_threshold": 0.6}"#), &base).unwrap();
        assert_eq!(p.penalties.novel, 0.2);
        assert_eq!(p.penalties.risk_high, 0.35, "a missing penalty falls back, it is not zero");
        assert_eq!(p.default_threshold, 0.6);
        assert_eq!(p.cost_soft_usd, 2.5);
    }

    #[test]
    fn thresholds_per_bucket() {
        let mut p = default_policy(0.55, 5.0);
        p.buckets.insert("low|app".into(), BucketPolicy { threshold: 0.4, consumed: vec![] });
        assert_eq!(threshold_for(&p, "low|app"), 0.4);
        assert_eq!(threshold_for(&p, "high|factory"), 0.55);
    }
}
