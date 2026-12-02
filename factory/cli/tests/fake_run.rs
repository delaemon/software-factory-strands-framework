//! The whole `change` flow on the fake engine, in a throwaway repository whose
//! gate commands are trivial, so the graph, the gates, the router and the
//! telemetry are exercised end to end in seconds.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

static N: AtomicU32 = AtomicU32::new(0);

/// Read at run time: the compile-time `env!` value can name another checkout,
/// because worktree runs share one target directory and cargo does not rebuild
/// when only the checkout path changed (docs/LEDGER.md #5).
fn repo_root() -> PathBuf {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| env!("CARGO_MANIFEST_DIR").to_string());
    Path::new(&manifest).join("../..")
}

fn sh(dir: &Path, cmd: &str) {
    let ok = Command::new("sh").arg("-c").arg(cmd).current_dir(dir).status().unwrap().success();
    assert!(ok, "{cmd}");
}

const CONFIG: &str = r#"{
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
    "models": { "triage": "m", "planner": "m", "implementer": "m", "qa": "m", "reviewer": "m", "analyst": "m", "improvement-planner": "m" },
    "budgetUsdPerRun": 5,
    "maxSteps": 40
  },
  "autonomy": { "autoMerge": true, "includeFactoryChanges": true, "maxAttempts": 3, "askBelowConfidence": 0.55, "highRiskRequiresHuman": true }
}"#;

fn fixture() -> PathBuf {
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
    std::fs::write(dir.join("factory.config.json"), CONFIG).unwrap();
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

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn factory(dir: &Path, args: &[&str]) -> Run {
    let out = Command::new(env!("CARGO_BIN_EXE_factory")).args(args).current_dir(dir).output().unwrap();
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn run_with(dir: &Path, scenario: Option<&str>) -> Run {
    let mut args = vec!["run", "--engine", "fake", "--task-id", "issue-1", "--task-title", "add a thing"];
    let path = dir.join("scenario.json");
    if let Some(s) = scenario {
        std::fs::write(&path, s).unwrap();
        args.extend(["--fake-scenario", path.to_str().unwrap()]);
    }
    factory(dir, &args)
}

fn telemetry(dir: &Path) -> String {
    let runs = dir.join("telemetry/runs");
    let mut all = String::new();
    for e in std::fs::read_dir(runs).unwrap().flatten() {
        all.push_str(&std::fs::read_to_string(e.path()).unwrap());
    }
    all
}

#[test]
fn green_fake_run_is_labelled_and_leaves_no_decision() {
    let dir = fixture();
    let r = run_with(&dir, None);
    assert_eq!(r.code, 0, "stdout:\n{}\nstderr:\n{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("FAKE RUN (not a real result)"), "{}", r.stdout);
    assert!(r.stdout.contains("fake: not logged"), "{}", r.stdout);
    // A fake decision is not evidence for the router.
    assert_eq!(std::fs::read_to_string(dir.join("decisions/decisions.jsonl")).unwrap(), "");
    let t = telemetry(&dir);
    assert!(t.contains(r#""engine":"fake""#));
    assert!(t.contains(r#""type":"run_end""#));
    assert!(t.contains("not published: fake engine"));
    // The mutated file was put back.
    assert_eq!(std::fs::read_to_string(dir.join("pure.rs")).unwrap(), "pub const ONE: u32 = 1;\n");
}

#[test]
fn qa_that_could_not_verify_is_never_green() {
    let dir = fixture();
    let r =
        run_with(&dir, Some(r#"{"qa": {"verified": false, "summary": "could not run the service", "evidence": []}}"#));
    assert_eq!(r.code, 3, "asks a human\nstdout:\n{}\nstderr:\n{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("attempts_exhausted:implement"), "{}", r.stdout);
}

#[test]
fn an_invalid_verdict_is_an_error_and_asks() {
    let dir = fixture();
    let r = run_with(&dir, Some(r#"{"reviewer": {"verdict": "looks fine to me"}}"#));
    assert_eq!(r.code, 3, "stdout:\n{}\nstderr:\n{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("unhandled_outcome:review:error"), "{}", r.stdout);
}

#[test]
fn a_gate_that_did_not_run_is_not_a_pass() {
    let dir = fixture();
    let cfg = std::fs::read_to_string(dir.join("factory.config.json")).unwrap().replace(r#""appE2e": "true", "#, "");
    std::fs::write(dir.join("factory.config.json"), cfg).unwrap();
    sh(&dir, "git -c user.email=t@example.invalid -c user.name=t commit -qam 'drop e2e'");
    let gates = factory(&dir, &["gates", "--tier", "full"]);
    assert_eq!(gates.code, 3, "{}", gates.stdout);
    assert!(gates.stdout.contains("note did not run"), "{}", gates.stdout);
    assert!(!gates.stdout.contains("all gates pass"), "{}", gates.stdout);
    let r = run_with(&dir, None);
    assert_eq!(r.code, 3, "stdout:\n{}\nstderr:\n{}", r.stdout, r.stderr);
}
