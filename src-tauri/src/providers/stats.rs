use super::positive;
use serde_json::{json, Value};
use std::time::Instant;

pub(super) struct Stats {
    start: Instant,
    first: Option<f64>,
    input: Option<u64>,
    output: Option<u64>,
    reasoning: Option<u64>,
    tps: Option<f64>,
    prompt_tps: Option<f64>,
    charge: Option<f64>,
    estimated: bool,
    allowance: Option<f64>,
    list_price: Option<f64>,
    source: Option<String>,
    rate_limit: Option<Value>,
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            first: None,
            input: None,
            output: None,
            reasoning: None,
            tps: None,
            prompt_tps: None,
            charge: None,
            estimated: false,
            allowance: None,
            list_price: None,
            source: None,
            rate_limit: None,
        }
    }
}

impl Stats {
    pub fn groq_limits(&mut self, headers: &reqwest::header::HeaderMap) {
        let count = |key: &str| headers.get(key)?.to_str().ok()?.parse::<u64>().ok();
        // Groq reports requests per day and tokens per minute. Zero is meaningful.
        self.rate_limit = Some(json!({
            "requestsLimit":count("x-ratelimit-limit-requests"),
            "requestsRemaining":count("x-ratelimit-remaining-requests"),
            "tokensLimit":count("x-ratelimit-limit-tokens"),
            "tokensRemaining":count("x-ratelimit-remaining-tokens"),
        }));
    }

    pub fn first_token(&mut self) {
        self.first
            .get_or_insert_with(|| self.start.elapsed().as_secs_f64() * 1000.);
    }

    pub fn delta(&self, id: &str, text: &str, reasoning: &str) -> Value {
        json!({
            "id":id, "text":text, "reasoning":reasoning,
            "elapsedMs":self.start.elapsed().as_millis() as u64,
            "tps":self.tps, "outputTokens":self.output, "ttftMs":self.first,
        })
    }

    pub fn update(&mut self, provider: &str, chunk: &Value) {
        let timings = &chunk["timings"];
        self.tps = positive(&timings["predicted_per_second"]).or(self.tps);
        self.prompt_tps = positive(&timings["prompt_per_second"]).or(self.prompt_tps);
        self.output = timings["predicted_n"].as_u64().or(self.output);
        if provider == "ollama" {
            self.input = chunk["prompt_eval_count"].as_u64().or(self.input);
            self.output = chunk["eval_count"].as_u64().or(self.output);
            if let (Some(n), Some(ns)) = (self.output, positive(&chunk["eval_duration"])) {
                self.tps = Some(n as f64 * 1e9 / ns);
            }
            if let (Some(n), Some(ns)) = (self.input, positive(&chunk["prompt_eval_duration"])) {
                // Runtimes that include cached input in the prompt count report it separately.
                let cached = chunk["prompt_eval_cached_count"].as_u64().unwrap_or(0);
                self.prompt_tps = n
                    .checked_sub(cached)
                    .filter(|v| *v > 0)
                    .map(|v| v as f64 * 1e9 / ns);
            }
            return;
        }
        if provider == "gemini" {
            let u = &chunk["usageMetadata"];
            self.input = u["promptTokenCount"].as_u64().or(self.input);
            self.reasoning = u["thoughtsTokenCount"].as_u64().or(self.reasoning);
            if let Some(total) = u["candidatesTokenCount"].as_u64() {
                self.output = total.checked_add(self.reasoning.unwrap_or(0));
            }
            return;
        }
        let u = if provider == "groq" {
            chunk.pointer("/x_groq/usage").filter(|u| u.is_object())
        } else {
            chunk
                .pointer("/response/usage")
                .or_else(|| chunk.pointer("/message/usage"))
        }
        .unwrap_or(&chunk["usage"]);
        if !u.is_object() {
            return;
        }
        let input = u["prompt_tokens"]
            .as_u64()
            .or_else(|| u["input_tokens"].as_u64());
        if let Some(n) = input {
            self.input = n
                .checked_add(u["cache_creation_input_tokens"].as_u64().unwrap_or(0))
                .and_then(|v| v.checked_add(u["cache_read_input_tokens"].as_u64().unwrap_or(0)));
        }
        self.output = u["completion_tokens"]
            .as_u64()
            .or_else(|| u["output_tokens"].as_u64())
            .or(self.output);
        self.reasoning = u["completion_tokens_details"]["reasoning_tokens"]
            .as_u64()
            .or_else(|| u["output_tokens_details"]["reasoning_tokens"].as_u64())
            .or(self.reasoning);
        let go = &u["opencode"];
        self.charge = u["cost"].as_f64().or(self.charge);
        self.estimated = go["estimated"].as_bool().unwrap_or(self.estimated);
        self.allowance = go["allowance"].as_f64().or(self.allowance);
        self.list_price = go["list_cost"].as_f64().or(self.list_price);
        self.source = go["billing_source"]
            .as_str()
            .map(str::to_owned)
            .or(self.source.take());
    }

    pub fn finish(self, request: &Value) -> Value {
        let ms = self.start.elapsed().as_secs_f64() * 1000.;
        let tps = self.tps.or_else(|| {
            let decode_ms = ms - self.first?;
            let n = self.output?;
            (decode_ms > 0. && n > 1).then(|| (n - 1) as f64 * 1000. / decode_ms)
        });
        let cost = self.charge.or_else(|| {
            let input_price = request["inputPrice"].as_f64().filter(|n| *n >= 0.)?;
            let output_price = request["outputPrice"].as_f64().filter(|n| *n >= 0.)?;
            Some((self.input? as f64 * input_price + self.output? as f64 * output_price) / 1e6)
        });
        let mut stats = json!({
            "inputTokens":self.input, "outputTokens":self.output, "reasoningTokens":self.reasoning,
            "ttftMs":self.first, "durationMs":ms, "tps":tps, "promptTps":self.prompt_tps,
            "tpsEstimated":tps.is_some() && self.tps.is_none(),
            "cost":cost, "costEstimated":cost.is_some() && (self.charge.is_none() || self.estimated),
            "allowance":self.allowance,"billingSource":self.source,"listCost":self.list_price,
            "context":request["context"].as_u64().filter(|n| *n>0)
        });
        if let Some(limits) = self.rate_limit {
            stats["rateLimit"] = limits;
        }
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_from_provider_is_not_unknown_or_estimate() {
        let mut stats = Stats::default();
        stats.update(
            "opencode",
            &json!({"usage":{"prompt_tokens":5000,"completion_tokens":900,
            "cost":0.0,"opencode":{"allowance":0.021,"list_cost":0.12,"billing_source":"go"}}}),
        );
        let s = stats.finish(&json!({"inputPrice":1,"outputPrice":4}));
        assert_eq!(s["cost"], 0.0);
        assert_eq!(s["costEstimated"], false);
        assert_eq!(s["allowance"], 0.021);
        assert!(s["promptTps"].is_null());
        assert!(s["ttftMs"].is_null());
    }

    #[test]
    fn ollama_timing_and_rate_estimate() {
        let mut stats = Stats::default();
        stats.update(
            "ollama",
            &json!({"eval_count":50,"eval_duration":2000000000,
            "prompt_eval_count":200,"prompt_eval_duration":500000000}),
        );
        let r = stats.finish(&json!({"inputPrice":1.0,"outputPrice":4.0}));
        assert_eq!(r["tps"], 25.);
        assert_eq!(r["promptTps"], 400.);
        assert_eq!(r["costEstimated"], true);
        assert_eq!(r["cost"], 0.0004);
    }
}
