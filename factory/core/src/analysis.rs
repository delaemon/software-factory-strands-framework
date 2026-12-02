//! The analyst's deterministic half: run telemetry and the decision log in, a
//! report out. The objective is verified, surviving change per dollar -- never
//! output volume. Fake-engine runs are counted separately and never mixed into
//! a real figure.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Outcome;
use crate::events::RunEvent;
use crate::pricing::{PriceTable, Usage, price_for};
use crate::router::{Choice, DecisionRecord, ResolutionVerdict};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RoleModelStats {
    pub role: String,
    pub model: String,
    pub calls: u32,
    pub pass: u32,
    pub fail: u32,
    pub error: u32,
    pub usage: Usage,
    pub cost_usd: f64,
    /// Calls whose cost could not be priced; `cost_usd` leaves them out.
    pub unpriced_calls: u32,
    pub price_verified: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Report {
    pub runs_real: u32,
    pub runs_fake: u32,
    /// Real runs the router automated, not later resolved `wrong_auto`.
    pub verified_surviving: u32,
    pub asked: u32,
    pub wrong_auto: u32,
    pub cost_usd_real: f64,
    pub cost_complete: bool,
    pub cost_per_verified_change: Option<f64>,
    pub by_role_model: Vec<RoleModelStats>,
    /// Non-pass node reasons, most frequent first.
    pub failure_reasons: Vec<(String, u32)>,
    pub decisions_total: u32,
    pub decisions_resolved: u32,
    pub notes: Vec<String>,
}

pub fn analyze(runs: &[Vec<RunEvent>], decisions: &[DecisionRecord], prices: &PriceTable) -> Report {
    let mut r = Report { cost_complete: true, ..Report::default() };
    let mut stats: BTreeMap<(String, String), RoleModelStats> = BTreeMap::new();
    let mut reasons: BTreeMap<String, u32> = BTreeMap::new();
    let decision_by_run: BTreeMap<&str, &DecisionRecord> = decisions.iter().map(|d| (d.run_id.as_str(), d)).collect();

    for events in runs {
        let Some(RunEvent::RunStart { run_id, engine, .. }) = events.first() else { continue };
        if engine != "strands" {
            r.runs_fake += 1;
            continue;
        }
        r.runs_real += 1;
        for e in events {
            match e {
                RunEvent::NodeEnd { role, model, outcome, reason, usage, cost_usd, .. } => {
                    if let Some(reason) = reason.as_ref().filter(|_| *outcome != Outcome::Pass) {
                        *reasons.entry(reason.split(':').next().unwrap_or(reason).to_string()).or_default() += 1;
                    }
                    let Some(model) = model else { continue };
                    let s = stats.entry((role.clone(), model.clone())).or_insert_with(|| RoleModelStats {
                        role: role.clone(),
                        model: model.clone(),
                        price_verified: price_for(prices, model).is_some_and(|p| p.verified),
                        ..RoleModelStats::default()
                    });
                    s.calls += 1;
                    match outcome {
                        Outcome::Pass => s.pass += 1,
                        Outcome::Fail => s.fail += 1,
                        _ => s.error += 1,
                    }
                    s.usage.add(usage);
                    match cost_usd {
                        Some(c) => {
                            s.cost_usd += c;
                            r.cost_usd_real += c;
                        }
                        None => {
                            s.unpriced_calls += 1;
                            r.cost_complete = false;
                        }
                    }
                }
                RunEvent::RunEnd { .. } => {
                    let Some(d) = decision_by_run.get(run_id.as_str()) else { continue };
                    let wrong = d.resolution.as_ref().is_some_and(|x| x.verdict == ResolutionVerdict::WrongAuto);
                    match (d.choice, wrong) {
                        (Choice::Auto, false) => r.verified_surviving += 1,
                        (Choice::Auto, true) => r.wrong_auto += 1,
                        (Choice::Ask, _) => r.asked += 1,
                    }
                }
                _ => {}
            }
        }
    }
    r.cost_per_verified_change =
        (r.verified_surviving > 0 && r.cost_complete).then(|| r.cost_usd_real / f64::from(r.verified_surviving));
    r.by_role_model = stats.into_values().collect();
    let mut reasons: Vec<(String, u32)> = reasons.into_iter().collect();
    reasons.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    r.failure_reasons = reasons;
    r.decisions_total = decisions.len() as u32;
    r.decisions_resolved = decisions.iter().filter(|d| d.resolution.is_some()).count() as u32;
    if r.by_role_model.iter().any(|s| !s.price_verified) {
        r.notes.push(
            "Some prices are unverified placeholders (factory/core/src/pricing.json): treat costs as estimates.".into(),
        );
    }
    if !r.cost_complete {
        r.notes.push(
            "Some calls used an unpriced model: total cost is incomplete and cost per change is not reported.".into(),
        );
    }
    if r.runs_fake > 0 {
        r.notes.push(format!("{} fake-engine run(s) excluded: they are never a real result.", r.runs_fake));
    }
    if r.runs_real == 0 {
        r.notes.push("No real runs yet: nothing here measures the factory.".into());
    }
    r
}

pub fn render_markdown(r: &Report) -> String {
    let mut s = String::from("# Factory analysis\n\n");
    s.push_str("Objective: verified, surviving change per dollar.\n\n");
    s.push_str(&format!(
        "| real runs | fake runs (excluded) | verified & surviving | asked | wrong_auto | cost (USD) | per verified change |\n| --- | --- | --- | --- | --- | --- | --- |\n| {} | {} | {} | {} | {} | {:.4}{} | {} |\n\n",
        r.runs_real,
        r.runs_fake,
        r.verified_surviving,
        r.asked,
        r.wrong_auto,
        r.cost_usd_real,
        if r.cost_complete { "" } else { " (incomplete)" },
        r.cost_per_verified_change.map_or("n/a".to_string(), |c| format!("{c:.4}")),
    ));
    if !r.by_role_model.is_empty() {
        s.push_str("## By role and model\n\n| role | model | calls | pass | fail | error | in tok | out tok | cache read | cost | unpriced |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |\n");
        for m in &r.by_role_model {
            s.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {:.4}{} | {} |\n",
                m.role,
                m.model,
                m.calls,
                m.pass,
                m.fail,
                m.error,
                m.usage.input_tokens,
                m.usage.output_tokens,
                m.usage.cache_read_input_tokens,
                m.cost_usd,
                if m.price_verified { "" } else { " (est.)" },
                m.unpriced_calls
            ));
        }
        s.push('\n');
    }
    if !r.failure_reasons.is_empty() {
        s.push_str("## Failure reasons\n\n");
        for (reason, n) in &r.failure_reasons {
            s.push_str(&format!("- {reason}: {n}\n"));
        }
        s.push('\n');
    }
    s.push_str(&format!("## Router\n\n{} decisions, {} resolved.\n\n", r.decisions_total, r.decisions_resolved));
    if !r.notes.is_empty() {
        s.push_str("## Notes\n\n");
        for n in &r.notes {
            s.push_str(&format!("- {n}\n"));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Task;
    use crate::pricing::price_table;
    use crate::router::decision::{Resolution, ResolvedBy};
    use crate::router::route::RouteResult;
    use crate::router::route::tests_support::features;

    fn run(id: &str, engine: &str, cost: Option<f64>) -> Vec<RunEvent> {
        vec![
            RunEvent::RunStart {
                run_id: id.into(),
                ts: "t".into(),
                flow: "change".into(),
                task: Task { id: "t".into(), title: "t".into(), body: String::new() },
                engine: engine.into(),
            },
            RunEvent::NodeEnd {
                run_id: id.into(),
                ts: "t".into(),
                node: "implement".into(),
                role: "implementer".into(),
                attempt: 1,
                outcome: Outcome::Fail,
                reason: Some("implementer_blocked".into()),
                output: None,
                model: Some("bedrock/global.anthropic.claude-sonnet-5-5".into()),
                usage: Usage { input_tokens: 10, output_tokens: 5, ..Usage::default() },
                cost_usd: cost,
                duration_ms: 1,
                next: None,
                next_reason: None,
            },
            RunEvent::RunEnd {
                run_id: id.into(),
                ts: "t".into(),
                outcome: Outcome::Pass,
                reason: None,
                decision: None,
                cost_usd: cost.unwrap_or(0.0),
                cost_known: cost.is_some(),
            },
        ]
    }

    fn decision(run: &str, choice: Choice, wrong: bool) -> DecisionRecord {
        let r = RouteResult {
            choice,
            confidence: 0.9,
            reason: String::new(),
            bucket: "low|app".into(),
            novelty: false,
            hard: false,
            threshold: 0.55,
        };
        let mut d = DecisionRecord::new(format!("d-{run}"), "t".into(), run.into(), "task".into(), features(), r);
        if wrong {
            d.resolution = Some(Resolution {
                by: ResolvedBy::Outcome,
                verdict: ResolutionVerdict::WrongAuto,
                note: String::new(),
            });
        }
        d
    }

    #[test]
    fn fake_runs_never_count_and_wrong_auto_does_not_survive() {
        let runs = vec![run("a", "strands", Some(1.0)), run("b", "strands", Some(3.0)), run("f", "fake", Some(0.0))];
        let ds = vec![
            decision("a", Choice::Auto, false),
            decision("b", Choice::Auto, true),
            decision("f", Choice::Auto, false),
        ];
        let r = analyze(&runs, &ds, &price_table());
        assert_eq!((r.runs_real, r.runs_fake, r.verified_surviving, r.wrong_auto), (2, 1, 1, 1));
        assert_eq!(r.cost_per_verified_change, Some(4.0), "all real spend over surviving changes");
        assert_eq!(r.by_role_model[0].calls, 2);
        assert_eq!(r.failure_reasons, vec![("implementer_blocked".to_string(), 2)]);
        assert!(render_markdown(&r).contains("| 2 | 1 | 1 | 0 | 1 | 4.0000 | 4.0000 |"));
    }

    #[test]
    fn unpriced_calls_make_cost_incomplete() {
        let r = analyze(&[run("a", "strands", None)], &[decision("a", Choice::Auto, false)], &price_table());
        assert!(!r.cost_complete);
        assert_eq!(r.cost_per_verified_change, None);
        assert!(r.notes.iter().any(|n| n.contains("incomplete")));
    }
}
