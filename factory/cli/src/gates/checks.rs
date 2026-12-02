//! The gates themselves.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use factory_core::config::Mutant;
use factory_core::flow::{NodeKind, parse_flow};
use factory_core::gates::GateExit;
use factory_core::roles::parse_role;

use super::{Ctx, Outcome};
use crate::git;
use crate::util::{sh, tail};

fn command_gate(ctx: &Ctx<'_>, key: &str) -> Outcome {
    let Some(cmd) = ctx.config.commands.get(key) else {
        return Outcome::new(GateExit::DidNotRun, format!("commands.{key} is not configured"));
    };
    let target = ctx.target_dir.display().to_string();
    match sh(cmd, ctx.dir, &[("CARGO_TARGET_DIR", &target), ("CARGO_TERM_COLOR", "never")]) {
        Err(e) => Outcome::new(GateExit::CouldNotLook, e),
        Ok(out) => {
            let exit = GateExit::from_command(out.status);
            let summary = match exit {
                GateExit::Passed => format!("`{cmd}` passed"),
                _ => format!("`{cmd}` exited {}", out.status.map_or("by signal".into(), |s| s.to_string())),
            };
            let evidence = if exit == GateExit::Passed { vec![] } else { vec![tail(&out.output, 40)] };
            Outcome::new(exit, summary).with_evidence(evidence)
        }
    }
}

pub fn fmt(ctx: &Ctx<'_>) -> Outcome {
    command_gate(ctx, "fmt")
}
pub fn clippy(ctx: &Ctx<'_>) -> Outcome {
    command_gate(ctx, "clippy")
}
pub fn factory_test(ctx: &Ctx<'_>) -> Outcome {
    command_gate(ctx, "factoryTest")
}
pub fn app_test(ctx: &Ctx<'_>) -> Outcome {
    command_gate(ctx, "appTest")
}
pub fn app_e2e(ctx: &Ctx<'_>) -> Outcome {
    command_gate(ctx, "appE2e")
}

fn tracked_files(dir: &Path) -> Result<Vec<String>, String> {
    let out = sh("git ls-files --cached --others --exclude-standard", dir, &[])?;
    if out.status != Some(0) {
        return Err(format!("git ls-files: {}", out.output.trim()));
    }
    Ok(out.output.lines().map(str::to_string).collect())
}

/// Credential shapes, assembled at run time so this file does not match itself.
fn secret_hits(line: &str) -> Vec<&'static str> {
    let mut hits = vec![];
    let dashes = "-".repeat(5);
    let (begin, key) = (format!("{dashes}BEGIN"), format!("PRIVATE KEY{dashes}"));
    if line.contains(&begin) && line.contains(&key) {
        hits.push("private key");
    }
    let aws = ["AK", "IA"].concat();
    if let Some(i) = line.find(&aws) {
        let rest: String = line[i + 4..].chars().take(16).collect();
        if rest.len() == 16 && rest.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) {
            hits.push("AWS access key id");
        }
    }
    for (prefix, what, min) in [
        (["sk-", "ant-"].concat(), "Anthropic API key", 20),
        (["gh", "p_"].concat(), "GitHub token", 36),
        (["github_", "pat_"].concat(), "GitHub token", 40),
        (["xox", "b-"].concat(), "Slack token", 20),
    ] {
        if let Some(i) = line.find(&prefix) {
            let rest = line[i + prefix.len()..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .count();
            if rest >= min {
                hits.push(what);
            }
        }
    }
    hits
}

pub fn secrets(ctx: &Ctx<'_>) -> Outcome {
    let files = match tracked_files(ctx.dir) {
        Ok(f) => f,
        Err(e) => return Outcome::new(GateExit::CouldNotLook, e),
    };
    let mut evidence = vec![];
    for f in &files {
        let Ok(text) = std::fs::read_to_string(ctx.dir.join(f)) else { continue }; // binary or vanished
        for (n, line) in text.lines().enumerate() {
            for what in secret_hits(line) {
                evidence.push(format!("{f}:{}: looks like a {what}", n + 1));
            }
        }
    }
    if evidence.is_empty() {
        Outcome::new(GateExit::Passed, format!("{} files scanned", files.len()))
    } else {
        Outcome::new(GateExit::Failed, format!("{} possible credential(s)", evidence.len())).with_evidence(evidence)
    }
}

fn rs_files(path: &Path) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path.to_path_buf()];
    }
    let mut out = vec![];
    let mut stack = vec![path.join("src")];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Dependency names in a Cargo.toml's `[dependencies]` table.
