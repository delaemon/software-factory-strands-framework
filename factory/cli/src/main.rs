//! `factory`: the factory's one shell.
//!
//! ```text
//! factory gates [--tier fast|quick|full] [--json]
//! factory run --task-title T [--task-body B] [--task-id ID] [--flow change]
//!             [--engine strands|fake] [--in-place] [--fake-scenario file.json]
//! factory decisions resolve --id DEC --verdict needed|unneeded|wrong_auto [--by human|outcome] [--note N]
//! factory policy learn [--dry-run]
//! factory analyze
//! ```
//!
//! Exit codes follow the gate vocabulary: 0 ok, 1 failed, 2 could not look
//! (including a bad command line), 3 did not run / asked a human.

mod engine;
mod fake;
mod gates;
mod git;
mod orchestrator;
mod util;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use factory_core::Outcome;
use factory_core::analysis::{analyze, render_markdown};
use factory_core::config::{EngineKind, FactoryConfig};
use factory_core::events::{Task, parse_events};
use factory_core::gates::Tier;
use factory_core::pricing::price_table;
use factory_core::router::decision::{ResolvedBy, parse_decisions};
use factory_core::router::learn::learn;
use factory_core::router::policy::{default_policy, parse_policy};
use factory_core::router::resolve::apply_resolution;
use factory_core::router::{Resolution, ResolutionVerdict};
use serde_json::Value;

use crate::util::{find_root, load_config, now_iso, read_optional};

const USAGE: &str =
    "usage: factory <gates|run|decisions resolve|policy learn|analyze> [options]  (see factory/cli/src/main.rs)";

/// `--name value` and bare `--flag` options.
struct Args {
    positional: Vec<String>,
    opts: BTreeMap<String, String>,
}

const FLAGS: &[&str] = &["json", "in-place", "dry-run"];

fn parse_args(raw: &[String]) -> Result<Args, String> {
    let mut positional = vec![];
    let mut opts = BTreeMap::new();
    let mut it = raw.iter();
    while let Some(a) = it.next() {
        if let Some(name) = a.strip_prefix("--") {
            if FLAGS.contains(&name) {
                opts.insert(name.to_string(), "true".to_string());
            } else {
                let v = it.next().ok_or_else(|| format!("--{name} needs a value"))?;
                opts.insert(name.to_string(), v.clone());
            }
        } else {
            positional.push(a.clone());
        }
    }
    Ok(Args { positional, opts })
}

impl Args {
    fn get(&self, k: &str) -> Option<&str> {
        self.opts.get(k).map(String::as_str)
    }
    fn flag(&self, k: &str) -> bool {
        self.opts.contains_key(k)
    }
    fn require(&self, k: &str) -> Result<&str, String> {
        self.get(k).ok_or_else(|| format!("--{k} is required"))
    }
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    match real_main(&raw) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("factory: {e}");
            ExitCode::from(2)
        }
    }
}

fn real_main(raw: &[String]) -> Result<u8, String> {
    let args = parse_args(raw)?;
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let root = find_root(&cwd)?;
    let cfg = load_config(&root)?;
    let pos: Vec<&str> = args.positional.iter().map(String::as_str).collect();
    match pos.as_slice() {
        ["gates"] => cmd_gates(&root, &cfg, &args),
        ["run"] => cmd_run(&root, &cfg, &args),
        ["decisions", "resolve"] => cmd_resolve(&root, &cfg, &args),
        ["policy", "learn"] => cmd_learn(&root, &cfg, &args),
        ["analyze"] => cmd_analyze(&root, &cfg),
        _ => Err(USAGE.into()),
    }
}

fn cmd_gates(root: &Path, cfg: &FactoryConfig, args: &Args) -> Result<u8, String> {
    let tier_s = args.get("tier").unwrap_or("full");
    let tier = Tier::parse(tier_s).ok_or_else(|| format!("unknown tier {tier_s}"))?;
    let json = args.flag("json");
    let target = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| root.join("target"));
    let ctx = gates::Ctx { dir: root, target_dir: &target, config: cfg };
    let (run, skipped) = gates::run_gates(&ctx, tier, |r| {
        if !json {
            println!("{}", gates::render_line(r));
            for e in &r.evidence {
                for line in e.lines().take(40) {
                    println!("                 | {line}");
                }
            }
        }
    });
    if json {
        println!("{}", serde_json::to_string_pretty(&run).map_err(|e| e.to_string())?);
    } else {
        println!("\n{}", run.headline(&skipped));
    }
    Ok(run.exit() as u8)
}

