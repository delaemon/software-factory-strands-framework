//! Recompute per-bucket ask thresholds from resolved decisions.
//!
//! - `wrong_auto` in a bucket (>= min_samples_wrong_auto) => ask MORE: threshold +step.
//! - resolved soft asks in a bucket >= min_samples and mostly `unneeded`
//!   (>= unneeded_ratio) => ask LESS: threshold -step.
//! - Never more than one step per bucket per run; decisions that justified a
//!   move are recorded as consumed so the same evidence never moves it twice.
//! - Hard asks (failed work, guards) are ignored: no threshold can change them.
//!
//! Every move writes a changelog entry saying why.

use std::collections::BTreeMap;

use super::decision::{DecisionRecord, ResolutionVerdict};
use super::policy::{BucketPolicy, ChangelogEntry, Evidence, Policy, threshold_for};
use super::route::Choice;

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

pub fn learn(policy: &Policy, decisions: &[DecisionRecord], now_iso: &str) -> (Policy, Vec<ChangelogEntry>) {
    let mut next = policy.clone();
    let mut changes = Vec::new();
    let mut by_bucket: BTreeMap<&str, Vec<&DecisionRecord>> = BTreeMap::new();
    for d in decisions {
        if d.resolution.is_none() {
            continue;
        }
        if next.buckets.get(&d.bucket).is_some_and(|b| b.consumed.contains(&d.id)) {
            continue;
        }
        by_bucket.entry(d.bucket.as_str()).or_default().push(d);
    }
    for (bucket, ds) in by_bucket {
        let mut ev = Evidence::default();
        for d in &ds {
            let Some(r) = &d.resolution else { continue };
            match (d.choice, r.verdict) {
                (Choice::Auto, ResolutionVerdict::WrongAuto) => ev.wrong_auto += 1,
                (Choice::Auto, _) => ev.ok_auto += 1,
                (Choice::Ask, _) if d.hard => {}
                (Choice::Ask, ResolutionVerdict::Unneeded) => ev.unneeded += 1,
                (Choice::Ask, ResolutionVerdict::Needed) => ev.needed += 1,
                (Choice::Ask, ResolutionVerdict::WrongAuto) => {}
            }
        }
        let from = threshold_for(&next, bucket);
        let asks = ev.unneeded + ev.needed;
        let (to, reason) = if ev.wrong_auto >= next.min_samples_wrong_auto {
            (
                round3((from + next.step).min(next.max_threshold)),
                format!("{} automatic decision(s) resolved wrong_auto: ask more in {bucket}", ev.wrong_auto),
            )
        } else if asks >= next.min_samples && f64::from(ev.unneeded) / f64::from(asks) >= next.unneeded_ratio {
            (
                round3((from - next.step).max(next.min_threshold)),
                format!(
                    "{}/{asks} asks resolved unneeded (>= {}): ask less in {bucket}",
                    ev.unneeded, next.unneeded_ratio
                ),
            )
        } else {
            (from, String::new())
        };
        if to == from {
            continue;
        }
        let mut consumed = next.buckets.get(bucket).map(|b| b.consumed.clone()).unwrap_or_default();
        consumed.extend(ds.iter().map(|d| d.id.clone()));
        next.buckets.insert(bucket.to_string(), BucketPolicy { threshold: to, consumed });
        let entry =
            ChangelogEntry { ts: now_iso.to_string(), bucket: bucket.to_string(), from, to, reason, evidence: ev };
        next.changelog.push(entry.clone());
        changes.push(entry);
    }
    (next, changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::decision::{Resolution, ResolvedBy};
    use crate::router::policy::default_policy;
    use crate::router::route::{RouteResult, tests_support::features};

    fn decision(id: &str, choice: Choice, hard: bool, verdict: ResolutionVerdict) -> DecisionRecord {
        let r = RouteResult {
            choice,
            confidence: 0.5,
            reason: String::new(),
            bucket: "low|app".into(),
            novelty: false,
            hard,
            threshold: 0.55,
        };
        let mut d = DecisionRecord::new(id.into(), "t".into(), "run".into(), "task".into(), features(), r);
        d.resolution = Some(Resolution { by: ResolvedBy::Human, verdict, note: String::new() });
        d
    }

    #[test]
    fn wrong_auto_raises_the_threshold_once() {
        let p = default_policy(0.55, 5.0);
        let ds = vec![decision("a", Choice::Auto, false, ResolutionVerdict::WrongAuto)];
        let (p2, changes) = learn(&p, &ds, "now");
        assert_eq!(changes.len(), 1);
        assert_eq!(p2.buckets["low|app"].threshold, 0.6);
        let (p3, changes) = learn(&p2, &ds, "later");
        assert!(changes.is_empty(), "the same evidence never moves a bucket twice");
        assert_eq!(p3.buckets["low|app"].threshold, 0.6);
    }

    #[test]
    fn mostly_unneeded_asks_lower_it_after_enough_samples() {
        let p = default_policy(0.55, 5.0);
        let mut ds: Vec<DecisionRecord> =
            (0..4).map(|i| decision(&format!("u{i}"), Choice::Ask, false, ResolutionVerdict::Unneeded)).collect();
        assert!(learn(&p, &ds, "now").1.is_empty(), "4 samples are not enough");
        ds.push(decision("u4", Choice::Ask, false, ResolutionVerdict::Unneeded));
        let (p2, changes) = learn(&p, &ds, "now");
        assert_eq!(changes[0].to, 0.5);
        assert_eq!(p2.changelog.len(), 1);
    }

    #[test]
    fn hard_asks_never_teach() {
        let p = default_policy(0.55, 5.0);
        let ds: Vec<DecisionRecord> =
            (0..10).map(|i| decision(&format!("h{i}"), Choice::Ask, true, ResolutionVerdict::Unneeded)).collect();
        assert!(learn(&p, &ds, "now").1.is_empty());
    }

    #[test]
    fn thresholds_stay_within_bounds() {
        let mut p = default_policy(0.95, 5.0);
        p.default_threshold = 0.95;
        let ds = vec![decision("a", Choice::Auto, false, ResolutionVerdict::WrongAuto)];
        assert!(learn(&p, &ds, "now").1.is_empty(), "already at max: nothing to move");
    }
}
