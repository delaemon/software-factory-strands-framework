//! Every gate, tiered, one verdict.
//!
//! Gates run in cause-first order: a result earlier in the list can invalidate
//! the ones after it (code that does not format or lint makes every test
//! result suspect), so this order is also the order of the work.

mod checks;

use std::path::Path;

use factory_core::config::FactoryConfig;
use factory_core::gates::{GateExit, GateResult, GateRun, Tier};

pub struct GateDef {
    pub name: &'static str,
    pub tier: Tier,
    pub run: fn(&Ctx<'_>) -> Outcome,
}

/// What a gate returns before the runner stamps its name and tier on it.
pub struct Outcome {
    pub exit: GateExit,
    pub summary: String,
    pub evidence: Vec<String>,
    pub weakens_guard: bool,
}

impl Outcome {
    pub fn new(exit: GateExit, summary: impl Into<String>) -> Self {
        Self { exit, summary: summary.into(), evidence: vec![], weakens_guard: false }
    }

    pub fn with_evidence(mut self, evidence: Vec<String>) -> Self {
        self.evidence = evidence;
        self
    }
}

pub struct Ctx<'a> {
    /// The tree being checked (the repository root, or a run's worktree).
    pub dir: &'a Path,
    /// Where `target/` lives, shared across worktrees so a run does not rebuild everything.
    pub target_dir: &'a Path,
    pub config: &'a FactoryConfig,
}

pub const GATES: &[GateDef] = &[
    GateDef { name: "secrets", tier: Tier::Fast, run: checks::secrets },
    GateDef { name: "config", tier: Tier::Fast, run: checks::config },
    GateDef { name: "fmt", tier: Tier::Fast, run: checks::fmt },
    GateDef { name: "boundary", tier: Tier::Fast, run: checks::boundary },
    GateDef { name: "clippy", tier: Tier::Quick, run: checks::clippy },
    GateDef { name: "factory-test", tier: Tier::Quick, run: checks::factory_test },
    GateDef { name: "app-test", tier: Tier::Quick, run: checks::app_test },
    GateDef { name: "app-e2e", tier: Tier::Full, run: checks::app_e2e },
    GateDef { name: "mutation", tier: Tier::Full, run: checks::mutation },
    GateDef { name: "ci-parity", tier: Tier::Full, run: checks::ci_parity },
    GateDef { name: "guard-weakening", tier: Tier::Full, run: checks::guard_weakening },
];

pub fn run_gates(ctx: &Ctx<'_>, tier: Tier, mut progress: impl FnMut(&GateResult)) -> (GateRun, Vec<String>) {
    let mut run = GateRun { tier: Some(tier), results: vec![] };
    let mut skipped = vec![];
    for g in GATES {
        if !tier.includes(g.tier) {
            skipped.push(g.name.to_string());
            continue;
        }
        let o = (g.run)(ctx);
        let r = GateResult {
            name: g.name.into(),
            tier: g.tier,
            exit: o.exit,
            summary: o.summary,
            evidence: o.evidence,
            weakens_guard: o.weakens_guard,
        };
        progress(&r);
        run.results.push(r);
    }
    (run, skipped)
}

pub fn render_line(r: &GateResult) -> String {
    let label = if r.exit == GateExit::DidNotRun { "note did not run".to_string() } else { r.exit.label().to_string() };
    format!("{label:<16} {:<16} {}", r.name, r.summary)
}
