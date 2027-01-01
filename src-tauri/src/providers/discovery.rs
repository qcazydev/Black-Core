use super::{field, free, JsonResult, Method, Server};
use futures_util::{stream, StreamExt};
use serde_json::{json, Value};

fn rows<'a>(data: &'a Value, key: &str) -> Result<&'a [Value], String> {
    data[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "Сервер не вернул список моделей. Проверьте адрес API.".into())
}

fn normalize(id: &str, data: &Value) -> Value {
    let name = ["displayName", "display_name", "name"]
        .into_iter()
        .map(|k| field(data, k))
        .find(|x| !x.is_empty())
        .unwrap_or(id);
    let caps = &data["capabilities"];
    let tools = caps["tools"]["supported"]
        .as_bool()
        .or_else(|| caps["trained_for_tool_use"].as_bool());
    let vision = caps["vision"]
        .as_bool()
        .or_else(|| caps["image_input"]["supported"].as_bool())
        .or_else(|| {
            data["modalities"]["input"].as_array().map(|list| {
                list.iter()
                    .any(|v| v.as_str().is_some_and(|s| s.starts_with("image")))
            })
        });
    let context = [
        &data["limit"]["context"],
        &data["context_length"],
        &data["max_input_tokens"],
        &data["inputTokenLimit"],
        &data["loaded_instances"][0]["config"]["context_length"],
        &data["max_context_length"],
        &data["meta"]["n_ctx_train"],
    ]
    .into_iter()
    .filter_map(Value::as_u64)
    .find(|n| *n > 0);
    let effort = &caps["effort"];
    let reasoning = caps["reasoning"]["effort"]
        .as_array()
        .or_else(|| caps["reasoning"]["allowed_options"].as_array())
        .cloned()
        .unwrap_or_else(|| {
            ["low", "medium", "high", "xhigh", "max"]
                .into_iter()
                .filter(|level| effort[*level]["supported"] == true)
                .map(Value::from)
                .collect()
        });
    let prices = &data["cost"]["text"];
    json!({
        "id":id, "name":name, "context":context, "tools":tools, "vision":vision,
        "reasoning":reasoning, "inputPrice":prices["input"]["price"].as_f64(),
        "outputPrice":prices["output"]["price"].as_f64()
    })
}

fn builtin_info(model: &mut Value, props: &Value) {
    let caps = &props["chat_template_caps"];
    model["tools"] = match (
        caps["supports_tools"].as_bool(),
        caps["supports_tool_calls"].as_bool(),
    ) {
        (Some(false), _) | (_, Some(false)) => json!(false),
        (Some(true), Some(true)) => json!(true),
        _ => Value::Null,
    };
    if let Some(ctx) = props["default_generation_settings"]["n_ctx"]
        .as_u64()
        .filter(|n| *n > 0)
    {
        model["context"] = ctx.into();
    }
    if let Some(vision) = props["modalities"]["vision"].as_bool() {
        model["vision"] = vision.into();
    }
    if caps["reasoning_effort_levels"].is_array() {
        model["reasoning"] = caps["reasoning_effort_levels"].clone();
    }
    // llama.cpp lists effort levels separately from the template's boolean switch.
    if field(props, "chat_template").contains("enable_thinking") {
        if let Some(levels) = model["reasoning"].as_array_mut() {
            if !levels
                .iter()
                .any(|s| s == "off" || s == "none" || s == "false")
            {
                levels.insert(0, json!("off"));
            }
        }
    }
}

fn ollama_cloud(model: &str, data: &Value) -> bool {
    // A localhost Ollama service can itself forward cloud requests.
    let id = model.to_ascii_lowercase();
    id.ends_with(":cloud")
        || id.ends_with("-cloud")
        || !field(data, "remote_model").is_empty()
        || !field(data, "remote_host").is_empty()
}

pub(super) async fn ollama_detail(server: &Server, model: &str) -> JsonResult {
    let req = server
        .request(Method::POST, "/api/show")
        .json(&json!({"model":model}));
    let detail = server.json(req).await?;
    if ollama_cloud(model, &detail) {
        return Err(
            "Модель Ollama использует облако. Для локального режима выберите загруженную модель."
                .into(),
        );
    }
    Ok(detail)
}

