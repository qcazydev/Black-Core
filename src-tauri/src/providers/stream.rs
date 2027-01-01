use super::{discovery, field, network_error, requests, stats::Stats, JsonResult, Method, Server};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const MAX_EVENT: usize = 8 * 1024 * 1024;
const MAX_STREAM: usize = 128 * 1024 * 1024;

#[derive(Default)]
struct PendingTool {
    name: String,
    args: String,
}

impl PendingTool {
    fn step(self) -> JsonResult {
        let v: Value =
            serde_json::from_str(&self.args).map_err(|_| "Неполный запрос действия агента.")?;
        let op = field(&v, "op");
        let arg = v["value"].as_str().ok_or("Нет аргумента инструмента.")?;
        if !matches!(op, "tree" | "read" | "search" | "test")
            || arg.len() > 1024
            || arg.chars().any(char::is_control)
            || (op != "tree" && arg.trim().is_empty())
        {
            return Err("Некорректный запрос инструмента агента.".into());
        }
        Ok(json!({"op":op,"value":arg}))
    }
    fn proposal(self) -> JsonResult {
        if self.name != "propose_edit" {
            return Err("Модель вызвала неизвестный инструмент. Изменения не применены.".into());
        }
        let args: Value = serde_json::from_str(&self.args)
            .map_err(|_| "Модель прислала неполное описание изменения. Повторите запрос.")?;
        let path = field(&args, "path");
        let content = args["content"]
            .as_str()
            .ok_or("Не указано содержимое файла.")?;
        let delete = args["delete"]
            .as_bool()
            .ok_or("Не указано действие с файлом.")?;
        // The workspace service performs authoritative filesystem checks before preview/write.
        if path.is_empty()
            || path.contains(':')
            || path.chars().any(char::is_control)
            || path
                .split(['\\', '/'])
                .any(|s| matches!(s, "" | ".." | "."))
            || content.contains('\0')
            || (delete && !content.is_empty())
        {
            return Err("Модель предложила недопустимое изменение файла.".into());
        }
        Ok(json!({"path":path,"content":content,"delete":delete}))
    }
}

#[derive(Default)]
pub(super) struct Generation {
    stats: Stats,
    text: String,
    reasoning: String,
    tools: BTreeMap<u64, PendingTool>,
    done: bool,
    finish_reason: bool,
    truncated: bool,
}

impl Generation {
    fn tool(&mut self, index: u64, call: &Value) {
        self.stats.first_token();
        let tool = self.tools.entry(index).or_default();
        if let Some(name) = call["name"].as_str() {
            tool.name.push_str(name);
        }
        let args = call
            .get("arguments")
            .or_else(|| call.get("args"))
            .unwrap_or(&Value::Null);
        if let Some(text) = args.as_str() {
            tool.args.push_str(text);
        } else if args.is_object() {
            tool.args = args.to_string();
        }
    }

    fn stop_reason(&mut self, reason: &str) -> Result<(), String> {
        match reason {
            "length" | "max_tokens" | "MAX_TOKENS" => self.truncated = true,
            "content_filter" | "SAFETY" | "PROHIBITED_CONTENT" | "BLOCKLIST" | "RECITATION" => {
                return Err("Провайдер остановил ответ из-за ограничений содержимого.".into())
            }
            "MALFORMED_FUNCTION_CALL" | "UNEXPECTED_TOOL_CALL" => {
                return Err("Модель вернула некорректный вызов инструмента.".into())
            }
            "" => return Ok(()),
            _ => {}
        }
        self.finish_reason = true;
        Ok(())
    }

