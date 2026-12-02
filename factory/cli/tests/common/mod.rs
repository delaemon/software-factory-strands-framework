//! Shared by the end-to-end tests: a throwaway repository whose gate commands
//! are trivial, and a way to run the `factory` binary in it.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

static N: AtomicU32 = AtomicU32::new(0);

/// Read at run time: the compile-time `env!` value can name another checkout,
/// because worktree runs share one target directory and cargo does not rebuild
/// when only the checkout path changed (docs/LEDGER.md #5).
pub fn repo_root() -> PathBuf {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| env!("CARGO_MANIFEST_DIR").to_string());
    Path::new(&manifest).join("../..")
}

pub fn sh(dir: &Path, cmd: &str) {
    let ok = Command::new("sh").arg("-c").arg(cmd).current_dir(dir).status().unwrap().success();
    assert!(ok, "{cmd}");
}

pub const CONFIG: &str = r#"{
  "git": { "baseBranch": "main" },
  "paths": {
    "flowsDir": "factory/flows", "agentsDir": "factory/agents", "runsDir": "telemetry/runs",
    "reportsDir": "reports", "worktreesDir": ".factory/worktrees",
    "decisionsFile": "decisions/decisions.jsonl", "policyFile": "decisions/policy.json"
  },
  "factoryPaths": ["factory/", "factory.config.json", "decisions/", ".github/"],
  "guardPaths": ["factory.config.json", ".github/", "decisions/policy.json"],
  "commands": {
    "fmt": "true", "clippy": "true", "factoryTest": "true", "appTest": "true", "appE2e": "true", "kill": "false"
  },
  "mutants": [
    { "name": "m", "claim": "the fixture's test notices", "file": "pure.rs", "find": "1", "replace": "2", "command": "kill" }
  ],
  "boundary": { "pure": [{ "path": "pure.rs", "allowedDeps": [] }], "forbidden": ["SystemTime"] },
  "engines": {
    "default": "fake",
    "models": { "triage": "openai/m", "planner": "openai/m", "implementer": "openai/m", "qa": "openai/m", "reviewer": "openai/m", "analyst": "openai/m", "improvement-planner": "openai/m" },
    "budgetUsdPerRun": 5,
    "maxSteps": 40
  },
  "autonomy": { "autoMerge": true, "includeFactoryChanges": true, "maxAttempts": 3, "askBelowConfidence": 0.55, "highRiskRequiresHuman": true }
}"#;

pub fn fixture() -> PathBuf {
    fixture_with(CONFIG)
}

pub fn fixture_with(config: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "factory-fake-run-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("factory/flows")).unwrap();
    std::fs::create_dir_all(dir.join(".github/workflows")).unwrap();
    std::fs::create_dir_all(dir.join("decisions")).unwrap();
    let real = repo_root();
    sh(&dir, &format!("cp -R {}/factory/agents factory/", real.display()));
    std::fs::copy(real.join("factory/flows/change.json"), dir.join("factory/flows/change.json")).unwrap();
    std::fs::write(dir.join("factory.config.json"), config).unwrap();
    std::fs::write(dir.join("pure.rs"), "pub const ONE: u32 = 1;\n").unwrap();
    std::fs::write(dir.join(".github/workflows/ci.yml"), "run: factory gates --tier full\n").unwrap();
    std::fs::write(dir.join("decisions/decisions.jsonl"), "").unwrap();
    std::fs::write(dir.join(".gitignore"), ".factory/\ntelemetry/\nreports/\n").unwrap();
    sh(
        &dir,
        "git init -q -b main && git -c user.email=t@example.invalid -c user.name=t add -A && git -c user.email=t@example.invalid -c user.name=t commit -qm init",
    );
    dir
}

pub struct Run {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub fn factory(dir: &Path, args: &[&str]) -> Run {
    factory_env(dir, args, &[])
}

pub fn factory_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Run {
    let out = Command::new(env!("CARGO_BIN_EXE_factory"))
        .args(args)
        .current_dir(dir)
        .envs(env.iter().copied())
        .output()
        .unwrap();
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

pub fn run_with(dir: &Path, scenario: Option<&str>) -> Run {
    let mut args = vec!["run", "--engine", "fake", "--task-id", "issue-1", "--task-title", "add a thing"];
    let path = dir.join("scenario.json");
    if let Some(s) = scenario {
        std::fs::write(&path, s).unwrap();
        args.extend(["--fake-scenario", path.to_str().unwrap()]);
    }
    factory(dir, &args)
}

pub fn telemetry(dir: &Path) -> String {
    let runs = dir.join("telemetry/runs");
    let mut all = String::new();
    for e in std::fs::read_dir(runs).unwrap().flatten() {
        all.push_str(&std::fs::read_to_string(e.path()).unwrap());
    }
    all
}