fn ollama_model(id: &str, detail: &Value) -> Option<Value> {
    let mut model = normalize(id, detail);
    if let Some(caps) = detail["capabilities"].as_array() {
        if !caps.iter().any(|v| v == "completion") {
            return None;
        }
        model["tools"] = json!(caps.iter().any(|v| v == "tools"));
        model["vision"] = json!(caps.iter().any(|v| v == "vision"));
    }
    if let Some(values) = detail["thinking"]["values"].as_array() {
        model["reasoning"] = Value::Array(
            values
                .iter()
                .filter_map(|v| {
                    if v.is_boolean() {
                        Some(Value::String(v.to_string()))
                    } else if v.is_string() {
                        Some(v.clone())
                    } else {
                        None
                    }
                })
                .collect(),
        );
    }
    if let Some(info) = detail["model_info"].as_object() {
        if let Some((_, ctx)) = info.iter().find(|(k, _)| k.ends_with(".context_length")) {
            model["context"] = ctx.clone();
        }
    }
    Some(model)
}

async fn ollama_list(server: &Server) -> Result<Vec<Value>, String> {
    let tags = server.get("/api/tags").await?;
    let ids = rows(&tags, "models")?
        .iter()
        .filter_map(|entry| {
            let id = entry["name"].as_str().or_else(|| entry["model"].as_str())?;
            (!ollama_cloud(id, entry)).then(|| id.to_owned())
        })
        .collect::<Vec<_>>();
    // /api/show only reads model metadata. Limit parallel reads on slower disks.
    let results = stream::iter(ids)
        .map(|id| async move {
            let detail = ollama_detail(server, &id).await?;
            Ok::<_, String>(ollama_model(&id, &detail))
        })
        .buffered(3)
        .collect::<Vec<_>>()
        .await;
    let mut models = vec![];
    let mut last_error = None;
    for row in results {
        match row {
            Ok(Some(model)) => models.push(model),
            Ok(None) => {}
            Err(error) => last_error = Some(error),
        }
    }
    if models.is_empty() {
        if let Some(error) = last_error {
            return Err(error);
        }
    }
    Ok(models)
}

async fn paged(server: &Server, gemini: bool) -> Result<Vec<Value>, String> {
    let mut models = vec![];
    let mut cursor = String::new();
    for _ in 0..50 {
        let mut url = reqwest::Url::parse(&server.base).map_err(|_| "Неверный адрес API.")?;
        url.query_pairs_mut()
            .append_pair(if gemini { "pageSize" } else { "limit" }, "100");
        if !cursor.is_empty() {
            url.query_pairs_mut()
                .append_pair(if gemini { "pageToken" } else { "after_id" }, &cursor);
        }
        let req = server.request(
            Method::GET,
            &format!("/models?{}", url.query().unwrap_or_default()),
        );
        let page = server.json(req).await?;
        for item in rows(&page, if gemini { "models" } else { "data" })? {
            if gemini
                && !item["supportedGenerationMethods"]
                    .as_array()
                    .is_some_and(|methods| methods.iter().any(|m| m == "generateContent"))
            {
                continue;
            }
            let id = if gemini {
                field(item, "name").trim_start_matches("models/")
            } else {
                field(item, "id")
            };
            if !id.is_empty() {
                models.push(normalize(id, item));
            }
        }
        if !gemini && page["has_more"] != true {
            return Ok(models);
        }
        let token = field(&page, if gemini { "nextPageToken" } else { "last_id" });
        if token.is_empty() {
            return Ok(models);
        }
        if token == cursor {
            break;
        }
        cursor = token.into();
    }
    Err("Сервер не закончил выдачу списка моделей.".into())
}

fn usage(data: &Value) -> JsonResult {
    let mut result = json!({});
    for name in ["rolling", "weekly", "monthly"] {
        let meter = &data["usage"][name];
        result[name] = if let (Some(percent @ 0..=100), Some(status), Some(reset)) = (
            meter["percent"].as_u64(),
            meter["status"].as_str(),
            meter["resetsAt"].as_str(),
        ) {
            json!({"percent":percent,"status":status,"resetsAt":reset})
        } else {
            Value::Null
        };
    }
    if result.as_object().unwrap().values().all(Value::is_null) {
        return Err("OpenCode Go не вернул данные об общей квоте.".into());
    }
    Ok(result)
}