fn cmd_run(root: &Path, cfg: &FactoryConfig, args: &Args) -> Result<u8, String> {
    let title = args.require("task-title")?.to_string();
    let engine = match args.get("engine") {
        None => cfg.engines.default,
        Some("fake") => EngineKind::Fake,
        Some("strands") => EngineKind::Strands,
        Some(other) => return Err(format!("unknown engine {other}")),
    };
    let scenario: BTreeMap<String, Value> = match args.get("fake-scenario") {
        None => BTreeMap::new(),
        Some(p) => {
            if engine != EngineKind::Fake {
                return Err("--fake-scenario needs --engine fake".into());
            }
            let text = std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?;
            serde_json::from_str(&text).map_err(|e| format!("{p}: {e}"))?
        }
    };
    let task = Task {
        id: args.get("task-id").map_or_else(|| util::new_id("task"), str::to_string),
        title,
        body: args.get("task-body").unwrap_or("").to_string(),
    };
    let run_args = orchestrator::RunArgs {
        task,
        flow: args.get("flow").unwrap_or("change").to_string(),
        engine,
        in_place: args.flag("in-place"),
        scenario,
    };
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    let s = rt.block_on(orchestrator::run(root, cfg, &run_args))?;
    let label = if s.engine == EngineKind::Fake { "FAKE RUN (not a real result)" } else { "run" };
    println!("{label} {}", s.run_id);
    println!(
        "  outcome   {}{}",
        s.outcome.as_str(),
        s.reason.as_deref().map(|r| format!(" ({r})")).unwrap_or_default()
    );
    println!(
        "  decision  {}{}",
        s.decision.map_or("none".to_string(), |c| format!("{c:?}").to_lowercase()),
        match (&s.decision_id, s.engine) {
            (Some(id), _) => format!(" -> decisions log {id}"),
            (None, EngineKind::Fake) => " (fake: not logged)".to_string(),
            (None, _) => String::new(),
        }
    );
    println!("  cost      ${:.4}{}", s.cost_usd, if s.cost_known { "" } else { " + unpriced calls" });
    println!("  worktree  {}", s.workdir.display());
    println!("  telemetry {}", s.telemetry.display());
    if let Some(c) = &s.commit {
        println!("  commit    {c}");
    }
    Ok(match s.outcome {
        Outcome::Pass => 0,
        Outcome::Ask => 3,
        Outcome::Fail | Outcome::Budget => 1,
        Outcome::Error => 2,
    })
}

fn cmd_resolve(root: &Path, cfg: &FactoryConfig, args: &Args) -> Result<u8, String> {
    let id = args.require("id")?;
    let verdict_s = args.require("verdict")?;
    let verdict: ResolutionVerdict = serde_json::from_value(Value::String(verdict_s.into()))
        .map_err(|_| "--verdict must be needed, unneeded or wrong_auto".to_string())?;
    let by: ResolvedBy = serde_json::from_value(Value::String(args.get("by").unwrap_or("human").into()))
        .map_err(|_| "--by must be human or outcome".to_string())?;
    let path = root.join(&cfg.paths.decisions_file);
    let text = read_optional(&path)?.unwrap_or_default();
    let resolution = Resolution { by, verdict, note: args.get("note").unwrap_or("").to_string() };
    let out = apply_resolution(&text, id, &resolution)?;
    std::fs::write(&path, out).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("resolved {id}: {verdict_s}");
    Ok(0)
}

fn cmd_learn(root: &Path, cfg: &FactoryConfig, args: &Args) -> Result<u8, String> {
    let policy_path = root.join(&cfg.paths.policy_file);
    let fallback = default_policy(cfg.autonomy.ask_below_confidence, cfg.engines.budget_usd_per_run);
    let policy = parse_policy(read_optional(&policy_path)?.as_deref(), &fallback)?;
    let (decisions, bad) = parse_decisions(&read_optional(&root.join(&cfg.paths.decisions_file))?.unwrap_or_default());
    if bad > 0 {
        eprintln!("warning: {bad} unparseable line(s) in the decisions log were skipped");
    }
    let (next, changes) = learn(&policy, &decisions, &now_iso());
    if changes.is_empty() {
        let resolved = decisions.iter().filter(|d| d.resolution.is_some()).count();
        println!("no threshold moved ({} decisions, {resolved} resolved)", decisions.len());
    }
    for c in &changes {
        println!("{}: {:.2} -> {:.2}  {}", c.bucket, c.from, c.to, c.reason);
    }
    if !args.flag("dry-run") {
        let text = serde_json::to_string_pretty(&next).map_err(|e| e.to_string())? + "\n";
        std::fs::write(&policy_path, text).map_err(|e| format!("{}: {e}", policy_path.display()))?;
    }
    Ok(0)
}

fn cmd_analyze(root: &Path, cfg: &FactoryConfig) -> Result<u8, String> {
    let runs_dir = root.join(&cfg.paths.runs_dir);
    let mut runs = vec![];
    if let Ok(entries) = std::fs::read_dir(&runs_dir) {
        let mut files: Vec<_> =
            entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl")).collect();
        files.sort();
        for f in files {
            let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
            runs.push(parse_events(&text));
        }
    }
    let (decisions, _) = parse_decisions(&read_optional(&root.join(&cfg.paths.decisions_file))?.unwrap_or_default());
    let report = analyze(&runs, &decisions, &price_table());
    let md = render_markdown(&report);
    let out = root.join(&cfg.paths.reports_dir).join("analysis.md");
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(&out, &md).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("{md}");
    println!("written to {}", out.display());
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args() {
        let raw: Vec<String> =
            ["run", "--task-title", "x", "--in-place", "--engine", "fake"].iter().map(|s| s.to_string()).collect();
        let a = parse_args(&raw).unwrap();
        assert_eq!(a.positional, vec!["run"]);
        assert_eq!(a.get("task-title"), Some("x"));
        assert!(a.flag("in-place"));
        assert_eq!(a.get("engine"), Some("fake"));
        assert!(parse_args(&["--tier".to_string()]).is_err());
    }
}
