//! The real model path, end to end, against a stand-in OpenAI-compatible
//! server: what Ollama, llama.cpp, LM Studio or vLLM serve at `/v1`.
//!
//! The fake engine scripts the model inside the process; this test instead
//! goes through the Strands OpenAI provider over HTTP, so it catches what the
//! fake cannot: the provider prefix reaching the server, the Chat Completions
//! wire format, structured output delivered as a streamed tool call, usage,
//! prices from the config, and a real (non-fake) decision being logged.

mod common;

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::post;
use common::*;
use serde_json::{Value, json};

type Seen = Arc<Mutex<Vec<Value>>>;

/// A plausible verdict for the role whose structured-output schema the request carries.
fn verdict_for(schema: &Value) -> Value {
    let props = &schema["properties"];
    let has = |k: &str| props.get(k).is_some();
    if has("actionable") {
        json!({"kind": "chore", "risk": "low", "summary": "small change", "actionable": true})
    } else if has("steps") {
        json!({"summary": "plan", "steps": ["edit the file"], "files": [], "acceptance": ["gates pass"], "risk": "low"})
    } else if has("files_changed") {
        json!({"status": "done", "summary": "changed nothing", "files_changed": []})
    } else if has("verified") {
        json!({"verified": true, "summary": "checked", "evidence": [{"command": "true", "result": "exit 0"}]})
    } else if has("weakens_guard") {
        json!({"verdict": "approve", "risk": "low", "weakens_guard": false, "findings": []})
    } else {
        json!({"status": "pass", "summary": "ok"})
    }
}

fn sse(chunks: &[Value]) -> String {
    let mut body: String = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
    body.push_str("data: [DONE]\n\n");
    body
}

async fn chat(State(seen): State<Seen>, body: String) -> impl IntoResponse {
    let req: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    seen.lock().unwrap().push(req.clone());
    let usage = json!({"choices": [], "usage": {"prompt_tokens": 120, "completion_tokens": 30, "total_tokens": 150}});
    let answered = req["messages"].as_array().and_then(|m| m.last()).is_some_and(|m| m["role"] == "tool");
    let tool = req["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|t| t["function"]["name"] == "strands_structured_output")
        .cloned();
    let chunks = match (answered, tool) {
        (false, Some(tool)) => {
            let args = verdict_for(&tool["function"]["parameters"]).to_string();
            vec![
                json!({"choices": [{"index": 0, "delta": {"role": "assistant"}}]}),
                json!({"choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0, "id": "call_1", "type": "function",
                    "function": {"name": "strands_structured_output", "arguments": args}}]}}]}),
                json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
                usage,
            ]
        }
        _ => vec![
            json!({"choices": [{"index": 0, "delta": {"role": "assistant", "content": "done"}}]}),
            json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
            usage,
        ],
    };
    ([(header::CONTENT_TYPE, "text/event-stream")], sse(&chunks))
}

/// Serve on a free loopback port in a background thread; returns the port.
fn serve(seen: Seen) -> u16 {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            tx.send(listener.local_addr().unwrap().port()).unwrap();
            let app = Router::new().route("/v1/chat/completions", post(chat)).with_state(seen);
            axum::serve(listener, app).await.unwrap();
        });
    });
    rx.recv().unwrap()
}

#[test]
fn an_openai_compatible_local_model_runs_the_whole_flow() {
    let seen: Seen = Arc::default();
    let port = serve(seen.clone());
    let config = CONFIG.replace("openai/m", "openai/qwen-local:7b").replace(
        r#""budgetUsdPerRun": 5,"#,
        &format!(
            r#""openaiBaseUrl": "http://127.0.0.1:{port}/v1",
               "prices": {{ "qwen-local:7b": {{ "input": 0, "output": 0, "cacheWrite": 0, "cacheRead": 0, "verified": true }} }},
               "budgetUsdPerRun": 5,"#
        ),
    );
    let dir = fixture_with(&config);
    let r = factory_env(
        &dir,
        &["run", "--engine", "strands", "--task-id", "issue-7", "--task-title", "add a thing"],
        // Loopback must not go through an outbound proxy; no real key is needed.
        &[("NO_PROXY", "127.0.0.1,localhost"), ("no_proxy", "127.0.0.1,localhost"), ("OPENAI_API_KEY", "unused")],
    );
    assert_eq!(r.code, 0, "stdout:\n{}\nstderr:\n{}", r.stdout, r.stderr);
    assert!(!r.stdout.contains("FAKE"), "{}", r.stdout);
    assert!(r.stdout.contains("$0.0000"), "priced from engines.prices, not unknown: {}", r.stdout);

    let requests = seen.lock().unwrap().clone();
    assert!(!requests.is_empty());
    for req in &requests {
        // The provider prefix is resolved by the factory, never sent.
        assert_eq!(req["model"], "qwen-local:7b");
        assert_eq!(req["stream"], true);
    }

    let t = telemetry(&dir);
    assert!(t.contains(r#""engine":"strands""#), "{t}");
    assert!(t.contains(r#""model":"openai/qwen-local:7b""#), "{t}");
    assert!(t.contains(r#""input_tokens":120"#), "usage recorded: {t}");
    // A real run's decision is evidence: it is logged.
    let decisions = std::fs::read_to_string(dir.join("decisions/decisions.jsonl")).unwrap();
    assert_eq!(decisions.lines().count(), 1, "{decisions}");
    assert!(decisions.contains(r#""task_id":"issue-7""#), "{decisions}");
}

#[test]
fn a_model_id_without_provider_is_rejected_by_config() {
    let dir = fixture_with(&CONFIG.replacen("openai/m", "qwen-local:7b", 1));
    let r = factory(&dir, &["gates", "--tier", "fast"]);
    assert_eq!(r.code, 2, "{}{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("has no provider"), "{}", r.stderr);
}
