//! Running one role as a Strands harness agent.
//!
//! Each agent node gets a fresh harness: the role body as `instructions`, the
//! role's built-in tools and nothing else, no session or long-term memory (a
//! node must not remember another run), and the role's verdict schema as the
//! structured-output schema, so the SDK validates the reply and asks the model
//! to fix it. Turns are capped per role; spend is capped by the orchestrator.
//!
//! The `fake` engine is the same harness on a scripted model
//! (`strands::testing::MockModel`), so the agent loop, the tools wiring and
//! the structured-output path are exercised offline. Its results are labelled
//! `fake` everywhere and are never a real result.

use std::collections::BTreeMap;
use std::path::Path;

use factory_core::config::EngineKind;
use factory_core::pricing::Usage;
use factory_core::roles::RoleDef;
use serde_json::Value;
use strands::agent::InvokeLimits;
use strands::{InvokeOptions, ModelSource};
use strands_harness::{
    BuiltinToolName, HarnessAgentOptions, MemoryOption, SessionOption, SkillsOption, create_harness,
};

use crate::fake;

#[derive(Debug, Clone)]
pub struct AgentReply {
    pub value: Option<Value>,
    pub text: String,
    pub usage: Usage,
    pub model: String,
    pub error: Option<String>,
}

fn tools(role: &RoleDef) -> Result<Vec<BuiltinToolName>, String> {
    role.tools
        .iter()
        .map(|t| {
            serde_json::from_value(Value::String(t.clone()))
                .map_err(|_| format!("role {}: unknown tool {t}", role.name))
        })
        .collect()
}

/// Run `role` on `prompt` in `workdir`. Never panics on a model failure: the
/// failure comes back in `error`, and the orchestrator turns it into outcome
/// `error`.
pub async fn run_agent(
    engine: EngineKind,
    model_id: &str,
    role: &RoleDef,
    prompt: &str,
    schema: Value,
    workdir: &Path,
    scenario: &BTreeMap<String, Value>,
) -> AgentReply {
    let label = match engine {
        EngineKind::Fake => "fake".to_string(),
        EngineKind::Strands => model_id.to_string(),
    };
    let failed = |e: String| AgentReply {
        value: None,
        text: String::new(),
        usage: Usage::default(),
        model: label.clone(),
        error: Some(e),
    };
    let builtin = match tools(role) {
        Ok(t) => t,
        Err(e) => return failed(e),
    };
    // The harness's built-in tools work in the process's current directory.
    if let Err(e) = std::env::set_current_dir(workdir) {
        return failed(format!("cannot enter {}: {e}", workdir.display()));
    }
    let model = match engine {
        EngineKind::Fake => ModelSource::from(fake::model_for(&role.name, scenario)),
        EngineKind::Strands => ModelSource::Id(model_id.to_string()),
    };
    let options = HarnessAgentOptions::builder()
        .model(model)
        .instructions(role.body.clone())
        .builtin_tools(builtin)
        .session(SessionOption::Off)
        .memory(MemoryOption::Off)
        .skills(SkillsOption::Off)
        .printer(false)
        .name(format!("factory-{}", role.name))
        .build();
    let mut agent = match create_harness(options).await {
        Ok(a) => a,
        Err(e) => return failed(format!("could not create the {} agent: {e}", role.name)),
    };
    let invoke = InvokeOptions {
        structured_output_schema: Some(schema),
        limits: Some(InvokeLimits {
            turns: Some(role.max_turns),
            structured_output_attempts: Some(3),
            ..InvokeLimits::default()
        }),
        ..InvokeOptions::default()
    };
    let result = agent.invoke_with(prompt, invoke).await;
    let usage = |m: Option<&strands::AgentMetrics>| {
        m.map(|m| Usage {
            input_tokens: m.accumulated_usage.input_tokens,
            output_tokens: m.accumulated_usage.output_tokens,
            cache_read_input_tokens: m.accumulated_usage.cache_read_input_tokens.unwrap_or(0),
            cache_write_input_tokens: m.accumulated_usage.cache_write_input_tokens.unwrap_or(0),
        })
        .unwrap_or_default()
    };
    let reply = match result {
        Ok(r) => AgentReply {
            value: r.structured_output_value().cloned(),
            text: r.last_message().text(),
            usage: usage(r.metrics()),
            model: label.clone(),
            error: None,
        },
        Err(e) => failed(format!("{} agent failed: {e}", role.name)),
    };
    let _ = agent.shutdown().await;
    reply
}
