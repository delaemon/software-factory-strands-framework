//! The gate vocabulary. Every gate answers with one of four exits:
//!
//! | exit | means | shown as |
//! | --- | --- | --- |
//! | 0 | ran, passed | `ok` |
//! | 1 | ran, failed | `FAIL` |
//! | 2 | could not look | `FAIL` |
//! | 3 | not configured / did not run | `note did not run` -- never a pass |
//!
//! An application command's own exit code is translated (zero passes, anything
//! else fails) before it gets here, so a test runner that happens to exit 3 can
//! never be mistaken for "did not run".

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Fast,
    Quick,
    Full,
}

impl Tier {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "fast" => Some(Self::Fast),
            "quick" => Some(Self::Quick),
            "full" => Some(Self::Full),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Quick => "quick",
            Self::Full => "full",
        }
    }

    /// Does a run at tier `self` ask a gate whose cheapest tier is `gate`?
    pub fn includes(self, gate: Tier) -> bool {
        gate <= self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "u8", try_from = "u8")]
pub enum GateExit {
    Passed = 0,
    Failed = 1,
    CouldNotLook = 2,
    DidNotRun = 3,
}

impl From<GateExit> for u8 {
    fn from(e: GateExit) -> u8 {
        e as u8
    }
}

impl TryFrom<u8> for GateExit {
    type Error = String;
    fn try_from(v: u8) -> Result<Self, String> {
        match v {
            0 => Ok(Self::Passed),
            1 => Ok(Self::Failed),
            2 => Ok(Self::CouldNotLook),
            3 => Ok(Self::DidNotRun),
            _ => Err(format!("gate exit {v} is not in the vocabulary")),
        }
    }
}

impl GateExit {
    pub fn label(self) -> &'static str {
        match self {
            Self::Passed => "ok",
            Self::Failed | Self::CouldNotLook => "FAIL",
            Self::DidNotRun => "note",
        }
    }

    /// Translate an application command's exit status. Only zero passes.
    pub fn from_command(status: Option<i32>) -> Self {
        if status == Some(0) { Self::Passed } else { Self::Failed }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateResult {
    pub name: String,
    pub tier: Tier,
    pub exit: GateExit,
    pub summary: String,
    #[serde(default)]
    pub evidence: Vec<String>,
    /// The change touches a guard (gates, CI, autonomy, policy). Never a
    /// failure by itself; the router always asks a human about it.
    #[serde(default)]
    pub weakens_guard: bool,
}

/// One gate run at one tier, as the router and the implementer see it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GateRun {
    pub tier: Option<Tier>,
    pub results: Vec<GateResult>,
}

impl GateRun {
    pub fn failed(&self) -> Vec<&GateResult> {
        self.results.iter().filter(|r| matches!(r.exit, GateExit::Failed | GateExit::CouldNotLook)).collect()
    }

    pub fn did_not_run(&self) -> Vec<&GateResult> {
        self.results.iter().filter(|r| r.exit == GateExit::DidNotRun).collect()
    }

    pub fn weakens_guard(&self) -> bool {
        self.results.iter().any(|r| r.weakens_guard)
    }

    /// The run's own exit: any failure is 1, else any did-not-run is 3, else 0.
    /// An empty run did not run.
    pub fn exit(&self) -> GateExit {
        if !self.failed().is_empty() {
            GateExit::Failed
        } else if self.results.is_empty() || !self.did_not_run().is_empty() {
            GateExit::DidNotRun
        } else {
            GateExit::Passed
        }
    }

    /// The one line a person reads. Only a full run with every gate passing may
    /// say "all gates pass"; lower tiers name what they skipped.
    pub fn headline(&self, skipped: &[String]) -> String {
        let tier = self.tier.map_or("?", Tier::as_str);
        match self.exit() {
            GateExit::Passed if self.tier == Some(Tier::Full) => {
                format!("all gates pass ({} gates, tier full)", self.results.len())
            }
            GateExit::Passed => format!(
                "{} gates pass at tier {tier}; not run at this tier: {}",
                self.results.len(),
                if skipped.is_empty() { "none".to_string() } else { skipped.join(", ") }
            ),
            GateExit::DidNotRun => {
                let names: Vec<&str> = self.did_not_run().iter().map(|r| r.name.as_str()).collect();
                format!(
                    "NOT GREEN: did not run: {}",
                    if names.is_empty() { "every gate".into() } else { names.join(", ") }
                )
            }
            _ => {
                let names: Vec<&str> = self.failed().iter().map(|r| r.name.as_str()).collect();
                format!("FAIL: {}", names.join(", "))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(name: &str, exit: GateExit) -> GateResult {
        GateResult {
            name: name.into(),
            tier: Tier::Fast,
            exit,
            summary: String::new(),
            evidence: vec![],
            weakens_guard: false,
        }
    }

    #[test]
    fn did_not_run_is_never_a_pass() {
        let run =
            GateRun { tier: Some(Tier::Full), results: vec![r("a", GateExit::Passed), r("b", GateExit::DidNotRun)] };
        assert_eq!(run.exit(), GateExit::DidNotRun);
        assert!(run.headline(&[]).starts_with("NOT GREEN"));
        assert_eq!(GateRun::default().exit(), GateExit::DidNotRun, "nothing ran, nothing passed");
    }

    #[test]
    fn only_full_says_all_gates_pass() {
        let mut run = GateRun { tier: Some(Tier::Quick), results: vec![r("a", GateExit::Passed)] };
        assert!(run.headline(&["e2e".into()]).contains("not run at this tier: e2e"));
        run.tier = Some(Tier::Full);
        assert!(run.headline(&[]).starts_with("all gates pass"));
    }

    #[test]
    fn could_not_look_fails() {
        let run = GateRun { tier: Some(Tier::Full), results: vec![r("a", GateExit::CouldNotLook)] };
        assert_eq!(run.exit(), GateExit::Failed);
        assert_eq!(GateExit::CouldNotLook.label(), "FAIL");
    }

    #[test]
    fn command_exit_three_is_a_failure_not_a_skip() {
        assert_eq!(GateExit::from_command(Some(3)), GateExit::Failed);
        assert_eq!(GateExit::from_command(None), GateExit::Failed);
        assert_eq!(GateExit::from_command(Some(0)), GateExit::Passed);
    }

    #[test]
    fn tiers_nest() {
        assert!(Tier::Full.includes(Tier::Fast));
        assert!(!Tier::Fast.includes(Tier::Quick));
        assert_eq!(serde_json::to_value(GateExit::DidNotRun).unwrap(), serde_json::json!(3));
    }
}