    fn event(
        &mut self,
        server: &Server,
        data: &Value,
        bytes: &[u8],
        emit: &impl Fn(Value),
    ) -> Result<(), String> {
        if bytes == b"[DONE]" {
            self.done = true;
            return Ok(());
        }
        let v: Value = serde_json::from_slice(bytes)
            .map_err(|_| "Неверный формат потока. Нужен SSE или потоковый API Ollama.")?;
        let kind = field(&v, "type");
        if !v["error"].is_null() || matches!(kind, "error" | "response.failed") {
            return Err(server.error(0, v.get("response").unwrap_or(&v)));
        }
        let p = server.provider.as_str();
        self.stats.update(p, &v);
        let mut text = String::new();
        let mut reasoning = String::new();
        let index = v["index"].as_u64().unwrap_or(0);
        match p {
            "ollama" => {
                let msg = &v["message"];
                text.push_str(msg["content"].as_str().unwrap_or_default());
                reasoning.push_str(msg["thinking"].as_str().unwrap_or_default());
                if let Some(calls) = msg["tool_calls"].as_array() {
                    for call in calls {
                        self.tool(self.tools.len() as u64, &call["function"]);
                    }
                }
                self.stop_reason(field(&v, "done_reason"))?;
                self.done = v["done"] == true;
            }
            "anthropic" => match kind {
                "content_block_start" => {
                    let block = &v["content_block"];
                    match field(block, "type") {
                        "tool_use" => {
                            self.tool(index, block);
                            if block["input"].as_object().is_some_and(|o| !o.is_empty()) {
                                self.tools.get_mut(&index).unwrap().args =
                                    block["input"].to_string();
                            }
                        }
                        "text" => text.push_str(block["text"].as_str().unwrap_or_default()),
                        _ => {}
                    }
                }
                "content_block_delta" => {
                    let delta = &v["delta"];
                    match field(delta, "type") {
                        "text_delta" => text.push_str(delta["text"].as_str().unwrap_or_default()),
                        "thinking_delta" => {
                            reasoning.push_str(delta["thinking"].as_str().unwrap_or_default())
                        }
                        "input_json_delta" => {
                            self.tools
                                .entry(index)
                                .or_default()
                                .args
                                .push_str(delta["partial_json"].as_str().unwrap_or_default());
                        }
                        _ => {}
                    }
                }
                "message_delta" => self.stop_reason(field(&v["delta"], "stop_reason"))?,
                "message_stop" => self.done = true,
                _ => {}
            },
            "openai" => match kind {
                "response.output_text.delta" | "response.refusal.delta" => {
                    text.push_str(v["delta"].as_str().unwrap_or_default());
                }
                "response.reasoning_summary_text.delta" => {
                    reasoning.push_str(v["delta"].as_str().unwrap_or_default());
                }
                "response.output_item.done" if v["item"]["type"] == "function_call" => {
                    self.tool(v["output_index"].as_u64().unwrap_or(0), &v["item"]);
                }
                "response.completed" => {
                    // Some gateways omit output_item.done but provide the complete final output.
                    if self.tools.is_empty() {
                        if let Some(items) = v["response"]["output"].as_array() {
                            for item in items.iter().filter(|m| m["type"] == "function_call") {
                                self.tool(self.tools.len() as u64, item);
                            }
                        }
                    }
                    self.done = true;
                }
                "response.incomplete" => {
                    self.truncated = true;
                    self.done = true;
                }
                _ => {}
            },
            "gemini" => {
                if !v["promptFeedback"]["blockReason"].is_null() {
                    return Err("Gemini отклонил запрос из-за ограничений содержимого.".into());
                }
                let candidate = &v["candidates"][0];
                if let Some(parts) = candidate["content"]["parts"].as_array() {
                    for part in parts {
                        if let Some(s) = part["text"].as_str() {
                            if part["thought"] == true {
                                reasoning.push_str(s);
                            } else {
                                text.push_str(s);
                            }
                        }
                        if let Some(call) = part.get("functionCall") {
                            self.tool(self.tools.len() as u64, call);
                        }
                    }
                }
                self.stop_reason(field(candidate, "finishReason"))?;
            }
            _ => {
                let choice = &v["choices"][0];
                let delta = &choice["delta"];
                text.push_str(
                    delta["content"]
                        .as_str()
                        .or_else(|| delta["refusal"].as_str())
                        .unwrap_or_default(),
                );
                reasoning.push_str(
                    delta["reasoning_content"]
                        .as_str()
                        .or_else(|| delta["reasoning"].as_str())
                        .unwrap_or_default(),
                );
                if let Some(calls) = delta["tool_calls"].as_array() {
                    for (n, call) in calls.iter().enumerate() {
                        self.tool(
                            call["index"].as_u64().unwrap_or(n as u64),
                            &call["function"],
                        );
                    }
                }
                self.stop_reason(field(choice, "finish_reason"))?;
            }
        }
        if !self.tools.is_empty() && data["tools"] != true {
            return Err("Модель запросила отключённый инструмент.".into());
        }
        if !text.is_empty() || !reasoning.is_empty() {
            self.stats.first_token();
            self.text.push_str(&text);
            self.reasoning.push_str(&reasoning);
            emit(self.stats.delta(field(data, "id"), &text, &reasoning));
        }
        Ok(())
    }

