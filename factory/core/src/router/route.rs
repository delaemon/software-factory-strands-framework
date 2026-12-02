//! The ask-vs-automate decision. Pure: features + policy + history -> decision.
//!
//! Two layers:
//!  - hard rules: states in which work has failed or a guard says stop. These
//!    always ask, whatever the learned thresholds say.
//!  - a soft score: estimated P(auto is safe), compared against the bucket's
//!    learned threshold. This is the only part `learn` moves.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::policy::{Policy, threshold_for};
use crate::verdict::Risk;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Auto,
    Ask,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteFeatures {
    pub flow: String,
    pub risk: Risk,
    pub paths: Vec<String>,
    pub gate_failures: u32,
    pub gates_did_not_run: u32,
    pub gates_ran: bool,
    pub attempts: u32,
    pub cost_usd: f64,
    /// A cost we could not compute (unpriced model) is not a cheap run.
    pub cost_known: bool,
    pub touches_factory: bool,
    pub weakens_guard: bool,
    /// `approve`, `request_changes` or `none`.
    pub reviewer_verdict: String,
    pub reviewer_risk: Option<Risk>,
    pub qa_verified: Option<bool>,
    /// Why the graph sent us here other than a normal pass, e.g. `attempts_exhausted:implement`.
    pub reason_in: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteOptions {
    pub auto_merge: bool,
    pub include_factory_changes: bool,
    pub high_risk_requires_human: bool,
}

/// What the router remembers of an earlier decision, for novelty.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PastDecision {
    pub bucket: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteResult {
    pub choice: Choice,
    pub confidence: f64,
    pub reason: String,
    pub bucket: String,
    pub novelty: bool,
    pub hard: bool,
    pub threshold: f64,
}

pub fn bucket_of(risk: Risk, touches_factory: bool) -> String {
    format!("{}|{}", risk.as_str(), if touches_factory { "factory" } else { "app" })
}

/// Path "area": the first two segments, e.g. `apps/orders` or `factory/core`.
pub fn area_of(p: &str) -> String {
    p.split('/').take(2).collect::<Vec<_>>().join("/")
}

pub fn is_novel(f: &RouteFeatures, history: &[PastDecision]) -> bool {
    let bucket = bucket_of(f.risk, f.touches_factory);
    let areas: BTreeSet<String> = f.paths.iter().map(|p| area_of(p)).collect();
    !history
        .iter()
        .any(|d| d.bucket == bucket && (areas.is_empty() || d.paths.iter().any(|p| areas.contains(&area_of(p)))))
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

pub fn route(f: &RouteFeatures, policy: &Policy, opts: &RouteOptions, history: &[PastDecision]) -> RouteResult {
    let bucket = bucket_of(f.risk, f.touches_factory);
    let novelty = is_novel(f, history);
    let threshold = threshold_for(policy, &bucket);
    let hard = |reason: String| RouteResult {
        choice: Choice::Ask,
        confidence: 0.0,
        reason: format!("hard:{reason}"),
        bucket: bucket.clone(),
        novelty,
        hard: true,
        threshold,
    };

    if let Some(r) = &f.reason_in {
        return hard(r.clone());
    }
    if !opts.auto_merge {
        return hard("autonomy.autoMerge=false".into());
    }
    if f.gate_failures > 0 {
        return hard(format!("gates_failed:{}", f.gate_failures));
    }
    if !f.gates_ran {
        return hard("gates_did_not_run".into());
    }
    // Exit 3 is never rendered as a pass, so it cannot license a merge.
    if f.gates_did_not_run > 0 {
        return hard(format!("gates_not_run:{}", f.gates_did_not_run));
    }
    if f.weakens_guard {
        return hard("weakens_guard".into());
    }
    // Never auto-merge on the agent's own "done": a verifier must approve.
    if f.reviewer_verdict != "approve" {
        return hard(format!("reviewer:{}", f.reviewer_verdict));
    }
    // "Could not verify" is not green.
    match f.qa_verified {
        Some(true) => {}
        Some(false) => return hard("qa:not_verified".into()),
        None => return hard("qa:missing".into()),
    }
    if f.touches_factory && !opts.include_factory_changes {
        return hard("factory_change_not_autonomous".into());
    }
    if opts.high_risk_requires_human && (f.reviewer_risk == Some(Risk::High) || f.risk == Risk::High) {
        return hard("high_risk_requires_human".into());
    }
    if !f.cost_known {
        return hard("cost_unknown".into());
    }

    let p = &policy.penalties;
    let mut parts = Vec::new();
    let mut c = policy.base_confidence;
    let mut pen = |amount: f64, why: String| {
        if amount > 0.0 {
            c -= amount;
            parts.push(format!("{why}-{amount}"));
        }
    };
    if f.risk == Risk::Medium {
        pen(p.risk_medium, "risk_medium".into());
    }
    if f.risk == Risk::High {
        pen(p.risk_high, "risk_high".into());
    }
    if f.touches_factory {
        pen(p.touches_factory, "touches_factory".into());
    }
    if f.attempts > 1 {
        pen(round3(p.extra_attempt * f64::from(f.attempts - 1)), format!("attempts{}", f.attempts));
    }
    if f.cost_usd > policy.cost_soft_usd {
        pen(p.over_cost, "over_cost".into());
    }
    if novelty {
        pen(p.novel, "novel".into());
    }
    let confidence = round3(c.clamp(0.0, 1.0));
    let choice = if confidence < threshold { Choice::Ask } else { Choice::Auto };
    let mut reason = match choice {
        Choice::Ask => format!("uncertain:{confidence}<{threshold}"),
        Choice::Auto => format!("confident:{confidence}>={threshold}"),
    };
    if !parts.is_empty() {
        reason.push_str(&format!(" ({})", parts.join(", ")));
    }
    RouteResult { choice, confidence, reason, bucket, novelty, hard: false, threshold }
}

#[cfg(test)]
pub(crate) mod tests_support {
    /// A green, low-risk, familiar change: the baseline other tests mutate.
    pub fn features() -> super::RouteFeatures {
        super::tests::green()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::policy::default_policy;

    pub fn green() -> RouteFeatures {
        RouteFeatures {
            flow: "change".into(),
            risk: Risk::Low,
            paths: vec!["apps/orders/core/src/pricing.rs".into()],
            gate_failures: 0,
            gates_did_not_run: 0,
            gates_ran: true,
            attempts: 1,
            cost_usd: 0.5,
            cost_known: true,
            touches_factory: false,
            weakens_guard: false,
            reviewer_verdict: "approve".into(),
            reviewer_risk: Some(Risk::Low),
            qa_verified: Some(true),
            reason_in: None,
        }
    }

    fn opts() -> RouteOptions {
        RouteOptions { auto_merge: true, include_factory_changes: true, high_risk_requires_human: true }
    }

    fn seen() -> Vec<PastDecision> {
        vec![PastDecision { bucket: "low|app".into(), paths: vec!["apps/orders/api/src/x.rs".into()] }]
    }

    #[test]
    fn a_familiar_green_low_risk_change_is_automated() {
        let r = route(&green(), &default_policy(0.55, 5.0), &opts(), &seen());
        assert_eq!(r.choice, Choice::Auto, "{}", r.reason);
        assert_eq!(r.confidence, 0.9);
        assert!(!r.novelty);
    }

    #[test]
    fn hard_rules_always_ask() {
        let p = default_policy(0.05, 5.0);
        type Tweak = Box<dyn Fn(&mut RouteFeatures)>;
        let cases: Vec<(Tweak, &str)> = vec![
            (
                Box::new(|f| f.reason_in = Some("attempts_exhausted:implement".into())),
                "hard:attempts_exhausted:implement",
            ),
            (Box::new(|f| f.gate_failures = 2), "hard:gates_failed:2"),
            (Box::new(|f| f.gates_ran = false), "hard:gates_did_not_run"),
            (Box::new(|f| f.gates_did_not_run = 1), "hard:gates_not_run:1"),
            (Box::new(|f| f.weakens_guard = true), "hard:weakens_guard"),
            (Box::new(|f| f.reviewer_verdict = "request_changes".into()), "hard:reviewer:request_changes"),
            (Box::new(|f| f.qa_verified = Some(false)), "hard:qa:not_verified"),
            (Box::new(|f| f.qa_verified = None), "hard:qa:missing"),
            (Box::new(|f| f.reviewer_risk = Some(Risk::High)), "hard:high_risk_requires_human"),
            (Box::new(|f| f.cost_known = false), "hard:cost_unknown"),
        ];
        for (mutate, want) in cases {
            let mut f = green();
            mutate(&mut f);
            let r = route(&f, &p, &opts(), &seen());
            assert_eq!((r.choice, r.hard, r.reason.as_str()), (Choice::Ask, true, want));
        }
    }

    #[test]
    fn auto_merge_off_and_factory_changes_off() {
        let p = default_policy(0.55, 5.0);
        let r = route(&green(), &p, &RouteOptions { auto_merge: false, ..opts() }, &seen());
        assert_eq!(r.reason, "hard:autonomy.autoMerge=false");
        let mut f = green();
        f.touches_factory = true;
        let r = route(&f, &p, &RouteOptions { include_factory_changes: false, ..opts() }, &seen());
        assert_eq!(r.reason, "hard:factory_change_not_autonomous");
    }

    #[test]
    fn soft_score_penalties_and_novelty() {
        let p = default_policy(0.55, 5.0);
        let mut f = green();
        f.risk = Risk::Medium;
        f.attempts = 3;
        // 0.9 - 0.15 (medium) - 0.1 (2 extra attempts) - 0.15 (novel: no medium|app history) = 0.5
        let r = route(&f, &p, &opts(), &seen());
        assert_eq!((r.choice, r.confidence), (Choice::Ask, 0.5), "{}", r.reason);
        assert!(r.novelty && !r.hard);
        assert!(r.reason.contains("novel-0.15"));
    }

    #[test]
    fn novelty_is_per_bucket_and_area() {
        let f = green();
        assert!(!is_novel(&f, &seen()));
        assert!(is_novel(
            &f,
            &[PastDecision { bucket: "low|app".into(), paths: vec!["factory/core/src/x.rs".into()] }]
        ));
        assert!(is_novel(&f, &[]));
    }
}
