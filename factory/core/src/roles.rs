//! Role files (`factory/agents/<role>.md`): a small front matter, then the
//! prompt body that becomes the Strands harness `instructions`.
//!
//! ```text
//! ---
//! name: reviewer
//! purpose: Independent code review with a risk rating.
//! tools: [read]
//! max_turns: 20
//! ---
//! You review one diff ...
//! ```
//!
//! `tools` names Strands harness built-ins (`shell`, `read`, `write`, `edit`,
//! `web_fetch`, `web_search`, `programmatic_tool_caller`, `subagent`). A role
//! gets exactly those and nothing else; an empty list means no tools.

use serde::{Deserialize, Serialize};

pub const KNOWN_TOOLS: [&str; 8] =
    ["shell", "read", "write", "edit", "web_fetch", "web_search", "programmatic_tool_caller", "subagent"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleDef {
    pub name: String,
    pub purpose: String,
    pub tools: Vec<String>,
    pub max_turns: u64,
    pub body: String,
}

fn list(v: &str) -> Result<Vec<String>, String> {
    let inner = v
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .ok_or_else(|| format!("expected [a, b], got {v}"))?;
    Ok(inner.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
}

pub fn parse_role(text: &str, source: &str) -> Result<RoleDef, String> {
    let err = |m: String| format!("{source}: {m}");
    let rest = text.strip_prefix("---\n").ok_or_else(|| err("missing front matter".into()))?;
    let (front, body) = rest.split_once("\n---\n").ok_or_else(|| err("unterminated front matter".into()))?;
    let (mut name, mut purpose, mut tools, mut max_turns) = (None, None, None, None);
    for line in front.lines().filter(|l| !l.trim().is_empty()) {
        let (k, v) = line.split_once(':').ok_or_else(|| err(format!("bad line: {line}")))?;
        let v = v.trim();
        match k.trim() {
            "name" => name = Some(v.to_string()),
            "purpose" => purpose = Some(v.to_string()),
            "tools" => tools = Some(list(v).map_err(err)?),
            "max_turns" => max_turns = Some(v.parse::<u64>().map_err(|e| err(format!("max_turns: {e}")))?),
            other => return Err(err(format!("unknown key {other}"))),
        }
    }
    let tools = tools.unwrap_or_default();
    if let Some(t) = tools.iter().find(|t| !KNOWN_TOOLS.contains(&t.as_str())) {
        return Err(err(format!("unknown tool {t}; known: {}", KNOWN_TOOLS.join(", "))));
    }
    let role = RoleDef {
        name: name.ok_or_else(|| err("missing name".into()))?,
        purpose: purpose.ok_or_else(|| err("missing purpose".into()))?,
        tools,
        max_turns: max_turns.ok_or_else(|| err("missing max_turns".into()))?,
        body: body.trim().to_string(),
    };
    if role.max_turns == 0 {
        return Err(err("max_turns must be >= 1".into()));
    }
    if role.body.is_empty() {
        return Err(err("empty prompt body".into()));
    }
    Ok(role)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_role() {
        let r = parse_role(
            "---\nname: qa\npurpose: Run it.\ntools: [shell, read]\nmax_turns: 30\n---\nYou verify.\n",
            "qa.md",
        )
        .unwrap();
        assert_eq!(r.tools, vec!["shell", "read"]);
        assert_eq!(r.max_turns, 30);
        assert_eq!(r.body, "You verify.");
    }

    #[test]
    fn rejects_unknown_tools_and_missing_fields() {
        assert!(
            parse_role("---\nname: x\npurpose: p\ntools: [bash]\nmax_turns: 3\n---\nb", "x")
                .unwrap_err()
                .contains("unknown tool bash")
        );
        assert!(
            parse_role("---\nname: x\ntools: []\nmax_turns: 3\n---\nb", "x").unwrap_err().contains("missing purpose")
        );
        assert!(parse_role("no front matter", "x").is_err());
        let r = parse_role("---\nname: x\npurpose: p\ntools: []\nmax_turns: 3\n---\nb", "x").unwrap();
        assert!(r.tools.is_empty());
    }
}