    pub fn finish(self, data: &Value, cancelled: bool) -> JsonResult {
        if !cancelled && !self.done && !self.finish_reason {
            return Err("Соединение прервалось до завершения генерации.".into());
        }
        let mut steps = Vec::new();
        let mut edits = Vec::new();
        if !cancelled && !self.truncated {
            if self.tools.len() > 12 {
                return Err("Слишком много действий за один шаг.".into());
            }
            for call in self.tools.into_values() {
                if call.name == "project_step" && data["agent"] == true && data["tools"] == true {
                    steps.push(call.step()?);
                } else {
                    edits.push(call.proposal()?);
                }
            }
        }
        if !cancelled
            && !self.truncated
            // Prefill can end immediately at the model's end-of-turn token.
            && data["continueFinalMessage"] != true
            && self.text.is_empty()
            && edits.is_empty() && steps.is_empty()
            && self.reasoning.is_empty()
        {
            return Err("Модель завершила генерацию без ответа. Проверьте лимит токенов.".into());
        }
        Ok(
            json!({"text":self.text,"reasoning":self.reasoning,"cancelled":cancelled,
            "truncated":self.truncated,"edits":edits,"steps":steps,"stats":self.stats.finish(data)}),
        )
    }
}

// Keep raw bytes until a complete event arrives. UTF-8 characters, JSON escapes and SSE
// delimiters can all straddle HTTP chunks. An SSE event may contain several data lines.
#[derive(Default)]
struct Framer {
    line: Vec<u8>,
    event: Vec<u8>,
    received: usize,
}
impl Framer {
    fn push(
        &mut self,
        bytes: &[u8],
        ndjson: bool,
        mut consume: impl FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        self.received += bytes.len();
        if self.received > MAX_STREAM {
            return Err("Превышен размер потока ответа.".into());
        }
        for segment in bytes.split_inclusive(|c| *c == b'\n') {
            self.line.extend_from_slice(segment);
            if self.line.len() + self.event.len() > MAX_EVENT {
                return Err("Слишком большой фрагмент ответа сервера.".into());
            }
            if !self.line.ends_with(b"\n") {
                continue;
            }
            let line = self.line.trim_ascii();
            if ndjson && !line.is_empty() {
                consume(line)?;
            } else if line.is_empty() && !self.event.is_empty() {
                consume(&self.event)?;
                self.event.clear();
            } else if let Some(payload) = line.strip_prefix(b"data:") {
                if !self.event.is_empty() {
                    self.event.push(b'\n');
                }
                self.event.extend_from_slice(payload.trim_ascii());
            }
            self.line.clear();
        }
        Ok(())
    }
}

// Use the bundled model's own chat template and tokenizer, including tools.
// Older runtimes can lack these endpoints. In that case the server still
// enforces its window and we never request more than the loaded context.
async fn prompt_tokens(server: &Server, body: &Value) -> Option<u64> {
    let template = server
        .request(Method::POST, "/../apply-template")
        .json(body);
    let rendered = server.json(template).await.ok()?;
    let prompt = rendered["prompt"].as_str()?;
    let request = server.request(Method::POST, "/../tokenize").json(&json!({
        "content":prompt,"add_special":true,"parse_special":true
    }));
    Some(server.json(request).await.ok()?["tokens"].as_array()?.len() as u64)
}

fn limit_output(body: &mut Value, context: u64, used: u64) -> Result<(), String> {
    let available = context.saturating_sub(used);
    if available == 0 {
        return Err(format!("Контекст заполнен. Для запроса нужно {used} токенов, окно модели — {context}. Увеличьте контекст в «Локальных моделях» и перезагрузите модель, сократите вложения или начните новый чат."));
    }
    let limit = body["max_tokens"]
        .as_u64()
        .unwrap_or(available)
        .min(available);
    body["max_tokens"] = limit.into();
    if let Some(budget) = body["reasoning_budget_tokens"].as_u64() {
        body["reasoning_budget_tokens"] = budget.min(limit / 2).into();
    }
    Ok(())
}