// The public NVIDIA list also includes non-chat services. Most entries expose
// only an ID, so keep unknown models selectable and allow manual IDs in the UI.
fn nvidia_chat_candidate(id: &str, item: &Value) -> bool {
    if let Some(endpoints) = item["supported_endpoints"].as_array() {
        return endpoints
            .iter()
            .any(|v| v.as_str().is_some_and(|p| p.ends_with("chat/completions")));
    }
    let name = id
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    !matches!(
        field(item, "type"),
        "embedding" | "embeddings" | "rerank" | "reranker"
    ) && !matches!(
        name.as_str(),
        "nvclip" | "ai-synthetic-video-detector" | "gliner2-pii"
    ) && !name.split(['-', '_']).any(|s| {
        matches!(
            s,
            "embed" | "embedqa" | "embedding" | "embeddings" | "rerank" | "reranker"
        )
    })
}

fn catalog_item(provider: &str, item: &Value, props: Option<&Value>) -> Option<Value> {
    match provider {
        "openrouter" => return free::openrouter_item(item),
        "groq" => return free::groq_item(item),
        _ => {}
    }
    let id = item["id"].as_str()?.trim();
    if id.is_empty() || (provider == "nvidia" && !nvidia_chat_candidate(id, item)) {
        return None;
    }
    if provider == "opencode"
        && (item["type"].as_str().is_some_and(|s| s != "chat")
            || item["go"]["unavailable_in_region"] == true)
    {
        return None;
    }
    let mut model = normalize(id, item);
    if provider == "nvidia" && id == super::NVIDIA_QWEN4 {
        // https://build.nvidia.com/qwen/qwen4-35b-a3b/apireference
        for (key, value) in [
            ("reasoning", json!(["off", "on"])),
            ("tools", json!(true)),
            ("vision", json!(true)),
            ("context", json!(1_048_576)),
        ] {
            if model[key].is_null() || model[key].as_array().is_some_and(Vec::is_empty) {
                model[key] = value;
            }
        }
    }
    if provider == "opencode" {
        // An omitted field does not mean that training is disabled.
        model["training"] = json!(item["go"]["training"].as_bool());
    }
    if let Some(props) = props {
        builtin_info(&mut model, props);
    }
    Some(model)
}

