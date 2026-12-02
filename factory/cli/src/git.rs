//! The git the factory needs: a worktree per run, what changed, and a local
//! commit. Pushing and opening pull requests are not automated yet.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::util::sh;

fn git(dir: &Path, args: &str) -> Result<String, String> {
    let out = sh(&format!("git {args}"), dir, &[])?;
    if out.status == Some(0) { Ok(out.output) } else { Err(format!("git {args}: {}", out.output.trim())) }
}

/// The ref to compare against: the local base branch, else `origin/<base>`.
pub fn base_ref(dir: &Path, base: &str) -> Option<String> {
    [base.to_string(), format!("origin/{base}")]
        .into_iter()
        .find(|r| git(dir, &format!("rev-parse --verify --quiet {r}^{{commit}}")).is_ok())
}

/// Paths changed relative to the merge base with `base`, plus uncommitted and
/// untracked files. `None` when there is no base to compare with.
pub fn changed_paths(dir: &Path, base: &str) -> Option<Vec<String>> {
    let base = base_ref(dir, base)?;
    let mb = git(dir, &format!("merge-base HEAD {base}")).ok()?;
    let mut paths = BTreeSet::new();
    for args in [format!("diff --name-only {}", mb.trim()), "ls-files --others --exclude-standard".to_string()] {
        for line in git(dir, &args).ok()?.lines().filter(|l| !l.trim().is_empty()) {
            paths.insert(line.trim().to_string());
        }
    }
    Some(paths.into_iter().collect())
}

/// The diff a reviewer sees: tracked changes against the merge base, and the
/// names of new files.
pub fn diff(dir: &Path, base: &str) -> String {
    let Some(base) = base_ref(dir, base) else { return "(no base ref to diff against)".into() };
    let Ok(mb) = git(dir, &format!("merge-base HEAD {base}")) else { return "(no merge base)".into() };
    let mut d = git(dir, &format!("diff {}", mb.trim())).unwrap_or_default();
    let untracked = git(dir, "ls-files --others --exclude-standard").unwrap_or_default();
    for f in untracked.lines().filter(|l| !l.trim().is_empty()) {
        d.push_str(&format!("\n(new file) {f}"));
    }
    d
}

pub fn add_worktree(root: &Path, dir: &Path, branch: &str, base: &str) -> Result<PathBuf, String> {
    let base = base_ref(root, base).ok_or_else(|| format!("no base branch {base} to start the run from"))?;
    git(root, &format!("worktree add -q -b {branch} {} {base}", dir.display()))?;
    Ok(dir.to_path_buf())
}

/// Commit everything in `dir` on its current branch. Returns the commit id, or
/// `None` when there was nothing to commit.
pub fn commit_all(dir: &Path, message: &str) -> Result<Option<String>, String> {
    git(dir, "add -A")?;
    if git(dir, "diff --cached --quiet").is_ok() {
        return Ok(None);
    }
    let msg_file = dir.join(".git-factory-msg");
    std::fs::write(&msg_file, message).map_err(|e| e.to_string())?;
    let r = git(dir, &format!("commit -q -F {}", msg_file.display()));
    let _ = std::fs::remove_file(&msg_file);
    r?;
    Ok(Some(git(dir, "rev-parse HEAD")?.trim().to_string()))
}
