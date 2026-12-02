//! `factory.config.json`: the only file that knows what the factory is pointed
//! at, which models play which role, and how autonomous it is.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::models::parse_model_ref;
use crate::pricing::{Price, PriceTable, price_table};

use crate::router::RouteOptions;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FactoryConfig {
    pub git: GitConfig,
    pub paths: Paths,
    /// Paths whose change is a change to the factory itself.
    pub factory_paths: Vec<String>,
    /// Paths whose change touches a guard: the router always asks a human.
    pub guard_paths: Vec<String>,
    /// Shell commands the command gates run. A missing one is "not configured" (exit 3).
    pub commands: BTreeMap<String, String>,
    #[serde(default)]
    pub mutants: Vec<Mutant>,
    pub boundary: Boundary,
    pub engines: Engines,
    pub autonomy: Autonomy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitConfig {
    pub base_branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Paths {
    pub flows_dir: String,
    pub agents_dir: String,
    pub runs_dir: String,
    pub reports_dir: String,
    pub worktrees_dir: String,
    pub decisions_file: String,
    pub policy_file: String,
}

/// A deliberate bug. The mutation gate applies it alone and expects the named
/// command to fail; a mutant that survives means a test does not bite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mutant {
    pub name: String,
    /// What would go wrong in production if this bug shipped.
    pub claim: String,
    /// Path relative to the repository root.
    pub file: String,
    pub find: String,
    pub replace: String,
    /// Key into `commands`; `appTest` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PureUnit {
    /// A crate directory (its `Cargo.toml` deps are checked too) or a single `.rs` file.
    pub path: String,
    #[serde(default)]
    pub allowed_deps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Boundary {
    pub pure: Vec<PureUnit>,
    /// Tokens that may not appear in pure code (clocks, randomness, I/O).
    pub forbidden: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind {
    /// Real models through the Strands harness.
    Strands,
    /// A scripted model inside the same Strands harness. Never a real result.
    Fake,
}

impl EngineKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strands => "strands",
            Self::Fake => "fake",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Engines {
    pub default: EngineKind,
    /// Role -> Strands model id (`bedrock/...`, `anthropic/...`, `openai/...`).
    pub models: BTreeMap<String, String>,
    /// Base URL for `openai/...` models (an OpenAI-compatible server such as
    /// Ollama's `http://localhost:11434/v1`). Absent: `OPENAI_BASE_URL`, else OpenAI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openai_base_url: Option<String>,
    /// Prices for models the built-in table does not know (local models: all
    /// zero, `verified: true`). Keyed by the name after `provider/`. These win
    /// over the built-in table.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prices: BTreeMap<String, Price>,
    pub budget_usd_per_run: f64,
    /// Upper bound on flow steps, against a graph that loops.
    pub max_steps: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Autonomy {
    pub auto_merge: bool,
    pub include_factory_changes: bool,
    pub max_attempts: u32,
    pub ask_below_confidence: f64,
    pub high_risk_requires_human: bool,
}

impl FactoryConfig {
    pub fn route_options(&self) -> RouteOptions {
        RouteOptions {
            auto_merge: self.autonomy.auto_merge,
            include_factory_changes: self.autonomy.include_factory_changes,
            high_risk_requires_human: self.autonomy.high_risk_requires_human,
        }
    }

    /// The built-in price table with `engines.prices` laid over it.
    pub fn price_table(&self) -> PriceTable {
        let mut t = price_table();
        t.models.extend(self.engines.prices.iter().map(|(k, v)| (k.clone(), *v)));
        t
    }

    pub fn model_for(&self, role: &str) -> Option<&str> {
        self.engines.models.get(role).map(String::as_str)
    }

    pub fn is_factory_path(&self, path: &str) -> bool {
        under_any(path, &self.factory_paths)
    }

    pub fn is_guard_path(&self, path: &str) -> bool {
        under_any(path, &self.guard_paths)
    }
}

/// `path` equals one of `prefixes` or lies under it (whole path segments only).
pub fn under_any(path: &str, prefixes: &[String]) -> bool {
    prefixes.iter().any(|p| {
        let p = p.trim_end_matches('/');
        path == p || path.strip_prefix(p).is_some_and(|rest| rest.starts_with('/'))
    })
}

pub fn parse_config(text: &str) -> Result<FactoryConfig, String> {
    let c: FactoryConfig = serde_json::from_str(text).map_err(|e| format!("factory.config.json: {e}"))?;
    if c.autonomy.max_attempts == 0 {
        return Err("factory.config.json: autonomy.maxAttempts must be >= 1".into());
    }
    if c.engines.budget_usd_per_run.is_nan() || c.engines.budget_usd_per_run <= 0.0 {
        return Err("factory.config.json: engines.budgetUsdPerRun must be > 0".into());
    }
    for (role, id) in &c.engines.models {
        parse_model_ref(id).map_err(|e| format!("factory.config.json: engines.models.{role}: {e}"))?;
    }
    for m in &c.mutants {
        if m.find == m.replace {
            return Err(format!("factory.config.json: mutant {} changes nothing", m.name));
        }
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_prefixes_match_whole_segments() {
        let ps = vec!["factory".to_string(), "decisions/policy.json".to_string()];
        assert!(under_any("factory/core/src/lib.rs", &ps));
        assert!(under_any("factory", &ps));
        assert!(!under_any("factory-notes.md", &ps));
        assert!(under_any("decisions/policy.json", &ps));
        assert!(!under_any("decisions/decisions.jsonl", &ps));
    }
}