pub(super) async fn load(server: &Server, op: &str) -> JsonResult {
    if op == "ai.usage" {
        if server.provider == "openrouter" {
            let result = server.get("/key").await?;
            let quota = &result["data"]["free_model_daily_requests"];
            return Ok(json!({
                "limit":quota["limit"].as_u64(),
                "remaining":quota["remaining"].as_u64()
            }));
        }
        if server.provider != "opencode" {
            return Err("Квота по запросу доступна только для OpenCode Go и OpenRouter.".into());
        }
        return usage(&server.get("/v1/usage").await?);
    }
    let mut models = match server.provider.as_str() {
        "ollama" => ollama_list(server).await?,
        "gemini" | "anthropic" => paged(server, server.provider == "gemini").await?,
        p => {
            let props = if p == "builtin" {
                server.get("/../props").await.ok()
            } else {
                None
            };
            let lm = if p == "lmstudio" && server.base.ends_with("/v1") {
                server
                    .get("/../api/v1/models")
                    .await
                    .ok()
                    .filter(|data| data["models"].is_array())
            } else {
                None
            };
            if let Some(list) = lm {
                rows(&list, "models")?
                    .iter()
                    .filter(|m| m["type"] == "llm")
                    .filter_map(|m| Some(normalize(m["key"].as_str()?, m)))
                    .collect()
            } else {
                let list = server
                    .get(if p == "opencode" {
                        "/v1/models"
                    } else {
                        "/models"
                    })
                    .await?;
                rows(&list, "data")?
                    .iter()
                    .filter_map(|m| catalog_item(p, m, props.as_ref()))
                    .collect()
            }
        }
    };
    models.sort_by(|a, b| field(a, "id").cmp(field(b, "id")));
    models.dedup_by(|a, b| a["id"] == b["id"]);
    // Keep the automatic free route easy to find even in a long catalog.
    if server.provider == "openrouter" {
        if let Some(index) = models.iter().position(|m| m["id"] == "openrouter/free") {
            models[..=index].rotate_right(1);
        }
    }
    Ok(json!({"models":models,"cloud":server.remote}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_can_disable_thinking_independently_of_effort_levels() {
        let mut m = normalize("local", &Value::Null);
        let mut props = json!({"chat_template_caps":{"reasoning_effort_levels":["low","high"]}});
        builtin_info(&mut m, &props);
        assert_eq!(m["reasoning"], json!(["low", "high"]));
        props["chat_template"] = json!("{% if enable_thinking %}...{% endif %}");
        builtin_info(&mut m, &props);
        assert_eq!(m["reasoning"], json!(["off", "low", "high"]));
        props["chat_template_caps"]["reasoning_effort_levels"] = json!([]);
        builtin_info(&mut m, &props);
        assert_eq!(m["reasoning"], json!(["off"]));
    }

    #[test]
    fn go_public_catalog_shape_and_training() {
        // Minimal subset of the public 2026-12-31 response. No key or external I/O.
        let response = json!({"object":"list","data":[
            {"id":"beam-contributor","name":"Beam Contributor","type":"chat",
             "go":{"monthly_usage":null,"training":true,"unavailable_in_region":false},
             "cost":{"text":{"input":{"price":0},"output":{"price":0}}}},
            {"id":"qwen4-max","name":"Qwen4 Max","type":"chat",
             "go":{"training":false,"monthly_usage":{"go":15,"go-plus":60,"go-teams":20}},
             "limit":{"context":1000000,"output":262144},
             "modalities":{"input":["text","image/jpeg"]},
             "capabilities":{"tools":{"supported":true},"reasoning":{"effort":["low","high","xhigh"]}},
             "cost":{"text":{"input":{"price":1.5},"output":{"price":4.5}}}},
            {"id":"qwen3-embedding-8b","type":"embedding"},
            {"id":"jev-1.16","type":"decision"}
        ]});
        let rows = rows(&response, "data").unwrap();
        let models = rows
            .iter()
            .filter_map(|item| catalog_item("opencode", item, None))
            .collect::<Vec<_>>();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0]["training"], true);
        assert_eq!(models[0]["inputPrice"], 0.0);
        assert_eq!(models[1]["training"], false);
        assert_eq!(models[1]["context"], 1_000_000);
        assert_eq!(models[1]["tools"], true);
        assert_eq!(models[1]["vision"], true);
        assert_eq!(models[1]["reasoning"], json!(["low", "high", "xhigh"]));
        assert_eq!(models[1]["outputPrice"], 4.5);
        assert!(models[1].get("monthly_usage").is_none());
        let mut restricted = rows[0].clone();
        restricted["go"]["unavailable_in_region"] = true.into();
        assert!(catalog_item("opencode", &restricted, None).is_none());
        assert!(
            catalog_item("opencode", &json!({"id":"minimal"}), None).unwrap()["training"].is_null()
        );
    }

    #[test]
    fn missing_metadata_stays_unknown() {
        let m = normalize("x", &json!({"id":"x"}));
        for k in ["context", "vision", "tools", "inputPrice", "outputPrice"] {
            assert!(m[k].is_null());
        }
    }

    #[test]
    fn go_quota_is_shared() {
        let raw = json!({"usage":{"rolling":{"status":"ok","percent":0,"resetsAt":"2026-01-01T10:00:00Z"},
            "weekly":{"status":"rate-limited","percent":100,"resetsAt":"2026-01-05T00:00:00Z"}},
            "go":{"monthly_usage":{"go":20}}});
        let out = usage(&raw).unwrap();
        assert_eq!(out["rolling"]["percent"], 0);
        assert_eq!(out["weekly"]["percent"], 100);
        assert!(out["monthly"].is_null());
        assert!(usage(&json!({})).is_err());
    }

    #[test]
    fn external_ollama_and_missing_tools() {
        assert!(ollama_cloud(
            "custom",
            &json!({"remote_host":"https://example.com"})
        ));
        assert!(ollama_cloud("model:cloud", &Value::Null));
        let item = ollama_model("m", &json!({"capabilities":["completion","vision"]})).unwrap();
        assert_eq!(item["tools"], false);
        assert_eq!(item["vision"], true);
    }
}
