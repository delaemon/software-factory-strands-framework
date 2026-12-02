//! The decision log record (`decisions/decisions.jsonl`, append-only except for
//! filling a `resolution` once).

use serde::{Deserialize, Serialize};

use super::route::{Choice, PastDecision, RouteFeatures, RouteResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionVerdict {
    /// We asked, and asking was right.
    Needed,
    /// We asked, and the human just said go.
    Unneeded,
    /// We automated, and that was wrong.
    WrongAuto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolvedBy {
    Human,
    Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    pub by: ResolvedBy,
    pub verdict: ResolutionVerdict,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionRecord {
    pub id: String,
    pub ts: String,
    pub run_id: String,
    pub task_id: String,
    pub choice: Choice,
    pub reason: String,
    pub confidence: f64,
    pub features: RouteFeatures,
    pub bucket: String,
    pub novelty: bool,
    pub hard: bool,
    pub threshold: f64,
    pub resolution: Option<Resolution>,
}

impl DecisionRecord {
    pub fn new(
        id: String,
        ts: String,
        run_id: String,
        task_id: String,
        features: RouteFeatures,
        r: RouteResult,
    ) -> Self {
        Self {
            id,
            ts,
            run_id,
            task_id,
            choice: r.choice,
            reason: r.reason,
            confidence: r.confidence,
            features,
            bucket: r.bucket,
            novelty: r.novelty,
            hard: r.hard,
            threshold: r.threshold,
            resolution: None,
        }
    }

    pub fn past(&self) -> PastDecision {
        PastDecision { bucket: self.bucket.clone(), paths: self.features.paths.clone() }
    }
}

/// Lines that do not parse are skipped (and counted), never fatal: one bad line
/// must not stop the router from reading the rest of its history.
pub fn parse_decisions(text: &str) -> (Vec<DecisionRecord>, usize) {
    let mut bad = 0;
    let records = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| match serde_json::from_str(l) {
            Ok(r) => Some(r),
            Err(_) => {
                bad += 1;
                None
            }
        })
        .collect();
    (records, bad)
}