fn cargo_deps(toml: &str) -> Vec<String> {
    let mut in_deps = false;
    let mut deps = vec![];
    for line in toml.lines().map(str::trim) {
        if line.starts_with('[') {
            in_deps = line == "[dependencies]";
            continue;
        }
        if in_deps && let Some((name, _)) = line.split_once('=') {
            let name = name.trim();
            if !name.is_empty() && !name.starts_with('#') {
                deps.push(name.split('.').next().unwrap_or(name).to_string());
            }
        }
    }
    deps
}

pub fn boundary(ctx: &Ctx<'_>) -> Outcome {
    let b = &ctx.config.boundary;
    if b.pure.is_empty() {
        return Outcome::new(GateExit::DidNotRun, "boundary.pure is empty");
    }
    let mut evidence = vec![];
    let mut scanned = 0;
    for unit in &b.pure {
        let path = ctx.dir.join(&unit.path);
        if !path.exists() {
            evidence.push(format!("{}: listed as pure but does not exist", unit.path));
            continue;
        }
        if path.is_dir() {
            match std::fs::read_to_string(path.join("Cargo.toml")) {
                Ok(toml) => {
                    for dep in cargo_deps(&toml) {
                        if !unit.allowed_deps.contains(&dep) {
                            evidence.push(format!(
                                "{}/Cargo.toml: dependency {dep} is not allowed in pure code",
                                unit.path
                            ));
                        }
                    }
                }
                Err(e) => evidence.push(format!("{}/Cargo.toml: {e}", unit.path)),
            }
        }
        for file in rs_files(&path) {
            scanned += 1;
            let Ok(text) = std::fs::read_to_string(&file) else {
                evidence.push(format!("{}: unreadable", file.display()));
                continue;
            };
            let rel = file.strip_prefix(ctx.dir).unwrap_or(&file).display().to_string();
            for (n, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                for token in b.forbidden.iter().filter(|t| code.contains(t.as_str())) {
                    evidence.push(format!("{rel}:{}: `{token}` in pure code", n + 1));
                }
            }
        }
    }
    if evidence.is_empty() {
        Outcome::new(GateExit::Passed, format!("{scanned} pure files clean"))
    } else {
        Outcome::new(GateExit::Failed, format!("{} boundary violation(s)", evidence.len())).with_evidence(evidence)
    }
}

pub fn config(ctx: &Ctx<'_>) -> Outcome {
    let p = &ctx.config.paths;
    let mut evidence = vec![];
    let mut roles = BTreeSet::new();
    let agents = ctx.dir.join(&p.agents_dir);
    match std::fs::read_dir(&agents) {
        Err(e) => return Outcome::new(GateExit::CouldNotLook, format!("{}: {e}", agents.display())),
        Ok(entries) => {
            for e in entries.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "md")) {
                let name = e.path().file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                match std::fs::read_to_string(e.path()).map_err(|e| e.to_string()).and_then(|t| parse_role(&t, &name)) {
                    Ok(r) if r.name != name => evidence.push(format!("{name}.md: name is {}", r.name)),
                    Ok(_) => {
                        if ctx.config.model_for(&name).is_none() {
                            evidence.push(format!("role {name} has no model in engines.models"));
                        }
                        roles.insert(name);
                    }
                    Err(e) => evidence.push(e),
                }
            }
        }
    }
    let flows = ctx.dir.join(&p.flows_dir);
    let mut nflows = 0;
    match std::fs::read_dir(&flows) {
        Err(e) => return Outcome::new(GateExit::CouldNotLook, format!("{}: {e}", flows.display())),
        Ok(entries) => {
            for e in entries.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json")) {
                nflows += 1;
                let src = e.path().display().to_string();
                match std::fs::read_to_string(e.path()).map_err(|e| e.to_string()).and_then(|t| parse_flow(&t, &src)) {
                    Ok(f) => {
                        for (id, n) in &f.nodes {
                            if n.kind() == NodeKind::Agent && !n.role.as_ref().is_some_and(|r| roles.contains(r)) {
                                evidence
                                    .push(format!("{}: node {id} uses role {:?} with no role file", f.name, n.role));
                            }
                            if n.kind() == NodeKind::Action
                                && !crate::orchestrator::ACTIONS.contains(&n.action.as_deref().unwrap_or(""))
                            {
                                evidence.push(format!("{}: node {id} names unknown action {:?}", f.name, n.action));
                            }
                        }
                    }
                    Err(e) => evidence.push(e),
                }
            }
        }
    }
    if evidence.is_empty() {
        Outcome::new(GateExit::Passed, format!("{} roles, {nflows} flows", roles.len()))
    } else {
        Outcome::new(GateExit::Failed, format!("{} problem(s)", evidence.len())).with_evidence(evidence)
    }
}

/// Restores a file's original text however the mutant run ends.
struct Restore<'a> {
    path: &'a Path,
    original: &'a str,
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        let _ = std::fs::write(self.path, self.original);
    }
}

