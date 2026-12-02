//! Fill a decision's `resolution` from a human answer or an outcome.
//!
//! Comment grammar: `/factory go` => unneeded (we asked, the human just said
//! go), `/factory needed` => needed, `/factory wrong` => wrong_auto on the
//! latest automatic decision for that issue or PR. Only comments from the
//! repository's owners, members and collaborators count: anyone else's comment
//! is untrusted input.
//!
//! The decision log is append-only except for this one transition: a
//! `resolution` goes from null to a value exactly once and is never
//! overwritten -- except that an outcome may later mark an automatic decision
//! `wrong_auto`.

use super::decision::{DecisionRecord, Resolution, ResolutionVerdict};
use super::route::Choice;

pub const TRUSTED_ASSOCIATIONS: [&str; 3] = ["OWNER", "MEMBER", "COLLABORATOR"];

pub fn parse_command(body: &str) -> Option<ResolutionVerdict> {
    body.lines().find_map(|line| {
        let rest = line.trim_start().strip_prefix("/factory")?;
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let word: String = rest.trim_start().chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        match word.to_ascii_lowercase().as_str() {
            "go" | "proceed" | "unneeded" => Some(ResolutionVerdict::Unneeded),
            "needed" | "stop" | "hold" => Some(ResolutionVerdict::Needed),
            "wrong" | "wrong_auto" => Some(ResolutionVerdict::WrongAuto),
            _ => None,
        }
    })
}

/// Which decision a comment on issue/PR `n` answers.
pub fn find_target(decisions: &[DecisionRecord], n: u64, verdict: ResolutionVerdict) -> Option<&DecisionRecord> {
    let ids = [format!("issue-{n}"), format!("pr-{n}")];
    decisions.iter().filter(|d| ids.contains(&d.task_id)).rfind(|d| match verdict {
        ResolutionVerdict::WrongAuto => {
            d.choice == Choice::Auto && d.resolution.as_ref().is_none_or(|r| r.verdict != ResolutionVerdict::WrongAuto)
        }
        _ => d.choice == Choice::Ask && d.resolution.is_none(),
    })
}

/// Rewrite the log with `id` resolved. Lines that are not decisions are kept
/// byte for byte.
pub fn apply_resolution(text: &str, id: &str, resolution: &Resolution) -> Result<String, String> {
    let mut found = false;
    let mut out = Vec::new();
    for line in text.split('\n') {
        let Ok(mut d) = serde_json::from_str::<DecisionRecord>(line) else {
            out.push(line.to_string());
            continue;
        };
        if d.id != id {
            out.push(line.to_string());
            continue;
        }
        found = true;
        let correcting_auto = resolution.verdict == ResolutionVerdict::WrongAuto
            && d.choice == Choice::Auto
            && d.resolution.as_ref().is_none_or(|r| r.verdict != ResolutionVerdict::WrongAuto);
        if let Some(r) = &d.resolution
            && !correcting_auto
        {
            return Err(format!("decision {id} already resolved ({:?})", r.verdict));
        }
        d.resolution = Some(resolution.clone());
        out.push(serde_json::to_string(&d).map_err(|e| e.to_string())?);
    }
    if !found {
        return Err(format!("no decision {id}"));
    }
    Ok(out.join("\n"))
}

/// What a workflow should do after a resolution.
pub fn action_for(v: ResolutionVerdict) -> &'static str {
    match v {
        ResolutionVerdict::Unneeded => "proceed",
        ResolutionVerdict::Needed => "halt",
        ResolutionVerdict::WrongAuto => "none",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::decision::ResolvedBy;
    use crate::router::route::RouteResult;
    use crate::router::route::tests_support::features;

    fn rec(id: &str, task: &str, choice: Choice) -> DecisionRecord {
        let r = RouteResult {
            choice,
            confidence: 0.5,
            reason: String::new(),
            bucket: "low|app".into(),
            novelty: false,
            hard: false,
            threshold: 0.55,
        };
        DecisionRecord::new(id.into(), "t".into(), "run".into(), task.into(), features(), r)
    }

    fn human(v: ResolutionVerdict) -> Resolution {
        Resolution { by: ResolvedBy::Human, verdict: v, note: String::new() }
    }

    #[test]
    fn commands() {
        assert_eq!(parse_command("thanks\n/factory go"), Some(ResolutionVerdict::Unneeded));
        assert_eq!(parse_command("  /factory Needed please"), Some(ResolutionVerdict::Needed));
        assert_eq!(parse_command("/factory wrong"), Some(ResolutionVerdict::WrongAuto));
        assert_eq!(parse_command("/factorygo"), None);
        assert_eq!(parse_command("/factory maybe"), None);
        assert_eq!(parse_command("say /factory go"), None, "must start the line");
    }

    #[test]
    fn targets_the_latest_open_ask_or_auto() {
        let ds = vec![
            rec("a", "issue-7", Choice::Ask),
            rec("b", "issue-7", Choice::Ask),
            rec("c", "issue-7", Choice::Auto),
            rec("d", "issue-8", Choice::Ask),
        ];
        assert_eq!(find_target(&ds, 7, ResolutionVerdict::Unneeded).unwrap().id, "b");
        assert_eq!(find_target(&ds, 7, ResolutionVerdict::WrongAuto).unwrap().id, "c");
        assert!(find_target(&ds, 9, ResolutionVerdict::Needed).is_none());
    }

    #[test]
    fn resolves_once_and_keeps_other_lines() {
        let text = format!(
            "{}\nnot json\n{}\n",
            serde_json::to_string(&rec("a", "issue-1", Choice::Ask)).unwrap(),
            serde_json::to_string(&rec("b", "issue-1", Choice::Auto)).unwrap()
        );
        let once = apply_resolution(&text, "a", &human(ResolutionVerdict::Needed)).unwrap();
        assert!(once.contains("\nnot json\n") && once.ends_with('\n'));
        assert!(
            apply_resolution(&once, "a", &human(ResolutionVerdict::Unneeded)).unwrap_err().contains("already resolved")
        );
        assert!(apply_resolution(&once, "zzz", &human(ResolutionVerdict::Needed)).unwrap_err().contains("no decision"));
        // An automatic decision resolved ok can still be corrected to wrong_auto, once.
        let ok = apply_resolution(&once, "b", &human(ResolutionVerdict::Unneeded)).unwrap();
        let wrong = apply_resolution(&ok, "b", &human(ResolutionVerdict::WrongAuto)).unwrap();
        assert!(apply_resolution(&wrong, "b", &human(ResolutionVerdict::WrongAuto)).is_err());
    }
}
