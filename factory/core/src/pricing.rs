//! Token prices and the cost of a model call.
//!
//! An unlisted model yields `None`, never 0: a cost we do not know must not
//! make a run look cheap. Prices carry `verified: false` until someone checks
//! them against the provider's published pricing, and reports say so.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const PRICING_JSON: &str = include_str!("pricing.json");

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_write: f64,
    pub cache_read: f64,
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PriceTable {
    pub unit: String,
    pub models: BTreeMap<String, Price>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_input_tokens: u64,
    #[serde(default)]
    pub cache_write_input_tokens: u64,
}

impl Usage {
    pub fn add(&mut self, other: &Usage) {
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.cache_read_input_tokens += other.cache_read_input_tokens;
        self.cache_write_input_tokens += other.cache_write_input_tokens;
    }
}

pub fn price_table() -> PriceTable {
    serde_json::from_str(PRICING_JSON)
        .unwrap_or(PriceTable { unit: "usd_per_million_tokens".into(), models: BTreeMap::new() })
}

/// The bare model name in a provider-qualified id:
/// `bedrock/global.anthropic.claude-opus-5-5` and `anthropic/claude-opus-5-5`
/// are both `claude-opus-5-5`.
pub fn model_key(model_id: &str) -> &str {
    let tail = model_id.rsplit('/').next().unwrap_or(model_id);
    let tail = tail.rsplit_once("anthropic.").map_or(tail, |(_, t)| t);
    tail.split_once(":").map_or(tail, |(t, _)| t)
}

/// The exact name after `provider/` first (local models such as `qwen3:8b`
/// differ only by tag), then the bare [`model_key`].
pub fn price_for<'a>(table: &'a PriceTable, model_id: &str) -> Option<&'a Price> {
    let name = model_id.split_once('/').map_or(model_id, |(_, n)| n);
    table.models.get(name).or_else(|| table.models.get(model_key(model_id)))
}

/// Cost in USD, or `None` when the model has no price.
pub fn cost_usd(table: &PriceTable, model_id: &str, usage: &Usage) -> Option<f64> {
    let p = price_for(table, model_id)?;
    let m = 1_000_000.0;
    // Strands follows Bedrock and Anthropic: `input_tokens` excludes the tokens
    // read from or written to the cache, so the four counters are disjoint.
    Some(
        (usage.input_tokens as f64 * p.input
            + usage.output_tokens as f64 * p.output
            + usage.cache_read_input_tokens as f64 * p.cache_read
            + usage.cache_write_input_tokens as f64 * p.cache_write)
            / m,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_keys() {
        assert_eq!(model_key("bedrock/global.anthropic.claude-opus-5-5"), "claude-opus-5-5");
        assert_eq!(model_key("anthropic/claude-sonnet-5-5"), "claude-sonnet-5-5");
        assert_eq!(model_key("us.anthropic.claude-haiku-5-5:0"), "claude-haiku-5-5");
        assert_eq!(model_key("claude-opus-5-5"), "claude-opus-5-5");
    }

    #[test]
    fn unknown_model_has_no_cost() {
        assert_eq!(cost_usd(&price_table(), "openai/gpt-x", &Usage::default()), None);
    }

    #[test]
    fn cost_counts_cache_separately() {
        let t = price_table();
        let u = Usage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_read_input_tokens: 0,
            cache_write_input_tokens: 0,
        };
        let p = price_for(&t, "claude-sonnet-5-5").unwrap();
        assert!((cost_usd(&t, "claude-sonnet-5-5", &u).unwrap() - (p.input + p.output)).abs() < 1e-9);
        // input_tokens excludes cached tokens, so a cache read adds its own price.
        let cached = Usage { cache_read_input_tokens: 1_000_000, ..u };
        assert!(
            (cost_usd(&t, "claude-sonnet-5-5", &cached).unwrap() - (p.input + p.cache_read + p.output)).abs() < 1e-9
        );
    }
}
