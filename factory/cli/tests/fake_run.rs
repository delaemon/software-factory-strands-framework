//! The whole `change` flow on the fake engine, in a throwaway repository whose
//! gate commands are trivial, so the graph, the gates, the router and the
//! telemetry are exercised end to end in seconds.

mod common;

use common::*;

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
