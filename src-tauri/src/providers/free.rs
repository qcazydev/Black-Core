//! Catalog and generation must apply the same restrictions, even for cached or manual IDs.
use serde_json::{json, Value};

pub(super) fn openrouter_id(id: &str) -> bool {
    if id == "openrouter/free" {
        return true;
    }
    let Some((owner, model)) = id.strip_suffix(":free").and_then(|s| s.split_once('/')) else {
        return false;
    };
    // Exactly one owner/model pair. No other routing variants, presets or plugins.
    id.len() <= 256
        && [owner, model].iter().all(|part| {
            part.starts_with(|c: char| c.is_ascii_alphanumeric())
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        })
}

fn zero(value: &Value) -> bool {
    match value {
        Value::Number(n) => n.as_f64() == Some(0.),
        Value::String(s) => {
            s == "0"
                || s.strip_prefix("0.")
                    .is_some_and(|frac| !frac.is_empty() && frac.bytes().all(|b| b == b'0'))
        }
        _ => false,
    }
}

pub(super) fn openrouter_item(item: &Value) -> Option<Value> {
    let id = item["id"].as_str()?;
    let prices = item["pricing"].as_object()?;
    let input = item["architecture"]["input_modalities"].as_array()?;
    let output = item["architecture"]["output_modalities"].as_array()?;
    if !openrouter_id(id)
        || !input.iter().any(|v| v == "text")
        || !output.iter().any(|v| v == "text")
        || !prices.contains_key("prompt")
        || !prices.contains_key("completion")
        // Also reject nonzero per-request, reasoning, cache or image prices and conditional rates.
        || !prices.iter().all(|(key, price)| {
            if key == "overrides" {
                price.as_array().is_some_and(Vec::is_empty)
            } else {
                zero(price)
            }
        })
    {
        return None;
    }
    let name = item["name"]
        .as_str()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or(id);
    let tools = item["supported_parameters"]
        .as_array()
        .map(|list| list.iter().any(|v| v == "tools"));
    Some(json!({
        "id":id, "name":name, "context":item["context_length"].as_u64().filter(|n| *n > 0),
        "tools":tools, "vision":input.iter().any(|v| v == "image"), "reasoning":[],
        "inputPrice":0.0, "outputPrice":0.0
    }))
}

// Groq /models reports active models for the key, including paid-only products.
// Keep chat IDs in sync with https://console.groq.com/docs/rate-limits (Free plan).
const GROQ_QWEN: &str = "qwen/qwen3.8-27b";
pub(super) fn groq_name(id: &str) -> Option<&'static str> {
    match id {
        "openai/gpt-oss-120b" => Some("GPT-OSS 120B"),
        "openai/gpt-oss-20b" => Some("GPT-OSS 20B"),
        GROQ_QWEN => Some("Qwen 3.8 27B"),
        _ => None,
    }
}

pub(super) fn groq_item(item: &Value) -> Option<Value> {
    let id = item["id"].as_str()?;
    let name = groq_name(id)?;
    if item["active"] != true {
        return None;
    }
    let reasoning = if id == GROQ_QWEN {
        json!(["none", "low", "medium", "high"])
    } else {
        json!(["low", "medium", "high"])
    };
    Some(json!({
        "id":id, "name":name, "context":item["context_window"].as_u64().filter(|n| *n > 0),
        "tools":true, "vision":id == GROQ_QWEN, "reasoning":reasoning,
        "inputPrice":null, "outputPrice":null
    }))
}
