//! Prompt assembly for agent nodes. The role body goes into the harness
//! instructions; the user prompt carries the task, what earlier nodes
//! concluded (as JSON), gate evidence on a retry, and the diff under review.
//! The output contract is the structured-output schema, not prose.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::events::Task;
use crate::gates::GateRun;

pub struct PromptInput<'a> {
    pub task: &'a Task,
    pub attempt: u32,
    /// Role -> its last verdict.
    pub prior: &'a BTreeMap<String, Value>,
    /// The most recent gate run, shown when it failed.
    pub gates: Option<&'a GateRun>,
    pub diff: Option<&'a str>,
    pub inputs: &'a BTreeMap<String, String>,
}

pub fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let head: String = s.chars().take(n).collect();
    format!("{head}\n...[truncated {} chars]", s.chars().count() - n)
}

pub fn build_prompt(p: &PromptInput<'_>) -> String {
    let mut parts = vec![
        format!("# Task {}: {}", p.task.id, p.task.title),
        if p.task.body.is_empty() { "(no description)".to_string() } else { clip(&p.task.body, 8000) },
    ];
    if p.attempt > 1 {
        parts.push(format!(
            "## Attempt {}\nEarlier attempts did not pass. Fix the causes below; do not start over.",
            p.attempt
        ));
    }
    if !p.prior.is_empty() {
        let lines: Vec<String> =
            p.prior.iter().map(|(r, v)| format!("- {r}: {}", clip(&v.to_string(), 3000))).collect();
        parts.push(format!("## Earlier steps (JSON)\n{}", lines.join("\n")));
    }
    if let Some(g) = p.gates {
        let failed = g.failed();
        let skipped = g.did_not_run();
        if !failed.is_empty() || !skipped.is_empty() {
            let names = |v: &[&crate::gates::GateResult]| {
                if v.is_empty() {
                    "none".to_string()
                } else {
                    v.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ")
                }
            };
            let mut s = format!(
                "## Gates ({}) failed: {}; did not run: {}",
                g.tier.map_or("?", |t| t.as_str()),
                names(&failed),
                names(&skipped)
            );
            for r in failed {
                s.push_str(&format!("\n### {}\n{}\n{}", r.name, r.summary, clip(&r.evidence.join("\n"), 2000)));
            }
            parts.push(s);
        }
    }
    for (name, body) in p.inputs {
        parts.push(format!("## Input: {name}\n{}", clip(body, 20000)));
    }
    if let Some(d) = p.diff {
        parts.push(format!(
            "## Diff under review\n```diff\n{}\n```",
            clip(if d.is_empty() { "(empty diff)" } else { d }, 30000)
        ));
    }
    parts.push(
        "## Output\nFinish by calling the structured output tool with your verdict. A reply without a valid verdict is treated as an error, not as success.".into(),
    );
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::{GateExit, GateResult, Tier};
    use serde_json::json;

    #[test]
    fn retry_prompt_carries_gate_evidence_and_prior_verdicts() {
        let task = Task { id: "issue-1".into(), title: "Fix tax".into(), body: "Tax is wrong".into() };
        let prior = BTreeMap::from([("planner".to_string(), json!({"steps": ["a"]}))]);
        let gates = GateRun {
            tier: Some(Tier::Quick),
            results: vec![GateResult {
                name: "app-test".into(),
                tier: Tier::Quick,
                exit: GateExit::Failed,
                summary: "1 test failed".into(),
                evidence: vec!["tax_is_on_the_discounted_amount".into()],
                weakens_guard: false,
            }],
        };
        let inputs = BTreeMap::new();
        let p = build_prompt(&PromptInput {
            task: &task,
            attempt: 2,
            prior: &prior,
            gates: Some(&gates),
            diff: Some(""),
            inputs: &inputs,
        });
        assert!(p.contains("## Attempt 2"));
        assert!(p.contains(r#"- planner: {"steps":["a"]}"#));
        assert!(p.contains("failed: app-test; did not run: none"));
        assert!(p.contains("tax_is_on_the_discounted_amount"));
        assert!(p.contains("(empty diff)"));
    }

    #[test]
    fn clip_counts_characters() {
        assert_eq!(clip("あいう", 2), "あい\n...[truncated 1 chars]");
        assert_eq!(clip("abc", 3), "abc");
    }
}