pub(super) async fn generate(
    server: &Server,
    data: &Value,
    state: &mut Generation,
    emit: impl Fn(Value),
) -> Result<(), String> {
    let provider = server.provider.as_str();
    let model = field(data, "model");
    let path = requests::path(provider, model)?;
    let ndjson = provider == "ollama";
    if ndjson {
        let info = discovery::ollama_detail(server, model).await?;
        if data["tools"] == true
            && info["capabilities"]
                .as_array()
                .is_some_and(|caps| !caps.iter().any(|v| v == "tools"))
        {
            return Err("У этой модели Ollama нет поддержки инструментов.".into());
        }
    }
    let mut body = requests::body(provider, data)?;
    if provider == "builtin" {
        if let Some(context) = data["context"].as_u64().filter(|n| *n > 0) {
            let used = prompt_tokens(server, &body).await.unwrap_or_default();
            limit_output(&mut body, context, used)?;
        }
    }
    let req = server.request(Method::POST, &path).json(&body);
    state.stats = Stats::default();
    let mut res = server.send(req).await?;
    if provider == "groq" {
        state.stats.groq_limits(res.headers());
    }
    let mut framer = Framer::default();
    while let Some(chunk) = res.chunk().await.map_err(network_error)? {
        framer.push(&chunk, ndjson, |event| {
            state.event(server, data, event, &emit)
        })?;
        if state.done {
            return Ok(());
        }
    }
    framer.push(b"\n\n", ndjson, |event| {
        state.event(server, data, event, &emit)
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_agent_calls() {
        for (op, allowed) in [
            ("tree", true),
            ("read", true),
            ("search", true),
            ("test", true),
            ("shell", false),
            ("delete", false),
        ] {
            let mut gen = Generation {
                done: true,
                ..Default::default()
            };
            gen.tools.insert(
                0,
                PendingTool {
                    name: "project_step".into(),
                    args: json!({"op":op,"value":"file"}).to_string(),
                },
            );
            assert_eq!(
                gen.finish(&json!({"agent":true,"tools":true}), false)
                    .is_ok(),
                allowed
            );
        }
    }

    #[test]
    fn local_output_uses_only_remaining_tokens() {
        let mut b = json!({"max_tokens":100000,"reasoning_budget_tokens":50000});
        limit_output(&mut b, 8192, 5694).unwrap();
        assert_eq!(b["max_tokens"], 2498);
        assert_eq!(b["reasoning_budget_tokens"], 1249);
        assert!(limit_output(&mut b, 8192, 8192).is_err());
        assert!(limit_output(&mut b, 8192, 8200).is_err());
        let mut direct = json!({"max_tokens":100000,"reasoning_budget_tokens":0});
        limit_output(&mut direct, 131072, 5694).unwrap();
        assert_eq!(direct["max_tokens"], 100000);
        assert_eq!(direct["reasoning_budget_tokens"], 0);
    }

    #[test]
    fn already_complete_prefill_may_end_without_more_text() {
        let mut generation = Generation::default();
        generation.stop_reason("stop").unwrap();
        let response = generation
            .finish(&json!({"continueFinalMessage":true}), false)
            .unwrap();
        assert_eq!(response["truncated"], false);
        assert_eq!(response["text"], "");
        let mut ordinary = Generation::default();
        ordinary.stop_reason("stop").unwrap();
        assert!(ordinary.finish(&Value::Null, false).is_err());
    }

    #[test]
    fn limit_without_visible_content_can_be_retried() {
        for reasoning in ["", "partial"] {
            let mut generation = Generation {
                reasoning: reasoning.into(),
                ..Default::default()
            };
            generation.stop_reason("length").unwrap();
            let response = generation.finish(&Value::Null, false).unwrap();
            assert_eq!(response["truncated"], true);
            assert_eq!(response["text"], "");
            assert_eq!(response["edits"], json!([]));
        }
    }

    #[test]
    fn arbitrary_utf8_chunk_boundaries() {
        let mut events = vec![];
        let mut framer = Framer::default();
        let raw = ": heartbeat\r\nevent: message\r\ndata: {\"id\":\r\ndata: \"Проверка\"}\r\n\r\ndata: [DONE]\n\n";
        for byte in raw.as_bytes().chunks(1) {
            framer
                .push(byte, false, |item| {
                    events.push(String::from_utf8(item.to_vec()).unwrap());
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(events, vec!["{\"id\":\n\"Проверка\"}", "[DONE]"]);
        let mut events = vec![];
        framer
            .push(b"{\"a\":1}\n{\"a\":2}\n", true, |item| {
                events.push(serde_json::from_slice::<Value>(item).unwrap());
                Ok(())
            })
            .unwrap();
        assert_eq!(events, vec![json!({"a":1}), json!({"a":2})]);
    }

    #[test]
    fn invalid_or_truncated_tool_never_returns_a_patch() {
        for path in ["../other", "C:\\other", "file:stream", "\\\\server\\file"] {
            let tool = PendingTool {
                name: "propose_edit".into(),
                args: json!({"path":path,"content":"x","delete":false}).to_string(),
            };
            assert!(tool.proposal().is_err());
        }
        let mut state = Generation::default();
        state.tool(
            0,
            &json!({"name":"propose_edit","args":{"path":"a","content":"x","delete":false}}),
        );
        state.text = "часть".into();
        state.stop_reason("length").unwrap();
        assert_eq!(
            state.finish(&Value::Null, false).unwrap()["edits"],
            json!([])
        );
    }
}