/// Mutants build in their own target directory. In the shared one, the last
/// mutant's binaries would be left behind as `target/debug/*` and run as if
/// they were the real thing (docs/LEDGER.md #4).
fn mutant_target_dir(target: &Path) -> PathBuf {
    target.join("mutants")
}

fn run_mutant(ctx: &Ctx<'_>, m: &Mutant) -> Result<bool, String> {
    let path = ctx.dir.join(&m.file);
    let original = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", m.file))?;
    let n = original.matches(&m.find).count();
    if n != 1 {
        return Err(format!("{}: `find` occurs {n} times in {} (must be exactly once)", m.name, m.file));
    }
    let key = m.command.as_deref().unwrap_or("appTest");
    let cmd = ctx.config.commands.get(key).ok_or_else(|| format!("{}: commands.{key} is not configured", m.name))?;
    let _restore = Restore { path: &path, original: &original };
    std::fs::write(&path, original.replacen(&m.find, &m.replace, 1)).map_err(|e| e.to_string())?;
    let target = mutant_target_dir(ctx.target_dir).display().to_string();
    let out = sh(cmd, ctx.dir, &[("CARGO_TARGET_DIR", &target), ("CARGO_TERM_COLOR", "never")])?;
    // Killed when the command fails. A mutant that does not even compile also
    // counts as killed, but that is a weak kill: say so.
    Ok(out.status != Some(0))
}

pub fn mutation(ctx: &Ctx<'_>) -> Outcome {
    let mutants = &ctx.config.mutants;
    if mutants.is_empty() {
        return Outcome::new(GateExit::DidNotRun, "no mutants configured");
    }
    let mut survived = vec![];
    let mut broken = vec![];
    for m in mutants {
        match run_mutant(ctx, m) {
            Ok(true) => {}
            Ok(false) => survived.push(format!("{} survived: {}", m.name, m.claim)),
            Err(e) => broken.push(e),
        }
    }
    if !broken.is_empty() {
        return Outcome::new(GateExit::CouldNotLook, format!("{} mutant(s) could not be applied", broken.len()))
            .with_evidence([broken, survived].concat());
    }
    if survived.is_empty() {
        Outcome::new(GateExit::Passed, format!("{} mutants killed", mutants.len()))
    } else {
        Outcome::new(GateExit::Failed, format!("{} of {} mutants survived", survived.len(), mutants.len()))
            .with_evidence(survived)
    }
}

pub fn ci_parity(ctx: &Ctx<'_>) -> Outcome {
    let path = ctx.dir.join(".github/workflows/ci.yml");
    match std::fs::read_to_string(&path) {
        Err(e) => Outcome::new(GateExit::Failed, format!(".github/workflows/ci.yml: {e}")),
        Ok(text) if text.contains("gates --tier full") => Outcome::new(GateExit::Passed, "CI runs `gates --tier full`"),
        Ok(_) => Outcome::new(
            GateExit::Failed,
            "CI does not run `gates --tier full`: what passes here would not be what CI checks",
        ),
    }
}

pub fn guard_weakening(ctx: &Ctx<'_>) -> Outcome {
    let base = &ctx.config.git.base_branch;
    let Some(paths) = git::changed_paths(ctx.dir, base) else {
        return Outcome::new(GateExit::DidNotRun, format!("no base ref {base} to compare with"));
    };
    let touched: Vec<String> = paths.into_iter().filter(|p| ctx.config.is_guard_path(p)).collect();
    if touched.is_empty() {
        return Outcome::new(GateExit::Passed, "no guard touched");
    }
    let mut o =
        Outcome::new(GateExit::Passed, format!("touches {} guard path(s): a human will be asked", touched.len()))
            .with_evidence(touched);
    o.weakens_guard = true;
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_shapes() {
        let key = format!("{}{}", "AKIA", "ABCDEFGHIJKLMNOP");
        assert_eq!(secret_hits(&format!("aws = \"{key}\"")), vec!["AWS access key id"]);
        assert!(secret_hits("AKIA is a prefix").is_empty());
        let gh = format!("{}{}", "ghp_", "a".repeat(36));
        assert_eq!(secret_hits(&gh), vec!["GitHub token"]);
        assert!(secret_hits("nothing here").is_empty());
    }

    #[test]
    fn mutants_never_build_into_the_shared_target() {
        let t = Path::new("/r/target");
        assert_ne!(mutant_target_dir(t), t);
        assert!(!mutant_target_dir(t).ends_with("debug") && !mutant_target_dir(t).ends_with("release"));
    }

    #[test]
    fn deps_of_a_manifest() {
        let toml = "[package]\nname = \"x\"\n\n[dependencies]\nserde.workspace = true\nserde_json = \"1\"\n\n[dev-dependencies]\ntokio = \"1\"\n";
        assert_eq!(cargo_deps(toml), vec!["serde", "serde_json"]);
    }
}
