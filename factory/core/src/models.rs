//! Which provider serves a role: `provider/name` ids from `engines.models`.
//!
//! - `bedrock/<model id>`: Amazon Bedrock (AWS credentials).
//! - `anthropic/<model>`: the Anthropic API (`ANTHROPIC_API_KEY`).
//! - `openai/<model>`: any OpenAI-compatible Chat Completions server: OpenAI
//!   itself, or an open-weight model behind Ollama, llama.cpp, LM Studio or
//!   vLLM, at `engines.openaiBaseUrl` (else `OPENAI_BASE_URL`).
//!
//! An id without a known provider is a configuration error, not a guess: the
//! SDK's bare model id means Bedrock, and silently sending a local model's name
//! to Bedrock would fail far from the cause.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Bedrock,
    Anthropic,
    OpenAi,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef {
    pub provider: Provider,
    /// The id the provider expects, without the `provider/` prefix.
    pub name: String,
}

pub fn parse_model_ref(id: &str) -> Result<ModelRef, String> {
    let (p, name) = id.split_once('/').ok_or_else(|| {
        format!("model id {id:?} has no provider: write bedrock/<id>, anthropic/<model> or openai/<model>")
    })?;
    let provider = match p {
        "bedrock" => Provider::Bedrock,
        "anthropic" => Provider::Anthropic,
        "openai" => Provider::OpenAi,
        other => return Err(format!("model id {id:?}: unknown provider {other:?} (bedrock, anthropic, openai)")),
    };
    if name.trim().is_empty() {
        return Err(format!("model id {id:?} has an empty model name"));
    }
    Ok(ModelRef { provider, name: name.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_prefix_is_stripped() {
        let r = parse_model_ref("bedrock/global.anthropic.claude-x").unwrap();
        assert_eq!((r.provider, r.name.as_str()), (Provider::Bedrock, "global.anthropic.claude-x"));
        // A local model name may itself contain '/' and ':'.
        let r = parse_model_ref("openai/hf.co/org/model:Q4_K_M").unwrap();
        assert_eq!((r.provider, r.name.as_str()), (Provider::OpenAi, "hf.co/org/model:Q4_K_M"));
        assert_eq!(parse_model_ref("anthropic/claude-x").unwrap().provider, Provider::Anthropic);
    }

    #[test]
    fn unknown_or_missing_provider_is_an_error() {
        assert!(parse_model_ref("global.anthropic.claude-x").is_err());
        assert!(parse_model_ref("ollama/qwen").is_err());
        assert!(parse_model_ref("openai/").is_err());
    }
}
