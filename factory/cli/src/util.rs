//! The shell's small helpers: the repository root, the clock, ids, and running
//! a shell command. Clocks and processes live here, never in factory-core.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use factory_core::config::{FactoryConfig, parse_config};

/// The directory holding `factory.config.json`, searching upward from `start`.
pub fn find_root(start: &Path) -> Result<PathBuf, String> {
    let mut dir = start.to_path_buf();
    loop {
        if dir.join("factory.config.json").is_file() {
            return Ok(dir);
        }
        if !dir.pop() {
            return Err(format!("no factory.config.json at or above {}", start.display()));
        }
    }
}

pub fn load_config(root: &Path) -> Result<FactoryConfig, String> {
    let text =
        std::fs::read_to_string(root.join("factory.config.json")).map_err(|e| format!("factory.config.json: {e}"))?;
    parse_config(&text)
}

pub fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

pub fn append_line(path: &Path, line: &str) -> Result<(), String> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    writeln!(f, "{line}").map_err(|e| format!("{}: {e}", path.display()))
}

pub fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

/// RFC 3339 UTC timestamp with milliseconds.
pub fn now_iso() -> String {
    iso_from_ms(now_ms())
}

pub fn iso_from_ms(ms: u128) -> String {
    let secs = (ms / 1000) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rem / 3600, rem % 3600 / 60, rem % 60, ms % 1000)
}

/// A sortable, unique-enough id: UTC time plus the process id and a counter.
pub fn new_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let ts = iso_from_ms(now_ms()).replace(['-', ':', '.'], "");
    format!("{prefix}-{}-{:x}{:x}", &ts[..15], std::process::id(), N.fetch_add(1, Ordering::SeqCst))
}

pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 40 {
            break;
        }
    }
    out.trim_end_matches('-').to_string()
}

pub struct CmdOutput {
    pub status: Option<i32>,
    pub output: String,
}

/// Run `cmd` with `sh -c` in `dir`, stdout and stderr together.
pub fn sh(cmd: &str, dir: &Path, env: &[(&str, &str)]) -> Result<CmdOutput, String> {
    let mut c = Command::new("sh");
    c.arg("-c").arg(format!("{cmd} 2>&1")).current_dir(dir).stdin(Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    let out = c.output().map_err(|e| format!("could not start sh: {e}"))?;
    Ok(CmdOutput { status: out.status.code(), output: String::from_utf8_lossy(&out.stdout).into_owned() })
}

pub fn tail(s: &str, lines: usize) -> String {
    let all: Vec<&str> = s.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_dates() {
        assert_eq!(iso_from_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_from_ms(951_782_400_123), "2000-02-29T00:00:00.123Z");
        assert_eq!(iso_from_ms(1_796_169_600_000), "2026-12-02T00:00:00.000Z");
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Filter GET /orders by State!"), "filter-get-orders-by-state");
        assert_eq!(slug("  --  "), "");
    }
}
